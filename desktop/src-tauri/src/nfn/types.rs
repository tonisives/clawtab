use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NfnSettings {
    pub require_agent_identity: bool,
    pub agent_definitions: std::collections::BTreeMap<String, AgentDefinition>,
    pub card_handle_commands: std::collections::BTreeMap<String, Vec<String>>,
    pub delivery: String,
    pub placement: String,
    pub move_corner: NfnCorner,
    pub focus: String,
    pub display: String,
    pub position: Option<NfnPosition>,
    pub preview_seconds: u32,
    pub hover_expand: bool,
    pub hide_on_pane_focus: bool,
    pub keyboard_hints: bool,
    pub focus_shortcut: String,
    pub silence_shortcut: String,
    pub sound: bool,
    pub menu_bar_icon: bool,
    pub mobile_when_idle: bool,
    pub idle_seconds: u32,
    pub silence: Option<NfnSilence>,
}

impl Default for NfnSettings {
    fn default() -> Self {
        Self {
            require_agent_identity: true,
            agent_definitions: Default::default(),
            card_handle_commands: Default::default(),
            delivery: "enhanced".into(),
            placement: "notch".into(),
            move_corner: NfnCorner::default(),
            focus: "follow".into(),
            display: "primary".into(),
            position: None,
            preview_seconds: 8,
            hover_expand: false,
            hide_on_pane_focus: false,
            keyboard_hints: false,
            focus_shortcut: "Ctrl+Alt+w".into(),
            silence_shortcut: "Ctrl+Alt+b".into(),
            sound: true,
            menu_bar_icon: true,
            mobile_when_idle: true,
            idle_seconds: 60,
            silence: None,
        }
    }
}

impl NfnSettings {
    pub fn silenced(&self, at: i64) -> bool {
        self.silence.as_ref().is_some_and(|silence| silence.until > at)
    }

    pub fn validate(&self) -> Result<(), String> {
        for (job, command) in &self.card_handle_commands {
            if job.trim().is_empty()
                || command.is_empty()
                || !std::path::Path::new(&command[0]).is_absolute()
                || command.iter().any(|arg| arg.contains('\0'))
            {
                return Err("Card handlers need a job ID and an absolute executable path".into());
            }
        }
        for (name, definition) in &self.agent_definitions {
            if name.trim().is_empty()
                || name.len() > 128
                || definition
                    .required_fields
                    .iter()
                    .any(|field| field.trim().is_empty())
                || definition
                    .focus_command
                    .as_ref()
                    .is_some_and(|command| command.trim().is_empty() || command.len() > 16000)
            {
                return Err(
                    "Agent definitions need nonempty names, fields and focus commands".into(),
                );
            }
        }
        for (name, binding) in [
            ("Focus", &self.focus_shortcut),
            ("Message bar actions", &self.silence_shortcut),
        ] {
            if binding.is_empty() {
                continue;
            }
            let binding = binding.to_ascii_lowercase();
            let parts: Vec<_> = binding.split('+').collect();
            let key = parts.last().copied().unwrap_or("");
            if parts.len() < 2
                || !parts[..parts.len() - 1].iter().all(|part| {
                    matches!(*part, "ctrl" | "alt" | "option" | "shift" | "meta" | "cmd")
                })
                || !(key == "space" || key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric())
            {
                return Err(format!(
                    "{name} shortcut must combine modifiers with a letter, digit, or Space"
                ));
            }
        }
        if !["enhanced", "native", "both"].contains(&self.delivery.as_str())
            || !["notch", "right", "custom", "corner"].contains(&self.placement.as_str())
            || !["follow", "independent"].contains(&self.focus.as_str())
            || !(2..=120).contains(&self.preview_seconds)
            || !(10..=3600).contains(&self.idle_seconds)
            || self.display.is_empty()
            || self.position.as_ref().is_some_and(|p| {
                !p.right.is_finite() || !p.top.is_finite() || p.right < 0.0 || p.top < 0.0
            })
            || (self.placement == "custom" && self.position.is_none())
            || self.silence.as_ref().is_some_and(|silence| {
                !["15m", "1h", "today"].contains(&silence.preset.as_str()) || silence.until <= 0
            })
        {
            return Err("Invalid notification settings".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NfnCorner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NfnPosition {
    pub right: f64,
    pub top: f64,
}

/// Hides the desktop bar and mutes desktop delivery until `until` (ms since epoch).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NfnSilence {
    pub preset: String,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AgentDefinition {
    #[serde(default)]
    pub required_fields: Vec<String>,
    pub identifier_field: Option<String>,
    pub focus_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MessageAgent {
    pub id: String,
    pub r#type: String,
    #[serde(default)]
    pub data: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NfnSource {
    pub agent: Option<MessageAgent>,
    pub tmux_socket: Option<String>,
    pub browser_pane_id: Option<String>,
    pub browser_session: Option<String>,
    pub pane_id: Option<String>,
    pub session_id: Option<String>,
    pub pane_pid: Option<String>,
    pub process_started_at: Option<i64>,
    pub agent_pid: Option<String>,
    pub agent_started_at: Option<i64>,
    pub provider: Option<String>,
    pub provider_home: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub task: Option<String>,
    pub group: Option<String>,
    pub agent_title: Option<String>,
    pub window_name: Option<String>,
    pub window_panes: Option<u32>,
    pub pane_title: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub job_id: Option<String>,
    pub run_id: Option<String>,
    pub client_tty: Option<String>,
    pub origin_pid: Option<u32>,
}

impl NfnSource {
    pub fn agent_key(&self) -> Option<String> {
        if self.pane_id.is_none() && self.job_id.is_none() {
            return self.agent.as_ref().map(|agent| {
                serde_json::to_string(&("custom", &agent.r#type, &agent.id)).unwrap()
            });
        }
        (self.pane_id.is_some() || (self.job_id.is_some() && self.run_id.is_some())).then(|| {
            serde_json::to_string(&(
                &self.pane_id,
                &self.session_id,
                &self.agent_pid,
                &self.agent_started_at,
                &self.job_id,
                &self.run_id,
            ))
            .unwrap()
        })
    }

    pub fn same_agent(&self, other: &Self) -> bool {
        if self.pane_id.is_none()
            && other.pane_id.is_none()
            && self.job_id.is_none()
            && other.job_id.is_none()
        {
            return self
                .agent
                .as_ref()
                .zip(other.agent.as_ref())
                .is_some_and(|(a, b)| a.id == b.id && a.r#type == b.r#type);
        }
        let identified = self.pane_id.is_some() || (self.job_id.is_some() && self.run_id.is_some());
        identified
            && self.pane_id == other.pane_id
            && self.session_id == other.session_id
            && self.agent_pid == other.agent_pid
            && self.agent_started_at == other.agent_started_at
            && self.job_id == other.job_id
            && self.run_id == other.run_id
    }

    pub fn same_thread(&self, other: &Self) -> bool {
        match (&self.job_id, &other.job_id) {
            (Some(job), Some(other_job)) => job == other_job,
            (None, None) => self.same_agent(other),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NfnAction {
    pub id: String,
    pub label: String,
    /// choice, focus, auto_yes, model, or plugin.
    pub kind: String,
    pub value: String,
    pub parameters: std::collections::BTreeMap<String, String>,
}

impl Default for NfnAction {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            kind: "choice".into(),
            value: String::new(),
            parameters: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NfnMedia {
    pub kind: String,
    pub src: String,
    pub alt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct NfnRequest {
    pub kind: String,
    pub channels: Vec<String>,
    pub telegram_chat_id: Option<i64>,
    pub title: String,
    pub body: String,
    pub template: String,
    pub data: Value,
    pub media: Vec<NfnMedia>,
    pub actions: Vec<NfnAction>,
    pub source: NfnSource,
    /// result returns a decision to the caller; agent_message submits it to the live agent.
    pub response_destination: String,
    pub dedupe_key: Option<String>,
    pub expires_at: Option<i64>,
    /// One-shot reminder delivery time, in Unix milliseconds.
    pub deliver_at: Option<i64>,
}

impl Default for NfnRequest {
    fn default() -> Self {
        Self {
            kind: String::new(),
            channels: Vec::new(),
            telegram_chat_id: None,
            title: String::new(),
            body: String::new(),
            template: "question".into(),
            data: serde_json::json!({}),
            media: Vec::new(),
            actions: Vec::new(),
            source: Default::default(),
            response_destination: "result".into(),
            dedupe_key: None,
            expires_at: None,
            deliver_at: None,
        }
    }
}

impl NfnRequest {
    pub fn message_kind(&self) -> &str {
        if !self.kind.is_empty() {
            return &self.kind;
        }
        match self.template.as_str() {
            "update"
                if self.data["event"] == "agent_finished" || self.data["event"] == "completed" =>
            {
                "completed"
            }
            "update" if self.data["event"] == "agent_alert" || self.data["event"] == "failed" => {
                "failed"
            }
            "update" => "update",
            "agent-approval" | "permission" | "social-review" => "approval",
            _ => "question",
        }
    }

    pub fn channel(&self, channel: &str) -> bool {
        self.channels.is_empty() || self.channels.iter().any(|value| value == channel)
    }

    pub fn independent_review(&self) -> bool {
        self.template == "social-review"
            || self.data["outreach"].is_object()
            || self.data["sections"].is_array()
    }

    pub fn needs_response(&self) -> bool {
        matches!(self.message_kind(), "question" | "approval")
    }

    #[allow(clippy::too_many_lines)]
    pub fn validate(&self) -> Result<(), String> {
        if let Some(due) = self.deliver_at {
            if !self.data.is_object() {
                return Err("Reminder data must be an object".into());
            }
            if due <= 0 || self.expires_at.is_some_and(|expiry| expiry <= due) {
                return Err("Reminder delivery must precede its expiry".into());
            }
            if self.message_kind() != "update" || self.response_destination != "result" {
                return Err(
                    "Scheduled reminders use kind update and response_destination result".into(),
                );
            }
        }
        if !["update", "question", "approval", "completed", "failed"].contains(&self.message_kind())
        {
            return Err("kind must be update, question, approval, completed, or failed".into());
        }
        if self.channels.len() > 3
            || self
                .channels
                .iter()
                .any(|channel| !["desktop", "mobile", "telegram"].contains(&channel.as_str()))
        {
            return Err("channels must contain desktop, mobile, or telegram".into());
        }
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > 512 * 1024 {
            return Err("Notification request exceeds 512 KiB".into());
        }
        if self.title.trim().is_empty() || self.title.len() > 512 || self.body.len() > 128 * 1024 {
            return Err("Provide a title up to 512 bytes and a body up to 128 KiB".into());
        }
        super::templates::validate_id(&self.template)?;
        if !["result", "agent_message"].contains(&self.response_destination.as_str()) {
            return Err("response_destination must be result or agent_message".into());
        }
        if self.response_destination == "agent_message" && self.source.pane_id.is_none() {
            return Err("agent_message requires an agent pane".into());
        }
        let mut ids = std::collections::HashSet::new();
        for action in &self.actions {
            if action.id.is_empty()
                || action.id.len() > 128
                || action.label.is_empty()
                || action.label.len() > 256
                || !ids.insert(&action.id)
                || !["choice", "focus", "auto_yes", "model", "plugin"]
                    .contains(&action.kind.as_str())
            {
                return Err("Actions need unique IDs, labels, and a supported kind".into());
            }
        }
        if self.actions.len() > 32
            || self.media.len() > 32
            || self.dedupe_key.as_ref().is_some_and(|key| key.len() > 256)
            || serde_json::to_vec(&self.data)
                .map_err(|e| e.to_string())?
                .len()
                > 256 * 1024
        {
            return Err("Notification payload is too large".into());
        }
        if let Some(sections) = self.data.get("sections") {
            let sections = sections.as_array().ok_or("sections must be an array")?;
            if sections.len() > 16 {
                return Err("Use at most 16 message sections".into());
            }
            let mut ids = std::collections::HashSet::new();
            let mut section_ids = std::collections::HashSet::new();
            for section in sections {
                let id = section["id"]
                    .as_str()
                    .filter(|id| !id.is_empty())
                    .ok_or("Sections need IDs")?;
                if !section_ids.insert(id) {
                    return Err("Section IDs must be unique".into());
                }
                let cards = section["cards"].as_array().ok_or("Sections need cards")?;
                if cards.len() > 100 {
                    return Err("Use at most 100 cards per section".into());
                }
                for card in cards {
                    let id = card["id"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or("Cards need IDs")?;
                    if !ids.insert(id) {
                        return Err("Card IDs must be unique across sections".into());
                    }
                    if let Some(source) = card.get("source") {
                        serde_json::from_value::<NfnSource>(source.clone())
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
        }
        for media in &self.media {
            if !["image", "video"].contains(&media.kind.as_str())
                || !(media.src.starts_with("https://")
                    || std::path::Path::new(&media.src).is_absolute())
            {
                return Err(
                    "Media requires image/video and an HTTPS URL or absolute local path".into(),
                );
            }
        }
        if self.template == "social-review" && self.data.get("targets").is_some() {
            let targets = self.social_targets()?;
            let mut ids = std::collections::HashSet::new();
            if targets.is_empty() || targets.len() > 8 {
                return Err("A social review needs 1 to 8 targets".into());
            }
            for target in targets {
                if target.id.is_empty()
                    || target.id.len() > 128
                    || !ids.insert(target.id)
                    || target.revision.len() != 64
                    || !target.revision.bytes().all(|b| b.is_ascii_hexdigit())
                    || target.platform.is_empty()
                    || target.account.is_empty()
                    || target
                        .media_indices
                        .iter()
                        .any(|index| *index >= self.media.len())
                {
                    return Err("Invalid social review target or media index".into());
                }
            }
        }
        Ok(())
    }

    fn social_targets(&self) -> Result<Vec<SocialTarget>, String> {
        serde_json::from_value(self.data["targets"].clone())
            .map_err(|e| format!("Invalid social targets: {e}"))
    }

    pub fn validate_decisions(&self, decisions: Option<&[SocialDecision]>) -> Result<(), String> {
        if self.template != "social-review" || self.data.get("targets").is_none() {
            return if decisions.is_some() {
                Err("This message has no social targets".into())
            } else {
                Ok(())
            };
        }
        let targets = self.social_targets()?;
        let decisions =
            decisions.ok_or("Choose a decision for each platform in the review card")?;
        let mut ids = std::collections::HashSet::new();
        if decisions.len() != targets.len() {
            return Err("Include every platform decision".into());
        }
        for decision in decisions {
            let target = targets
                .iter()
                .find(|target| target.id == decision.target_id)
                .ok_or("Unknown social target")?;
            if !ids.insert(&decision.target_id) || target.revision != decision.revision {
                return Err("The reviewed revision changed; reopen the review".into());
            }
            if !["approve", "revise", "deny"].contains(&decision.decision.as_str())
                || decision
                    .comment
                    .as_ref()
                    .is_some_and(|text| text.len() > 32768)
                || decision.decision == "approve"
                    && decision
                        .comment
                        .as_ref()
                        .is_some_and(|text| !text.trim().is_empty())
            {
                return Err("Commented posts require revision before approval".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
struct SocialTarget {
    id: String,
    revision: String,
    platform: String,
    account: String,
    #[serde(default)]
    media_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SocialDecision {
    pub target_id: String,
    pub revision: String,
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NfnResponse {
    pub request_id: String,
    pub action_id: String,
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<Vec<SocialDecision>>,
    pub status: String,
    pub responded_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NfnRecord {
    pub id: String,
    pub request: NfnRequest,
    pub status: String,
    pub response: Option<NfnResponse>,
    pub created_at: i64,
    pub updated_at: i64,
    pub read_at: Option<i64>,
    pub dismissed_at: Option<i64>,
    #[serde(default)]
    pub ignored: bool,
    pub error: Option<String>,
    pub question_id: Option<String>,
    #[serde(default)]
    pub deliveries: std::collections::BTreeMap<String, MessageDelivery>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IgnoredAgent {
    pub id: String,
    pub source: NfnSource,
    pub title: String,
    pub ignored_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MessageDelivery {
    pub status: String,
    pub updated_at: i64,
    pub error: Option<String>,
    pub external_id: Option<i64>,
    pub external_ids: Vec<i64>,
    pub target: Option<i64>,
}

impl NfnRecord {
    pub fn pending(&self) -> bool {
        self.status == "pending" || self.status == "delivering"
    }
}

/// Editable content of an informational message. Identity and decisions stay fixed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NfnUpdate {
    pub title: Option<String>,
    pub body: Option<String>,
    pub data: Option<Value>,
    pub media: Option<Vec<NfnMedia>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum NfnCommand {
    Todos,
    TodoRefresh,
    TodoLink {
        note: String,
        agents: Option<String>,
    },
    TodoAdd {
        text: String,
        group: String,
    },
    TodoUpdate {
        id: String,
        checked: bool,
    },
    TodoFocus {
        id: String,
    },
    TodoStart {
        id: String,
        cwd: String,
    },
    Send {
        request: Box<NfnRequest>,
    },
    Update {
        id: String,
        patch: NfnUpdate,
    },
    Scheduled {
        #[serde(default)]
        offset: usize,
    },
    Get {
        id: String,
    },
    List {
        #[serde(default)]
        offset: usize,
        #[serde(default)]
        pending_only: bool,
        #[serde(default)]
        query: String,
    },
    Cancel {
        id: String,
    },
    Read {
        id: String,
    },
    Dismiss {
        id: String,
    },
    HandleCard {
        id: String,
        card_id: String,
    },
    DismissCard {
        id: String,
        card_id: String,
    },
    DismissMany {
        ids: Vec<String>,
    },
    KillSession {
        id: String,
    },
    Ignore {
        id: String,
    },
    Unignore {
        id: String,
    },
    IgnoredAgents,
    IgnoreJobSuccess {
        job_id: String,
        ignored: bool,
    },
    Respond {
        id: String,
        action_id: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        decisions: Option<Vec<SocialDecision>>,
    },
    /// Opens a file from the message's list on this computer.
    OpenFile {
        id: String,
        index: usize,
    },
    Focus {
        id: String,
        #[serde(default)]
        card_id: Option<String>,
        #[serde(default)]
        pane_id: Option<String>,
    },
    SessionTargets {
        id: String,
    },
    Resume {
        id: String,
        #[serde(default)]
        card_id: Option<String>,
    },
    Reveal {
        id: String,
    },
    OpenBrowser {
        id: String,
    },
    OpenJob {
        id: String,
    },
    Context {
        id: String,
    },
    PaneContext {
        pane_id: String,
    },
    PaneInput {
        pane_id: String,
        text: String,
    },
    ShellInput {
        id: String,
        text: String,
    },
    AutoYes {
        id: String,
    },
    Model {
        id: String,
        model: String,
        effort: String,
    },
    Plugin {
        id: String,
        action_id: String,
        #[serde(default)]
        parameters: std::collections::HashMap<String, String>,
    },
    Templates,
    Info,
    Validate {
        yaml: String,
    },
    SaveTemplate {
        yaml: String,
    },
    Show,
    Settings,
    SaveSettings {
        patch: Value,
    },
    SetPosition {
        display: String,
        position: NfnPosition,
    },
    ViewedPane {
        pane_id: Option<String>,
        window_id: String,
    },
    Platform {
        state: PlatformState,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlatformState {
    pub available: bool,
    pub focus_shortcut_error: Option<String>,
    pub silence_shortcut_error: Option<String>,
    pub focused: Option<bool>,
    pub authorized: Option<bool>,
    pub sound_allowed: bool,
    pub frontmost_pid: Option<u32>,
    pub user_active: bool,
    pub idle_seconds: u64,
    pub screen_sleeping: bool,
    pub screen_locked: bool,
    pub displays: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delivery {
    pub overlay: bool,
    pub native: bool,
    pub sound: bool,
}

pub fn delivery(
    settings: &NfnSettings,
    platform: &PlatformState,
    enabled: bool,
    viewed: bool,
) -> Delivery {
    if !enabled || viewed || settings.silenced(now()) {
        return Delivery {
            overlay: false,
            native: false,
            sound: false,
        };
    }
    let follows = settings.focus == "follow";
    let overlay = settings.delivery != "native"
        && platform.available
        && (!follows || (platform.focused == Some(false) && platform.authorized == Some(true)));
    Delivery {
        overlay,
        native: settings.delivery == "native" || settings.delivery == "both" || !overlay,
        sound: overlay
            && settings.delivery != "both"
            && settings.sound
            && (!follows || platform.sound_allowed),
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn platform_decisions_bind_revisions_and_require_comment_revision() {
        let request = NfnRequest {
            title: "Today's posts".into(),
            template: "social-review".into(),
            data: serde_json::json!({"targets":[{"id":"x","platform":"x","account":"@test","revision":"a".repeat(64)}]}),
            ..Default::default()
        };
        assert!(request.validate().is_ok());
        assert!(request.validate_decisions(None).is_err());
        let mut decisions = vec![SocialDecision {
            target_id: "x".into(),
            revision: "a".repeat(64),
            decision: "approve".into(),
            comment: None,
        }];
        assert!(request.validate_decisions(Some(&decisions)).is_ok());
        decisions[0].comment = Some("Change the first line".into());
        assert!(request.validate_decisions(Some(&decisions)).is_err());
        decisions[0].decision = "revise".into();
        assert!(request.validate_decisions(Some(&decisions)).is_ok());
        decisions[0].revision = "b".repeat(64);
        assert!(request.validate_decisions(Some(&decisions)).is_err());
    }
    #[test]
    fn policy_never_plays_fallback_sound_and_preserves_focus_choice() {
        let settings = NfnSettings::default();
        let mut platform = PlatformState {
            available: true,
            authorized: Some(true),
            focused: Some(false),
            sound_allowed: true,
            ..Default::default()
        };
        assert_eq!(
            delivery(&settings, &platform, true, false),
            Delivery {
                overlay: true,
                native: false,
                sound: true
            }
        );
        for focused in [None, Some(true)] {
            platform.focused = focused;
            assert_eq!(
                delivery(&settings, &platform, true, false),
                Delivery {
                    overlay: false,
                    native: true,
                    sound: false
                }
            );
        }
        platform.focused = Some(false);
        platform.authorized = Some(false);
        assert!(!delivery(&settings, &platform, true, false).sound);
        assert!(!delivery(&settings, &platform, false, false).native);
        assert!(!delivery(&settings, &platform, true, true).native);
        let independent = NfnSettings {
            focus: "independent".into(),
            ..settings
        };
        assert!(delivery(&independent, &platform, true, false).overlay);
        let silenced = NfnSettings {
            silence: Some(NfnSilence {
                preset: "1h".into(),
                until: now() + 60_000,
            }),
            ..independent
        };
        assert_eq!(
            delivery(&silenced, &platform, true, false),
            Delivery {
                overlay: false,
                native: false,
                sound: false
            }
        );
    }
}
