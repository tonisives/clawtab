use crate::debug_spawn;
use serde::Serialize;
use std::collections::HashSet;
use std::process::{Command, Output};

mod agent_titles;
#[cfg(test)]
mod auto_yes_tests;
mod window_name;
pub use agent_titles::sync_agent_titles;
pub use window_name::next_ct_window_name;
mod group_session;
pub use group_session::find_group_session;
mod pane_lifecycle;
pub(crate) use pane_lifecycle::{
    capture_pane_on_activity, reconcile_pane_process_state, wait_for_pane_exit,
    PANE_RECONCILE_INTERVAL,
};
pub use pane_lifecycle::{pane_process_state, retain_exited_pane, PaneProcessState};

const AUTO_YES_MONITOR_BELL_ORIGINAL: &str = "@clawtab-auto-yes-monitor-bell-original";
const AUTO_YES_PANE_OPTION: &str = "@clawtab-auto-yes";

#[derive(Debug, Clone, Serialize)]
pub struct TmuxWindow {
    pub name: String,
    pub index: u32,
    pub active: bool,
}

/// Run `tmux <args>` with telemetry. Mirrors `Command::new("tmux").args(args).output()`.
fn run(args: &[&str], callsite: &'static str) -> std::io::Result<Output> {
    debug_spawn::run_logged("tmux", args, callsite)
}

pub fn is_available() -> bool {
    run(&["-V"], "tmux::is_available")
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Restore daemon auto-yes state from the pane-local options that survive a
/// daemon rebuild or restart.
pub fn auto_yes_panes_from_options() -> Result<HashSet<String>, String> {
    let output = run(
        &["list-panes", "-a", "-F", "#{pane_id}\t#{@clawtab-auto-yes}"],
        "tmux::auto_yes_panes_from_options",
    )
    .map_err(|e| format!("Failed to list tmux panes: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("no server running") || stderr.contains("no sessions") {
            return Ok(HashSet::new());
        }
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (pane_id, enabled) = line.split_once('\t')?;
            (enabled == "1").then(|| pane_id.to_string())
        })
        .collect())
}

/// Suppress background terminal bells for windows containing auto-yes panes.
/// Codex emits a terminal notification before an approval hook can answer, so
/// tmux must stop that bell from reaching the terminal while auto-yes is active.
/// The previous window value is restored when its last auto-yes pane is removed.
pub fn sync_auto_yes_bell_monitoring(auto_yes_panes: &HashSet<String>) -> Result<(), String> {
    let panes_output = run(
        &[
            "list-panes",
            "-a",
            "-F",
            &format!("#{{pane_id}}\t#{{window_id}}\t#{{{AUTO_YES_PANE_OPTION}}}"),
        ],
        "tmux::sync_auto_yes_bell_monitoring::list_panes",
    )
    .map_err(|e| format!("Failed to list tmux panes: {}", e))?;

    if !panes_output.status.success() {
        let stderr = String::from_utf8_lossy(&panes_output.stderr);
        if stderr.contains("no server running") || stderr.contains("no sessions") {
            return Ok(());
        }
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    let format = format!(
        "#{{window_id}}\t#{{monitor-bell}}\t#{{{}}}",
        AUTO_YES_MONITOR_BELL_ORIGINAL
    );
    let windows_output = run(
        &["list-windows", "-a", "-F", &format],
        "tmux::sync_auto_yes_bell_monitoring::list_windows",
    )
    .map_err(|e| format!("Failed to list tmux windows: {}", e))?;
    if !windows_output.status.success() {
        return Err(format!(
            "tmux error: {}",
            String::from_utf8_lossy(&windows_output.stderr).trim()
        ));
    }

    let updates = auto_yes_option_updates(
        &String::from_utf8_lossy(&panes_output.stdout),
        &String::from_utf8_lossy(&windows_output.stdout),
        auto_yes_panes,
    );
    if !updates.is_empty() {
        let args: Vec<_> = updates.iter().map(String::as_str).collect();
        let output = run(&args, "tmux::sync_auto_yes_bell_monitoring::update")
            .map_err(|e| format!("Failed to sync auto-yes options: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "tmux error: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
    }
    Ok(())
}

// Only send changed options, in one tmux command queue. Rewriting every pane
// makes a toggle slower as more terminal sessions are opened.
fn auto_yes_option_updates(
    panes: &str,
    windows: &str,
    auto_yes_panes: &HashSet<String>,
) -> Vec<String> {
    let mut updates = Vec::new();
    let mut append = |args: &[&str]| {
        if !updates.is_empty() {
            updates.push(";".into());
        }
        updates.extend(args.iter().map(|arg| (*arg).to_string()));
    };
    let mut auto_yes_windows = HashSet::new();
    for line in panes.lines() {
        let mut fields = line.splitn(3, '\t');
        let (Some(pane), Some(window)) = (fields.next(), fields.next()) else {
            continue;
        };
        let enabled = fields.next().unwrap_or_default();
        if auto_yes_panes.contains(pane) {
            auto_yes_windows.insert(window);
            if enabled != "1" {
                append(&["set-option", "-pt", pane, AUTO_YES_PANE_OPTION, "1"]);
            }
        } else if !enabled.is_empty() {
            append(&["set-option", "-pqu", "-t", pane, AUTO_YES_PANE_OPTION]);
        }
    }

    let mut seen_windows = HashSet::new();
    for line in windows.lines() {
        let mut fields = line.splitn(3, '\t');
        let Some(window_id) = fields.next() else {
            continue;
        };
        if !seen_windows.insert(window_id) {
            continue;
        }
        let monitor_bell = match fields.next().unwrap_or("1") {
            "0" | "off" => "off",
            _ => "on",
        };
        let original = fields.next().unwrap_or("");

        if auto_yes_windows.contains(window_id) {
            if original.is_empty() {
                append(&[
                    "set-option",
                    "-w",
                    "-t",
                    window_id,
                    AUTO_YES_MONITOR_BELL_ORIGINAL,
                    monitor_bell,
                ]);
            }
            if monitor_bell != "off" {
                append(&["set-option", "-w", "-t", window_id, "monitor-bell", "off"]);
            }
        } else if !original.is_empty() {
            if monitor_bell != original {
                append(&[
                    "set-option",
                    "-w",
                    "-t",
                    window_id,
                    "monitor-bell",
                    original,
                ]);
            }
            append(&[
                "set-option",
                "-wqu",
                "-t",
                window_id,
                AUTO_YES_MONITOR_BELL_ORIGINAL,
            ]);
        }
    }

    updates
}

pub fn list_sessions() -> Result<Vec<String>, String> {
    let output = run(
        &["list-sessions", "-F", "#{session_name}"],
        "tmux::list_sessions",
    )
    .map_err(|e| format!("Failed to run tmux: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        // "no server running" is not an error, just means no sessions
        if stderr.contains("no server running") || stderr.contains("no sessions") {
            return Ok(vec![]);
        }
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect())
}

pub fn list_windows(session: &str) -> Result<Vec<TmuxWindow>, String> {
    let output = run(
        &[
            "list-windows",
            "-t",
            session,
            "-F",
            "#{window_index}:#{window_name}:#{window_active}",
        ],
        "tmux::list_windows",
    )
    .map_err(|e| format!("Failed to list tmux windows: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(3, ':').collect();
            if parts.len() >= 3 {
                Some(TmuxWindow {
                    index: parts[0].parse().unwrap_or(0),
                    name: parts[1].to_string(),
                    active: parts[2] == "1",
                })
            } else {
                None
            }
        })
        .collect())
}

pub fn session_exists(session: &str) -> bool {
    run(&["has-session", "-t", session], "tmux::session_exists")
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// True for ephemeral `clawtab-*-view-N` sessions created by the PTY viewer.
fn is_view_session(name: &str) -> bool {
    name.starts_with("clawtab-") && name.contains("-view-")
}

/// Resolve the real owning (non-view) tmux session for a pane.
///
/// `display-message -t %pane_id -p '#{session_name}'` is unreliable when the
/// pane's window is shared across a session group: tmux picks whichever group
/// member it likes, often returning an ephemeral `clawtab-*-view-N` session.
/// Instead, look up the pane's window_id, then list all windows to find the
/// non-view session that owns that window.
pub fn resolve_real_session_for_pane(pane_id: &str) -> Result<String, String> {
    let window_id = run(
        &["display-message", "-t", pane_id, "-p", "#{window_id}"],
        "tmux::resolve_real_session_for_pane::window_id",
    )
    .map_err(|e| format!("Failed to resolve window for pane: {}", e))?;
    if !window_id.status.success() {
        return Err(format!(
            "tmux error: {}",
            String::from_utf8_lossy(&window_id.stderr).trim()
        ));
    }
    let window_id = String::from_utf8_lossy(&window_id.stdout)
        .trim()
        .to_string();

    let output = run(
        &[
            "list-windows",
            "-a",
            "-F",
            "#{session_name}\x1e#{window_id}",
        ],
        "tmux::resolve_real_session_for_pane::list_windows",
    )
    .map_err(|e| format!("Failed to list windows: {}", e))?;
    if !output.status.success() {
        return Err(format!(
            "tmux error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let mut fallback: Option<String> = None;
    for line in raw.lines() {
        let mut parts = line.splitn(2, '\x1e');
        let session = parts.next().unwrap_or("");
        let wid = parts.next().unwrap_or("");
        if wid != window_id {
            continue;
        }
        if !is_view_session(session) {
            return Ok(session.to_string());
        }
        if fallback.is_none() {
            fallback = Some(session.to_string());
        }
    }
    fallback.ok_or_else(|| format!("no session owns window {}", window_id))
}

pub fn create_session(session: &str) -> Result<(), String> {
    let output = run(
        &["new-session", "-d", "-s", session],
        "tmux::create_session",
    )
    .map_err(|e| format!("Failed to create tmux session: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

pub fn window_exists(session: &str, window_name: &str) -> bool {
    list_windows(session)
        .map(|windows| windows.iter().any(|w| w.name == window_name))
        .unwrap_or(false)
}

/// Resolve the tmux session that should host a fork of `pane_id`.
///
/// If the pane is in a ct-* window, we must use the origin session recorded in
/// `@clawtab-origin` rather than `#{session_name}`. Session groups resolve the
/// latter non-deterministically to whichever group member tmux feels like,
/// often a dying clawtab-view-*.
///
/// For all other windows (e.g. clawtab-shell-*), we use the same window-ID
/// scan as `resolve_real_session_for_pane` so that panes viewed through an
/// ephemeral view session are still routed to the real owning session, not to
/// the view session or the user's own tmux session.
pub fn resolve_fork_session(pane_id: &str) -> Result<String, String> {
    let info = run(
        &[
            "display-message",
            "-t",
            pane_id,
            "-p",
            "#{session_name}|CT|#{window_id}|CT|#{window_name}",
        ],
        "tmux::resolve_fork_session::info",
    )
    .map_err(|e| format!("Failed to run tmux: {}", e))?;
    if !info.status.success() {
        return Err(format!(
            "tmux display-message: {}",
            String::from_utf8_lossy(&info.stderr).trim()
        ));
    }
    let raw = String::from_utf8_lossy(&info.stdout).trim().to_string();
    let parts: Vec<&str> = raw.split("|CT|").collect();
    if parts.len() < 3 {
        return Err(format!("malformed display-message output: {}", raw));
    }
    let window_id = parts[1];
    let window_name = parts[2];

    if window_name.starts_with("ct-") {
        let origin = run(
            &[
                "show-options",
                "-w",
                "-v",
                "-t",
                window_id,
                "@clawtab-origin",
            ],
            "tmux::resolve_fork_session::origin",
        )
        .map_err(|e| format!("Failed to read @clawtab-origin: {}", e))?;
        if origin.status.success() {
            let origin_raw = String::from_utf8_lossy(&origin.stdout).trim().to_string();
            if let Some(origin_session) = origin_raw.split('\t').next() {
                if !origin_session.is_empty() {
                    return Ok(origin_session.to_string());
                }
            }
        }
    }

    // For non-ct-* windows (e.g. clawtab-shell-*), resolve via window-ID scan
    // so that panes viewed through a view session are correctly routed to the
    // real owning session rather than the ephemeral view session (or whatever
    // session tmux happens to report for the group member).
    let all_windows = run(
        &[
            "list-windows",
            "-a",
            "-F",
            "#{session_name}\x1e#{window_id}",
        ],
        "tmux::resolve_fork_session::list_windows",
    )
    .map_err(|e| format!("Failed to list windows: {}", e))?;
    if all_windows.status.success() {
        let raw_all = String::from_utf8_lossy(&all_windows.stdout);
        let mut fallback: Option<String> = None;
        for line in raw_all.lines() {
            let mut ps = line.splitn(2, '\x1e');
            let session = ps.next().unwrap_or("");
            let wid = ps.next().unwrap_or("");
            if wid != window_id {
                continue;
            }
            if !is_view_session(session) {
                return Ok(session.to_string());
            }
            if fallback.is_none() {
                fallback = Some(session.to_string());
            }
        }
        if let Some(s) = fallback {
            return Ok(s);
        }
    }

    // Last resort: use whatever session_name tmux reported
    Ok(parts[0].to_string())
}

pub fn create_window_with_cwd(
    session: &str,
    name: &str,
    cwd: Option<&str>,
    env_vars: &[(String, String)],
) -> Result<String, String> {
    let mut args = vec![
        "new-window",
        "-a",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        session,
        "-n",
        name,
    ];
    if let Some(cwd) = cwd {
        args.push("-c");
        args.push(cwd);
    }
    let env_pairs: Vec<String> = env_vars
        .iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect();
    for pair in &env_pairs {
        args.push("-e");
        args.push(pair);
    }

    let output = run(&args, "tmux::create_window_with_cwd")
        .map_err(|e| format!("Failed to create tmux window: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Set the title of a tmux pane (used to tag panes with job slugs).
pub fn set_pane_title(pane_id: &str, title: &str) -> Result<(), String> {
    let output = run(
        &["select-pane", "-t", pane_id, "-T", title],
        "tmux::set_pane_title",
    )
    .map_err(|e| format!("Failed to set pane title: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

pub fn set_pane_display_name(pane_id: &str, display_name: Option<&str>) -> Result<(), String> {
    set_pane_title(pane_id, display_name.unwrap_or(""))?;
    let args = match display_name {
        Some(name) => vec!["set-option", "-pt", pane_id, "@clawtab-display-name", name],
        None => vec!["set-option", "-pqu", "-t", pane_id, "@clawtab-display-name"],
    };
    let output = run(&args, "tmux::set_pane_display_name")
        .map_err(|error| format!("Failed to persist pane display name: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "tmux error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

pub fn set_pane_pinned(pane_id: &str, pinned: bool) -> Result<(), String> {
    let args = if pinned {
        vec!["set-option", "-pt", pane_id, "@clawtab-pinned", "1"]
    } else {
        vec!["set-option", "-pqu", "-t", pane_id, "@clawtab-pinned"]
    };
    let output = run(&args, "tmux::set_pane_pinned")
        .map_err(|error| format!("Failed to update pane pin: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "tmux error: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// Remove a ClawTab-managed display name from a pane that has returned to a
/// plain shell after its agent exits.
pub fn clear_pane_display_name(pane_id: &str) -> Result<(), String> {
    let display_name = run(
        &[
            "show-option",
            "-pqv",
            "-t",
            pane_id,
            "@clawtab-display-name",
        ],
        "tmux::clear_pane_display_name::show_option",
    )
    .map_err(|e| format!("Failed to inspect pane display name: {}", e))?;

    if !display_name.status.success() {
        let stderr = String::from_utf8_lossy(&display_name.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    if !String::from_utf8_lossy(&display_name.stdout)
        .trim()
        .is_empty()
    {
        set_pane_title(pane_id, "")?;
    }

    let output = run(
        &["set-option", "-pqu", "-t", pane_id, "@clawtab-display-name"],
        "tmux::clear_pane_display_name",
    )
    .map_err(|e| format!("Failed to clear pane display name: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Tag a pane with the owning job's slug via a tmux per-pane user option.
/// Unlike pane_title, this can't be overwritten by the running process's
/// terminal output, so it survives the whole lifetime of the pane.
pub fn set_pane_slug(pane_id: &str, slug: &str) -> Result<(), String> {
    let output = run(
        &["set-option", "-pt", pane_id, "@clawtab-slug", slug],
        "tmux::set_pane_slug",
    )
    .map_err(|e| format!("Failed to set pane slug: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// List `(pane_id, pane_pid)` for every pane tagged with the given slug.
/// `pane_pid` is a monotonically-increasing OS pid that serves as a proxy for
/// pane age (older panes have smaller pids). Used by prune-to-limit to identify
/// orphan panes whose history entries were already trimmed.
pub fn list_panes_by_slug(slug: &str) -> Result<Vec<(String, u64)>, String> {
    let output = run(
        &[
            "list-panes",
            "-a",
            "-F",
            "#{@clawtab-slug}|CT|#{pane_id}|CT|#{pane_pid}",
        ],
        "tmux::list_panes_by_slug",
    )
    .map_err(|e| format!("Failed to list panes: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut panes = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split("|CT|").collect();
        if parts.len() < 3 {
            continue;
        }
        if parts[0] != slug {
            continue;
        }
        let pid: u64 = parts[2].parse().unwrap_or(0);
        panes.push((parts[1].to_string(), pid));
    }
    Ok(panes)
}

/// Send keys to a specific pane by its ID (e.g. "%42").
/// Pane IDs starting with '%' are global tmux targets and used directly.
pub fn send_keys_to_pane(_session: &str, pane_id: &str, keys: &str) -> Result<(), String> {
    let output = run(
        &["send-keys", "-t", pane_id, keys, "Enter"],
        "tmux::send_keys_to_pane",
    )
    .map_err(|e| format!("Failed to send keys to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Enter tmux copy-mode for a specific pane.
pub fn enter_copy_mode(pane_id: &str) -> Result<(), String> {
    let output = run(&["copy-mode", "-t", pane_id], "tmux::enter_copy_mode")
        .map_err(|e| format!("Failed to enter copy mode: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Send one tmux key to a pane. Intended for non-text keys such as C-u.
pub fn send_key_to_pane(pane_id: &str, key: &str) -> Result<(), String> {
    let output = run(&["send-keys", "-t", pane_id, key], "tmux::send_key_to_pane")
        .map_err(|e| format!("Failed to send key to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Send the same tmux key repeatedly in one invocation.
pub fn send_key_to_pane_repeated(
    pane_id: &str,
    key: &str,
    repeat_count: usize,
) -> Result<(), String> {
    if repeat_count == 0 {
        return Ok(());
    }
    let repeat_count = repeat_count.to_string();
    let output = run(
        &["send-keys", "-N", &repeat_count, "-t", pane_id, key],
        "tmux::send_key_to_pane_repeated",
    )
    .map_err(|e| format!("Failed to send repeated key to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

pub fn pane_pid(pane_id: &str) -> Result<String, String> {
    let output = run(
        &["display-message", "-p", "-t", pane_id, "#{pane_pid}"],
        "tmux::pane_pid",
    )
    .map_err(|e| format!("Failed to inspect pane: {}", e))?;
    if !output.status.success() {
        return Err("tmux could not inspect the requested pane".to_string());
    }
    let pane_pid = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if pane_pid.is_empty() || !pane_pid.chars().all(|ch| ch.is_ascii_digit()) {
        return Err("tmux returned an invalid pane process id".to_string());
    }
    Ok(pane_pid)
}

/// Send literal text without submitting it. Agent actions use this instead of
/// shell interpolation so plugin parameters can never become tmux commands.
pub fn send_literal_to_pane(pane_id: &str, text: &str) -> Result<(), String> {
    let output = run(
        &["send-keys", "-t", pane_id, "-l", text],
        "tmux::send_literal_to_pane",
    )
    .map_err(|e| format!("Failed to send literal text to pane: {}", e))?;
    if output.status.success() {
        Ok(())
    } else {
        Err("tmux rejected literal pane input".to_string())
    }
}

/// Send one tmux copy-mode command to a pane.
pub fn send_copy_mode_command_to_pane(pane_id: &str, command: &str) -> Result<(), String> {
    let output = run(
        &["send-keys", "-t", pane_id, "-X", command],
        "tmux::send_copy_mode_command_to_pane",
    )
    .map_err(|e| format!("Failed to send copy-mode command to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Send text to a TUI pane (like Claude Code) that uses vim-style input.
/// Types the text literally, then presses Enter to submit.
pub fn send_keys_to_tui_pane(pane_id: &str, text: &str) -> Result<(), String> {
    // Send text literally (prevents tmux from interpreting special keys)
    let output = run(
        &["send-keys", "-t", pane_id, "-l", text],
        "tmux::send_keys_to_tui_pane::text",
    )
    .map_err(|e| format!("Failed to send text to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    // Press Enter to submit
    let output = run(
        &["send-keys", "-t", pane_id, "Enter"],
        "tmux::send_keys_to_tui_pane::enter",
    )
    .map_err(|e| format!("Failed to send Enter to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Send a keystroke to select a "Type something" option, then type freetext and press Enter.
/// The keystroke is sent without -l so it acts as navigation, then the freetext is sent literally.
pub fn send_keys_to_tui_pane_freetext(
    pane_id: &str,
    keystroke: &str,
    freetext: &str,
) -> Result<(), String> {
    // Send the option number as a keystroke (navigates to the option)
    let output = run(
        &["send-keys", "-t", pane_id, keystroke],
        "tmux::send_keys_to_tui_pane_freetext::keystroke",
    )
    .map_err(|e| format!("Failed to send keystroke to pane: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    // Type the freetext literally
    let output = run(
        &["send-keys", "-t", pane_id, "-l", freetext],
        "tmux::send_keys_to_tui_pane_freetext::text",
    )
    .map_err(|e| format!("Failed to send freetext to pane: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    // Press Enter to submit
    let output = run(
        &["send-keys", "-t", pane_id, "Enter"],
        "tmux::send_keys_to_tui_pane_freetext::enter",
    )
    .map_err(|e| format!("Failed to send Enter to pane: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(())
}

/// Capture the full visible area of a pane with ANSI escape sequences preserved.
/// Returns (text, pane_height). Uses `-N` to preserve rows and trailing spaces,
/// matching the batched question detector's capture.
pub fn capture_pane_visible(pane_id: &str) -> Result<(String, u16), String> {
    let dim_output = run(
        &["display", "-t", pane_id, "-p", "#{pane_height}"],
        "tmux::capture_pane_visible::height",
    )
    .map_err(|e| format!("Failed to get pane height: {}", e))?;
    if !dim_output.status.success() {
        let stderr = String::from_utf8_lossy(&dim_output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    let height: u16 = String::from_utf8_lossy(&dim_output.stdout)
        .trim()
        .parse()
        .map_err(|_| "Failed to parse pane height".to_string())?;
    let end = format!("{}", height.saturating_sub(1));
    let output = run(
        &[
            "capture-pane",
            "-t",
            pane_id,
            "-p",
            "-e",
            "-N",
            "-S",
            "0",
            "-E",
            &end,
        ],
        "tmux::capture_pane_visible",
    )
    .map_err(|e| format!("Failed to capture pane: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok((String::from_utf8_lossy(&output.stdout).to_string(), height))
}

/// Capture only the currently visible pane text with one tmux invocation.
///
/// Callers that do not need the pane height should prefer this over
/// `capture_pane_visible`, which also queries pane dimensions. This matters for
/// latency-sensitive TUI control loops where each capture launches tmux.
pub fn capture_pane_visible_text(pane_id: &str) -> Result<String, String> {
    let output = run(
        &["capture-pane", "-t", pane_id, "-p", "-e", "-J"],
        "tmux::capture_pane_visible_text",
    )
    .map_err(|error| format!("Failed to capture pane: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Send a mouse click (press + release) to a pane at the given column and row.
/// Coordinates are 0-indexed from the top-left of the pane.
/// Uses SGR mouse encoding which modern TUI apps (opencode, etc.) understand.
pub fn send_mouse_click_to_pane(pane_id: &str, col: u16, row: u16) -> Result<(), String> {
    // SGR mouse uses 1-based coordinates
    let x = col + 1;
    let y = row + 1;
    // Press: ESC [ < 0 ; X ; Y M
    let press = format!("\x1b[<0;{};{}M", x, y);
    // Release: ESC [ < 0 ; X ; Y m
    let release = format!("\x1b[<0;{};{}m", x, y);

    let output = run(
        &["send-keys", "-t", pane_id, "-l", &press],
        "tmux::send_mouse_click::press",
    )
    .map_err(|e| format!("Failed to send mouse press: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    let output = run(
        &["send-keys", "-t", pane_id, "-l", &release],
        "tmux::send_mouse_click::release",
    )
    .map_err(|e| format!("Failed to send mouse release: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Capture the last N lines from a specific pane.
/// Pane IDs starting with '%' are global tmux targets and used directly.
pub fn capture_pane(_session: &str, pane_id: &str, lines: u32) -> Result<String, String> {
    capture_pane_output(pane_id, lines, false)
}

/// Preserve hard line breaks while letting captured soft wraps fit the message view.
pub fn capture_pane_reflowed(pane_id: &str, lines: u32) -> Result<String, String> {
    capture_pane_output(pane_id, lines, true)
}

fn capture_pane_output(pane_id: &str, lines: u32, join: bool) -> Result<String, String> {
    let start = format!("-{}", lines);
    let mut args = capture_pane_args(pane_id, &start).to_vec();
    if join {
        args.push("-J");
    }
    let output = run(&args, "tmux::capture_pane")
        .map_err(|e| format!("Failed to capture pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn capture_pane_args<'a>(pane_id: &'a str, start: &'a str) -> [&'a str; 7] {
    ["capture-pane", "-t", pane_id, "-p", "-e", "-S", start]
}

/// Capture only recent scrollback, excluding the currently visible screen.
/// Visible-screen changes include echoed input and TUI redraws, so this is the
/// stable activity signal used by the tmux status indicator.
pub fn capture_pane_history(pane_id: &str, lines: u32) -> Result<String, String> {
    let start = format!("-{}", lines);
    let output = run(
        &[
            "capture-pane",
            "-t",
            pane_id,
            "-p",
            "-e",
            "-S",
            &start,
            "-E",
            "-1",
        ],
        "tmux::capture_pane_history",
    )
    .map_err(|e| format!("Failed to capture pane history: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Capture the full visible pane with ANSI styles and the cursor row preserved.
pub fn capture_pane_screen(pane_id: &str, pane_height: u16) -> Result<String, String> {
    capture_pane_screens(&[(pane_id, pane_height)])
        .map(|mut captures| captures.pop().unwrap_or_default())
}

/// Capture full visible screens for many panes through one tmux client. Starting a
/// tmux process per pane is expensive when the question detector is monitoring
/// many fallback agents, while tmux can execute the same command queue in one
/// connection.
pub fn capture_pane_screens(panes: &[(&str, u16)]) -> Result<Vec<String>, String> {
    if panes.is_empty() {
        return Ok(Vec::new());
    }

    let mut owned_args = Vec::with_capacity(panes.len() * 15 + 5);
    for (index, (pane_id, pane_height)) in panes.iter().enumerate() {
        if index > 0 {
            owned_args.push(";".to_string());
        }
        owned_args.extend([
            "display-message".to_string(),
            "-p".to_string(),
            format!("__CLAWTAB_CAPTURE_{index}__"),
            ";".to_string(),
            "capture-pane".to_string(),
            "-t".to_string(),
            (*pane_id).to_string(),
            "-p".to_string(),
            "-e".to_string(),
            "-N".to_string(),
            "-S".to_string(),
            "0".to_string(),
            "-E".to_string(),
            pane_height.saturating_sub(1).to_string(),
        ]);
    }
    owned_args.extend([
        ";".to_string(),
        "display-message".to_string(),
        "-p".to_string(),
        format!("__CLAWTAB_CAPTURE_{}__", panes.len()),
    ]);
    let args: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let output = run(&args, "tmux::capture_pane_screens")
        .map_err(|e| format!("Failed to capture pane activity: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    let mut raw_captures = vec![String::new(); panes.len()];
    let mut current = None;
    for line in String::from_utf8_lossy(&output.stdout).split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(index) = trimmed
            .strip_prefix("__CLAWTAB_CAPTURE_")
            .and_then(|value| value.strip_suffix("__"))
            .and_then(|value| value.parse::<usize>().ok())
        {
            current = (index < panes.len()).then_some(index);
        } else if let Some(index) = current {
            raw_captures[index].push_str(line);
        }
    }

    Ok(raw_captures)
}

/// List pane IDs in a specific window. Returns panes like `%12`, `%13`.
pub fn list_panes_in_window(session: &str, window: &str) -> Result<Vec<String>, String> {
    let target = format!("{}:{}", session, window);
    let output = run(
        &["list-panes", "-t", &target, "-F", "#{pane_id}"],
        "tmux::list_panes_in_window",
    )
    .map_err(|e| format!("Failed to list panes: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

/// Check if a tmux pane exists (hasn't been killed/closed).
pub fn pane_exists(pane_id: &str) -> bool {
    let output = run(
        &["list-panes", "-t", pane_id, "-F", "#{pane_id}"],
        "tmux::pane_exists",
    );
    match output {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            stdout.lines().any(|line| line.trim() == pane_id)
        }
        _ => false,
    }
}

/// Check if a specific pane has an active (non-shell) process running.
/// Pane IDs starting with '%' are global tmux targets and used directly.
pub fn is_pane_busy(_session: &str, pane_id: &str) -> bool {
    let output = run(
        &[
            "list-panes",
            "-t",
            pane_id,
            "-F",
            "#{pane_id}:#{pane_current_command}",
        ],
        "tmux::is_pane_busy",
    );

    match output {
        Ok(o) if o.status.success() => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            stdout.lines().any(|line| {
                if let Some((id, cmd)) = line.split_once(':') {
                    id == pane_id
                        && !cmd.trim().is_empty()
                        && !matches!(cmd.trim(), "bash" | "zsh" | "fish" | "sh" | "dash")
                } else {
                    false
                }
            })
        }
        _ => false,
    }
}

/// Capture the entire scrollback from a pane.
pub fn capture_pane_full(pane_id: &str) -> Result<String, String> {
    let output = run(
        &["capture-pane", "-t", pane_id, "-p", "-e", "-S", "-"],
        "tmux::capture_pane_full",
    )
    .map_err(|e| format!("Failed to capture pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Mark a pane as the most recently active Claude session, so that
/// `claude --continue` picks it up as the session to resume.
///
/// Types "forking" into the TUI, then sends ESC ESC to cancel it without
/// submitting. The TUI-level keystroke updates Claude's "most recent session"
/// bookkeeping before the window is replaced by the fork.
pub async fn mark_pane_as_forking(pane_id: &str) -> Result<(), String> {
    send_keys_to_tui_pane(pane_id, "forking")?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let _ = run(
        &["send-keys", "-t", pane_id, "Escape", "Escape"],
        "tmux::mark_pane_as_forking::escape",
    );
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    Ok(())
}

/// Send C-c (SIGINT) to a specific pane by its ID.
pub fn send_sigint_to_pane(pane_id: &str) -> Result<(), String> {
    let output = run(
        &["send-keys", "-t", pane_id, "C-c"],
        "tmux::send_sigint_to_pane",
    )
    .map_err(|e| format!("Failed to send C-c to pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

/// Kill a specific pane by its ID (e.g. "%42").
pub fn kill_pane(pane_id: &str) -> Result<(), String> {
    let output = run(&["kill-pane", "-t", pane_id], "tmux::kill_pane")
        .map_err(|e| format!("Failed to kill pane: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

pub async fn close_pane_gracefully(pane_id: &str) -> Result<(), String> {
    if pane_exists(pane_id) {
        let _ = run(
            &["send-keys", "-t", pane_id, "C-d"],
            "tmux::close_pane_gracefully::send_eof",
        );
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    }
    if pane_exists(pane_id) {
        kill_pane(pane_id)?;
    }
    Ok(())
}

/// Kill a tmux window by session and window name.
pub fn kill_window(session: &str, window: &str) -> Result<(), String> {
    let target = format!("{}:{}", session, window);
    let output = run(&["kill-window", "-t", &target], "tmux::kill_window")
        .map_err(|e| format!("Failed to kill window: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }
    Ok(())
}

pub fn focus_window(session: &str, window: &str) -> Result<(), String> {
    let target = format!("{}:{}", session, window);
    let output = run(&["select-window", "-t", &target], "tmux::focus_window")
        .map_err(|e| format!("Failed to focus window: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    // Activate the terminal window that has this tmux session attached
    let _ = activate_terminal_for_session(session);
    Ok(())
}

/// Get the working directory of a pane.
pub fn get_pane_path(pane_id: &str) -> Result<String, String> {
    let output = run(
        &[
            "display-message",
            "-t",
            pane_id,
            "-p",
            "#{pane_current_path}",
        ],
        "tmux::get_pane_path",
    )
    .map_err(|e| format!("Failed to get pane path: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("tmux error: {}", stderr.trim()));
    }

    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if path.is_empty() {
        return Err("Pane has no working directory".to_string());
    }
    Ok(path)
}

/// Find which terminal app has the tmux client for a session and bring it to front.
fn activate_terminal_for_session(session: &str) -> Result<(), String> {
    // Get the TTY of the client attached to this session
    let output = run(
        &["list-clients", "-t", session, "-F", "#{client_tty}"],
        "tmux::activate_terminal_for_session",
    )
    .map_err(|e| format!("Failed to list clients: {}", e))?;

    let tty = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();

    if tty.is_empty() {
        return Err("No client attached to session".to_string());
    }

    // Strip /dev/ prefix to get the tty name for ps
    let tty_short = tty.trim_start_matches("/dev/");

    // Find the tmux client process on this TTY, then walk up to find the terminal app
    let ps_output = Command::new("ps")
        .args(["-o", "pid,ppid,comm", "-t", tty_short])
        .output()
        .map_err(|e| format!("Failed to run ps: {}", e))?;

    let ps_str = String::from_utf8_lossy(&ps_output.stdout);

    // Find the shell process (parent of tmux client) and get its parent (the terminal app)
    let mut terminal_pid: Option<u32> = None;
    for line in ps_str.lines().skip(1) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[2].contains("tmux") {
            // tmux's parent is the shell, shell's parent is the terminal
            if let Ok(shell_pid) = parts[1].parse::<u32>() {
                // Get the shell's parent
                let parent_output = Command::new("ps")
                    .args(["-o", "ppid", "-p", &shell_pid.to_string()])
                    .output()
                    .ok();
                if let Some(out) = parent_output {
                    let s = String::from_utf8_lossy(&out.stdout);
                    if let Some(ppid_str) = s.lines().nth(1) {
                        terminal_pid = ppid_str.trim().parse().ok();
                    }
                }
            }
            break;
        }
    }

    let pid = terminal_pid.ok_or("Could not find terminal process")?;

    // Get the app name from the PID
    let app_output = Command::new("ps")
        .args(["-o", "comm", "-p", &pid.to_string()])
        .output()
        .map_err(|e| format!("Failed to get app name: {}", e))?;

    let comm = String::from_utf8_lossy(&app_output.stdout)
        .lines()
        .nth(1)
        .unwrap_or("")
        .trim()
        .to_string();

    // Extract the .app name from the path (e.g. /Applications/Alacritty.app/Contents/MacOS/alacritty)
    let app_name = if let Some(start) = comm.find("/Applications/") {
        let after = &comm[start + 14..];
        after.split(".app").next().unwrap_or(&comm).to_string()
    } else {
        // Fallback: use the binary name
        comm.rsplit('/').next().unwrap_or(&comm).to_string()
    };

    // Activate the app via osascript
    Command::new("osascript")
        .args([
            "-e",
            &format!(r#"tell application "{}" to activate"#, app_name),
        ])
        .output()
        .map_err(|e| format!("Failed to activate {}: {}", app_name, e))?;

    Ok(())
}

// ---------------------------------------------------------------------------
// PTY viewer helpers
//
// Thin named wrappers used by pty/ for the calls that were previously inline.
// Kept together so every tmux command the PTY module sends is visible here.
// ---------------------------------------------------------------------------

fn run_capture(args: &[&str], callsite: &'static str) -> Result<String, String> {
    let out = run(args, callsite).map_err(|e| format!("tmux {}: {}", args[0], e))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("tmux {}: {}", args[0], stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run_ok(args: &[&str], callsite: &'static str) -> Result<(), String> {
    run_capture(args, callsite).map(|_| ())
}

/// `display-message -t <pane_id> -p '#{pane_width} #{pane_height}'`.
pub fn display_pane_size(pane_id: &str) -> Result<(u16, u16), String> {
    let raw = run_capture(
        &[
            "display-message",
            "-t",
            pane_id,
            "-p",
            "#{pane_width} #{pane_height}",
        ],
        "tmux::display_pane_size",
    )?;
    let parts: Vec<&str> = raw.split(' ').collect();
    let cols: u16 = parts.first().and_then(|s| s.parse().ok()).unwrap_or(80);
    let rows: u16 = parts.get(1).and_then(|s| s.parse().ok()).unwrap_or(24);
    Ok((cols, rows))
}

pub struct PaneOrigin {
    pub session: String,
    pub window_id: String,
    pub window_name: String,
}

/// `display-message -t <pane_id> -p '#{session_name}|CT|#{window_id}|CT|#{window_name}'`.
pub fn display_pane_origin(pane_id: &str) -> Result<PaneOrigin, String> {
    let raw = run_capture(
        &[
            "display-message",
            "-t",
            pane_id,
            "-p",
            "#{session_name}|CT|#{window_id}|CT|#{window_name}",
        ],
        "tmux::display_pane_origin",
    )?;
    let parts: Vec<&str> = raw.split("|CT|").collect();
    if parts.len() != 3 {
        return Err(format!("malformed pane origin: {}", raw));
    }
    Ok(PaneOrigin {
        session: parts[0].to_string(),
        window_id: parts[1].to_string(),
        window_name: parts[2].to_string(),
    })
}

pub struct PaneOriginFull {
    pub window_id: String,
    pub pane_index: String,
    pub window_name: String,
    pub window_panes: u32,
}

/// `display-message -t <pane_id> -p '#{window_id}|CT|#{pane_index}|CT|#{window_name}|CT|#{window_panes}'`.
pub fn display_pane_origin_full(pane_id: &str) -> Result<PaneOriginFull, String> {
    let raw = run_capture(
        &[
            "display-message",
            "-t",
            pane_id,
            "-p",
            "#{window_id}|CT|#{pane_index}|CT|#{window_name}|CT|#{window_panes}",
        ],
        "tmux::display_pane_origin_full",
    )?;
    let parts: Vec<&str> = raw.split("|CT|").collect();
    if parts.len() < 4 {
        return Err(format!("malformed origin: {}", raw));
    }
    Ok(PaneOriginFull {
        window_id: parts[0].to_string(),
        pane_index: parts[1].to_string(),
        window_name: parts[2].to_string(),
        window_panes: parts[3].parse().unwrap_or(1),
    })
}

/// `display-message -t <pane_id> -p '#{window_id}'`.
pub fn display_pane_window_id(pane_id: &str) -> Result<String, String> {
    run_capture(
        &["display-message", "-t", pane_id, "-p", "#{window_id}"],
        "tmux::display_pane_window_id",
    )
}

/// `display-message -t <window_id> -p '#{window_panes}'`.
pub fn display_window_pane_count(window_id: &str) -> Result<u32, String> {
    let raw = run_capture(
        &["display-message", "-t", window_id, "-p", "#{window_panes}"],
        "tmux::display_window_pane_count",
    )?;
    Ok(raw.trim().parse().unwrap_or(1))
}

/// `kill-session -t <session>`. Swallows errors for cleanup callers via `let _`.
pub fn kill_session(session: &str) -> Result<(), String> {
    run_ok(&["kill-session", "-t", session], "tmux::kill_session")
}

/// `kill-window -t <window_id>` (as opposed to [`kill_window`] which takes
/// `session:name`).
pub fn kill_window_by_id(window_id: &str) -> Result<(), String> {
    run_ok(&["kill-window", "-t", window_id], "tmux::kill_window_by_id")
}

/// `rename-window -t <target> <new_name>`.
pub fn rename_window(target: &str, new_name: &str) -> Result<(), String> {
    run_ok(
        &["rename-window", "-t", target, new_name],
        "tmux::rename_window",
    )
}

/// `resize-window -t <window_id> -x <cols> -y <rows>`.
pub fn resize_window(window_id: &str, cols: u16, rows: u16) -> Result<(), String> {
    let cols = cols.to_string();
    let rows = rows.to_string();
    run_ok(
        &["resize-window", "-t", window_id, "-x", &cols, "-y", &rows],
        "tmux::resize_window",
    )
}

/// `resize-window -A -t <window_id>`.
///
/// This intentionally runs before restoring `window-size`: `resize-window`
/// records a manual size, while restoring the session option makes subsequent
/// client resizes automatic again.
pub fn resize_window_to_largest_session(window_id: &str) -> Result<(), String> {
    run_ok(
        &["resize-window", "-A", "-t", window_id],
        "tmux::resize_window_to_largest_session",
    )
}

/// Return the target window's `window-size` value.
pub fn get_window_size_option(window_id: &str) -> Result<Option<String>, String> {
    let value = run_capture(
        &["show-options", "-qv", "-t", window_id, "window-size"],
        "tmux::get_window_size_option",
    )?;
    let value = value.trim();
    Ok((!value.is_empty()).then(|| value.to_string()))
}

/// Restore the exact window captured by [`get_window_size_option`].
pub fn restore_window_size_option(window_id: &str, value: Option<&str>) -> Result<(), String> {
    if let Some(value) = value {
        run_ok(
            &["set-option", "-t", window_id, "window-size", value],
            "tmux::restore_window_size_option::set",
        )
    } else {
        run_ok(
            &["set-option", "-qu", "-t", window_id, "window-size"],
            "tmux::restore_window_size_option::unset",
        )
    }
}

/// `break-pane -d -s <pane_id> -t <session>: -n <name>`.
pub fn break_pane_detached(
    pane_id: &str,
    session: &str,
    new_window_name: &str,
) -> Result<(), String> {
    let target = format!("{}:", session);
    run_ok(
        &[
            "break-pane",
            "-d",
            "-s",
            pane_id,
            "-t",
            &target,
            "-n",
            new_window_name,
        ],
        "tmux::break_pane_detached",
    )
}

/// `join-pane -d -s <src_pane_id> -t <dst_window_id>`.
pub fn join_pane(src_pane_id: &str, dst_window_id: &str) -> Result<(), String> {
    run_ok(
        &["join-pane", "-d", "-s", src_pane_id, "-t", dst_window_id],
        "tmux::join_pane",
    )
}

/// `set-option -w -t <window_id> @clawtab-origin <meta>`.
pub fn set_window_origin(window_id: &str, meta: &str) -> Result<(), String> {
    run_ok(
        &["set-option", "-w", "-t", window_id, "@clawtab-origin", meta],
        "tmux::set_window_origin",
    )
}

/// `show-options -w -v -t <window_id> @clawtab-origin`.
pub fn get_window_origin(window_id: &str) -> Result<String, String> {
    run_capture(
        &[
            "show-options",
            "-w",
            "-v",
            "-t",
            window_id,
            "@clawtab-origin",
        ],
        "tmux::get_window_origin",
    )
}

/// `new-session -d -s <session> -n __tmp sh -c 'while :; do sleep 3600; done'`.
/// Recreates a missing session with a long-sleeping placeholder window so a
/// pane can be broken back into it.
pub fn new_session_with_placeholder(session: &str) -> Result<(), String> {
    run_ok(
        &[
            "new-session",
            "-d",
            "-s",
            session,
            "-n",
            "__tmp",
            "sh",
            "-c",
            "while :; do sleep 3600; done",
        ],
        "tmux::new_session_with_placeholder",
    )
}

/// Link only the requested window. A viewer must end when that window closes,
/// rather than switching to another window in the user's session group.
pub fn new_window_view_session(view_name: &str, window_id: &str) -> Result<(), String> {
    new_session_with_placeholder(view_name)?;
    let placeholder = format!("{}:__tmp", view_name);
    let result = run_ok(
        &[
            "link-window",
            "-a",
            "-d",
            "-s",
            window_id,
            "-t",
            &placeholder,
        ],
        "tmux::new_window_view_session",
    )
    .and_then(|_| {
        run_ok(
            &["kill-window", "-t", &placeholder],
            "tmux::remove_view_placeholder",
        )
    });
    if result.is_err() {
        let _ = kill_session(view_name);
    }
    result
}

/// `select-window -t <target>`. `target` is a `session:window_id` string.
pub fn select_window(target: &str) -> Result<(), String> {
    run_ok(&["select-window", "-t", target], "tmux::select_window")
}

/// `set-option -t <session> status off`. Used by the view session creator to
/// hide the tmux status bar in the captured PTY.
pub fn set_session_status_off(session: &str) -> Result<(), String> {
    run_ok(
        &["set-option", "-t", session, "status", "off"],
        "tmux::set_session_status_off",
    )
}

/// Request a complete redraw on the dedicated viewer's existing PTY stream.
pub fn refresh_session_clients(session: &str) -> Result<(), String> {
    let clients = run_capture(
        &["list-clients", "-t", session, "-F", "#{client_tty}"],
        "tmux::refresh_session_clients",
    )?;
    for client in clients.lines().filter(|client| !client.is_empty()) {
        run_ok(
            &["refresh-client", "-t", client],
            "tmux::refresh_session_clients",
        )?;
    }
    Ok(())
}

/// `capture-pane -e -p -t <pane_id>` — the escaped-output variant used for the
/// initial viewer snapshot.
pub fn capture_pane_escaped(pane_id: &str) -> Result<String, String> {
    run_capture(
        &["capture-pane", "-e", "-p", "-t", pane_id],
        "tmux::capture_pane_escaped",
    )
}

/// `list-windows -t <session> -F '#{window_id}'`.
pub fn list_window_ids_in_session(session: &str) -> Result<Vec<String>, String> {
    let raw = run_capture(
        &["list-windows", "-t", session, "-F", "#{window_id}"],
        "tmux::list_window_ids_in_session",
    )?;
    Ok(raw.lines().map(|l| l.trim().to_string()).collect())
}

/// `list-windows -t <session> -F '#{window_name}'`.
pub fn list_window_names_in_session(session: &str) -> Result<Vec<String>, String> {
    let raw = run_capture(
        &["list-windows", "-t", session, "-F", "#{window_name}"],
        "tmux::list_window_names_in_session",
    )?;
    Ok(raw.lines().map(|l| l.trim().to_string()).collect())
}

/// `list-windows -a -F '#{session_name}|CT|#{window_id}'`. Used by the capture
/// helper to resolve the real (non-view) session owning a window.
pub fn list_all_windows_with_session() -> Result<Vec<(String, String)>, String> {
    let raw = run_capture(
        &[
            "list-windows",
            "-a",
            "-F",
            "#{session_name}|CT|#{window_id}",
        ],
        "tmux::list_all_windows_with_session",
    )?;
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.splitn(2, "|CT|");
        let s = parts.next().unwrap_or("").to_string();
        let w = parts.next().unwrap_or("").to_string();
        if !s.is_empty() && !w.is_empty() {
            out.push((s, w));
        }
    }
    Ok(out)
}

/// `list-sessions -F '#{session_name}\x1e#{session_group}'`. Used by the
/// orphaned-view-session sweep to find sessions that still share a group with
/// at least one non-view member.
pub fn list_sessions_with_groups() -> Result<String, String> {
    run_capture(
        &["list-sessions", "-F", "#{session_name}\x1e#{session_group}"],
        "tmux::list_sessions_with_groups",
    )
}

/// `list-panes -a -F '#{session_name}|CT|#{window_id}|CT|#{window_name}|CT|#{pane_id}|CT|#{pane_current_command}'`.
/// Used by the orphaned-ct-windows sweep to find idle ct-* windows.
pub fn list_panes_all_with_commands() -> Result<String, String> {
    run_capture(
        &[
            "list-panes",
            "-a",
            "-F",
            "#{session_name}|CT|#{window_id}|CT|#{window_name}|CT|#{pane_id}|CT|#{pane_current_command}",
        ],
        "tmux::list_panes_all_with_commands",
    )
}

/// Returns true when `pane_id` is the active pane in an active window of an
/// attached tmux session.
pub fn is_active_attached_pane(pane_id: &str) -> Result<bool, String> {
    let raw = run_capture(
        &[
            "list-panes",
            "-a",
            "-F",
            "#{session_attached}|CT|#{window_active}|CT|#{pane_active}|CT|#{pane_id}",
        ],
        "tmux::is_active_attached_pane",
    )?;
    for line in raw.lines() {
        let mut parts = line.split("|CT|");
        let attached = parts
            .next()
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0);
        let window_active = parts.next().unwrap_or("") == "1";
        let pane_active = parts.next().unwrap_or("") == "1";
        let current_pane = parts.next().unwrap_or("");
        if attached > 0 && window_active && pane_active && current_pane == pane_id {
            return Ok(true);
        }
    }
    Ok(false)
}
