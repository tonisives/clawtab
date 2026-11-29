//! Process completion is not the same as a pane being idle or showing a shell.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::process::Stdio;
use std::time::{Duration, Instant};

pub(crate) const PANE_RECONCILE_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneProcessState {
    Running,
    Exited(Option<i32>),
    Missing,
}

/// Preserve the owned pane's exit status and output until its monitor collects them.
pub fn retain_exited_pane(pane_id: &str) -> Result<(), String> {
    let output = super::run(
        &["set-option", "-p", "-t", pane_id, "remain-on-exit", "on"],
        "tmux::retain_exited_pane",
    )
    .map_err(|_| "Unable to configure guarded pane retention".to_string())?;
    if !output.status.success() {
        return Err("Unable to configure guarded pane retention".into());
    }
    Ok(())
}

/// Failed queries are unknown, not exits. Only a successful inventory proves absence.
pub fn pane_process_state(pane_id: &str) -> Result<PaneProcessState, String> {
    read_inventory()?.state(pane_id)
}

// All job monitors share this fallback. A new monitor and an exit event read fresh state.
pub(crate) fn reconcile_pane_process_state(pane_id: &str) -> Result<PaneProcessState, String> {
    static CACHE: Mutex<Option<(Instant, Result<PaneInventory, String>)>> = Mutex::new(None);
    let mut cache = CACHE.lock();
    if let Some((at, result)) = cache.as_ref() {
        if at.elapsed() < PANE_RECONCILE_INTERVAL {
            return result.as_ref().map_err(Clone::clone)?.state(pane_id);
        }
    }
    let inventory = read_inventory();
    let state = inventory
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|inventory| inventory.state(pane_id));
    *cache = Some((Instant::now(), inventory));
    state
}

pub(crate) async fn wait_for_pane_exit(pane_id: &str) -> Result<(), String> {
    wait_for_pane_event(pane_id, "pane-died", &[]).await?;
    Ok(())
}

pub(crate) async fn capture_pane_on_activity(
    pane_id: &str,
    lines: u32,
    delay: u64,
) -> Result<String, String> {
    let start = format!("-{lines}");
    let delay = delay.to_string();
    // The timer and capture run in the same tmux request. The timer coalesces
    // redraws without launching a shell or capturing again for each write.
    let mut after_event = vec![";", "run-shell", "-d", &delay, ";"];
    after_event.extend(super::capture_pane_args(pane_id, &start));
    wait_for_pane_event(pane_id, "pane-activity", &after_event).await
}

async fn wait_for_pane_event(
    pane_id: &str,
    event: &str,
    after_event: &[&str],
) -> Result<String, String> {
    let valid_pane = pane_id
        .strip_prefix('%')
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()));
    if !valid_pane {
        return Err("Invalid tmux pane ID".into());
    }
    let filter = format!("#{{==:#{{pane}},{pane_id}}}");
    let output = tokio::process::Command::new("tmux")
        .args(["wait-for", "-E", "-F", &filter, event])
        .args(after_event)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn read_inventory() -> Result<PaneInventory, String> {
    let output = super::run(
        &[
            "list-panes",
            "-a",
            "-F",
            "#{pane_id}|#{pane_dead}|#{pane_dead_status}",
        ],
        "tmux::pane_process_state",
    )
    .map_err(|_| "Guarded pane inventory unavailable".to_string())?;
    if !output.status.success() {
        if server_absent(&String::from_utf8_lossy(&output.stderr)) {
            return Ok(PaneInventory::default());
        }
        return Err("Guarded pane inventory unavailable".into());
    }
    Ok(PaneInventory::parse(&String::from_utf8_lossy(
        &output.stdout,
    )))
}

// tmux explicitly reports an absent server after a container restart. Other
// failures, including permission and connection errors, still leave state unknown.
fn server_absent(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        line.starts_with("no server running on ")
            || (line.starts_with("error connecting to ")
                && line.ends_with(" (No such file or directory)"))
    })
}

#[derive(Default)]
struct PaneInventory(HashMap<String, Result<PaneProcessState, &'static str>>);

impl PaneInventory {
    fn parse(inventory: &str) -> Self {
        let mut panes = HashMap::new();
        for line in inventory.lines() {
            let Some((pane, fields)) = line.split_once('|') else {
                panes.insert(
                    line.to_string(),
                    Err("Invalid guarded pane lifecycle metadata"),
                );
                continue;
            };
            let mut fields = fields.split('|');
            let state = match (fields.next(), fields.next(), fields.next()) {
                (Some("0"), Some(""), None) => Ok(PaneProcessState::Running),
                (Some("1"), Some(""), None) => Ok(PaneProcessState::Exited(None)),
                (Some("1"), Some(code), None) => code
                    .parse::<i32>()
                    .ok()
                    .filter(|code| (0..=255).contains(code))
                    .map(|code| PaneProcessState::Exited(Some(code)))
                    .ok_or("Invalid guarded pane exit status"),
                _ => Err("Invalid guarded pane lifecycle metadata"),
            };
            // Grouped tmux sessions can list the same pane more than once.
            panes
                .entry(pane.to_string())
                .and_modify(|previous| {
                    if *previous != state {
                        *previous = Err("Inconsistent guarded pane lifecycle metadata");
                    }
                })
                .or_insert(state);
        }
        Self(panes)
    }

    fn state(&self, pane_id: &str) -> Result<PaneProcessState, String> {
        self.0
            .get(pane_id)
            .copied()
            .unwrap_or(Ok(PaneProcessState::Missing))
            .map_err(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_state(inventory: &str, pane_id: &str) -> Result<PaneProcessState, String> {
        PaneInventory::parse(inventory).state(pane_id)
    }

    #[test]
    fn stopped_server_means_sessions_are_gone() {
        assert!(server_absent(
            "no server running on /tmp/tmux-1000/default\n"
        ));
        assert!(server_absent(
            "error connecting to /tmp/tmux-1000/default (No such file or directory)\n"
        ));
        assert!(!server_absent(
            "error connecting to /tmp/tmux-1000/default (Permission denied)"
        ));
        assert!(!server_absent("server exited unexpectedly"));
    }

    #[test]
    fn startup_shell_and_idle_agent_are_alive() {
        assert_eq!(
            parse_state("%17|0|\n", "%17"),
            Ok(PaneProcessState::Running)
        );
    }

    #[test]
    fn preserves_real_success_failure_and_unknown_exit() {
        for (text, code) in [("0", Some(0)), ("7", Some(7)), ("", None)] {
            assert_eq!(
                parse_state(&format!("%17|1|{text}\n"), "%17"),
                Ok(PaneProcessState::Exited(code))
            );
        }
    }

    #[test]
    fn absent_target_is_not_another_panes_exit() {
        assert_eq!(
            parse_state("%170|1|0\n", "%17"),
            Ok(PaneProcessState::Missing)
        );
    }

    #[test]
    fn malformed_or_conflicting_metadata_is_unknown() {
        for inventory in [
            "%17|",
            "%17|2|",
            "%17|1|invalid",
            "%17|1|-1",
            "%17|1|256",
            "%17|0||extra",
            "%17|0|\n%17|1|0",
        ] {
            assert!(parse_state(inventory, "%17").is_err());
        }
    }

    #[test]
    fn grouped_session_duplicates_are_consistent() {
        assert_eq!(
            parse_state("%17|0|\n%17|0|", "%17"),
            Ok(PaneProcessState::Running)
        );
    }
}
