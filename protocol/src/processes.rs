//! Agent list updates that carry only the agents that changed.
//!
//! Each list has a hash made by the host. An update names the hash it starts
//! from, so a receiver holding any other list knows to ask for the full one.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde_json::{json, Value};

use crate::{DesktopMessage, DetectedProcess};

/// Receivers only compare hashes, they never compute them.
pub fn process_list_hash(processes: &[DetectedProcess]) -> String {
    let mut hasher = DefaultHasher::new();
    serde_json::to_string(processes)
        .unwrap_or_default()
        .hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn process_changes(
    base: &str,
    previous: &[DetectedProcess],
    hash: &str,
    current: &[DetectedProcess],
) -> DesktopMessage {
    DesktopMessage::DetectedProcessesChanged {
        base: base.to_string(),
        hash: hash.to_string(),
        pane_ids: current
            .iter()
            .map(|process| process.pane_id.clone())
            .collect(),
        processes: current
            .iter()
            .filter(|process| !previous.contains(process))
            .cloned()
            .collect(),
    }
}

/// Rebuild the full list message. Works on JSON so fields added by newer hosts survive.
/// Returns None when the update does not follow `current`.
pub fn apply_process_changes(current: &Value, changes: &Value) -> Option<Value> {
    if current["hash"].as_str()? != changes["base"].as_str()? {
        return None;
    }
    let find = |list: &Value, pane: &Value| {
        list["processes"]
            .as_array()?
            .iter()
            .find(|process| process["pane_id"] == *pane)
            .cloned()
    };
    let processes = changes["pane_ids"]
        .as_array()?
        .iter()
        .map(|pane| find(changes, pane).or_else(|| find(current, pane)))
        .collect::<Option<Vec<_>>>()?;
    Some(json!({
        "type": "detected_processes",
        // Not the id of `current`, which may be a reply to one client.
        "id": "process_changes",
        "processes": processes,
        "hash": changes["hash"],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pane: &str, tokens: u64) -> DetectedProcess {
        serde_json::from_value(json!({
            "pane_id": pane, "cwd": "/", "version": "", "provider": "claude",
            "can_fork_session": true, "can_send_skills": true, "can_inject_secrets": true,
            "tmux_session": "s", "window_name": "w", "log_lines": "", "token_count": tokens,
        }))
        .unwrap()
    }

    fn full(processes: &[DetectedProcess]) -> Value {
        serde_json::to_value(DesktopMessage::DetectedProcesses {
            id: "process_changes".into(),
            processes: processes.to_vec(),
            hash: Some(process_list_hash(processes)),
        })
        .unwrap()
    }

    fn update(previous: &[DetectedProcess], current: &[DetectedProcess]) -> Value {
        serde_json::to_value(process_changes(
            &process_list_hash(previous),
            previous,
            &process_list_hash(current),
            current,
        ))
        .unwrap()
    }

    #[test]
    fn update_with_changed_added_removed_and_moved_agents_rebuilds_the_full_list() {
        let old = [process("%1", 1), process("%2", 1), process("%3", 1)];
        let new = [process("%4", 1), process("%3", 1), process("%1", 2)];
        let changes = update(&old, &new);
        let sent: Vec<_> = changes["processes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|process| process["pane_id"].as_str().unwrap())
            .collect();
        assert_eq!(sent, ["%4", "%1"]);
        assert_eq!(
            apply_process_changes(&full(&old), &changes),
            Some(full(&new))
        );
    }

    #[test]
    fn update_from_another_list_is_refused() {
        let old = [process("%1", 1)];
        let missed = [process("%1", 2)];
        let new = [process("%1", 3)];
        assert_eq!(
            apply_process_changes(&full(&old), &update(&missed, &new)),
            None
        );
        let mut without_hash = full(&old);
        without_hash.as_object_mut().unwrap().remove("hash");
        assert_eq!(
            apply_process_changes(&without_hash, &update(&old, &new)),
            None
        );
    }
}
