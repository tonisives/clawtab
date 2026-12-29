use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::job::{
    AgentActivity, ClaudeQuestion, DetectedProcess, JobPolicy, JobStatus, JobUpdate, RemoteJob,
    RunDetail, RunRecord,
};
use crate::usage::UsageSnapshot;

/// Messages sent by mobile/web clients to the relay server.
/// The relay forwards these to the appropriate desktop app.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    TakeControl {
        id: String,
        pane_id: String,
        holder: String,
        cols: u32,
        rows: u32,
    },
    RenewControl {
        id: String,
        pane_id: String,
        holder: String,
        control_epoch: u64,
    },
    ReleaseControl {
        id: String,
        pane_id: String,
        holder: String,
        control_epoch: u64,
    },
    ListJobs {
        id: String,
    },
    RunJob {
        id: String,
        name: String,
        #[serde(default)]
        params: HashMap<String, String>,
        /// Optional per-run provider override. Existing mobile/web clients may
        /// omit it and retain the configured job provider.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy: Option<JobPolicy>,
        /// When set, this run was started by a remote trigger (webhook).
        /// The desktop should use this as the run_id and produce a structured
        /// result file at logs/<trigger_id>.json.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger_id: Option<String>,
    },
    PauseJob {
        id: String,
        name: String,
    },
    ResumeJob {
        id: String,
        name: String,
    },
    StopJob {
        id: String,
        name: String,
    },
    SendInput {
        id: String,
        name: String,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        freetext: Option<String>,
    },
    SubscribeLogs {
        id: String,
        name: String,
    },
    UnsubscribeLogs {
        name: String,
    },
    GetRunHistory {
        id: String,
        name: String,
        limit: u32,
    },
    RunAgent {
        id: String,
        prompt: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        work_dir: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy: Option<JobPolicy>,
        /// When set, this run was started by a remote trigger (webhook).
        /// The desktop should use this as the run_id and produce a structured
        /// result file at logs/<trigger_id>.json.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger_id: Option<String>,
    },
    CreateJob {
        id: String,
        name: String,
        job_type: String,
        #[serde(default)]
        path: String,
        #[serde(default)]
        prompt: String,
        #[serde(default)]
        cron: String,
        #[serde(default)]
        group: String,
    },
    UpdateJob {
        id: String,
        name: String,
        update: JobUpdate,
    },
    DetectProcesses {
        id: String,
    },
    GetSettings {
        id: String,
        #[serde(default)]
        refresh_models: bool,
    },
    GetUsage {
        id: String,
    },
    GetRunDetail {
        id: String,
        run_id: String,
    },
    GetDetectedProcessLogs {
        id: String,
        tmux_session: String,
        pane_id: String,
        #[serde(default)]
        lines: Option<u32>,
    },
    SendDetectedProcessInput {
        id: String,
        pane_id: String,
        text: String,
    },
    StopDetectedProcess {
        id: String,
        pane_id: String,
    },
    RegisterPushToken {
        id: String,
        push_token: String,
        platform: String,
    },
    AnswerQuestion {
        id: String,
        question_id: String,
        pane_id: String,
        answer: String,
        /// For "Type something" options: send the option number as a keystroke,
        /// then type this freetext literally, then press Enter.
        #[serde(skip_serializing_if = "Option::is_none")]
        freetext: Option<String>,
    },
    /// Tell relay which pane_ids have auto-yes enabled (suppresses question
    /// notifications and asking indicators)
    SetAutoYesPanes {
        id: String,
        pane_ids: Vec<String>,
    },
    SetPinnedItem {
        id: String,
        key: String,
        pinned: bool,
    },
    MergePinnedItems {
        id: String,
        items: Vec<String>,
    },
    SetPaneDisplayName {
        id: String,
        pane_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    GetNotificationHistory {
        id: String,
        limit: u32,
    },
    /// Subscribe to real-time PTY output for a tmux pane (xterm.js streaming)
    SubscribePty {
        id: String,
        pane_id: String,
        tmux_session: String,
        cols: u32,
        rows: u32,
    },
    /// Stop PTY streaming for a pane
    UnsubscribePty {
        pane_id: String,
    },
    /// Send keyboard input to a PTY-subscribed pane (base64-encoded)
    PtyInput {
        pane_id: String,
        data: String,
    },
    /// Send a tmux key or command to a pane without relying on the attached PTY prefix.
    TmuxPaneKey {
        pane_id: String,
        key: String,
    },
    /// Resize a PTY-subscribed pane
    PtyResize {
        pane_id: String,
        cols: u32,
        rows: u32,
    },
    ListAgentActions {
        id: String,
        pane_id: String,
    },
    StartAgentAction {
        id: String,
        pane_id: String,
        action_id: String,
        #[serde(default)]
        parameters: crate::AgentActionParameters,
    },
    GetAgentActionRun {
        id: String,
        run_id: String,
    },
    CancelAgentAction {
        id: String,
        run_id: String,
    },
}

/// Messages sent by the desktop app to the relay server.
/// These are either responses to client requests (with matching `id`)
/// or proactive state updates (no `id`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DesktopMessage {
    /// Response to list_jobs
    JobsList {
        id: String,
        jobs: Vec<RemoteJob>,
        statuses: HashMap<String, JobStatus>,
    },
    /// Proactive status change
    StatusUpdate {
        name: String,
        status: JobStatus,
    },
    /// Log output for a subscribed job
    LogChunk {
        name: String,
        content: String,
        timestamp: String,
    },
    /// Job config changed (create/edit/delete)
    JobsChanged {
        jobs: Vec<RemoteJob>,
        statuses: HashMap<String, JobStatus>,
    },
    /// Response to get_run_history
    RunHistory {
        id: String,
        runs: Vec<RunRecord>,
    },
    /// Ack for run_job
    RunJobAck {
        id: String,
        success: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_at: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for pause_job
    PauseJobAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for resume_job
    ResumeJobAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for stop_job
    StopJobAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for send_input
    SendInputAck {
        id: String,
        success: bool,
    },
    /// Ack for subscribe_logs
    SubscribeLogsAck {
        id: String,
        success: bool,
    },
    /// Ack for run_agent
    RunAgentAck {
        id: String,
        success: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_at: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pane_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tmux_session: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        work_dir: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for create_job
    CreateJobAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for update_job
    UpdateJobAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Response to detect_processes
    DetectedProcesses {
        id: String,
        processes: Vec<DetectedProcess>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hash: Option<String>,
    },
    /// What changed since the list with hash `base`. `pane_ids` is the complete
    /// new list in order. `processes` has new agents, and the changed fields of
    /// known ones. Sent only to relays that accept it.
    DetectedProcessesChanged {
        base: String,
        hash: String,
        pane_ids: Vec<String>,
        processes: Vec<serde_json::Value>,
    },
    /// Authoritative per-pane agent state used by tmux and remote clients.
    AgentActivity {
        activity: Vec<AgentActivity>,
    },
    /// Response to get_settings
    SettingsResponse {
        id: String,
        enabled_models: HashMap<String, Vec<String>>,
        #[serde(default)]
        disabled_models: HashMap<String, Vec<String>>,
        #[serde(default)]
        detected_models: HashMap<String, Vec<(String, String)>>,
        #[serde(default)]
        model_detection_errors: HashMap<String, String>,
        default_provider: String,
        default_model: Option<String>,
    },
    /// Response to get_usage
    UsageResponse {
        id: String,
        usage: UsageSnapshot,
    },
    /// Response to get_run_detail
    RunDetailResponse {
        id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<RunDetail>,
    },
    /// Response to get_detected_process_logs
    DetectedProcessLogs {
        id: String,
        logs: String,
    },
    /// Ack for send_detected_process_input
    SendDetectedProcessInputAck {
        id: String,
        success: bool,
    },
    /// Ack for stop_detected_process
    StopDetectedProcessAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Desktop proactively pushes when Claude questions change
    ClaudeQuestions {
        questions: Vec<ClaudeQuestion>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        apns_questions: Option<Vec<ClaudeQuestion>>,
    },
    /// Desktop pushes job status events for APNs push notifications
    JobNotification {
        name: String,
        event: String,
        run_id: String,
    },
    /// A newly detected agent failure for notification delivery.
    AgentAlert {
        pane_id: String,
        title: String,
        body: String,
    },
    MessagesChanged {
        records: Vec<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hash: Option<String>,
    },
    /// What changed since the list with hash `base`. `ids` is the complete new
    /// list in order. Sent only to relays that accept it.
    MessagesUpdated {
        base: String,
        hash: String,
        ids: Vec<serde_json::Value>,
        records: Vec<serde_json::Value>,
    },
    MessageNotification {
        record: serde_json::Value,
    },
    /// Desktop pushes which pane_ids have auto-yes enabled (synced to mobile)
    AutoYesPanes {
        pane_ids: Vec<String>,
    },
    /// Authoritative ordered pins shared by all owner clients.
    PinnedItems {
        items: Vec<String>,
    },
    SetPinnedItemAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    MergePinnedItemsAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    PaneDisplayNameChanged {
        pane_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_name: Option<String>,
    },
    SetPaneDisplayNameAck {
        id: String,
        success: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Ack for subscribe_pty
    SubscribePtyAck {
        id: String,
        success: bool,
    },
    /// Real-time PTY output (base64-encoded raw terminal bytes)
    PtyOutput {
        pane_id: String,
        data: String,
    },
    /// PTY session ended
    PtyExit {
        pane_id: String,
    },
    /// Final result for a remote-trigger run. Sent by the desktop when a run
    /// started with `trigger_id` finishes. Carries a structured JSON payload
    /// (read from logs/<trigger_id>.json on disk if produced) plus exit_code.
    TriggerResult {
        trigger_id: String,
        /// "succeeded" | "failed" | "deferred" | "rejected" | "no_device"
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// `valid`, `missing`, `invalid_json`, `unreadable`, or
        /// `not_requested`. This is explicit so a successful process without
        /// a usable structured result is distinguishable from a valid result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result_status: Option<String>,
        /// Earliest retry time for a deferred/rejected policy decision.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_at: Option<String>,
    },
    AgentActions {
        id: String,
        pane_id: String,
        actions: Vec<crate::AgentActionDescriptor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<crate::AgentSessionData>,
    },
    AgentActionStarted {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<crate::AgentActionRun>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    AgentActionRun {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<crate::AgentActionRun>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    AgentActionProgress {
        run: crate::AgentActionRun,
    },
}

/// Messages sent by the relay server to connected clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        connection_id: String,
        server_version: String,
        /// The relay accepts `detected_processes_changed`.
        #[serde(default)]
        process_updates: bool,
        /// The relay accepts `messages_updated`.
        #[serde(default)]
        message_updates: bool,
    },
    Error {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        code: String,
        message: String,
    },
    DesktopStatus {
        device_id: String,
        device_name: String,
        online: bool,
    },
}

/// Error codes used in ServerMessage::Error
pub mod error_codes {
    pub const DESKTOP_OFFLINE: &str = "DESKTOP_OFFLINE";
    pub const JOB_NOT_FOUND: &str = "JOB_NOT_FOUND";
    pub const UNAUTHORIZED: &str = "UNAUTHORIZED";
    pub const SUBSCRIPTION_EXPIRED: &str = "SUBSCRIPTION_EXPIRED";
    pub const RATE_LIMITED: &str = "RATE_LIMITED";
    pub const INTERNAL_ERROR: &str = "INTERNAL_ERROR";
    pub const INVALID_MESSAGE: &str = "INVALID_MESSAGE";
}

#[cfg(test)]
mod tests {
    use super::{ClientMessage, DesktopMessage};
    use crate::{AgentActionRun, AgentActionRunState, JobPolicy};
    use std::collections::HashMap;

    #[test]
    fn agent_action_request_round_trips() {
        let message = ClientMessage::StartAgentAction {
            id: "request-1".into(),
            pane_id: "%7".into(),
            action_id: "codex.set_model".into(),
            parameters: HashMap::from([
                ("model".into(), "gpt-5.6-luna".into()),
                ("effort".into(), "medium".into()),
            ]),
        };
        let json = serde_json::to_string(&message).expect("serialize request");
        assert!(json.contains("start_agent_action"));
        assert!(serde_json::from_str::<ClientMessage>(&json).is_ok());
    }

    #[test]
    fn progress_payload_contains_no_terminal_capture_field() {
        let message = DesktopMessage::AgentActionProgress {
            run: AgentActionRun {
                run_id: "run-1".into(),
                pane_id: "%7".into(),
                action_id: "local.example.summarize_session".into(),
                state: AgentActionRunState::Running,
                progress: "Compacting context".into(),
                progress_percent: 50,
                result: None,
                error: None,
            },
        };
        let value = serde_json::to_value(message).expect("serialize progress");
        assert!(value.get("capture").is_none());
        assert!(value.get("screen").is_none());
        assert!(value.get("draft").is_none());
    }

    #[test]
    fn crm_policy_round_trips_and_uses_the_safe_name() {
        let message = ClientMessage::RunAgent {
            id: "request-1".into(),
            prompt: "research".into(),
            work_dir: None,
            provider: Some("codex".into()),
            model: Some("gpt-5.6-luna".into()),
            effort: Some("max".into()),
            policy: Some(JobPolicy::CrmSocialResearch),
            trigger_id: None,
        };
        let value = serde_json::to_value(&message).expect("serialize policy request");
        assert_eq!(value["policy"], "crm_social_research");
        let decoded: ClientMessage = serde_json::from_value(value).expect("decode policy request");
        assert!(matches!(
            decoded,
            ClientMessage::RunAgent {
                policy: Some(JobPolicy::CrmSocialResearch),
                ..
            }
        ));
    }
}
