//! What the voice knows about the agent's work.
use crate::nfn::NfnSource;

/// Enough for the last hours of an agent, and small enough that the first reply is still quick.
const CONVERSATION: usize = 24 * 1024;
const SCREEN: usize = 6 * 1024;

pub fn recent(source: &NfnSource) -> String {
    let conversation = crate::agent_session::recent_conversation(source, CONVERSATION)
        .or_else(|| crate::agent_session::latest_agent_message(source))
        .unwrap_or_default();
    let screen = source
        .pane_id
        .as_deref()
        .and_then(|pane| crate::terminal_backend::capture_pane_recent_ansi(pane, 120).ok())
        .map(|log| clawtab_protocol::notification_text(&log).to_string())
        .unwrap_or_default();
    format!(
        "<conversation>\n{conversation}\n</conversation>\n<screen>\n{}\n</screen>",
        tail(screen.trim(), SCREEN)
    )
}

/// The last bytes of a text, from the start of a character.
pub fn tail(text: &str, bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tail_starts_on_a_character() {
        assert_eq!(super::tail("aéb", 2), "b");
        assert_eq!(super::tail("ab", 9), "ab");
    }
}
