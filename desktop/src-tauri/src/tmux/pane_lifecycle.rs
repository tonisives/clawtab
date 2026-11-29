//! Process completion is not the same as a pane being idle or showing a shell.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::time::{Duration, Instant};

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

// Share one server-wide listing among job monitors whose ticks overlap.
pub(crate) fn poll_pane_process_state(pane_id: &str) -> Result<PaneProcessState, String> {
    static CACHE: Mutex<Option<(Instant, Result<PaneInventory, String>)>> = Mutex::new(None);
    let mut cache = CACHE.lock();
    if let Some((at, result)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(1) {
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
