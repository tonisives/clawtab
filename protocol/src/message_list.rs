//! Message list updates that carry only the messages that changed.
//! They use the same hash check as agent list updates.

use serde_json::{json, Value};

use crate::DesktopMessage;

pub fn message_changes(
    base: &str,
    previous: &[Value],
    hash: &str,
    current: &[Value],
) -> DesktopMessage {
    DesktopMessage::MessagesUpdated {
        base: base.to_string(),
        hash: hash.to_string(),
        ids: current.iter().map(|record| record["id"].clone()).collect(),
        records: current
            .iter()
            .filter(|record| !previous.contains(record))
            .cloned()
            .collect(),
    }
}

/// Rebuild the full list message, or None when the update does not follow `current`.
pub fn apply_message_changes(current: &Value, changes: &Value) -> Option<Value> {
    if current["hash"].as_str()? != changes["base"].as_str()? {
        return None;
    }
    let find = |list: &Value, id: &Value| {
        list["records"]
            .as_array()?
            .iter()
            .find(|record| record["id"] == *id)
            .cloned()
    };
    let records = changes["ids"]
        .as_array()?
        .iter()
        .map(|id| find(changes, id).or_else(|| find(current, id)))
        .collect::<Option<Vec<_>>>()?;
    Some(json!({"type": "messages_changed", "records": records, "hash": changes["hash"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_hash;

    fn message(id: &str, status: &str) -> Value {
        json!({"id": id, "status": status, "response": null, "request": {"body": "text"}})
    }

    fn full(records: &[Value]) -> Value {
        serde_json::to_value(DesktopMessage::MessagesChanged {
            records: records.to_vec(),
            hash: Some(list_hash(records)),
        })
        .unwrap()
    }

    fn update(previous: &[Value], current: &[Value]) -> Value {
        serde_json::to_value(message_changes(
            &list_hash(previous),
            previous,
            &list_hash(current),
            current,
        ))
        .unwrap()
    }

    #[test]
    fn update_with_new_changed_and_removed_messages_rebuilds_the_full_list() {
        let old = ["a", "b", "c"].map(|id| message(id, "pending"));
        let new = [
            message("d", "pending"),
            message("c", "pending"),
            message("a", "resolved"),
        ];
        let changes = update(&old, &new);
        assert_eq!(changes["type"], "messages_updated");
        assert_eq!(changes["ids"], json!(["d", "c", "a"]));
        assert_eq!(changes["records"], json!([new[0], new[2]]));
        assert_eq!(
            apply_message_changes(&full(&old), &changes),
            Some(full(&new))
        );
    }

    #[test]
    fn update_from_another_list_is_refused() {
        let [old, missed, new] =
            ["pending", "delivering", "resolved"].map(|status| [message("a", status)]);
        assert_eq!(
            apply_message_changes(&full(&old), &update(&missed, &new)),
            None
        );
        let without_hash = json!({"type": "messages_changed", "records": old});
        assert_eq!(
            apply_message_changes(&without_hash, &update(&old, &new)),
            None
        );
    }
}
