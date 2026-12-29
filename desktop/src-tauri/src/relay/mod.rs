mod handler;
#[cfg(test)]
mod reconnect_tests;

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use clawtab_protocol::{
    AgentActivity, ClaudeQuestion, DesktopMessage, DetectedProcess, JobStatus as RemoteJobStatus,
    RemoteJob,
};

use crate::config::jobs::{Job, JobStatus, JobsConfig};
use crate::pty::SharedPtyManager;

pub use crate::process_snapshot::detect_processes_snapshot;

const RELAY_SEND_TIMEOUT: Duration = Duration::from_secs(10);
const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RELAY_HTTP_TIMEOUT: Duration = Duration::from_secs(15);
/// Claude redraws an approval countdown every second. The phone gets it this often.
const QUESTION_TEXT_INTERVAL: Duration = Duration::from_secs(30);
/// The relay pushes one question per message, so the others need another message.
const QUESTION_PUSH_INTERVAL: Duration = Duration::from_secs(4);

/// Relay connection state, shared via Arc<Mutex<..>> in AppState.
pub struct RelayHandle {
    tx: mpsc::Sender<String>,
    cancel: tokio_util::sync::CancellationToken,
    shutdown: tokio_util::sync::CancellationToken,
    /// Agent activity last sent on this connection. A new connection starts
    /// empty, so the relay gets the current state again after a reconnect.
    last_activity: Mutex<Option<Vec<AgentActivity>>>,
    /// Agent list last sent on this connection, with its hash.
    last_processes: Mutex<Option<(String, Vec<DetectedProcess>)>>,
    /// The relay accepts updates that carry only the agents that changed.
    process_updates: AtomicBool,
    /// Message list last sent on this connection, with its hash.
    last_messages: Mutex<Option<(String, Vec<serde_json::Value>)>>,
    /// The relay accepts updates that carry only the messages that changed.
    message_updates: AtomicBool,
    /// Open questions last sent on this connection, and when.
    last_questions: Mutex<Option<(Vec<ClaudeQuestion>, Instant)>>,
}

impl RelayHandle {
    fn new(
        tx: mpsc::Sender<String>,
        cancel: tokio_util::sync::CancellationToken,
        shutdown: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            tx,
            cancel,
            shutdown,
            last_activity: Mutex::default(),
            last_processes: Mutex::default(),
            process_updates: AtomicBool::new(false),
            last_messages: Mutex::default(),
            message_updates: AtomicBool::new(false),
            last_questions: Mutex::default(),
        }
    }

    pub fn send_raw(&self, message: String) -> Result<(), String> {
        self.tx
            .try_send(message)
            .map_err(|_| "Relay connection is unavailable or busy".into())
    }
    /// Send a protocol message to the relay server.
    pub fn send_message(&self, msg: &DesktopMessage) {
        if let Ok(json) = serde_json::to_string(msg) {
            if self.tx.try_send(json).is_err() {
                log::warn!("Relay: outgoing queue unavailable, reconnecting");
                self.cancel.cancel();
            }
        }
    }

    /// Send agent activity unless this connection already has the same state.
    /// Local activity also carries timestamps, which remote clients do not get.
    pub fn send_activity(&self, activity: &[crate::ipc::AgentActivity]) {
        let activity: Vec<AgentActivity> = activity
            .iter()
            .map(|item| AgentActivity {
                pane_id: item.pane_id.clone(),
                working: item.working,
                asking: item.asking,
                background: item.background,
                alert: item.alert.clone(),
            })
            .collect();
        let mut last = self.last_activity.lock();
        if last.as_ref() == Some(&activity) {
            return;
        }
        *last = Some(activity.clone());
        self.send_message(&DesktopMessage::AgentActivity { activity });
    }

    /// Send the agents that changed since the last list on this connection, or
    /// the full list when the relay has none. Returns the hash of the list.
    pub fn send_processes(&self, processes: Vec<DetectedProcess>) -> String {
        let hash = clawtab_protocol::list_hash(&processes);
        let mut last = self.last_processes.lock();
        match last.as_ref() {
            Some((base, _)) if *base == hash => return hash,
            Some((base, previous)) if self.process_updates.load(Ordering::Relaxed) => {
                self.send_message(&clawtab_protocol::process_changes(
                    base, previous, &hash, &processes,
                ));
            }
            _ => self.send_process_list(&hash, &processes),
        }
        *last = Some((hash.clone(), processes));
        hash
    }

    /// Send the last list in full, after the relay could not apply an update.
    pub fn resend_processes(&self) {
        if let Some((hash, processes)) = self.last_processes.lock().as_ref() {
            self.send_process_list(hash, processes);
        }
    }

    pub fn accept_updates(&self, processes: bool, messages: bool) {
        self.process_updates.store(processes, Ordering::Relaxed);
        self.message_updates.store(messages, Ordering::Relaxed);
    }

    fn send_process_list(&self, hash: &str, processes: &[DetectedProcess]) {
        self.send_message(&DesktopMessage::DetectedProcesses {
            id: "daemon_process_snapshot".to_string(),
            processes: processes.to_vec(),
            hash: Some(hash.to_string()),
        });
    }

    /// Send the messages that changed since the last list on this connection,
    /// or the full list when the relay has none.
    pub fn send_messages(&self, records: Vec<serde_json::Value>) {
        let hash = clawtab_protocol::list_hash(&records);
        let mut last = self.last_messages.lock();
        match last.as_ref() {
            Some((base, _)) if *base == hash => return,
            Some((base, previous)) if self.message_updates.load(Ordering::Relaxed) => {
                self.send_message(&clawtab_protocol::message_changes(
                    base, previous, &hash, &records,
                ));
            }
            _ => self.send_message_list(&hash, &records),
        }
        *last = Some((hash, records));
    }

    /// Send the last list in full, after the relay could not apply an update.
    pub fn resend_messages(&self) {
        if let Some((hash, records)) = self.last_messages.lock().as_ref() {
            self.send_message_list(hash, records);
        }
    }

    fn send_message_list(&self, hash: &str, records: &[serde_json::Value]) {
        self.send_message(&DesktopMessage::MessagesChanged {
            records: records.to_vec(),
            hash: Some(hash.to_string()),
        });
    }

    /// Send the open questions unless this connection already has them.
    /// `apns_questions` are the ones the relay should push to the phone itself.
    pub fn send_questions(
        &self,
        questions: Vec<ClaudeQuestion>,
        apns_questions: Vec<ClaudeQuestion>,
    ) {
        let mut last = self.last_questions.lock();
        if let Some((sent, at)) = last.as_ref() {
            let interval = if !apns_questions.is_empty() {
                QUESTION_PUSH_INTERVAL
            } else if same_text(sent, &questions) {
                Duration::MAX
            } else {
                QUESTION_TEXT_INTERVAL
            };
            if same_questions(sent, &questions) && at.elapsed() < interval {
                return;
            }
        }
        *last = Some((questions.clone(), Instant::now()));
        self.send_message(&DesktopMessage::ClaudeQuestions {
            questions,
            apns_questions: Some(apns_questions),
        });
    }

    /// Send the questions again on the next check. The relay removes an answered
    /// question from its own list only when it gets a list.
    pub fn question_answered(&self) {
        *self.last_questions.lock() = None;
    }

    /// Disconnect from the relay server.
    pub fn disconnect(&self) {
        self.shutdown.cancel();
    }
}

/// Claude blinks and recolours text while it waits. Only the words count.
fn same_text(sent: &[ClaudeQuestion], current: &[ClaudeQuestion]) -> bool {
    let words = |question: &ClaudeQuestion| {
        crate::questions::strip_ansi(&question.context_lines)
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    sent.iter().map(words).eq(current.iter().map(words))
}

/// The question ID covers the text, except for redraws such as a countdown.
fn same_questions(sent: &[ClaudeQuestion], current: &[ClaudeQuestion]) -> bool {
    let without_text = |question: &ClaudeQuestion| ClaudeQuestion {
        context_lines: String::new(),
        ..question.clone()
    };
    sent.iter()
        .map(without_text)
        .eq(current.iter().map(without_text))
}

/// Push the full job list + statuses to relay. Called on connect and on job config change.
pub fn push_full_state(
    handle: &RelayHandle,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) {
    let jobs = jobs_config.lock().jobs.clone();
    let statuses = job_status.lock().clone();

    let remote_jobs: Vec<RemoteJob> = jobs.iter().map(job_to_remote).collect();
    let remote_statuses: HashMap<String, RemoteJobStatus> = statuses
        .into_iter()
        .map(|(k, v)| (k, status_to_remote(&v)))
        .collect();

    handle.send_message(&DesktopMessage::JobsChanged {
        jobs: remote_jobs,
        statuses: remote_statuses,
    });
    if let Some(service) = crate::nfn::service() {
        service.publish_messages(handle);
    }
}

/// Push full state to relay if connected. Convenience wrapper for job config changes.
pub fn push_full_state_if_connected(
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) {
    {
        let guard = relay.lock();
        if let Some(handle) = guard.as_ref() {
            push_full_state(handle, jobs_config, job_status);
        }
    }
}

/// Notify relay of a single job status change.
pub fn push_status_update(
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    job_id: &str,
    status: &JobStatus,
) {
    {
        let guard = relay.lock();
        if let Some(handle) = guard.as_ref() {
            handle.send_message(&DesktopMessage::StatusUpdate {
                name: job_id.to_string(),
                status: status_to_remote(status),
            });
        }
    }
}

/// Push a job notification to relay for APNs push delivery.
pub fn push_job_notification(
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    job_id: &str,
    event: &str,
    run_id: &str,
) {
    if let Some(service) = crate::nfn::service() {
        service.job_message(job_id, event, Some(run_id), vec!["desktop".into()], None);
        return;
    }
    {
        let guard = relay.lock();
        if let Some(handle) = guard.as_ref() {
            handle.send_message(&DesktopMessage::JobNotification {
                name: job_id.to_string(),
                event: event.to_string(),
                run_id: run_id.to_string(),
            });
        }
    }
}

/// Push a log chunk to relay for a specific job.
pub fn push_log_chunk(relay: &Arc<Mutex<Option<RelayHandle>>>, job_id: &str, content: &str) {
    if content.is_empty() {
        return;
    }
    {
        let guard = relay.lock();
        if let Some(handle) = guard.as_ref() {
            handle.send_message(&DesktopMessage::LogChunk {
                name: job_id.to_string(),
                content: content.to_string(),
                timestamp: chrono::Utc::now().to_rfc3339(),
            });
        }
    }
}

/// Push the final structured result for a remote-trigger run to the relay.
pub struct TriggerResultPayload {
    pub status: String,
    pub exit_code: Option<i32>,
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub result_status: Option<String>,
    pub retry_at: Option<String>,
}

pub fn push_trigger_result(
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    trigger_id: &str,
    payload: TriggerResultPayload,
) {
    {
        let guard = relay.lock();
        if let Some(handle) = guard.as_ref() {
            handle.send_message(&DesktopMessage::TriggerResult {
                trigger_id: trigger_id.to_string(),
                status: payload.status,
                exit_code: payload.exit_code,
                result: payload.result,
                error: payload.error,
                result_status: payload.result_status,
                retry_at: payload.retry_at,
            });
        }
    }
}

/// Check subscription status via HTTP. Returns (subscribed, Option<new_access_token>, Option<new_refresh_token>).
pub async fn check_subscription_http(
    server_url: &str,
    access_token: &str,
    refresh_token: &str,
) -> Result<(bool, Option<String>, Option<String>), String> {
    let client = reqwest::Client::builder()
        .timeout(RELAY_HTTP_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build relay HTTP client: {e}"))?;
    let url = format!("{}/subscription/status", server_url.trim_end_matches('/'));

    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", access_token))
        .send()
        .await
        .map_err(|e| format!("Request failed: {}", e))?;

    if resp.status().as_u16() == 401 && !refresh_token.is_empty() {
        // Try refresh
        let refresh_url = format!("{}/auth/refresh", server_url.trim_end_matches('/'));
        let refresh_resp = client
            .post(&refresh_url)
            .json(&serde_json::json!({ "refresh_token": refresh_token }))
            .send()
            .await
            .map_err(|e| format!("Refresh failed: {}", e))?;

        if !refresh_resp.status().is_success() {
            return Err(if matches!(refresh_resp.status().as_u16(), 400 | 401) {
                "Token refresh failed".to_string()
            } else {
                format!(
                    "Token refresh temporarily unavailable (HTTP {})",
                    refresh_resp.status()
                )
            });
        }

        let body: serde_json::Value = refresh_resp
            .json()
            .await
            .map_err(|e| format!("Invalid refresh response: {}", e))?;

        let new_access = body["access_token"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let new_refresh = body["refresh_token"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        // Retry subscription check with new token
        let retry_resp = client
            .get(&url)
            .header("Authorization", format!("Bearer {}", new_access))
            .send()
            .await
            .map_err(|e| format!("Retry request failed: {}", e))?;

        if !retry_resp.status().is_success() {
            return Err(format!(
                "Subscription check failed: {}",
                retry_resp.status()
            ));
        }

        let sub: serde_json::Value = retry_resp
            .json()
            .await
            .map_err(|e| format!("Invalid response: {}", e))?;

        let subscribed = sub["subscribed"].as_bool().unwrap_or(false);
        return Ok((subscribed, Some(new_access), Some(new_refresh)));
    }

    if !resp.status().is_success() {
        return Err(format!("Subscription check failed: {}", resp.status()));
    }

    let sub: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid response: {}", e))?;

    let subscribed = sub["subscribed"].as_bool().unwrap_or(false);
    Ok((subscribed, None, None))
}

/// Inputs for `connect_loop` grouped together to keep argument counts manageable.
pub struct ConnectLoopParams {
    pub ws_url: String,
    pub device_token: String,
    pub server_url: String,
    pub relay_sub_required: Arc<Mutex<bool>>,
    pub jobs_config: Arc<Mutex<JobsConfig>>,
    pub ctx: crate::job_context::JobContext,
    pub pty_manager: SharedPtyManager,
    pub event_sink: Arc<dyn crate::events::EventSink>,
}

/// Start the relay connection loop. Runs forever with reconnection.
pub async fn connect_loop(params: ConnectLoopParams) {
    let ConnectLoopParams {
        ws_url,
        device_token,
        server_url,
        relay_sub_required,
        jobs_config,
        ctx,
        pty_manager,
        event_sink,
    } = params;
    let relay = ctx.relay.clone();
    let secrets = ctx.secrets.clone();
    let job_status = ctx.job_status.clone();
    let auto_yes_panes = ctx.auto_yes_panes.clone();
    let mut backoff = Duration::from_secs(1);
    let max_backoff = Duration::from_secs(60);

    loop {
        if !ctx
            .settings
            .lock()
            .relay
            .as_ref()
            .is_some_and(|relay| relay.enabled)
        {
            return;
        }
        match precheck_subscription(&secrets, &server_url, &relay_sub_required).await {
            SubscriptionResult::Ok => {}
            SubscriptionResult::Unsubscribed => {
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(max_backoff);
                continue;
            }
        }

        log::info!("Relay: connecting to {}", ws_url);
        let full_ws_url = format!("{}?device_token={}", ws_url, device_token);
        let outcome = attempt_session(
            &full_ws_url,
            &relay_sub_required,
            &relay,
            &auto_yes_panes,
            &jobs_config,
            &job_status,
            &ctx,
            &pty_manager,
            event_sink.as_ref(),
            &mut backoff,
        )
        .await;
        if matches!(outcome, SessionOutcome::Done) {
            return;
        }

        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(max_backoff);
    }
}

enum SubscriptionResult {
    Ok,
    Unsubscribed,
}

async fn precheck_subscription(
    secrets: &Arc<Mutex<crate::secrets::SecretsManager>>,
    server_url: &str,
    relay_sub_required: &Arc<Mutex<bool>>,
) -> SubscriptionResult {
    let (access_token, refresh_token_val) = {
        let mut s = secrets.lock();
        s.reload_keys(&["relay_access_token", "relay_refresh_token"]);
        (
            s.get("relay_access_token").cloned().unwrap_or_default(),
            s.get("relay_refresh_token").cloned().unwrap_or_default(),
        )
    };
    if access_token.is_empty() {
        return SubscriptionResult::Ok;
    }
    match check_subscription_http(server_url, &access_token, &refresh_token_val).await {
        Ok((subscribed, new_access, new_refresh)) => {
            if let (Some(at), Some(rt)) = (new_access, new_refresh) {
                let mut s = secrets.lock();
                s.reload_keys(&["relay_access_token", "relay_refresh_token"]);
                if s.get("relay_access_token") == Some(&access_token)
                    && s.get("relay_refresh_token") == Some(&refresh_token_val)
                {
                    let _ = s.set("relay_access_token", &at);
                    let _ = s.set("relay_refresh_token", &rt);
                }
            }
            if !subscribed {
                log::info!("Relay: subscription required, not connecting");
                *relay_sub_required.lock() = true;
                return SubscriptionResult::Unsubscribed;
            }
            *relay_sub_required.lock() = false;
            SubscriptionResult::Ok
        }
        Err(e) => {
            log::warn!(
                "Relay: subscription check failed: {}, proceeding with WS",
                e
            );
            SubscriptionResult::Ok
        }
    }
}

enum SessionOutcome {
    Done,
    Retry,
}

#[allow(clippy::too_many_arguments)]
async fn attempt_session(
    full_ws_url: &str,
    relay_sub_required: &Arc<Mutex<bool>>,
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    auto_yes_panes: &Arc<Mutex<std::collections::HashSet<String>>>,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<std::collections::HashMap<String, JobStatus>>>,
    ctx: &crate::job_context::JobContext,
    pty_manager: &SharedPtyManager,
    event_sink: &dyn crate::events::EventSink,
    backoff: &mut Duration,
) -> SessionOutcome {
    match tokio::time::timeout(
        RELAY_CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async(full_ws_url),
    )
    .await
    {
        Ok(Ok((ws_stream, _))) => {
            log::info!("Relay: connected");
            *backoff = Duration::from_secs(1);
            *relay_sub_required.lock() = false;

            let (ws_sink, ws_stream) = ws_stream.split();
            let (tx, rx) = mpsc::channel::<String>(512);
            // Queue overflow must retire only this socket. Intentional
            // disconnects also cancel the parent and stop the reconnect loop.
            let shutdown = tokio_util::sync::CancellationToken::new();
            let cancel = shutdown.child_token();
            let handle = RelayHandle::new(tx.clone(), cancel.clone(), shutdown.clone());

            push_full_state(&handle, jobs_config, job_status);
            let processes = crate::process_snapshot::detect_processes_snapshot(
                jobs_config,
                &ctx.job_status,
                pty_manager,
            )
            .await;
            handle.send_processes(processes);
            let pane_ids: Vec<String> = auto_yes_panes.lock().iter().cloned().collect();
            handle.send_message(&DesktopMessage::AutoYesPanes { pane_ids });
            if !install_relay_handle(ctx, handle) {
                return SessionOutcome::Done;
            }

            run_session(
                SessionChannels {
                    ws_sink,
                    ws_stream,
                    rx,
                    tx,
                    cancel: cancel.clone(),
                },
                jobs_config,
                ctx,
                pty_manager,
                event_sink,
            )
            .await;

            {
                let mut guard = relay.lock();
                *guard = None;
            }

            if shutdown.is_cancelled() {
                log::info!("Relay: disconnected by user");
                return SessionOutcome::Done;
            }
            log::info!("Relay: connection lost, reconnecting in {:?}", backoff);
            SessionOutcome::Retry
        }
        Ok(Err(e)) => {
            let err_str = e.to_string();
            log::error!("Relay: connect failed: {}", err_str);
            if err_str.contains("403") {
                log::info!("Relay: subscription required (403 from server)");
                *relay_sub_required.lock() = true;
                return SessionOutcome::Retry;
            }
            SessionOutcome::Retry
        }
        Err(_) => {
            log::warn!(
                "Relay: connection attempt timed out after {:?}",
                RELAY_CONNECT_TIMEOUT
            );
            SessionOutcome::Retry
        }
    }
}

// A sign-out may arrive while the WebSocket handshake is pending.
fn install_relay_handle(ctx: &crate::job_context::JobContext, handle: RelayHandle) -> bool {
    let settings = ctx.settings.lock();
    if !settings.relay.as_ref().is_some_and(|relay| relay.enabled) {
        return false;
    }
    *ctx.relay.lock() = Some(handle);
    true
}

struct SessionChannels<S, R> {
    ws_sink: S,
    ws_stream: R,
    rx: mpsc::Receiver<String>,
    tx: mpsc::Sender<String>,
    cancel: tokio_util::sync::CancellationToken,
}

async fn run_session<S, R>(
    channels: SessionChannels<S, R>,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &crate::job_context::JobContext,
    pty_manager: &SharedPtyManager,
    event_sink: &dyn crate::events::EventSink,
) where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    R: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let SessionChannels {
        mut ws_sink,
        mut ws_stream,
        mut rx,
        tx,
        cancel,
    } = channels;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
    let mut last_pong = tokio::time::Instant::now();
    let pong_timeout = Duration::from_secs(90); // 3 missed pings
    let mut requests = futures_util::stream::FuturesUnordered::new();

    loop {
        tokio::select! {
            Some(msg) = rx.recv() => {
                if !send_ws_message(&mut ws_sink, Message::Text(msg.into())).await {
                    break;
                }
            }
            Some(msg) = ws_stream.next() => {
                match msg {
                    Ok(Message::Text(text)) => {
                        if requests.len() >= 64 {
                            reject_busy_request(&text, &tx, &cancel);
                            continue;
                        }
                        requests.push(async move {
                            handler::handle_incoming(&text, jobs_config, ctx, pty_manager, event_sink).await
                        });
                    }
                    Ok(Message::Ping(data)) => {
                        if !send_ws_message(&mut ws_sink, Message::Pong(data)).await {
                            break;
                        }
                    }
                    Ok(Message::Pong(_)) => {
                        last_pong = tokio::time::Instant::now();
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    _ => {}
                }
            }
            Some(response) = requests.next(), if !requests.is_empty() => {
                if let Some(json) = response { if tx.try_send(json).is_err(){cancel.cancel();} }
            }
            _ = heartbeat.tick() => {
                if last_pong.elapsed() > pong_timeout {
                    log::warn!("Relay: no pong received in {:?}, reconnecting", last_pong.elapsed());
                    break;
                }
                if !send_ws_message(&mut ws_sink, Message::Ping(vec![].into())).await {
                    break;
                }
            }
            _ = cancel.cancelled() => break,
        }
    }
}

async fn send_ws_message<S>(ws_sink: &mut S, message: Message) -> bool
where
    S: SinkExt<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match tokio::time::timeout(RELAY_SEND_TIMEOUT, ws_sink.send(message)).await {
        Ok(Ok(())) => true,
        Ok(Err(error)) => {
            log::warn!("Relay: websocket send failed: {error}");
            false
        }
        Err(_) => {
            log::warn!(
                "Relay: websocket send timed out after {:?}, reconnecting",
                RELAY_SEND_TIMEOUT
            );
            false
        }
    }
}

fn job_to_remote(job: &Job) -> RemoteJob {
    // Compute effective work_dir: prefer explicit work_dir, then folder_path root
    let work_dir = job
        .work_dir
        .clone()
        .or_else(|| job.folder_path.as_ref().map(|fp| fp.to_string()));
    RemoteJob {
        name: job.name.clone(),
        job_type: match job.job_type {
            crate::config::jobs::JobType::Binary => "binary".to_string(),
            crate::config::jobs::JobType::Claude => "claude".to_string(),
            crate::config::jobs::JobType::Job => "job".to_string(),
        },
        enabled: job.enabled,
        cron: job.cron.clone(),
        cron_timezone: job.cron_timezone.clone(),
        schedule: job.schedule.clone(),
        run_once: job
            .run_once
            .as_ref()
            .map(|once| clawtab_protocol::RunOnceSchedule {
                at: once.at.to_rfc3339(),
                remove_after_start: once.remove_after_start,
            }),
        group: job.group.clone(),
        slug: job.slug.clone(),
        work_dir,
        tmux_session: job.tmux_session.clone(),
        terminal_backend: job.terminal_backend,
        aerospace_workspace: job.aerospace_workspace.clone(),
        notify_target: Some(
            match job.notify_target {
                crate::config::jobs::NotifyTarget::None => "none",
                crate::config::jobs::NotifyTarget::Telegram => "telegram",
                crate::config::jobs::NotifyTarget::App => "app",
            }
            .to_string(),
        ),
        kill_on_end: Some(job.kill_on_end),
        auto_yes: Some(job.auto_yes),
        max_history: Some(job.max_history),
        path: Some(job.path.clone()),
        params: job.params.clone(),
        agent_provider: job
            .agent_provider
            .map(|provider| provider.as_str().to_string()),
        agent_model: job.agent_model.clone(),
        agent_effort: job.agent_effort.clone(),
        added_at: job.added_at.clone(),
    }
}

fn status_to_remote(status: &JobStatus) -> RemoteJobStatus {
    match status {
        JobStatus::Idle => RemoteJobStatus::Idle,
        JobStatus::Running {
            run_id, started_at, ..
        } => RemoteJobStatus::Running {
            run_id: run_id.clone(),
            started_at: started_at.clone(),
        },
        JobStatus::Success { last_run } => RemoteJobStatus::Success {
            last_run: last_run.clone(),
        },
        JobStatus::Failed {
            last_run,
            exit_code,
        } => RemoteJobStatus::Failed {
            last_run: last_run.clone(),
            exit_code: *exit_code,
        },
        JobStatus::Paused => RemoteJobStatus::Paused,
    }
}

fn reject_busy_request(
    text: &str,
    tx: &mpsc::Sender<String>,
    cancel: &tokio_util::sync::CancellationToken,
) {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        let response=serde_json::json!({"type":"error","id":value["id"],"message":"Host is busy; retry with the same operation ID"}).to_string();
        if tx.try_send(response).is_err() {
            cancel.cancel();
        }
    }
}
