//! The Claude process behind a call. It stays open from the first ring to the end, so a reply does not wait
//! for a start, and it streams, so the phone reads the first sentence while the rest is written.
use super::speech::{Piece, Sentences};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

#[derive(Debug, PartialEq)]
pub enum Event {
    Say { turn: u64, text: String },
    Tell { turn: u64, text: String },
    Done { turn: u64 },
    Failed { turn: u64, message: String },
}

pub struct Voice {
    // Killed when dropped.
    _child: Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    replies: Replies,
}

impl Voice {
    pub fn start(model: &str, instructions: &str) -> Result<Self, String> {
        let directory = crate::runtime_paths::ensure()?.join("calls");
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let mut child = Command::new(claude()?)
            .args(["-p", "--model", model, "--effort", "low"])
            .args(["--system-prompt", instructions, "--tools", ""])
            .args(["--input-format", "stream-json"])
            .args(["--output-format", "stream-json"])
            .args(["--include-partial-messages", "--verbose"])
            .args(["--strict-mcp-config", "--setting-sources", ""])
            .args(["--disable-slash-commands", "--no-session-persistence"])
            // An empty folder, so no project instructions reach the call.
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("Could not start Claude: {error}"))?;
        let stdin = child.stdin.take().ok_or("Claude has no input")?;
        let stdout = child.stdout.take().ok_or("Claude has no output")?;
        Ok(Self {
            _child: child,
            stdin,
            stdout: BufReader::new(stdout).lines(),
            replies: Replies::default(),
        })
    }

    /// Says something to the voice. A reply still being written is cut off first.
    pub async fn say(&mut self, turn: u64, text: &str) -> Result<(), String> {
        let mut lines = String::new();
        if self.replies.begin(turn) {
            lines = json!({"type":"control_request","request_id":format!("cut-{turn}"),"request":{"subtype":"interrupt"}})
                .to_string()
                + "\n";
        }
        lines += &json!({"type":"user","message":{"role":"user","content":text}}).to_string();
        lines.push('\n');
        self.stdin
            .write_all(lines.as_bytes())
            .await
            .map_err(|error| format!("Claude stopped: {error}"))
    }

    /// Waits for the next output. Safe to drop while it waits.
    pub async fn next(&mut self) -> Result<Vec<Event>, String> {
        let line = self
            .stdout
            .next_line()
            .await
            .map_err(|error| error.to_string())?
            .ok_or("Claude stopped. Check that it is signed in on this machine")?;
        Ok(serde_json::from_str(&line)
            .map(|value| self.replies.read(&value))
            .unwrap_or_default())
    }
}

/// Turns Claude's output into events for the turn it belongs to.
#[derive(Default)]
struct Replies {
    turn: u64,
    writing: bool,
    /// Results still to come from replies that were cut off. Everything before them is stale.
    stale: usize,
    sentences: Sentences,
}

impl Replies {
    /// Starts a turn. Returns whether a reply has to be cut off for it.
    fn begin(&mut self, turn: u64) -> bool {
        let cut = self.writing;
        self.stale += usize::from(cut);
        self.sentences.clear();
        self.turn = turn;
        self.writing = true;
        cut
    }

    fn read(&mut self, line: &Value) -> Vec<Event> {
        let turn = self.turn;
        if line["type"] == "result" {
            if self.stale > 0 {
                self.stale -= 1;
                return Vec::new();
            }
            self.writing = false;
            if line["is_error"] == true {
                self.sentences.clear();
                let message = line["result"].as_str().unwrap_or("Claude could not reply");
                return vec![Event::Failed {
                    turn,
                    message: message.into(),
                }];
            }
            let pieces = self.sentences.finish();
            let mut events = events(turn, pieces);
            events.push(Event::Done { turn });
            return events;
        }
        let delta = &line["event"]["delta"];
        if self.stale > 0 || line["type"] != "stream_event" || delta["type"] != "text_delta" {
            return Vec::new();
        }
        let pieces = self.sentences.push(delta["text"].as_str().unwrap_or(""));
        events(turn, pieces)
    }
}

fn events(turn: u64, pieces: Vec<Piece>) -> Vec<Event> {
    pieces
        .into_iter()
        .map(|piece| match piece {
            Piece::Say(text) => Event::Say { turn, text },
            Piece::Tell(text) => Event::Tell { turn, text },
        })
        .collect()
}

/// launchd gives the daemon a short PATH, so the usual install places are checked too.
fn claude() -> Result<PathBuf, String> {
    if let Ok(path) = which::which("claude") {
        return Ok(path);
    }
    let home = dirs::home_dir().unwrap_or_default();
    [
        home.join(".local/bin/claude"),
        home.join(".claude/local/claude"),
        "/opt/homebrew/bin/claude".into(),
        "/usr/local/bin/claude".into(),
    ]
    .into_iter()
    .find(|path| path.is_file())
    .ok_or_else(|| "Calls need Claude Code on this machine".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> Value {
        json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":value}}})
    }

    #[test]
    fn sentences_come_out_while_the_reply_is_written() {
        let mut replies = Replies::default();
        assert!(!replies.begin(1));
        assert!(replies.read(&text("It passed.")).is_empty());
        assert_eq!(
            replies.read(&text(" Should I")),
            [Event::Say {
                turn: 1,
                text: "It passed.".into()
            }]
        );
        replies.read(&text(" merge?\nTELL: Merge."));
        assert_eq!(
            replies.read(&json!({"type":"result","is_error":false})),
            [
                Event::Tell {
                    turn: 1,
                    text: "Merge.".into()
                },
                Event::Done { turn: 1 }
            ]
        );
    }

    #[test]
    fn a_reply_that_was_cut_off_is_dropped_with_its_message_to_the_agent() {
        let mut replies = Replies::default();
        replies.begin(1);
        replies.read(&text("I'll merge it.\nTELL: Mer"));
        assert!(replies.begin(2));
        assert!(replies.read(&text("ge it.")).is_empty());
        assert!(replies
            .read(&json!({"type":"result","is_error":true}))
            .is_empty());
        replies.read(&text("Okay, I'll wait."));
        assert_eq!(
            replies.read(&json!({"type":"result","is_error":false})),
            [
                Event::Say {
                    turn: 2,
                    text: "Okay, I'll wait.".into()
                },
                Event::Done { turn: 2 }
            ]
        );
        assert!(!replies.begin(3));
    }
}
