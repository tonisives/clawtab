use std::io::Cursor;

use a2::{
    Client, ClientConfig, CollapseId, DefaultNotificationBuilder, Endpoint, NotificationBuilder,
    NotificationOptions, Priority, PushType,
};
use serde::Serialize;

use crate::config::Config;

pub struct ApnsClient {
    production: Client,
    sandbox: Client,
    topic: String,
}

#[derive(Serialize)]
struct QuestionPayload {
    question_id: String,
    pane_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    matched_job: Option<String>,
    options: Vec<PayloadOption>,
}

#[derive(Serialize)]
struct PayloadOption {
    number: String,
    label: String,
}

#[derive(Serialize)]
struct JobPayload {
    job_id: String,
    run_id: String,
}

fn message_collapse_id(metadata: &serde_json::Value) -> Result<Option<CollapseId<'_>>, String> {
    metadata["message_id"]
        .as_str()
        .map(CollapseId::new)
        .transpose()
        .map_err(|error| error.to_string())
}

/// Result of a single APNs send attempt.
enum SendResult {
    Ok,
    /// Token is invalid for this environment (400/410) - worth retrying on the other.
    BadToken,
    /// Non-recoverable error.
    Fatal(String),
}

fn classify_send_result(result: Result<a2::Response, a2::Error>) -> SendResult {
    match result {
        Ok(_) => SendResult::Ok,
        Err(a2::Error::ResponseError(response)) => {
            if response.code == 400 || response.code == 410 {
                SendResult::BadToken
            } else {
                if response.code == 403 {
                    tracing::error!(
                        "APNs 403 InvalidProviderToken - check: \
                         (1) APNS_KEY_ID matches the key ID in Apple Developer Console, \
                         (2) APNS_TEAM_ID matches your Apple Developer Team ID, \
                         (3) the .p8 file is the correct key for this key ID"
                    );
                }
                SendResult::Fatal(format!(
                    "APNs error {}: {:?}",
                    response.code, response.error
                ))
            }
        }
        Err(e) => SendResult::Fatal(format!("APNs send error: {e}")),
    }
}

impl ApnsClient {
    pub fn new(config: &Config) -> Result<Self, String> {
        let key_path = config
            .apns_key_path
            .as_ref()
            .ok_or("APNS_KEY_PATH not set")?;
        let key_id = config.apns_key_id.as_ref().ok_or("APNS_KEY_ID not set")?;
        let team_id = config.apns_team_id.as_ref().ok_or("APNS_TEAM_ID not set")?;

        let topic = config
            .apns_topic
            .clone()
            .unwrap_or_else(|| "cc.clawtab".to_string());

        let key_bytes = std::fs::read(key_path)
            .map_err(|e| format!("failed to read APNs key at {key_path}: {e}"))?;

        let key_str = String::from_utf8_lossy(&key_bytes);
        if !key_str.contains("BEGIN PRIVATE KEY") {
            return Err(
                "APNs .p8 file does not contain 'BEGIN PRIVATE KEY' - must be PKCS#8 PEM format"
                    .to_string(),
            );
        }

        let production = Client::token(
            &mut Cursor::new(&key_bytes),
            key_id,
            team_id,
            ClientConfig::new(Endpoint::Production),
        )
        .map_err(|e| format!("failed to create APNs production client: {e}"))?;

        let sandbox = Client::token(
            &mut Cursor::new(&key_bytes),
            key_id,
            team_id,
            ClientConfig::new(Endpoint::Sandbox),
        )
        .map_err(|e| format!("failed to create APNs sandbox client: {e}"))?;

        tracing::info!(
            "APNs config: key_id={key_id} team_id={team_id} topic={topic} endpoints=production+sandbox key_path={key_path}"
        );

        Ok(Self {
            production,
            sandbox,
            topic,
        })
    }

    pub async fn send_job_notification(
        &self,
        device_token: &str,
        job_id: &str,
        event: &str,
        run_id: &str,
    ) -> Result<(), String> {
        let title = "ClawTab";
        let body = format!("Job {} {}", job_id, event);

        let custom_data = JobPayload {
            job_id: job_id.to_string(),
            run_id: run_id.to_string(),
        };
        let custom_json =
            serde_json::to_value(&custom_data).map_err(|e| format!("json error: {e}"))?;

        self.send_status_notification(device_token, title, &body, &custom_json)
            .await
    }

    pub async fn send_agent_alert_notification(
        &self,
        device_token: &str,
        pane_id: &str,
        title: &str,
        body: &str,
    ) -> Result<(), String> {
        let custom = serde_json::json!({"event":"agent_alert", "pane_id":pane_id});
        self.send_status_notification(device_token, title, body, &custom)
            .await
    }

    pub async fn send_message_notification(
        &self,
        token: &str,
        machine: &str,
        record: &serde_json::Value,
        quiet: bool,
    ) -> Result<(), String> {
        let request = &record["request"];
        let actions: Vec<_> = request["actions"].as_array().into_iter().flatten()
            .filter(|action| action["kind"] == "choice").take(3)
            .map(|action| serde_json::json!({"id":action["id"],"label":push_text(action["label"].as_str().unwrap_or(""), 48)})).collect();
        let options: Vec<_> = actions.iter().enumerate().map(|(index, action)| serde_json::json!({"number":(index+1).to_string(),"label":action["label"]})).collect();
        let kind = request["kind"]
            .as_str()
            .filter(|kind| !kind.is_empty())
            .unwrap_or_else(|| match request["template"].as_str() {
                Some("update") => "update",
                Some("permission" | "agent-approval" | "social-review") => "approval",
                _ => "question",
            });
        let custom = serde_json::json!({"event":"message","message_id":record["id"],"machine_id":machine,"kind":kind,"actions":actions,"options":options,"quiet":quiet});
        let title = push_text(request["title"].as_str().unwrap_or("ClawTab"), 100);
        let body = push_text(request["body"].as_str().unwrap_or(""), 300);
        self.send_status_notification(token, &title, &body, &custom)
            .await
    }

    async fn send_status_notification(
        &self,
        device_token: &str,
        title: &str,
        body: &str,
        custom_json: &serde_json::Value,
    ) -> Result<(), String> {
        // APNs limits the whole payload to 4 KiB, including source metadata.
        let title = push_text(title, 160);
        let body = push_text(body, 600);
        let collapse_id = message_collapse_id(custom_json)?;

        let build_payload = || {
            let builder = DefaultNotificationBuilder::new()
                .set_title(&title)
                .set_body(&body);
            // The phone already rings for a call. This one is there to read and reply to.
            let builder = if custom_json["quiet"] == true {
                builder
            } else {
                builder.set_sound("default")
            };

            let builder = if custom_json["event"] == "message"
                && matches!(custom_json["kind"].as_str(), Some("question" | "approval"))
            {
                let category = match custom_json["actions"].as_array().map_or(0, Vec::len) {
                    0 => "CLAWTAB_M0",
                    1 => "CLAWTAB_M1",
                    2 => "CLAWTAB_M2",
                    _ => "CLAWTAB_M3",
                };
                builder.set_category(category).set_mutable_content()
            } else {
                builder
            };

            let options_obj = NotificationOptions {
                apns_id: None,
                apns_expiration: None,
                apns_priority: Some(Priority::High),
                apns_topic: Some(&self.topic),
                apns_collapse_id: collapse_id.clone(),
                apns_push_type: Some(PushType::Alert),
            };

            let mut payload = builder.build(device_token, options_obj);
            payload.add_custom_data("clawtab", custom_json).ok();
            payload
        };
        self.send_either(build_payload).await
    }

    /// Rings a phone. Only for tokens from PushKit, which iOS keeps apart from the ones for notifications.
    pub async fn send_call(
        &self,
        voip_token: &str,
        machine: &str,
        record: &serde_json::Value,
    ) -> Result<(), String> {
        let topic = format!("{}.voip", self.topic);
        let custom = call_payload(machine, record);
        // A ring that arrives late is worse than none, so APNs drops it after half a minute.
        let until = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs() + 30);
        self.send_either(|| {
            let mut payload = DefaultNotificationBuilder::new().build(
                voip_token,
                NotificationOptions {
                    apns_expiration: Some(until),
                    apns_priority: Some(Priority::High),
                    apns_topic: Some(&topic),
                    apns_push_type: Some(PushType::Voip),
                    ..Default::default()
                },
            );
            payload.add_custom_data("clawtab", &custom).ok();
            payload
        })
        .await
    }

    /// Development builds have sandbox tokens, so a token production refuses is tried there.
    async fn send_either<'a>(
        &self,
        payload: impl Fn() -> a2::request::payload::Payload<'a>,
    ) -> Result<(), String> {
        match classify_send_result(self.production.send(payload()).await) {
            SendResult::Ok => return Ok(()),
            SendResult::BadToken => {
                tracing::debug!("production rejected token, trying sandbox");
            }
            SendResult::Fatal(e) => return Err(e),
        }
        match classify_send_result(self.sandbox.send(payload()).await) {
            SendResult::Ok => {
                tracing::debug!("push delivered via sandbox");
                Ok(())
            }
            SendResult::BadToken => Err("invalid_token:both".to_string()),
            SendResult::Fatal(e) => Err(e),
        }
    }

    pub async fn send_question_notification(
        &self,
        device_token: &str,
        title: &str,
        body: &str,
        question_id: &str,
        pane_id: &str,
        matched_job: Option<&str>,
        options: &[(String, String)],
    ) -> Result<(), String> {
        let title = push_text(title, 160);
        let body = push_text(body, 600);
        let payload_options: Vec<PayloadOption> = options
            .iter()
            .map(|(n, l)| PayloadOption {
                number: n.clone(),
                label: push_text(l, 48),
            })
            .collect();

        let custom_data = QuestionPayload {
            question_id: question_id.to_string(),
            pane_id: pane_id.to_string(),
            matched_job: matched_job.map(|s| s.to_string()),
            options: payload_options,
        };

        let custom_json =
            serde_json::to_value(&custom_data).map_err(|e| format!("json error: {e}"))?;

        // Pick category based on option count (pre-registered in the iOS app)
        let category = match options.len().min(4) {
            2 => "CLAUDE_Q2",
            3 => "CLAUDE_Q3",
            _ => "CLAUDE_Q4",
        };

        let build_payload = || {
            let builder = DefaultNotificationBuilder::new()
                .set_title(&title)
                .set_body(&body)
                .set_mutable_content()
                .set_category(category)
                .set_sound("default");

            let options_obj = NotificationOptions {
                apns_id: None,
                apns_expiration: None,
                apns_priority: Some(Priority::High),
                apns_topic: Some(&self.topic),
                apns_collapse_id: None,
                apns_push_type: Some(PushType::Alert),
            };

            let mut payload = builder.build(device_token, options_obj);
            payload.add_custom_data("clawtab", &custom_json).ok();
            payload
        };

        // Try production first
        match classify_send_result(self.production.send(build_payload()).await) {
            SendResult::Ok => return Ok(()),
            SendResult::BadToken => {
                tracing::debug!("production rejected token, trying sandbox: {device_token}");
            }
            SendResult::Fatal(e) => return Err(e),
        }

        // Retry on sandbox
        match classify_send_result(self.sandbox.send(build_payload()).await) {
            SendResult::Ok => {
                tracing::debug!("push delivered via sandbox: {device_token}");
                Ok(())
            }
            SendResult::BadToken => Err("invalid_token:both".to_string()),
            SendResult::Fatal(e) => Err(e),
        }
    }
}

/// What the phone shows while it rings and says when it is answered. APNs allows 5 KiB for calls.
fn call_payload(machine: &str, record: &serde_json::Value) -> serde_json::Value {
    let request = &record["request"];
    let call = &request["data"]["call"];
    let text = |value: &serde_json::Value, limit| push_text(value.as_str().unwrap_or(""), limit);
    serde_json::json!({
        "event": "call",
        "message_id": record["id"],
        "machine_id": machine,
        "pane_id": request["source"]["pane_id"],
        "title": text(&request["title"], 100),
        "agent": text(&call["agent"], 60),
        "line": text(&call["line"], 700),
    })
}

fn push_text(text: &str, limit: usize) -> String {
    clawtab_protocol::notification_text(text)
        .chars()
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{call_payload, message_collapse_id, push_text};
    use serde_json::json;

    #[test]
    fn push_strips_codes_before_truncating() {
        let prefix = "[2m[0m[38;2;99;168;248m[39m".repeat(30);
        assert_eq!(push_text(&format!("{prefix}Ready to review"), 5), "Ready");
        assert_eq!(push_text("\x1b[31mภาษาไทย\x1b[0m", 4), "ภาษา");
    }

    #[test]
    fn a_call_fits_the_push_limit_in_any_script() {
        let long = "ภาษาไทย ".repeat(400);
        let record = json!({"id":uuid::Uuid::new_v4(),"request":{"title":long,"source":{"pane_id":"%12"},
            "data":{"call":{"agent":long,"line":long}}}});
        let payload = call_payload(&uuid::Uuid::new_v4().to_string(), &record);
        assert!(
            payload.to_string().len() < 4096,
            "{}",
            payload.to_string().len()
        );
        assert_eq!(payload["pane_id"], "%12");
    }

    #[test]
    fn collapse_id_preserves_the_message_uuid() {
        let id = uuid::Uuid::new_v4().to_string();
        let metadata = json!({"message_id": id});
        assert_eq!(message_collapse_id(&metadata).unwrap().unwrap().value, id);
    }

    #[test]
    fn collapse_id_limit_counts_utf8_bytes() {
        for id in ["a".repeat(64), "é".repeat(32)] {
            let metadata = json!({"message_id": id});
            assert_eq!(message_collapse_id(&metadata).unwrap().unwrap().value, id);
        }
        for id in ["a".repeat(65), "é".repeat(33)] {
            assert!(message_collapse_id(&json!({"message_id": id})).is_err());
        }
    }

    #[test]
    fn collapse_id_is_optional_for_legacy_metadata() {
        for metadata in [
            json!({}),
            json!({"message_id": null}),
            json!({"message_id": 7}),
        ] {
            assert!(message_collapse_id(&metadata).unwrap().is_none());
        }
    }
}
