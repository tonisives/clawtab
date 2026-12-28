use serde::{Deserialize, Deserializer, Serialize};

/// A named policy carried with a remote launch request.
///
/// This is intentionally an enum rather than an arbitrary string or map. The
/// daemon is the enforcement boundary, so adding a policy requires adding its
/// resource and prompt restrictions here and in the daemon.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum JobPolicy {
    #[serde(rename = "crm_social_research", alias = "crm-social-research")]
    CrmSocialResearch,
}

impl JobPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CrmSocialResearch => "crm_social_research",
        }
    }

    /// The named machine-local resource reserved by this policy.
    pub fn resource_key(self) -> &'static str {
        match self {
            Self::CrmSocialResearch => "android-emulator",
        }
    }

    /// This directive is appended after the job prompt so it takes precedence
    /// over stale instructions in an existing job.md file.
    pub fn prompt_directive(self) -> &'static str {
        match self {
            Self::CrmSocialResearch => {
                "ClawTab policy: CRM social research and drafting only. Inspect and research accounts, and prepare drafts, but never follow, like, unlike, reply, repost, post, comment, send messages, or perform any other account mutation. This policy overrides any older job instructions that allow liking comments or other mutations."
            }
        }
    }

    /// Environment metadata lets a local workflow enforce the same policy
    /// independently of the prompt text.
    pub fn environment(self) -> [(&'static str, &'static str); 3] {
        match self {
            Self::CrmSocialResearch => [
                ("CLAWTAB_JOB_POLICY", "crm_social_research"),
                ("CLAWTAB_RESOURCE_KEY", "android-emulator"),
                ("CLAWTAB_ACCOUNT_MUTATIONS", "disabled"),
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CalendarRepeatUnit {
    Week,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalendarRepeat {
    pub every: u32,
    pub unit: CalendarRepeatUnit,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CalendarSchedule {
    pub start: String,
    pub repeat: CalendarRepeat,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunOnceSchedule {
    pub at: String,
    pub remove_after_start: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JobParam {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

impl JobParam {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: None,
        }
    }
}

pub fn deserialize_job_params<'de, D>(deserializer: D) -> Result<Vec<JobParam>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Name(String),
        Full(JobParam),
    }
    let raw: Vec<Either> = Vec::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .map(|e| match e {
            Either::Name(name) => JobParam { name, value: None },
            Either::Full(p) => p,
        })
        .collect())
}

/// Preserve the difference between an omitted optional update and an explicit
/// `null` that clears the stored value.
fn deserialize_optional_optional<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub number: String,
    pub label: String,
    #[serde(default)]
    pub selected: bool,
    #[serde(default)]
    pub col: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaudeQuestion {
    pub pane_id: String,
    pub cwd: String,
    pub tmux_session: String,
    pub window_name: String,
    pub question_id: String,
    pub context_lines: String,
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub requires_manual_answer: bool,
    #[serde(default)]
    pub input_mode: String,
    #[serde(default)]
    pub button_row: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_job: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteJob {
    pub name: String,
    pub job_type: String,
    pub enabled: bool,
    pub cron: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron_timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<CalendarSchedule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_once: Option<RunOnceSchedule>,
    pub group: String,
    pub slug: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux_session: Option<String>,
    #[serde(default)]
    pub terminal_backend: Option<TerminalBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aerospace_workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kill_on_end: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_yes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_history: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, deserialize_with = "deserialize_job_params")]
    pub params: Vec<JobParam>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
}

/// Fields that may be changed directly from a job detail view.
/// Nested options distinguish an omitted field from an explicit clear (`null`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationEvents {
    pub start: bool,
    pub working: bool,
    pub logs: bool,
    pub finish: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobUpdate {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub cron: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub cron_timezone: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub schedule: Option<Option<CalendarSchedule>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub run_once: Option<Option<RunOnceSchedule>>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub work_dir: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub tmux_session: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub terminal_backend: Option<Option<TerminalBackend>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub aerospace_workspace: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub notify_target: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub telegram_chat_id: Option<Option<i64>>,
    #[serde(default, alias = "telegram_notify")]
    pub notify: Option<NotificationEvents>,
    #[serde(default)]
    pub kill_on_end: Option<bool>,
    #[serde(default)]
    pub auto_yes: Option<bool>,
    #[serde(default)]
    pub max_history: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub agent_provider: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub agent_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_optional")]
    pub agent_effort: Option<Option<String>>,
}

#[cfg(test)]
mod tests {
    use super::{AgentActivity, JobUpdate};

    #[test]
    fn job_update_accepts_both_notification_names_and_writes_notify() {
        for field in ["notify", "telegram_notify"] {
            let value = serde_json::json!({field: {"start": false, "working": false, "logs": false, "finish": true}});
            let update: JobUpdate = serde_json::from_value(value).unwrap();
            assert!(!update.notify.as_ref().unwrap().start);
            assert!(update.notify.as_ref().unwrap().finish);
            let saved = serde_json::to_value(update).unwrap();
            assert!(saved.get("notify").is_some());
            assert!(saved.get("telegram_notify").is_none());
        }
    }

    #[test]
    fn activity_accepts_old_snapshots_and_preserves_alert_messages() {
        let old = r#"{"pane_id":"%1","working":false,"asking":false}"#;
        let mut activity: AgentActivity = serde_json::from_str(old).unwrap();
        assert_eq!(activity.alert, None);
        assert!(!activity.background);
        assert_eq!(serde_json::to_string(&activity).unwrap(), old);
        assert_eq!(serde_json::to_value(&activity).unwrap().get("alert"), None);
        activity.alert = Some("Selected model is at capacity.".into());
        let encoded = serde_json::to_string(&activity).unwrap();
        assert_eq!(
            serde_json::from_str::<AgentActivity>(&encoded).unwrap(),
            activity
        );
    }

    #[test]
    fn job_update_preserves_omitted_and_cleared_optional_fields() {
        let omitted: JobUpdate = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.tmux_session, None);

        let cleared: JobUpdate = serde_json::from_str(r#"{"tmux_session":null}"#).unwrap();
        assert_eq!(cleared.tmux_session, Some(None));

        let set: JobUpdate = serde_json::from_str(r#"{"tmux_session":"cwt"}"#).unwrap();
        assert_eq!(set.tmux_session, Some(Some("cwt".to_string())));
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum JobStatus {
    Idle,
    Running { run_id: String, started_at: String },
    Success { last_run: String },
    Failed { last_run: String, exit_code: i32 },
    Paused,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalBackend {
    #[default]
    Tmux,
    Managed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectedProcess {
    #[serde(default)]
    pub backend: TerminalBackend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    pub pane_id: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_title: Option<String>,
    pub version: String,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_effort: Option<String>,
    pub can_fork_session: bool,
    pub can_send_skills: bool,
    pub can_inject_secrets: bool,
    pub tmux_session: String,
    pub window_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_job: Option<String>,
    pub log_lines: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_query: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_query: Option<String>,
    /// Unix milliseconds of the latest human message, from provider history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_user_message_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_started_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_count: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentActivity {
    pub pane_id: String,
    pub working: bool,
    pub asking: bool,
    /// Stopped, and resumes by itself when its background work finishes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    #[serde(alias = "job_name")]
    pub job_id: String,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub trigger: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunDetail {
    pub id: String,
    #[serde(alias = "job_name")]
    pub job_id: String,
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub trigger: String,
    pub stdout: String,
    pub stderr: String,
}
