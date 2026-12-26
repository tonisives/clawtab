pub mod commands;
pub mod failure;
pub mod polling;
pub mod types;

use std::sync::atomic::{AtomicBool, Ordering};

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Tracks an active interactive agent session for a Telegram chat.
pub struct ActiveAgent {
    pub pane_id: String,
    pub tmux_session: String,
    pub run_id: String,
    pub job_id: String,
}

const MAX_MESSAGE_LEN: usize = 4096;

/// Describe Telegram transport failures without formatting reqwest's URL,
/// which contains the bot token in its path.
pub(crate) fn telegram_request_error(operation: &str, error: &reqwest::Error) -> String {
    let reason = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "connection failed"
    } else if error.is_decode() {
        "response decode failed"
    } else if error.is_body() {
        "request or response body failed"
    } else {
        "request failed"
    };

    match error.status() {
        Some(status) => format!("Telegram {} {} with status {}", operation, reason, status),
        None => format!("Telegram {} {}", operation, reason),
    }
}

/// When true, the agent poller yields to the setup poller so they don't compete
/// for getUpdates from the same bot.
static SETUP_POLLING_ACTIVE: AtomicBool = AtomicBool::new(false);

pub fn set_setup_polling(active: bool) {
    SETUP_POLLING_ACTIVE.store(active, Ordering::Relaxed);
}

pub fn is_setup_polling() -> bool {
    SETUP_POLLING_ACTIVE.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub chat_ids: Vec<i64>,
    pub chat_names: HashMap<String, String>,
    pub notify_on_success: bool,
    pub notify_on_failure: bool,
    pub agent_enabled: bool,
}

impl Default for TelegramConfig {
    fn default() -> Self {
        Self {
            bot_token: String::new(),
            chat_ids: Vec::new(),
            chat_names: HashMap::new(),
            notify_on_success: true,
            notify_on_failure: true,
            agent_enabled: false,
        }
    }
}

impl TelegramConfig {
    pub fn is_configured(&self) -> bool {
        !self.bot_token.is_empty() && !self.chat_ids.is_empty()
    }
}

/// Send a message to a specific chat. Splits long messages into chunks.
pub async fn send_message(bot_token: &str, chat_id: i64, text: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    // Split into chunks if the message is too long
    let chunks = split_message(text);

    for chunk in chunks {
        let url = format!("https://api.telegram.org/bot{}/sendMessage", bot_token);

        let resp = client
            .post(&url)
            .json(&serde_json::json!({
                "chat_id": chat_id,
                "text": chunk,
                "parse_mode": "HTML",
            }))
            .send()
            .await
            .map_err(|e| telegram_request_error("sendMessage", &e))?;

        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(format!("Telegram API error: {}", body));
        }
    }

    Ok(())
}

pub async fn send_clawtab_message(
    bot_token: &str,
    chat_id: i64,
    record: &crate::nfn::NfnRecord,
) -> Result<Vec<i64>, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let text = if record.request.body.starts_with(&record.request.title) {
        record.request.body.clone()
    } else {
        format!("{}\n\n{}", record.request.title, record.request.body)
    };
    let buttons: Vec<Vec<serde_json::Value>> = record.request.actions.iter().enumerate()
        .filter(|(_, action)| action.kind == "choice")
        .map(|(index, action)| vec![serde_json::json!({"text":action.label,"callback_data":format!("msg:{}:{index}",record.id)})]).collect();
    let text = if record.request.needs_response() {
        format!("{text}\n\nReply to this message to answer.")
    } else {
        text
    };
    let mut ids = Vec::new();
    for chunk in split_message(&text) {
        let mut payload = serde_json::json!({"chat_id":chat_id,"text":chunk});
        if !buttons.is_empty() {
            payload["reply_markup"] = serde_json::json!({"inline_keyboard":buttons});
        }
        let response = client
            .post(format!(
                "https://api.telegram.org/bot{bot_token}/sendMessage"
            ))
            .json(&payload)
            .send()
            .await
            .map_err(|e| telegram_request_error("sendMessage", &e))?;
        let value: serde_json::Value = response
            .json()
            .await
            .map_err(|e| telegram_request_error("sendMessage response", &e))?;
        if value["ok"] != true {
            return Err(value["description"]
                .as_str()
                .unwrap_or("Telegram delivery failed")
                .into());
        }
        ids.push(
            value["result"]["message_id"]
                .as_i64()
                .ok_or("Telegram returned no message ID")?,
        );
    }
    Ok(ids)
}

pub async fn clear_clawtab_message(
    bot_token: &str,
    chat_id: i64,
    message_id: i64,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client.post(format!("https://api.telegram.org/bot{bot_token}/editMessageReplyMarkup"))
        .json(&serde_json::json!({"chat_id":chat_id,"message_id":message_id,"reply_markup":{"inline_keyboard":[]}})).send().await
        .map_err(|e| telegram_request_error("editMessageReplyMarkup", &e))?;
    let value: serde_json::Value = response
        .json()
        .await
        .map_err(|e| telegram_request_error("editMessageReplyMarkup response", &e))?;
    if value["ok"] == true
        || value["description"]
            .as_str()
            .is_some_and(|text| text.contains("message is not modified"))
    {
        Ok(())
    } else {
        Err(value["description"]
            .as_str()
            .unwrap_or("Could not update Telegram message")
            .into())
    }
}

/// Send a notification to all configured chat IDs
pub async fn notify(config: &TelegramConfig, text: &str) {
    if !config.is_configured() {
        return;
    }

    for &chat_id in &config.chat_ids {
        if let Err(e) = send_message(&config.bot_token, chat_id, text).await {
            log::error!("Failed to send Telegram notification to {}: {}", chat_id, e);
        }
    }
}

pub(crate) fn format_job_status_message(
    group_name: &str,
    job_id: &str,
    status: &str,
    exit_code: Option<i32>,
) -> String {
    let code_str = exit_code
        .map(|code| format!(" (exit {})", code))
        .unwrap_or_default();
    format!(
        "<b>{}</b>: Job <code>{}</code> {}{}",
        html_escape(group_name),
        html_escape(job_id),
        status,
        code_str
    )
}

/// Send a job completion notification
pub async fn notify_job_result(
    config: &TelegramConfig,
    group_name: &str,
    job_id: &str,
    exit_code: Option<i32>,
    success: bool,
) {
    if !config.is_configured() {
        return;
    }

    if success && !config.notify_on_success {
        return;
    }
    if !success && !config.notify_on_failure {
        return;
    }

    let status = if success { "finished" } else { "failed" };
    let text = format_job_status_message(group_name, job_id, status, exit_code);

    notify(config, &text).await;
}

/// Test the bot connection by sending a test message
pub async fn test_connection(bot_token: &str, chat_id: i64) -> Result<(), String> {
    send_message(
        bot_token,
        chat_id,
        "ClawTab test message - connection successful.",
    )
    .await
}

/// Check if the bot has group privacy mode disabled (can_read_all_group_messages).
/// Returns true if the bot can read all group messages, false if privacy mode is on.
pub async fn can_read_group_messages(bot_token: &str) -> bool {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok();
    let client = match client {
        Some(c) => c,
        None => return true, // Assume OK if client fails
    };

    let url = format!("https://api.telegram.org/bot{}/getMe", bot_token);
    let resp = match client.get(&url).send().await {
        Ok(r) => r,
        Err(_) => return true,
    };

    #[derive(serde::Deserialize)]
    struct BotInfo {
        can_read_all_group_messages: Option<bool>,
    }
    #[derive(serde::Deserialize)]
    struct Response {
        ok: bool,
        result: Option<BotInfo>,
    }

    match resp.json::<Response>().await {
        Ok(r) if r.ok => r
            .result
            .and_then(|b| b.can_read_all_group_messages)
            .unwrap_or(true),
        _ => true,
    }
}

/// Send a message and return its message_id for later editing/deletion.
pub async fn send_message_returning_id(
    bot_token: &str,
    chat_id: i64,
    text: &str,
) -> Result<i64, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let url = format!("https://api.telegram.org/bot{}/sendMessage", bot_token);

    let resp = client
        .post(&url)
        .json(&serde_json::json!({
            "chat_id": chat_id,
            "text": text,
            "parse_mode": "HTML",
        }))
        .send()
        .await
        .map_err(|e| telegram_request_error("sendMessage", &e))?;

    let body = resp
        .text()
        .await
        .map_err(|e| telegram_request_error("read sendMessage response", &e))?;

    let parsed: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("Failed to parse response: {}", e))?;

    parsed["result"]["message_id"]
        .as_i64()
        .ok_or_else(|| format!("No message_id in response: {}", body))
}

/// Edit an existing message's text.
pub async fn edit_message_text(
    bot_token: &str,
    chat_id: i64,
    message_id: i64,
    text: &str,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let url = format!("https://api.telegram.org/bot{}/editMessageText", bot_token);

    let resp = client
        .post(&url)
        .json(&serde_json::json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": text,
            "parse_mode": "HTML",
        }))
        .send()
        .await
        .map_err(|e| telegram_request_error("editMessageText", &e))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Telegram editMessageText error: {}", body));
    }

    Ok(())
}

/// Delete a message by ID.
pub async fn delete_message(bot_token: &str, chat_id: i64, message_id: i64) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let url = format!("https://api.telegram.org/bot{}/deleteMessage", bot_token);

    let resp = client
        .post(&url)
        .json(&serde_json::json!({
            "chat_id": chat_id,
            "message_id": message_id,
        }))
        .send()
        .await
        .map_err(|e| telegram_request_error("deleteMessage", &e))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Telegram deleteMessage error: {}", body));
    }

    Ok(())
}

/// Send a chat action (e.g. "typing") to show activity indicator.
pub async fn send_chat_action(bot_token: &str, chat_id: i64, action: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let url = format!("https://api.telegram.org/bot{}/sendChatAction", bot_token);

    let resp = client
        .post(&url)
        .json(&serde_json::json!({
            "chat_id": chat_id,
            "action": action,
        }))
        .send()
        .await
        .map_err(|e| telegram_request_error("sendChatAction", &e))?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("Telegram sendChatAction error: {}", body));
    }

    Ok(())
}

/// Answer a callback query (dismiss the loading spinner on the button).
pub async fn answer_callback_query(bot_token: &str, callback_query_id: &str) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {}", e))?;

    let url = format!(
        "https://api.telegram.org/bot{}/answerCallbackQuery",
        bot_token
    );

    client
        .post(&url)
        .json(&serde_json::json!({
            "callback_query_id": callback_query_id,
        }))
        .send()
        .await
        .map_err(|e| telegram_request_error("answerCallbackQuery", &e))?;

    Ok(())
}

/// Strip ANSI escape sequences from text (for sending to Telegram).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Skip CSI sequences: ESC [ ... final_byte
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(&ch) = chars.peek() {
                    if ('\x20'..='\x3f').contains(&ch) {
                        chars.next();
                    } else {
                        break;
                    }
                }
                if let Some(&ch) = chars.peek() {
                    if ('\x40'..='\x7e').contains(&ch) {
                        chars.next();
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn split_message(text: &str) -> Vec<String> {
    if text.len() <= MAX_MESSAGE_LEN {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut remaining = text;

    while !remaining.is_empty() {
        if remaining.len() <= MAX_MESSAGE_LEN {
            chunks.push(remaining.to_string());
            break;
        }

        // Find a good split point (newline before the limit)
        let split_at = remaining[..MAX_MESSAGE_LEN]
            .rfind('\n')
            .unwrap_or(MAX_MESSAGE_LEN);

        chunks.push(remaining[..split_at].to_string());
        remaining = remaining[split_at..].trim_start_matches('\n');
    }

    chunks
}

#[cfg(test)]
mod tests {
    use super::format_job_status_message;

    #[test]
    fn job_status_message_uses_group_prefix() {
        assert_eq!(
            format_job_status_message("backend", "daily-backup", "finished", None),
            "<b>backend</b>: Job <code>daily-backup</code> finished"
        );
    }

    #[test]
    fn job_status_message_escapes_names_and_includes_failure_code() {
        assert_eq!(
            format_job_status_message("api & web", "deploy <prod>", "failed", Some(1)),
            "<b>api &amp; web</b>: Job <code>deploy &lt;prod&gt;</code> failed (exit 1)"
        );
    }
}
