//! Running processes, read from the system. On macOS this starts no `ps`, which used to be
//! most of what the daemon started.

pub(super) struct Process {
    pub pid: u32,
    pub parent: u32,
    /// macOS does not tell when another user's process started.
    pub started: Option<i64>,
    pub command: String,
}

pub(crate) use system::parent_and_program;
#[cfg(unix)]
pub(super) use system::all;
pub(super) use system::some;

#[cfg(target_os = "macos")]
mod system {
    use super::Process;
    use libc::{c_int, pid_t};
    use std::ffi::{c_char, CStr};
    use std::mem::{size_of, size_of_val, MaybeUninit};

    /// `proc_bsdshortinfo` and its flavor from `sys/proc_info.h`, missing in our libc version.
    #[repr(C)]
    struct ShortInfo {
        _pid: u32,
        parent: u32,
        _group_and_status: [u32; 2],
        name: [c_char; 16],
        _flags_and_owners: [u32; 8],
    }
    const SHORT_INFO: c_int = 13;

    pub fn all() -> Vec<Process> {
        read(pids())
    }

    pub fn some(pids: &[&str]) -> Vec<Process> {
        read(pids.iter().filter_map(|pid| pid.parse().ok()).collect())
    }

    pub fn parent_and_program(pid: u32) -> Option<(u32, String)> {
        let pid = pid_t::try_from(pid).ok()?;
        let parent = short_info(pid)?.parent;
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let length =
            unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        path.truncate(usize::try_from(length).ok()?);
        Some((parent, String::from_utf8_lossy(&path).into_owned()))
    }

    fn pids() -> Vec<pid_t> {
        let mut pids: Vec<pid_t> = vec![0; 4096];
        loop {
            let size = size_of_val(pids.as_slice()) as c_int;
            let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
            let count = usize::try_from(count).unwrap_or(0);
            // A full buffer can mean that some did not fit.
            if count < pids.len() {
                pids.truncate(count);
                return pids;
            }
            pids.resize(pids.len() * 2, 0);
        }
    }

    fn read(pids: Vec<pid_t>) -> Vec<Process> {
        let mut buffer = vec![0u8; max_argument_bytes()];
        pids.into_iter()
            .filter_map(|pid| {
                // Only the short form can be read for other users' processes.
                let (parent, started, name) = match info(pid) {
                    Some(info) => (
                        info.pbi_ppid,
                        i64::try_from(info.pbi_start_tvsec).ok(),
                        text(&info.pbi_comm),
                    ),
                    None => {
                        let info = short_info(pid)?;
                        (info.parent, None, text(&info.name))
                    }
                };
                let command = command(pid, &mut buffer).unwrap_or(name);
                (!command.is_empty()).then(|| Process {
                    pid: pid.unsigned_abs(),
                    parent,
                    started,
                    command,
                })
            })
            .collect()
    }

    fn info(pid: pid_t) -> Option<libc::proc_bsdinfo> {
        unsafe { pid_info(pid, libc::PROC_PIDTBSDINFO) }
    }

    fn short_info(pid: pid_t) -> Option<ShortInfo> {
        unsafe { pid_info(pid, SHORT_INFO) }
    }

    /// # Safety
    /// `T` must be the plain C struct that belongs to `flavor`.
    unsafe fn pid_info<T>(pid: pid_t, flavor: c_int) -> Option<T> {
        let mut info = MaybeUninit::<T>::zeroed();
        let size = size_of::<T>() as c_int;
        let read = libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size);
        (read == size).then(|| info.assume_init())
    }

    fn text(value: &[c_char]) -> String {
        let bytes: Vec<u8> = value.iter().map(|byte| *byte as u8).collect();
        CStr::from_bytes_until_nul(&bytes)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn max_argument_bytes() -> usize {
        let mut value: c_int = 0;
        let mut size = size_of::<c_int>();
        let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let result = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as u32,
                (&raw mut value).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            usize::try_from(value).unwrap_or(0)
        } else {
            1024 * 1024
        }
    }

    fn command(pid: pid_t, buffer: &mut [u8]) -> Option<String> {
        let mut size = buffer.len();
        let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let result = unsafe {
            libc::sysctl(
                name.as_mut_ptr(),
                name.len() as u32,
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if result != 0 {
            return None;
        }
        arguments(buffer.get(..size)?)
    }

    /// The layout is the argument count, the program path, padding, then the arguments and
    /// the environment, each ended by a zero byte.
    pub(super) fn arguments(raw: &[u8]) -> Option<String> {
        let (count, rest) = raw.split_first_chunk::<4>()?;
        let count = usize::try_from(i32::from_ne_bytes(*count)).ok()?;
        let path_end = rest.iter().position(|byte| *byte == 0)?;
        let rest = &rest[path_end..];
        let start = rest.iter().position(|byte| *byte != 0)?;
        let arguments: Vec<_> = rest[start..]
            .split(|byte| *byte == 0)
            .take(count)
            .map(String::from_utf8_lossy)
            .collect();
        let command = arguments.join(" ");
        let words: Vec<_> = command.split_whitespace().collect();
        (!words.is_empty()).then(|| words.join(" "))
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use super::Process;
    use std::process::Command;

    #[cfg(unix)]
    pub fn all() -> Vec<Process> {
        ps(&["-Ao", "pid=,ppid=,lstart=,command="])
    }

    pub fn some(pids: &[&str]) -> Vec<Process> {
        ps(&["-p", &pids.join(","), "-o", "pid=,ppid=,lstart=,command="])
    }

    pub fn parent_and_program(pid: u32) -> Option<(u32, String)> {
        let output = Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "ppid=,comm="])
            .output()
            .ok()?;
        let value = String::from_utf8_lossy(&output.stdout);
        let (parent, program) = value.trim().split_once(char::is_whitespace)?;
        Some((parent.parse().ok()?, program.trim().to_string()))
    }

    fn ps(args: &[&str]) -> Vec<Process> {
        match Command::new("ps").args(args).output() {
            Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(parse)
                .collect(),
            _ => Vec::new(),
        }
    }

    fn parse(line: &str) -> Option<Process> {
        let mut parts = line.split_whitespace();
        let pid = parts.next()?.parse().ok()?;
        let parent = parts.next()?.parse().ok()?;
        // lstart= emits exactly 5 fixed tokens: "Day Mon DoM HH:MM:SS Year"
        let started: Vec<&str> = parts.by_ref().take(5).collect();
        let command = parts.collect::<Vec<_>>().join(" ");
        (started.len() == 5 && !command.is_empty()).then(|| Process {
            pid,
            parent,
            started: parse_lstart(&started.join(" ")),
            command,
        })
    }

    fn parse_lstart(value: &str) -> Option<i64> {
        use chrono::{NaiveDateTime, TimeZone};
        let naive = NaiveDateTime::parse_from_str(value, "%a %b %e %H:%M:%S %Y").ok()?;
        chrono::Local
            .from_local_datetime(&naive)
            .single()
            .map(|time| time.timestamp())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn arguments_stop_before_the_environment() {
        let mut raw = 3i32.to_ne_bytes().to_vec();
        raw.extend(b"/bin/node\0\0\0\0node\0claude\0--name a\nb\0HOME=/Users/me\0");
        assert_eq!(
            system::arguments(&raw).as_deref(),
            Some("node claude --name a b")
        );
        assert_eq!(system::arguments(&raw[..4]), None);
        assert_eq!(system::arguments(&[]), None);
    }

    #[test]
    fn a_child_process_is_listed_like_ps_lists_it() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        // Until the program is loaded, the child still shows its parent's arguments.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut found = some(&[&pid.to_string()]);
        while found.first().is_none_or(|p| p.command != "/bin/sleep 30")
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
            found = some(&[&pid.to_string()]);
        }
        let ps = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "lstart="])
            .output()
            .unwrap();
        let listed = all().into_iter().any(|process| process.pid == pid);
        let parent = parent_and_program(pid);
        child.kill().unwrap();
        child.wait().unwrap();

        let started = chrono::DateTime::from_timestamp(found[0].started.unwrap(), 0)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%a %b %e %H:%M:%S %Y")
            .to_string();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].command, "/bin/sleep 30");
        assert_eq!(found[0].parent, std::process::id());
        assert_eq!(started, String::from_utf8_lossy(&ps.stdout).trim());
        assert!(listed);
        assert_eq!(parent, Some((std::process::id(), "/bin/sleep".into())));
    }

    #[test]
    fn processes_of_other_users_keep_their_parent() {
        let launchd = some(&["1"]);
        assert_eq!(launchd[0].command, "launchd");
        assert_eq!(launchd[0].parent, 0);
    }
}
