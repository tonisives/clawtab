use crate::nfn::types::NfnSource;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

// Read once at completion so saved cards retain that turn's links.
pub(crate) fn latest_agent_message(source: &NfnSource) -> Option<String> {
    let session = source.session_id.as_deref()?;
    if session.is_empty() || session.contains(['/', '\\']) || session == ".." {
        return None;
    }
    let home = dirs::home_dir()?;
    let message = match source.provider.as_deref()? {
        "codex" => read_jsonl(&super::codex::rollout_path(session)?, "codex"),
        "claude" => {
            let cwd = source.cwd.as_deref()?;
            super::claude::session_transcript_paths(&home.join(".claude/projects"), cwd, session)
                .iter()
                .find_map(|path| read_jsonl(path, "claude"))
        }
        "hermes" => {
            let root = source
                .provider_home
                .as_deref()
                .map(std::path::PathBuf::from)
                .unwrap_or_else(super::hermes::default_home);
            let conn = read_db(&root.join("state.db"))?;
            conn.query_row("SELECT content FROM messages WHERE session_id = ?1 AND role = 'assistant' AND active = 1 AND coalesce(_compressed_summary, 0) = 0 ORDER BY timestamp DESC, id DESC LIMIT 1", [session], |row| row.get::<_, String>(0)).ok()
                .and_then(|content| super::hermes::message_text(&content))
        }
        "opencode" => {
            let conn = read_db(&super::opencode::opencode_db_path())?;
            let mut query = conn.prepare("SELECT json_extract(p.data, '$.text') FROM part p WHERE p.message_id = (SELECT id FROM message WHERE session_id = ?1 AND json_extract(data, '$.role') = 'assistant' ORDER BY time_created DESC, id DESC LIMIT 1) AND json_extract(p.data, '$.type') = 'text' ORDER BY p.time_created, p.id").ok()?;
            let parts = query
                .query_map([session], |row| row.get::<_, String>(0))
                .ok()?;
            Some(parts.filter_map(Result::ok).collect::<Vec<_>>().join("\n"))
        }
        _ => None,
    }?;
    (!message.trim().is_empty() && message.len() <= 64 * 1024).then_some(message)
}

/// The last part of a conversation as text, without tool calls. Claude and Codex only.
pub(crate) fn recent_conversation(source: &NfnSource, bytes: usize) -> Option<String> {
    let session = source.session_id.as_deref()?;
    if session.is_empty() || session.contains(['/', '\\']) || session == ".." {
        return None;
    }
    let provider = source.provider.as_deref()?;
    let path = match provider {
        "codex" => super::codex::rollout_path(session)?,
        "claude" => super::claude::session_transcript_paths(
            &dirs::home_dir()?.join(".claude/projects"),
            source.cwd.as_deref()?,
            session,
        )
        .into_iter()
        .find(|path| path.is_file())?,
        _ => return None,
    };
    let lines = tail_lines(&path, 4 * 1024 * 1024)?;
    let turns: Vec<_> = lines
        .filter_map(|line| spoken_turn(&line, provider))
        .collect();
    let mut size = 0;
    let kept = turns
        .iter()
        .rev()
        .take_while(|turn| {
            size += turn.len();
            size <= bytes
        })
        .count();
    let text = turns[turns.len() - kept..].join("\n\n");
    (!text.is_empty()).then_some(text)
}

/// "Owner: ..." or "Agent: ..." for a line somebody wrote, and nothing for tools, hooks and reminders.
fn spoken_turn(line: &str, provider: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    let (role, content) = if provider == "codex" {
        let payload = &value["payload"];
        if value["type"] != "response_item" || payload["type"] != "message" {
            return None;
        }
        (payload["role"].as_str()?, &payload["content"])
    } else {
        if value["isSidechain"] == true || value["isMeta"] == true {
            return None;
        }
        (value["type"].as_str()?, &value["message"]["content"])
    };
    let text = match role {
        "assistant" => text_content(content)?,
        "user" => user_text(content)?,
        _ => return None,
    };
    let text = text.trim();
    // Injected blocks start with a tag. What a person types rarely does.
    if text.is_empty() || (role == "user" && text.starts_with('<')) {
        return None;
    }
    let text: String = text.chars().take(4000).collect();
    let speaker = if role == "user" { "Owner" } else { "Agent" };
    Some(format!("{speaker}: {text}"))
}

fn user_text(content: &Value) -> Option<String> {
    let Some(parts) = content.as_array() else {
        return text_content(content);
    };
    let text = parts
        .iter()
        .filter(|part| matches!(part["type"].as_str(), Some("text" | "input_text")))
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

fn read_db(path: &Path) -> Option<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.busy_timeout(std::time::Duration::from_millis(100))
        .ok()?;
    Some(conn)
}

fn read_jsonl(path: &Path, provider: &str) -> Option<String> {
    // Large sessions must not require a full transcript scan at completion.
    latest_jsonl(tail_lines(path, 512 * 1024)?, provider)
}

fn tail_lines(path: &Path, bytes: u64) -> Option<impl Iterator<Item = String>> {
    let mut file = std::fs::File::open(path).ok()?;
    let offset = file.metadata().ok()?.len().saturating_sub(bytes);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut reader = BufReader::new(file);
    if offset > 0 {
        // The cut can fall inside a character, so the partial first line is skipped as bytes.
        reader.read_until(b'\n', &mut Vec::new()).ok()?;
    }
    Some(reader.lines().map_while(Result::ok))
}

fn latest_jsonl(lines: impl Iterator<Item = String>, provider: &str) -> Option<String> {
    let mut latest = None;
    for line in lines {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if provider == "codex" {
            let payload = &value["payload"];
            match (value["type"].as_str(), payload["type"].as_str()) {
                (Some("event_msg"), Some("user_message" | "task_started")) => latest = None,
                (Some("event_msg"), Some("agent_message")) => {
                    latest = payload["message"].as_str().map(str::to_owned)
                }
                (Some("event_msg"), Some("task_complete")) => {
                    if let Some(message) = payload["last_agent_message"].as_str() {
                        latest = Some(message.into());
                    }
                }
                (Some("response_item"), Some("message")) if payload["role"] == "assistant" => {
                    latest = text_content(&payload["content"])
                }
                _ => {}
            }
        } else {
            match value["type"].as_str() {
                Some("user")
                    if value["message"]["content"].as_array().is_none_or(|parts| {
                        !parts.iter().any(|part| part["type"] == "tool_result")
                    }) =>
                {
                    latest = None
                }
                Some("assistant") => {
                    if let Some(text) = text_content(&value["message"]["content"]) {
                        latest = Some(text);
                    }
                }
                _ => {}
            }
        }
    }
    latest
}

fn text_content(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.into());
    }
    let text = content
        .as_array()?
        .iter()
        .filter(|part| matches!(part["type"].as_str(), Some("text" | "output_text")))
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn conversations_keep_what_people_and_agents_wrote() {
        let claude = |value: Value| spoken_turn(&value.to_string(), "claude");
        assert_eq!(
            claude(json!({"type":"user","message":{"content":"Fix the relay"}})).unwrap(),
            "Owner: Fix the relay"
        );
        assert_eq!(
            claude(json!({"type":"assistant","message":{"content":[{"type":"tool_use"},{"type":"text","text":"Done"}]}}))
                .unwrap(),
            "Agent: Done"
        );
        for skipped in [
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"log"}]}}),
            json!({"type":"user","message":{"content":"<system-reminder>x</system-reminder>"}}),
            json!({"type":"user","isMeta":true,"message":{"content":"Caveat"}}),
            json!({"type":"assistant","isSidechain":true,"message":{"content":"Helper"}}),
        ] {
            assert_eq!(claude(skipped), None);
        }
        let codex = json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Ship it"}]}});
        assert_eq!(
            spoken_turn(&codex.to_string(), "codex").unwrap(),
            "Owner: Ship it"
        );
    }

    #[test]
    fn claude_project_paths_include_worktrees_and_punctuation() {
        let projects = Path::new("/projects");
        let [current, legacy] = super::super::claude::session_transcript_paths(
            projects,
            "/workspace/.worktrees/My Project",
            "session",
        );
        assert_eq!(
            current,
            projects.join("-workspace--worktrees-My-Project/session.jsonl")
        );
        assert_eq!(
            legacy,
            projects.join("-workspace-worktrees-My Project/session.jsonl")
        );
    }

    #[test]
    fn latest_reply_excludes_tools_and_previous_turns() {
        let lines = [
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"Old https://old.test"}}),
            json!({"type":"event_msg","payload":{"type":"task_started"}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","output":"https://tool.test"}}),
        ];
        assert_eq!(
            latest_jsonl(lines.iter().map(Value::to_string), "codex"),
            None
        );
        let lines = lines.into_iter().chain([json!({"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"[Preview](https://preview.test)"}})]);
        assert_eq!(
            latest_jsonl(lines.map(|v| v.to_string()), "codex").as_deref(),
            Some("[Preview](https://preview.test)")
        );
    }

    #[test]
    fn claude_reads_text_without_thinking_or_tool_results() {
        let lines = [
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"Preview https://preview.test"}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"https://tool.test"}]}}),
        ];
        assert_eq!(
            latest_jsonl(lines.iter().map(Value::to_string), "claude").as_deref(),
            Some("Preview https://preview.test")
        );
    }
}
