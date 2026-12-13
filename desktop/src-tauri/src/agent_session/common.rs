use super::ProcessSnapshot;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::OnceLock;

pub(super) const SESSION_CACHE_MAX_ENTRIES: usize = 256;

pub(super) fn insert_bounded<K, V>(cache: &mut HashMap<K, V>, key: K, value: V, max: usize)
where
    K: Clone + Eq + Hash,
{
    if cache.len() >= max && !cache.contains_key(&key) {
        if let Some(entry) = cache.keys().next().cloned() {
            cache.remove(&entry);
        }
    }
    cache.insert(key, value);
}

pub(super) fn normalize_optional_owned(value: String) -> Option<String> {
    normalize_optional_str(value.as_str())
}

pub(super) fn normalize_optional_str(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn normalize_prompt_text(value: &str) -> Option<String> {
    let replaced = value
        .replace("\\012", "\n")
        .replace("\\n", "\n")
        .replace("\\t", "\t");
    normalize_optional_str(&replaced)
}

pub(super) fn format_local_timestamp(epoch_secs: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(epoch_secs, 0).map(|dt| {
        dt.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
}

pub(super) fn normalize_unix_timestamp_secs(value: i64) -> i64 {
    if value.abs() >= 100_000_000_000 {
        value / 1000
    } else {
        value
    }
}

pub(super) fn find_child_process(
    parent_pid: &str,
    snapshot: Option<&ProcessSnapshot>,
    matches_command: fn(&str) -> bool,
) -> Option<String> {
    let owned_snapshot;
    let snapshot = match snapshot {
        Some(snapshot) => snapshot,
        None => {
            owned_snapshot = ProcessSnapshot::capture();
            &owned_snapshot
        }
    };

    let children = snapshot.child_pids(parent_pid);
    for child_pid in children {
        if snapshot
            .command_for_pid(child_pid)
            .is_some_and(matches_command)
        {
            return Some(child_pid.clone());
        }
    }

    for child_pid in children {
        if let Some(pid) = find_child_process(child_pid, Some(snapshot), matches_command) {
            return Some(pid);
        }
    }

    None
}

pub(super) fn is_semver(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::normalize_unix_timestamp_secs;

    #[test]
    fn normalizes_seconds_and_milliseconds() {
        assert_eq!(normalize_unix_timestamp_secs(1_779_857_239), 1_779_857_239);
        assert_eq!(
            normalize_unix_timestamp_secs(1_779_857_239_000),
            1_779_857_239
        );
    }
}

/// Search newest complete JSONL records first, including metadata before long tool output.
pub(super) fn read_latest_jsonl<T>(
    path: &std::path::Path,
    extract: impl Fn(&serde_json::Value) -> Option<T>,
) -> Option<T> {
    read_latest_jsonl_after(path, 0, extract)
}

/// Like `read_latest_jsonl`, ignoring records before the `floor` byte offset.
fn read_latest_jsonl_after<T>(
    path: &std::path::Path,
    floor: u64,
    extract: impl Fn(&serde_json::Value) -> Option<T>,
) -> Option<T> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut position = file.metadata().ok()?.len();
    let mut remainder = Vec::new();
    while position > floor {
        let start = position.saturating_sub(64 * 1024).max(floor);
        let mut bytes = vec![0; (position - start) as usize];
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut bytes).ok()?;
        bytes.extend_from_slice(&remainder);
        let first_complete = if start == floor {
            0
        } else {
            bytes
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|index| index + 1)
                .unwrap_or(bytes.len())
        };
        for line in bytes[first_complete..].rsplit(|byte| *byte == b'\n') {
            if let Some(result) = serde_json::from_slice(line)
                .ok()
                .and_then(|value| extract(&value))
            {
                return Some(result);
            }
        }
        remainder = bytes[..first_complete].to_vec();
        position = start;
    }
    None
}

/// Cache the historical message time, rather than the time a client observes activity.
pub(super) fn last_user_message_at(
    path: &std::path::Path,
    is_user_message: impl Fn(&serde_json::Value) -> bool,
) -> Option<i64> {
    cached_message_time(path, false, is_user_message)
}

pub(super) fn last_action_at(
    path: &std::path::Path,
    is_action: impl Fn(&serde_json::Value) -> bool,
) -> Option<i64> {
    cached_message_time(path, true, is_action)
}

fn cached_message_time(
    path: &std::path::Path,
    action: bool,
    is_message: impl Fn(&serde_json::Value) -> bool,
) -> Option<i64> {
    static CACHE: OnceLock<LatestJsonlCache<(PathBuf, bool), i64>> = OnceLock::new();
    read_latest_jsonl_cached(
        CACHE.get_or_init(Default::default),
        (path.to_path_buf(), action),
        path,
        |value| {
            if !is_message(value) {
                return None;
            }
            chrono::DateTime::parse_from_rfc3339(value.get("timestamp")?.as_str()?)
                .ok()
                .map(|time| time.timestamp_millis())
        },
    )
}

pub(super) type LatestJsonlCache<K, T> = Mutex<HashMap<K, LatestJsonl<T>>>;

pub(super) struct LatestJsonl<T> {
    modified: Option<std::time::SystemTime>,
    len: u64,
    // Records before this offset are already reflected in `latest`.
    scanned: u64,
    latest: Option<T>,
}

/// Like `read_latest_jsonl`, reading only the records added since the last call.
/// The latest match can be over 100 MB from the end of an active session.
pub(super) fn read_latest_jsonl_cached<K: Clone + Eq + Hash, T: Clone>(
    cache: &LatestJsonlCache<K, T>,
    key: K,
    path: &std::path::Path,
    extract: impl Fn(&serde_json::Value) -> Option<T>,
) -> Option<T> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata.modified().ok();
    let len = metadata.len();
    // Sessions only grow, so an active one needs just its new records read.
    let (floor, previous) = match cache.lock().get(&key) {
        Some(entry) if entry.modified == modified && entry.len == len => {
            return entry.latest.clone()
        }
        Some(entry) if entry.len < len => (entry.scanned, entry.latest.clone()),
        _ => (0, None),
    };
    let latest = read_latest_jsonl_after(path, floor, extract).or(previous);
    // Read an unfinished last record again once it is complete.
    let scanned = if ends_with_newline(path, len) {
        len
    } else {
        floor
    };
    insert_bounded(
        &mut cache.lock(),
        key,
        LatestJsonl {
            modified,
            len,
            scanned,
            latest: latest.clone(),
        },
        SESSION_CACHE_MAX_ENTRIES,
    );
    latest
}

fn ends_with_newline(path: &std::path::Path, len: u64) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let mut last = [0];
    len > 0
        && std::fs::File::open(path).is_ok_and(|mut file| {
            file.seek(SeekFrom::Start(len - 1)).is_ok() && file.read_exact(&mut last).is_ok()
        })
        && last == [b'\n']
}
