//! Agent list updates that carry only what changed.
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
            .filter_map(|process| {
                let old = previous.iter().find(|old| old.pane_id == process.pane_id);
                (old != Some(process)).then(|| changed_fields(old, process))
            })
            .collect(),
    }
}

/// The fields that differ from `old`, with null for the ones that are gone.
/// Prompts can be long, and most updates only move a token count.
fn changed_fields(old: Option<&DetectedProcess>, process: &DetectedProcess) -> Value {
    let mut fields = serde_json::to_value(process).unwrap_or_default();
    let old = serde_json::to_value(old).unwrap_or_default();
    if let (Some(old), Some(fields)) = (old.as_object(), fields.as_object_mut()) {
        for (name, value) in old {
            if !fields.contains_key(name) {
                fields.insert(name.clone(), Value::Null);
            } else if name != "pane_id" && fields[name] == *value {
                fields.remove(name);
            }
        }
    }
    fields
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
        .map(|pane| match (find(current, pane), find(changes, pane)) {
            (process, Some(Value::Object(fields))) => {
                let mut process = process.unwrap_or_else(|| json!({}));
                let target = process.as_object_mut()?;
                target.extend(fields);
                target.retain(|_, value| !value.is_null());
                Some(process)
            }
            (process, _) => process,
        })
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

    fn titled(pane: &str, title: &str) -> DetectedProcess {
        DetectedProcess {
            display_name: Some(title.into()),
            ..process(pane, 1)
        }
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
    fn known_agents_send_only_the_fields_that_changed() {
        let old = [titled("%1", "a"), titled("%2", "a"), process("%3", 1)];
        let new = [titled("%1", "b"), process("%2", 1), process("%3", 2)];
        let changes = update(&old, &new);
        assert_eq!(
            changes["processes"],
            json!([
                {"pane_id": "%1", "display_name": "b"},
                {"pane_id": "%2", "display_name": null},
                {"pane_id": "%3", "token_count": 2},
            ])
        );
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
