use crate::agent_session::{ProcessProvider, ProcessSnapshot};
use crate::events::EventSink;
use crate::ipc::AgentActivity;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

mod hermes;
mod recovery;

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

const EVENT_VERSION: u8 = 1;
const MAX_EVENT_BYTES: u64 = 16 * 1024;
const MAX_BACKGROUND_IDS: usize = 32;
const OWNED_COMMAND_FRAGMENT: &str = ".config/clawtab/hooks/clawtab-hook";
const OPENCODE_SENTINEL: &str = "// clawtab-agent-hooks v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookAgentState {
    Idle,
    Working,
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookAttention {
    Permission,
    Question,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEventV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hermes_home: Option<String>,
    pub version: u8,
    pub provider: ProcessProvider,
    pub event: String,
    pub session_id: String,
    pub pane_id: Option<String>,
    pub process_id: Option<u32>,
    pub cwd: Option<String>,
    pub occurred_at_ms: u64,
    pub state: HookAgentState,
    pub attention: Option<HookAttention>,
    pub pending_tool: Option<String>,
    #[serde(default)]
    pub ended: bool,
    /// Work Claude left running at its last stop. It resumes by itself when
    /// this finishes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<String>,
    /// Background work already running at the user's last prompt, such as a dev
    /// server. The answer to that prompt does not wait for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_background: Vec<String>,
}

impl HookEventV1 {
    #[allow(clippy::too_many_lines)]
    pub fn from_provider_payload(
        provider: ProcessProvider,
        event: &str,
        payload: &Value,
        pane_id: Option<String>,
        process_id: Option<u32>,
    ) -> Option<Self> {
        if provider == ProcessProvider::Hermes {
            return hermes::event(event, payload);
        }
        if provider == ProcessProvider::Shell {
            return None;
        }
        let session_id = payload
            .get("session_id")
            .or_else(|| payload.get("conversationId"))
            .or_else(|| payload.get("sessionID"))
            .and_then(Value::as_str)?
            .trim();
        if session_id.is_empty() || session_id.len() > 256 {
            return None;
        }
        // Claude also reports a session start after compacting, usually mid-turn.
        // Compacting does not start or end a turn, so the state stays as it was.
        if event == "session_start"
            && payload.get("source").and_then(Value::as_str) == Some("compact")
        {
            return None;
        }
        // Claude submits a prompt to itself when background work reports back.
        let event = if event == "user_prompt_submit" && is_background_report(payload) {
            "background_resume"
        } else {
            event
        };
        let notification_type = payload
            .get("notification_type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let (state, attention, ended) = match event {
            "session_start" => (HookAgentState::Idle, None, false),
            "user_prompt_submit" | "background_resume" | "post_question" | "pre_invocation" => {
                (HookAgentState::Working, None, false)
            }
            "permission_request" => (
                HookAgentState::Waiting,
                Some(HookAttention::Permission),
                false,
            ),
            "ask_user_question" => (
                HookAgentState::Waiting,
                Some(HookAttention::Question),
                false,
            ),
            "notification" if notification_type == "permission_prompt" => (
                HookAgentState::Waiting,
                Some(HookAttention::Permission),
                false,
            ),
            "notification" if notification_type == "elicitation_dialog" => (
                HookAgentState::Waiting,
                Some(HookAttention::Question),
                false,
            ),
            "notification" | "stop" => (HookAgentState::Idle, None, false),
            "session_end" => (HookAgentState::Idle, None, true),
            _ => return None,
        };
        let pending_tool = payload
            .get("tool_name")
            .and_then(Value::as_str)
            .filter(|value| value.len() <= 80)
            .map(str::to_string);
        let cwd = payload
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|value| value.len() <= 2048)
            .map(str::to_string);
        Some(Self {
            status_url: None,
            hermes_home: None,
            version: EVENT_VERSION,
            provider,
            event: event.to_string(),
            session_id: session_id.to_string(),
            pane_id: pane_id.filter(|value| valid_pane_id(value)),
            process_id,
            cwd,
            occurred_at_ms: now_ms(),
            state,
            attention,
            pending_tool,
            ended,
            background: if event == "stop" {
                background_work(payload)
            } else {
                Vec::new()
            },
            earlier_background: Vec::new(),
        })
    }

    fn carry_background(&mut self, previous: &HookEventV1) {
        self.earlier_background = if self.event == "user_prompt_submit" {
            previous.background.clone()
        } else {
            previous.earlier_background.clone()
        };
        if self.event != "stop" {
            self.background = previous.background.clone();
        }
    }

    /// Claude has stopped but resumes by itself. Its idle notification follows a
    /// minute after the stop and does not change that.
    fn waiting_on_background(&self) -> bool {
        self.state == HookAgentState::Idle
            && matches!(self.event.as_str(), "stop" | "notification")
            && self
                .background
                .iter()
                .any(|id| !self.earlier_background.contains(id))
    }

    fn valid(&self) -> bool {
        self.version == EVENT_VERSION
            && self.provider != ProcessProvider::Shell
            && (self.provider != ProcessProvider::Hermes
                || self
                    .hermes_home
                    .as_ref()
                    .is_some_and(|home| Path::new(home).is_absolute() && home.len() <= 4096))
            && !self.event.is_empty()
            && self.event.len() <= 80
            && !self.session_id.is_empty()
            && self.session_id.len() <= 256
            && self.pane_id.as_deref().is_none_or(valid_pane_id)
            && self.cwd.as_ref().is_none_or(|value| value.len() <= 2048)
            && self
                .status_url
                .as_ref()
                .is_none_or(|value| value.len() <= 2048)
            && self
                .pending_tool
                .as_ref()
                .is_none_or(|value| value.len() <= 80)
    }

    fn storage_key(&self) -> String {
        if self.provider == ProcessProvider::Hermes {
            hermes::session_key(
                self.hermes_home.as_deref().unwrap_or_default(),
                &self.session_id,
            )
        } else {
            session_key(self.provider, &self.session_id)
        }
    }
}

fn is_background_report(payload: &Value) -> bool {
    payload
        .get("prompt")
        .and_then(Value::as_str)
        .is_some_and(|prompt| {
            prompt.starts_with("<task-notification>")
                || prompt.starts_with("Another Claude session")
        })
}

/// IDs of running shells, subagents and monitors, plus one-shot wakeups. A
/// recurring schedule never finishes, so a turn does not wait for it.
fn background_work(payload: &Value) -> Vec<String> {
    let entries = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    entries("background_tasks")
        .chain(
            entries("session_crons")
                .filter(|cron| cron.get("recurring").and_then(Value::as_bool) == Some(false)),
        )
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .filter(|id| !id.is_empty() && id.len() <= 80)
        .take(MAX_BACKGROUND_IDS)
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookPaneState {
    pub event: String,
    pub session_id: String,
    pub state: HookAgentState,
    pub attention: Option<HookAttention>,
    pub updated_at_ms: u64,
    pub waiting_on_background: bool,
}

impl HookPaneState {
    pub fn last_action_at_ms(&self, provider: ProcessProvider) -> Option<u64> {
        match self.event.as_str() {
            "session_start" | "on_session_start" => None,
            "notification" if self.state == HookAgentState::Idle => None,
            // Codex also stops housekeeping turns; its transcript records work.
            "stop" if provider == ProcessProvider::Codex => None,
            _ => Some(self.updated_at_ms),
        }
    }
}

#[derive(Clone, Default)]
pub struct HookRuntime {
    sessions: Arc<Mutex<HashMap<String, HookEventV1>>>,
    // A shared Codex server inherits the pane it started in. Its hooks identify
    // the session correctly, but that inherited pane/PID does not identify the TUI.
    codex_panes: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    hermes_panes: Arc<Mutex<HashMap<String, String>>>,
    notify: Arc<Notify>,
}

impl HookRuntime {
    pub fn pane_state(&self, pane_id: &str, provider: ProcessProvider) -> Option<HookPaneState> {
        let hermes_session = self.hermes_panes.lock().get(pane_id).cloned();
        let codex_sessions = if provider == ProcessProvider::Codex {
            Some(
                self.codex_panes
                    .lock()
                    .get(pane_id)
                    .cloned()
                    .unwrap_or_default(),
            )
        } else {
            None
        };
        self.sessions
            .lock()
            .values()
            .filter(|event| {
                !event.ended
                    && event.provider == provider
                    && (provider != ProcessProvider::Hermes
                        || hermes_session.as_deref() == Some(event.storage_key().as_str()))
                    && codex_sessions.as_ref().map_or_else(
                        || {
                            provider == ProcessProvider::Hermes
                                || event.pane_id.as_deref() == Some(pane_id)
                        },
                        |ids| ids.contains(&event.session_id),
                    )
            })
            .max_by_key(|event| {
                let priority = match event.state {
                    HookAgentState::Waiting => 2,
                    HookAgentState::Working => 1,
                    HookAgentState::Idle => 0,
                };
                (priority, event.occurred_at_ms)
            })
            .map(|event| HookPaneState {
                event: event.event.clone(),
                session_id: event.session_id.clone(),
                state: event.state,
                attention: event.attention,
                updated_at_ms: event.occurred_at_ms,
                waiting_on_background: event.waiting_on_background(),
            })
    }

    pub fn all_bound_panes(&self) -> HashSet<String> {
        let mut panes: HashSet<String> = self
            .sessions
            .lock()
            .values()
            .filter(|event| !event.ended && event.provider != ProcessProvider::Codex)
            .filter_map(|event| event.pane_id.clone())
            .collect();
        panes.extend(
            self.codex_panes
                .lock()
                .iter()
                .filter(|(_, ids)| !ids.is_empty())
                .map(|(pane, _)| pane.clone()),
        );
        panes.extend(self.hermes_panes.lock().keys().cloned());
        panes
    }

    pub fn recent_attention(&self, age: Duration) -> bool {
        let cutoff = now_ms().saturating_sub(age.as_millis() as u64);
        self.sessions.lock().values().any(|event| {
            !event.ended && event.attention.is_some() && event.occurred_at_ms >= cutoff
        })
    }

    pub fn retain_live_panes(
        &self,
        live_panes: &HashSet<String>,
        codex_panes: &HashSet<String>,
        hermes_panes: &HashSet<String>,
    ) {
        self.hermes_panes
            .lock()
            .retain(|pane, _| hermes_panes.contains(pane));
        if live_panes.is_empty() {
            return;
        }
        self.codex_panes
            .lock()
            .retain(|pane, _| codex_panes.contains(pane));
        let removed: Vec<String> = {
            let mut sessions = self.sessions.lock();
            let removed = sessions
                .iter()
                .filter(|(_, event)| {
                    event.provider != ProcessProvider::Codex
                        && event
                            .pane_id
                            .as_ref()
                            .is_some_and(|pane_id| !live_panes.contains(pane_id))
                })
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            sessions.retain(|key, _| !removed.contains(key));
            removed
        };
        for key in removed {
            let _ = fs::remove_file(sessions_dir().join(format!("{}.json", key)));
        }
    }

    pub(crate) fn bind_process_to_pane(
        &self,
        pane_id: &str,
        pane_pid: &str,
        provider: ProcessProvider,
        snapshot: &ProcessSnapshot,
        title: &str,
        cwd: &str,
    ) -> Option<String> {
        if provider == ProcessProvider::Hermes {
            let identity =
                crate::agent_session::hermes::identity_for_pane(pane_pid, Some(snapshot));
            let mut panes = self.hermes_panes.lock();
            if let Some(identity) = identity {
                panes.insert(
                    pane_id.to_string(),
                    hermes::session_key(&identity.home.to_string_lossy(), &identity.session_id),
                );
            } else {
                panes.remove(pane_id);
            }
            return None;
        }
        if provider == ProcessProvider::Codex {
            let ids = match crate::agent_session::codex_thread_id_for_observed_title(
                pane_pid, snapshot, title, cwd,
            ) {
                Some(id) => HashSet::from([id]),
                None => {
                    let candidate_pids = snapshot.process_tree_pids(pane_pid);
                    self.sessions
                        .lock()
                        .values()
                        .filter(|event| event.provider == provider && !event.ended)
                        .filter(|event| {
                            event.process_id.is_some_and(|pid| {
                                let pid = pid.to_string();
                                candidate_pids.contains(&pid)
                                    && snapshot
                                        .command_for_pid(&pid)
                                        .is_some_and(|command| !command.contains("app-server"))
                            })
                        })
                        .map(|event| event.session_id.clone())
                        .collect()
                }
            };
            let thread_id = ids.iter().next().filter(|_| ids.len() == 1).cloned();
            self.codex_panes.lock().insert(pane_id.to_string(), ids);
            return thread_id;
        }
        let candidate_pids = snapshot.process_tree_pids(pane_pid);
        let (changed, removed): (Vec<HookEventV1>, Vec<String>) = {
            let mut sessions = self.sessions.lock();
            let removed = stale_process_session_keys(&sessions, pane_id, provider, &candidate_pids);
            for key in &removed {
                sessions.remove(key);
            }
            let changed = sessions
                .values_mut()
                .filter(|event| {
                    event.provider == provider
                        && event.pane_id.is_none()
                        && event
                            .process_id
                            .is_some_and(|pid| candidate_pids.contains(&pid.to_string()))
                })
                .map(|event| {
                    event.pane_id = Some(pane_id.to_string());
                    event.clone()
                })
                .collect();
            (changed, removed)
        };
        for key in removed {
            let _ = fs::remove_file(sessions_dir().join(format!("{}.json", key)));
        }
        for event in changed {
            let _ = persist_session_event(&event);
        }
        None
    }

    pub async fn notified(&self) {
        self.notify.notified().await;
    }

    pub fn wake_question_detection(&self) {
        // Keep a permit when the detector is already scanning, so a toggle
        // during that pass also gets processed before the next polling delay.
        self.notify.notify_one();
    }

    fn event_panes(&self, event: &HookEventV1) -> Vec<String> {
        if event.provider == ProcessProvider::Hermes {
            let key = event.storage_key();
            return self
                .hermes_panes
                .lock()
                .iter()
                .filter(|(_, session)| **session == key)
                .map(|(pane, _)| pane.clone())
                .collect();
        }
        if event.provider == ProcessProvider::Codex {
            return self
                .codex_panes
                .lock()
                .iter()
                .filter(|(_, ids)| ids.contains(&event.session_id))
                .map(|(pane, _)| pane.clone())
                .collect();
        }
        event.pane_id.iter().cloned().collect()
    }

    fn apply(&self, event: HookEventV1) -> bool {
        let key = event.storage_key();
        let mut sessions = self.sessions.lock();
        if sessions
            .get(&key)
            .is_some_and(|previous| previous.occurred_at_ms > event.occurred_at_ms)
        {
            return false;
        }
        if event.ended {
            sessions.remove(&key);
        } else {
            sessions.insert(key, event);
        }
        drop(sessions);
        self.wake_question_detection();
        true
    }
}

fn reconcile_completed_turn(
    current: &mut HookEventV1,
    observed: &HookEventV1,
    completed_at: u64,
) -> bool {
    if current != observed || current.ended || completed_at <= current.occurred_at_ms {
        return false;
    }
    current.event = "reconciled_idle".to_string();
    current.state = HookAgentState::Idle;
    current.attention = None;
    current.pending_tool = None;
    current.occurred_at_ms = completed_at;
    true
}

fn stale_process_session_keys(
    sessions: &HashMap<String, HookEventV1>,
    pane_id: &str,
    provider: ProcessProvider,
    live_process_ids: &HashSet<String>,
) -> Vec<String> {
    sessions
        .iter()
        .filter(|(_, event)| {
            event.provider == provider
                && event.pane_id.as_deref() == Some(pane_id)
                && event
                    .process_id
                    .is_some_and(|process_id| !live_process_ids.contains(&process_id.to_string()))
        })
        .map(|(key, _)| key.clone())
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentIntegrationStatus {
    pub provider: ProcessProvider,
    pub detected: bool,
    pub configured: bool,
    pub active: bool,
    pub needs_repair: bool,
    pub needs_restart: bool,
    pub capabilities: Vec<String>,
    pub detail: String,
}

pub fn integration_statuses() -> Vec<AgentIntegrationStatus> {
    supported_providers()
        .into_iter()
        .map(|provider| {
            let detected = crate::tools::which(provider.binary_name()).is_some();
            let configured = provider_configured(provider);
            let helper_present = helper_path().is_file();
            let active = provider_has_active_marker(provider);
            let needs_repair = configured
                && (!provider_configuration_complete(provider)
                    || (provider != ProcessProvider::Opencode && !helper_present)
                    || (provider == ProcessProvider::Codex && codex_hooks_disabled()));
            let detail = if active {
                "Hook events received".to_string()
            } else if needs_repair {
                "Hook helper is missing or outdated".to_string()
            } else if configured {
                if provider == ProcessProvider::Codex {
                    "Enabled in Codex, but no events received; approve it in /hooks, then fully relaunch Codex"
                        .to_string()
                } else if provider == ProcessProvider::Hermes {
                    format!("Configured for {}; restart that Hermes gateway and open a session", crate::agent_session::hermes::integration_home().display())
                } else {
                    "Configured; restart running agent sessions".to_string()
                }
            } else if detected {
                "Available for setup".to_string()
            } else {
                "Agent binary not detected".to_string()
            };
            AgentIntegrationStatus {
                provider,
                detected,
                configured,
                active,
                needs_repair,
                needs_restart: configured && !active,
                capabilities: provider_capabilities(provider),
                detail,
            }
        })
        .collect()
}

pub fn install_provider(
    provider: ProcessProvider,
    helper_source: Option<&Path>,
) -> Result<(), String> {
    if !supported_providers().contains(&provider) {
        return Err("This provider does not support hooks".to_string());
    }
    if provider != ProcessProvider::Opencode {
        install_helper(helper_source)?;
    }
    match provider {
        ProcessProvider::Claude => install_claude(),
        ProcessProvider::Codex => install_codex(),
        ProcessProvider::Opencode => install_opencode(),
        ProcessProvider::Antigravity => install_antigravity(),
        ProcessProvider::Hermes => {
            hermes::install(&crate::agent_session::hermes::integration_home())
        }
        ProcessProvider::Shell => unreachable!(),
    }
}

pub fn remove_provider(provider: ProcessProvider) -> Result<(), String> {
    match provider {
        ProcessProvider::Claude => remove_json_hooks(&claude_settings_path()),
        ProcessProvider::Codex => remove_json_hooks(&codex_hooks_path()),
        ProcessProvider::Opencode => remove_opencode(),
        ProcessProvider::Antigravity => remove_antigravity(),
        ProcessProvider::Hermes => {
            hermes::remove(&crate::agent_session::hermes::integration_home())
        }
        ProcessProvider::Shell => Err("Shell does not support hooks".to_string()),
    }
}

pub fn write_event(event: &HookEventV1) -> Result<(), String> {
    if !event.valid() {
        return Err("invalid hook event".to_string());
    }
    if let Some(id) = event
        .pane_id
        .as_deref()
        .filter(|id| crate::managed::is_managed(id))
    {
        let _ = crate::managed::request(
            id,
            crate::managed::Request::Metadata {
                values: Default::default(),
                conversation_id: Some(event.session_id.clone()),
            },
        );
    }
    let dir = inbox_dir();
    create_private_dir(&dir)?;
    let file_name = format!("{}-{}.json", event.occurred_at_ms, uuid::Uuid::new_v4());
    atomic_write_json(&dir.join(file_name), event)
}

pub async fn run_event_watcher(
    runtime: HookRuntime,
    agent_activity: Arc<Mutex<Vec<AgentActivity>>>,
    auto_yes_panes: Arc<Mutex<HashSet<String>>>,
    event_sink: Arc<dyn EventSink>,
) {
    use notify::{RecursiveMode, Watcher};
    let inbox = inbox_dir();
    let sessions = sessions_dir();
    if let Err(error) = create_private_dir(&inbox).and_then(|_| create_private_dir(&sessions)) {
        log::warn!(
            "[agent-hooks] failed to prepare event directories: {}",
            error
        );
        return;
    }
    // One pending wakeup is enough: each pass drains the entire inbox.
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut watcher = match inbox_watcher(tx) {
        Ok(watcher) => watcher,
        Err(error) => {
            log::warn!("[agent-hooks] failed to create watcher: {}", error);
            return;
        }
    };
    if let Err(error) = watcher.watch(&inbox, RecursiveMode::NonRecursive) {
        log::warn!("[agent-hooks] failed to watch inbox: {}", error);
        return;
    }
    // Register first so events written during startup cannot be missed.
    replay_session_markers(&runtime);
    tokio::spawn(recovery::run(runtime.clone()));
    process_inbox(
        &runtime,
        &agent_activity,
        &auto_yes_panes,
        event_sink.as_ref(),
    );
    loop {
        tokio::select! {
            event = rx.recv() => { if event.is_none() { return; } }
            () = tokio::time::sleep(Duration::from_secs(600)) => {}
        }
        process_inbox(
            &runtime,
            &agent_activity,
            &auto_yes_panes,
            event_sink.as_ref(),
        );
    }
}

fn inbox_watcher(tx: tokio::sync::mpsc::Sender<()>) -> notify::Result<notify::RecommendedWatcher> {
    use notify::{EventKind, RecommendedWatcher, Watcher};
    RecommendedWatcher::new(
        move |result: notify::Result<notify::Event>| {
            if let Ok(event) = result {
                // Linux reports opening/reading the directory as access events.
                // Waking on those would make process_inbox trigger itself forever.
                // Removing consumed events also requires no further scan.
                if matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_)) {
                    let _ = tx.try_send(());
                }
            }
        },
        notify::Config::default(),
    )
}

fn process_inbox(
    runtime: &HookRuntime,
    agent_activity: &Arc<Mutex<Vec<AgentActivity>>>,
    auto_yes_panes: &Arc<Mutex<HashSet<String>>>,
    event_sink: &dyn EventSink,
) {
    let Ok(entries) = fs::read_dir(inbox_dir()) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    paths.sort();
    for path in paths {
        let event = read_event_file(&path);
        let Some(event) = event else {
            let _ = fs::remove_file(&path);
            continue;
        };
        match consume_event(runtime, &event, &path, persist_session_event) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) => {
                log::warn!("[agent-hooks] could not persist event: {}", error);
                continue;
            }
        }
        runtime.wake_question_detection();
        for pane_id in runtime.event_panes(&event) {
            let mut activity = agent_activity.lock().clone();
            let (last_action_at_ms, last_input_at_ms) = activity
                .iter()
                .find(|item| item.pane_id == pane_id)
                .map(|item| (item.last_action_at_ms, item.last_input_at_ms))
                .unwrap_or_default();
            let size_warning = activity
                .iter()
                .find(|item| item.pane_id == pane_id)
                .and_then(|item| item.alert.as_deref())
                .and_then(|alert| {
                    alert
                        .lines()
                        .find(|line| line.starts_with("Codex session file is "))
                })
                .map(str::to_string);
            activity.retain(|item| item.pane_id != pane_id);
            if let Some(state) = runtime.pane_state(&pane_id, event.provider) {
                let auto_yes = auto_yes_panes.lock().contains(&pane_id);
                let mut item = activity_from_hook_state(
                    &pane_id,
                    event.provider,
                    &state,
                    auto_yes,
                    last_action_at_ms,
                );
                item.alert = size_warning;
                // The detector woken above reads new input from the session.
                item.last_input_at_ms = last_input_at_ms;
                activity.push(item);
            }
            activity.sort_by(|left, right| left.pane_id.cmp(&right.pane_id));
            *agent_activity.lock() = activity.clone();
            event_sink.emit_agent_activity_changed(activity);
        }
        log::debug!(
            "[agent-hooks] processed {} event for {}",
            event.event,
            event.provider.as_str()
        );
    }
}

fn consume_event(
    runtime: &HookRuntime,
    event: &HookEventV1,
    path: &Path,
    persist: impl FnOnce(&HookEventV1) -> Result<(), String>,
) -> Result<bool, String> {
    // Serialize durable writes with recovery so an older inbox record cannot
    // replace a newer marker between the timestamp check and the write.
    let mut sessions = runtime.sessions.lock();
    let key = event.storage_key();
    if sessions
        .get(&key)
        .is_some_and(|previous| previous.occurred_at_ms > event.occurred_at_ms)
    {
        let _ = fs::remove_file(path);
        return Ok(false);
    }
    let mut event = event.clone();
    if let Some(previous) = sessions.get(&key) {
        event.carry_background(previous);
    }
    persist(&event)?;
    if event.ended {
        sessions.remove(&key);
    } else {
        sessions.insert(key, event);
    }
    let _ = fs::remove_file(path);
    Ok(true)
}

fn activity_from_hook_state(
    pane_id: &str,
    provider: ProcessProvider,
    state: &HookPaneState,
    auto_yes: bool,
    previous_action_at_ms: Option<u64>,
) -> AgentActivity {
    AgentActivity {
        pane_id: pane_id.to_string(),
        last_action_at_ms: previous_action_at_ms.max(state.last_action_at_ms(provider)),
        last_input_at_ms: None,
        working: state.state == HookAgentState::Working && state.attention.is_none(),
        asking: !auto_yes && (state.state == HookAgentState::Waiting || state.attention.is_some()),
        background: state.waiting_on_background,
        alert: None,
    }
}

fn read_event_file(path: &Path) -> Option<HookEventV1> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_EVENT_BYTES {
        return None;
    }
    let event: HookEventV1 = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    event.valid().then_some(event)
}

fn replay_session_markers(runtime: &HookRuntime) {
    let Ok(entries) = fs::read_dir(sessions_dir()) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if let Some(event) = read_event_file(&path) {
            runtime.apply(event);
        }
    }
}

fn persist_session_event(event: &HookEventV1) -> Result<(), String> {
    let path = sessions_dir().join(format!("{}.json", event.storage_key()));
    if event.ended {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    } else {
        atomic_write_json(&path, event)
    }
}

fn supported_providers() -> [ProcessProvider; 5] {
    [
        ProcessProvider::Claude,
        ProcessProvider::Codex,
        ProcessProvider::Opencode,
        ProcessProvider::Antigravity,
        ProcessProvider::Hermes,
    ]
}

fn provider_capabilities(provider: ProcessProvider) -> Vec<String> {
    match provider {
        ProcessProvider::Claude
        | ProcessProvider::Codex
        | ProcessProvider::Opencode
        | ProcessProvider::Hermes => {
            vec!["lifecycle".to_string(), "attention".to_string()]
        }
        ProcessProvider::Antigravity => vec!["lifecycle".to_string()],
        ProcessProvider::Shell => Vec::new(),
    }
}

fn hooks_root() -> PathBuf {
    if let Some(root) = std::env::var_os("CLAWTAB_AGENT_HOOKS_DIR") {
        return PathBuf::from(root);
    }
    crate::config::config_dir()
        .unwrap_or_else(|| PathBuf::from(".clawtab"))
        .join("agent-hooks")
}

pub fn helper_path() -> PathBuf {
    crate::config::config_dir()
        .unwrap_or_else(|| PathBuf::from(".clawtab"))
        .join("hooks")
        .join(if cfg!(windows) {
            "clawtab-hook.exe"
        } else {
            "clawtab-hook"
        })
}

fn inbox_dir() -> PathBuf {
    hooks_root().join("inbox")
}

fn sessions_dir() -> PathBuf {
    hooks_root().join("sessions")
}

fn install_helper(source: Option<&Path>) -> Result<(), String> {
    let destination = helper_path();
    if let Some(parent) = destination.parent() {
        create_private_dir(parent)?;
    }
    if let Some(source) = source.filter(|path| path.is_file()) {
        fs::copy(source, &destination)
            .map_err(|error| format!("Failed to install hook helper: {}", error))?;
    } else if !destination.is_file() {
        return Err("The bundled clawtab-hook helper could not be found".to_string());
    }
    #[cfg(unix)]
    fs::set_permissions(&destination, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("Failed to set hook helper permissions: {}", error))?;
    Ok(())
}

/// The helper shipped beside the running daemon.
pub fn bundled_helper() -> Option<PathBuf> {
    let helper = std::env::current_exe()
        .ok()?
        .with_file_name(helper_path().file_name()?);
    helper.is_file().then_some(helper)
}

/// Provider settings point to a copy of the helper, which an upgrade leaves behind.
/// Returns whether an installed copy was replaced.
pub fn refresh_helper(source: &Path, installed: &Path) -> Result<bool, String> {
    if !installed.is_file() {
        return Ok(false);
    }
    let read = |path: &Path| {
        fs::read(path).map_err(|error| format!("Failed to read {}: {}", path.display(), error))
    };
    let bundled = read(source)?;
    if read(installed)? == bundled {
        return Ok(false);
    }
    // A rename keeps running helpers intact; macOS kills a signed binary that is
    // overwritten in place.
    atomic_write(installed, &bundled, 0o700)?;
    Ok(true)
}

fn install_claude() -> Result<(), String> {
    let path = claude_settings_path();
    let command = helper_command(ProcessProvider::Claude);
    let entries = [
        ("SessionStart", "", "session_start"),
        ("UserPromptSubmit", "", "user_prompt_submit"),
        ("PermissionRequest", "", "permission_request"),
        ("PreToolUse", "AskUserQuestion", "ask_user_question"),
        ("PostToolUse", "AskUserQuestion", "post_question"),
        (
            "Notification",
            "idle_prompt|permission_prompt|elicitation_dialog",
            "notification",
        ),
        ("Stop", "", "stop"),
        ("SessionEnd", "", "session_end"),
    ];
    install_json_hooks(&path, &command, &entries, false)
}

fn install_codex() -> Result<(), String> {
    let path = codex_hooks_path();
    let command = helper_command(ProcessProvider::Codex);
    install_json_hooks(
        &path,
        &command,
        &[
            ("SessionStart", "startup|resume|clear", "session_start"),
            ("UserPromptSubmit", "", "user_prompt_submit"),
            ("PermissionRequest", "", "permission_request"),
            ("Stop", "", "stop"),
        ],
        true,
    )?;
    enable_codex_hooks()
}

fn install_antigravity() -> Result<(), String> {
    let path = antigravity_hooks_path();
    let existed = path.exists();
    let mut root = read_json_object(&path)?;
    backup_once(&path, existed)?;
    let command = shell_quote_path(&helper_path());
    root.insert(
        "clawtab".to_string(),
        json!({
            "PreInvocation": [{"type": "command", "command": format!("{} antigravity pre_invocation", command)}],
            "Stop": [{"type": "command", "command": format!("{} antigravity stop", command)}]
        }),
    );
    atomic_write_json_value(&path, &Value::Object(root))
}

fn install_opencode() -> Result<(), String> {
    let path = opencode_plugin_path();
    if path.exists() {
        let current = fs::read_to_string(&path)
            .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?;
        if !current.contains(OPENCODE_SENTINEL) {
            return Err(format!(
                "Refused to overwrite unowned plugin {}",
                path.display()
            ));
        }
        backup_once(&path, true)?;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Failed to create {}: {}", parent.display(), error))?;
    }
    atomic_write(&path, opencode_plugin().as_bytes(), 0o600)?;
    let legacy = opencode_legacy_plugin_path();
    if legacy.exists()
        && fs::read_to_string(&legacy)
            .map(|value| value.contains(OPENCODE_SENTINEL))
            .unwrap_or(false)
    {
        fs::remove_file(legacy)
            .map_err(|error| format!("Failed to remove legacy plugin: {}", error))?;
    }
    Ok(())
}

fn install_json_hooks(
    path: &Path,
    command: &str,
    entries: &[(&str, &str, &str)],
    timeout_sec: bool,
) -> Result<(), String> {
    let existed = path.exists();
    let mut root = read_json_object(path)?;
    let hooks = root
        .entry("hooks".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            format!(
                "Refused to modify {}: hooks must be an object",
                path.display()
            )
        })?;
    for (slot, matcher, event) in entries {
        let groups = hooks
            .entry((*slot).to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| {
                format!(
                    "Refused to modify {}: {} must be an array",
                    path.display(),
                    slot
                )
            })?;
        remove_owned_groups(groups);
        let mut hook = json!({
            "type": "command",
            "command": format!("{} {}", command, event)
        });
        if timeout_sec {
            hook["timeoutSec"] = json!(1);
        }
        groups.push(json!({
            "matcher": matcher,
            "hooks": [hook]
        }));
    }
    backup_once(path, existed)?;
    atomic_write_json_value(path, &Value::Object(root))
}

fn remove_json_hooks(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json_object(path)?;
    let mut changed = false;
    if let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
            let before = groups.len();
            remove_owned_groups(groups);
            changed |= groups.len() != before;
        }
        hooks.retain(|_, value| !value.as_array().is_some_and(Vec::is_empty));
    }
    if !changed {
        return Ok(());
    }
    atomic_write_json_value(path, &Value::Object(root))
}

fn remove_owned_groups(groups: &mut Vec<Value>) {
    groups.retain(|group| {
        !group
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hooks| {
                hooks.iter().any(|hook| {
                    hook.get("command")
                        .and_then(Value::as_str)
                        .is_some_and(is_owned_command)
                })
            })
    });
}

fn remove_antigravity() -> Result<(), String> {
    let path = antigravity_hooks_path();
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json_object(&path)?;
    if root.remove("clawtab").is_none() {
        return Ok(());
    }
    atomic_write_json_value(&path, &Value::Object(root))
}

fn remove_opencode() -> Result<(), String> {
    for path in [opencode_plugin_path(), opencode_legacy_plugin_path()] {
        if !path.exists() {
            continue;
        }
        let contents = fs::read_to_string(&path)
            .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?;
        if contents.contains(OPENCODE_SENTINEL) {
            fs::remove_file(&path)
                .map_err(|error| format!("Failed to remove {}: {}", path.display(), error))?;
        }
    }
    Ok(())
}

fn provider_configured(provider: ProcessProvider) -> bool {
    match provider {
        ProcessProvider::Claude => json_hooks_configured(&claude_settings_path()),
        ProcessProvider::Codex => json_hooks_configured(&codex_hooks_path()),
        ProcessProvider::Opencode => [opencode_plugin_path(), opencode_legacy_plugin_path()]
            .into_iter()
            .any(|path| {
                fs::read_to_string(path)
                    .map(|value| value.contains(OPENCODE_SENTINEL))
                    .unwrap_or(false)
            }),
        ProcessProvider::Antigravity => read_json_object(&antigravity_hooks_path())
            .ok()
            .and_then(|root| root.get("clawtab").cloned())
            .is_some(),
        ProcessProvider::Hermes => {
            hermes::configured(&crate::agent_session::hermes::integration_home())
        }
        ProcessProvider::Shell => false,
    }
}

fn provider_configuration_complete(provider: ProcessProvider) -> bool {
    match provider {
        ProcessProvider::Claude => {
            let slots = owned_hook_slots(&claude_settings_path());
            [
                "SessionStart",
                "UserPromptSubmit",
                "PermissionRequest",
                "PreToolUse",
                "PostToolUse",
                "Notification",
                "Stop",
                "SessionEnd",
            ]
            .into_iter()
            .all(|slot| slots.contains(slot))
        }
        ProcessProvider::Codex => {
            let slots = owned_hook_slots(&codex_hooks_path());
            [
                "SessionStart",
                "UserPromptSubmit",
                "PermissionRequest",
                "Stop",
            ]
            .into_iter()
            .all(|slot| slots.contains(slot))
                && !codex_hooks_disabled()
        }
        ProcessProvider::Opencode => fs::read_to_string(opencode_plugin_path())
            .is_ok_and(|value| value.contains(OPENCODE_SENTINEL) && value.contains("status_url:")),
        ProcessProvider::Hermes => {
            hermes::complete(&crate::agent_session::hermes::integration_home())
        }
        ProcessProvider::Antigravity => read_json_object(&antigravity_hooks_path())
            .ok()
            .and_then(|root| root.get("clawtab").cloned())
            .is_some_and(|hook| {
                hook.get("PreInvocation")
                    .and_then(Value::as_array)
                    .is_some()
                    && hook.get("Stop").and_then(Value::as_array).is_some()
            }),
        ProcessProvider::Shell => false,
    }
}

fn json_hooks_configured(path: &Path) -> bool {
    !owned_hook_slots(path).is_empty()
}

fn owned_hook_slots(path: &Path) -> HashSet<String> {
    read_json_object(path)
        .ok()
        .and_then(|root| root.get("hooks").cloned())
        .and_then(|hooks| hooks.as_object().cloned())
        .map(|hooks| {
            hooks
                .into_iter()
                .filter_map(|(slot, groups)| {
                    groups
                        .as_array()
                        .is_some_and(|groups| {
                            groups.iter().any(|group| {
                                group
                                    .get("hooks")
                                    .and_then(Value::as_array)
                                    .is_some_and(|hooks| {
                                        hooks.iter().any(|hook| {
                                            hook.get("command")
                                                .and_then(Value::as_str)
                                                .is_some_and(is_owned_command)
                                        })
                                    })
                            })
                        })
                        .then_some(slot)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn provider_has_active_marker(provider: ProcessProvider) -> bool {
    let Ok(entries) = fs::read_dir(sessions_dir()) else {
        return false;
    };
    let hermes_home = (provider == ProcessProvider::Hermes).then(|| {
        let home = crate::agent_session::hermes::integration_home();
        home.canonicalize()
            .unwrap_or(home)
            .to_string_lossy()
            .into_owned()
    });
    entries
        .flatten()
        .filter_map(|entry| read_event_file(&entry.path()))
        .any(|event| {
            event.provider == provider
                && !event.ended
                && hermes_home
                    .as_ref()
                    .is_none_or(|home| event.hermes_home.as_ref() == Some(home))
        })
}

fn enable_codex_hooks() -> Result<(), String> {
    let path = codex_home().join("config.toml");
    let original = fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = original.lines().map(str::to_string).collect();
    if let Some(start) = lines.iter().position(|line| line.trim() == "[features]") {
        let end = lines
            .iter()
            .enumerate()
            .skip(start + 1)
            .find(|(_, line)| line.trim().starts_with('['))
            .map(|(index, _)| index)
            .unwrap_or(lines.len());
        let mut key_index = None;
        let mut duplicate_indices = Vec::new();
        for (index, line) in lines.iter().enumerate().take(end).skip(start + 1) {
            let trimmed = line.trim();
            if trimmed.starts_with("hooks =") || trimmed.starts_with("codex_hooks =") {
                if key_index.is_none() {
                    key_index = Some(index);
                } else {
                    duplicate_indices.push(index);
                }
            }
        }
        for index in duplicate_indices.into_iter().rev() {
            lines.remove(index);
        }
        if let Some(index) = key_index {
            lines[index] = "hooks = true".to_string();
        } else {
            lines.insert(end, "hooks = true".to_string());
        }
    } else {
        if !lines.is_empty() && !lines.last().is_some_and(String::is_empty) {
            lines.push(String::new());
        }
        lines.push("[features]".to_string());
        lines.push("hooks = true".to_string());
    }
    let contents = format!("{}\n", lines.join("\n"));
    backup_once(&path, path.exists())?;
    atomic_write(&path, contents.as_bytes(), 0o600)
}

fn codex_hooks_disabled() -> bool {
    let Ok(contents) = fs::read_to_string(codex_home().join("config.toml")) else {
        return false;
    };
    let mut in_features = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_features = trimmed == "[features]";
            continue;
        }
        if in_features && (trimmed == "hooks = false" || trimmed == "codex_hooks = false") {
            return true;
        }
    }
    false
}

fn helper_command(provider: ProcessProvider) -> String {
    format!("{} {}", shell_quote_path(&helper_path()), provider.as_str())
}

fn shell_quote_path(path: &Path) -> String {
    #[cfg(windows)]
    return format!("\"{}\"", path.to_string_lossy());
    #[cfg(unix)]
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

fn is_owned_command(command: &str) -> bool {
    command.contains(OWNED_COMMAND_FRAGMENT) || command.contains("clawtab-hook")
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>, String> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?;
    serde_json::from_str::<Value>(&contents)
        .map_err(|error| format!("Refused to modify malformed {}: {}", path.display(), error))?
        .as_object()
        .cloned()
        .ok_or_else(|| {
            format!(
                "Refused to modify {}: top level must be an object",
                path.display()
            )
        })
}

fn backup_once(path: &Path, existed: bool) -> Result<(), String> {
    if !existed {
        return Ok(());
    }
    let backup = PathBuf::from(format!("{}.clawtab-backup", path.display()));
    if !backup.exists() {
        fs::copy(path, backup)
            .map_err(|error| format!("Failed to back up {}: {}", path.display(), error))?;
    }
    Ok(())
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| format!("Failed to serialize hook event: {}", error))?;
    atomic_write(path, &bytes, 0o600)
}

fn atomic_write_json_value(path: &Path, value: &Value) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("Failed to serialize {}: {}", path.display(), error))?;
    bytes.push(b'\n');
    atomic_write(path, &bytes, 0o600)
}

fn atomic_write(path: &Path, contents: &[u8], _mode: u32) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Failed to create {}: {}", parent.display(), error))?;
    let temp = parent.join(format!(".clawtab-{}.tmp", uuid::Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    options.mode(_mode);
    let mut file = options
        .open(&temp)
        .map_err(|error| format!("Failed to create {}: {}", temp.display(), error))?;
    file.write_all(contents)
        .and_then(|_| file.sync_all())
        .map_err(|error| format!("Failed to write {}: {}", temp.display(), error))?;
    fs::rename(&temp, path)
        .map_err(|error| format!("Failed to replace {}: {}", path.display(), error))
}

fn create_private_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path)
        .map_err(|error| format!("Failed to create {}: {}", path.display(), error))?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("Failed to secure {}: {}", path.display(), error))?;
    Ok(())
}

fn claude_settings_path() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".claude")))
        .unwrap_or_else(|| PathBuf::from(".claude"))
        .join("settings.json")
}

fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))
        .unwrap_or_else(|| PathBuf::from(".codex"))
}

fn codex_hooks_path() -> PathBuf {
    codex_home().join("hooks.json")
}

fn antigravity_hooks_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".gemini/config/hooks.json")
}

fn opencode_config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"))
        .join("opencode")
}

fn opencode_plugin_path() -> PathBuf {
    opencode_config_dir().join("plugins/clawtab.js")
}

fn opencode_legacy_plugin_path() -> PathBuf {
    opencode_config_dir().join("plugin/clawtab.js")
}

fn valid_pane_id(value: &str) -> bool {
    if crate::managed::is_managed(value) {
        return true;
    }
    value.strip_prefix('%').is_some_and(|rest| {
        !rest.is_empty() && rest.chars().all(|character| character.is_ascii_digit())
    })
}

fn session_key(provider: ProcessProvider, session_id: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    provider.hash(&mut hasher);
    session_id.hash(&mut hasher);
    format!("{}-{:016x}", provider.as_str(), hasher.finish())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn opencode_plugin() -> String {
    let inbox = inbox_dir()
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!(
        r#"{sentinel}
import {{ mkdir, rename, writeFile }} from "node:fs/promises"
import {{ randomUUID }} from "node:crypto"

const inbox = "{inbox}"

const emit = async (serverUrl, event, state, attention = null, ended = false) => {{
  const properties = event?.properties ?? {{}}
  const sessionId = properties.sessionID ?? properties.sessionId ?? properties.id
  if (!sessionId) return
  const paneId = /^managed:[0-9a-f-]{{36}}$/.test(process.env.CLAWTAB_SESSION_ID ?? "") ? process.env.CLAWTAB_SESSION_ID : (/^%\d+$/.test(process.env.TMUX_PANE ?? "") ? process.env.TMUX_PANE : null)
  const payload = {{
    version: 1,
    provider: "opencode",
    status_url: serverUrl?.origin ?? null,
    event: event.type,
    session_id: String(sessionId),
    pane_id: paneId,
    process_id: process.pid,
    cwd: typeof properties.directory === "string" ? properties.directory : null,
    occurred_at_ms: Date.now(),
    state,
    attention,
    pending_tool: null,
    ended,
  }}
  await mkdir(inbox, {{ recursive: true, mode: 0o700 }})
  const name = `${{Date.now()}}-${{randomUUID()}}.json`
  const temporary = `${{inbox}}/.${{name}}.tmp`
  await writeFile(temporary, JSON.stringify(payload), {{ mode: 0o600 }})
  await rename(temporary, `${{inbox}}/${{name}}`)
}}

export const ClawTab = async ({{ serverUrl }}) => ({{
  event: async ({{ event }}) => {{
    try {{
      if (event.type === "session.created") await emit(serverUrl, event, "idle")
      else if (event.type === "session.deleted") await emit(serverUrl, event, "idle", null, true)
      else if (event.type === "session.idle") await emit(serverUrl, event, "idle")
      else if (event.type === "permission.asked") await emit(serverUrl, event, "waiting", "permission")
      else if (event.type === "permission.replied") await emit(serverUrl, event, "working")
      else if (event.type === "session.status") {{
        const status = event.properties?.status?.type ?? event.properties?.status
        await emit(serverUrl, event, status === "idle" ? "idle" : "working")
      }}
    }} catch {{
      // Hooks must never interfere with OpenCode.
    }}
  }},
}})
"#,
        sentinel = OPENCODE_SENTINEL,
        inbox = inbox
    )
}

#[cfg(test)]
mod tests {
    use super::{
        activity_from_hook_state, consume_event, install_json_hooks, reconcile_completed_turn,
        remove_json_hooks, stale_process_session_keys, HookAgentState, HookAttention, HookEventV1,
        HookPaneState, HookRuntime,
    };
    use crate::agent_session::ProcessProvider;
    use serde_json::{json, Value};
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;

    #[test]
    fn inbox_acknowledgement_follows_persistence_and_preserves_newer_state() {
        let runtime = HookRuntime::default();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("event.json");
        fs::write(&path, "queued").unwrap();
        let event = HookEventV1::from_provider_payload(
            ProcessProvider::Claude,
            "user_prompt_submit",
            &json!({"session_id": "one"}),
            Some("%1".into()),
            Some(1),
        )
        .unwrap();
        assert!(
            super::consume_event(&runtime, &event, &path, |_| Err("disk full".into())).is_err()
        );
        assert!(path.exists());
        assert!(runtime.pane_state("%1", ProcessProvider::Claude).is_none());
        assert!(super::consume_event(&runtime, &event, &path, |_| Ok(())).unwrap());
        assert!(!path.exists());
        assert_eq!(
            runtime
                .pane_state("%1", ProcessProvider::Claude)
                .unwrap()
                .state,
            HookAgentState::Working
        );
        let mut newer = event.clone();
        newer.occurred_at_ms += 10;
        newer.state = HookAgentState::Idle;
        runtime.apply(newer);
        fs::write(&path, "replayed after crash").unwrap();
        assert!(!super::consume_event(&runtime, &event, &path, |_| panic!(
            "older event must not be persisted"
        ))
        .unwrap());
        assert!(!path.exists());
        assert_eq!(
            runtime
                .pane_state("%1", ProcessProvider::Claude)
                .unwrap()
                .state,
            HookAgentState::Idle
        );
    }

    #[tokio::test]
    async fn question_detection_wakeup_survives_an_active_scan_and_coalesces() {
        use std::time::Duration;
        let runtime = HookRuntime::default();
        runtime.wake_question_detection();
        runtime.clone().wake_question_detection();
        tokio::time::timeout(Duration::from_millis(100), runtime.notified())
            .await
            .expect("a toggle during scanning must wake the next detector wait");
        assert!(
            tokio::time::timeout(Duration::from_millis(10), runtime.notified())
                .await
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn inbox_reads_and_removals_do_not_wake_watcher() {
        use notify::{RecursiveMode, Watcher};
        use std::time::Duration;
        use tokio::time::timeout;

        let dir = tempfile::tempdir().expect("inbox directory");
        let event_path = dir.path().join("event.json");
        fs::write(&event_path, "{}").expect("existing event");
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut watcher = super::inbox_watcher(tx).expect("inbox watcher");
        watcher
            .watch(dir.path(), RecursiveMode::NonRecursive)
            .expect("watch inbox");

        let entries: Vec<_> = fs::read_dir(dir.path()).expect("scan inbox").collect();
        assert_eq!(entries.len(), 1);
        fs::read(&event_path).expect("read event");
        fs::remove_file(&event_path).expect("consume event");
        assert!(timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn atomic_hook_writes_wake_watcher_and_coalesce() {
        use notify::{RecursiveMode, Watcher};
        use std::time::Duration;
        use tokio::time::{sleep, timeout};

        let dir = tempfile::tempdir().expect("inbox directory");
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut watcher = super::inbox_watcher(tx).expect("inbox watcher");
        watcher
            .watch(dir.path(), RecursiveMode::NonRecursive)
            .expect("watch inbox");
        for index in 0..20 {
            super::atomic_write_json(&dir.path().join(format!("{index}.json")), &json!({}))
                .expect("atomic hook event");
        }
        // Let the OS deliver the burst without draining the single pending wakeup.
        sleep(Duration::from_millis(100)).await;
        assert_eq!(rx.len(), 1);
        assert_eq!(
            timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("write notification"),
            Some(())
        );
        assert_eq!(fs::read_dir(dir.path()).expect("scan inbox").count(), 20);
        assert!(timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err());
    }

    #[test]
    fn completed_codex_turn_clears_stale_permission_and_preserves_newer_hooks() {
        let mut waiting = HookEventV1::from_provider_payload(
            ProcessProvider::Codex,
            "permission_request",
            &json!({"session_id": "interrupted", "tool_name": "exec_command"}),
            Some("%119".to_string()),
            Some(42),
        )
        .expect("permission event");
        waiting.occurred_at_ms = 1_000;
        let mut current = waiting.clone();
        assert!(reconcile_completed_turn(&mut current, &waiting, 2_000));
        assert_eq!(current.state, HookAgentState::Idle);
        assert_eq!(current.attention, None);
        assert_eq!(current.pending_tool, None);
        assert_eq!(current.occurred_at_ms, 2_000);

        let mut newer = waiting.clone();
        newer.occurred_at_ms = 3_000;
        newer.state = HookAgentState::Working;
        assert!(!reconcile_completed_turn(&mut newer, &waiting, 2_000));
        assert_eq!(newer.state, HookAgentState::Working);
        assert!(!reconcile_completed_turn(
            &mut waiting.clone(),
            &waiting,
            1_000
        ));
    }

    #[test]
    fn normalizes_permission_without_persisting_tool_input() {
        let event = HookEventV1::from_provider_payload(
            ProcessProvider::Codex,
            "permission_request",
            &json!({
                "session_id": "session-1",
                "cwd": "/tmp/project",
                "tool_name": "Bash",
                "tool_input": {"command": "secret command"}
            }),
            Some("%7".to_string()),
            Some(42),
        )
        .expect("event");
        assert_eq!(event.state, HookAgentState::Waiting);
        assert_eq!(event.attention, Some(HookAttention::Permission));
        let serialized = serde_json::to_string(&event).expect("json");
        assert!(!serialized.contains("secret command"));
    }

    #[test]
    fn compacting_does_not_end_a_working_turn() {
        let start = |source: &str| {
            HookEventV1::from_provider_payload(
                ProcessProvider::Claude,
                "session_start",
                &json!({"session_id": "session", "source": source}),
                Some("%3".to_string()),
                Some(42),
            )
        };
        assert!(start("compact").is_none());
        for source in ["startup", "resume", "clear"] {
            assert_eq!(start(source).expect(source).state, HookAgentState::Idle);
        }
    }

    #[test]
    fn rejects_invalid_session_and_pane_values() {
        assert!(HookEventV1::from_provider_payload(
            ProcessProvider::Claude,
            "session_start",
            &json!({"session_id": ""}),
            None,
            None,
        )
        .is_none());
        let event = HookEventV1::from_provider_payload(
            ProcessProvider::Claude,
            "session_start",
            &json!({"session_id": "ok"}),
            Some("../../pane".to_string()),
            None,
        )
        .expect("event");
        assert!(event.pane_id.is_none());
    }

    #[test]
    fn hook_install_and_remove_preserve_unrelated_entries() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("settings.json");
        fs::write(
            &path,
            r#"{"theme":"dark","hooks":{"Stop":[{"hooks":[{"type":"command","command":"other-hook"}]}]}}"#,
        )
        .expect("fixture");
        install_json_hooks(
            &path,
            "'/tmp/.config/clawtab/hooks/clawtab-hook' codex",
            &[("Stop", "", "stop")],
            true,
        )
        .expect("install");
        install_json_hooks(
            &path,
            "'/tmp/.config/clawtab/hooks/clawtab-hook' codex",
            &[("Stop", "", "stop")],
            true,
        )
        .expect("repair");
        let installed = fs::read_to_string(&path).expect("installed");
        assert!(installed.contains("other-hook"));
        assert!(installed.contains("clawtab-hook"));
        assert_eq!(installed.matches("clawtab-hook").count(), 1);
        assert!(directory
            .path()
            .join("settings.json.clawtab-backup")
            .is_file());
        remove_json_hooks(&path).expect("remove");
        let removed = fs::read_to_string(path).expect("removed");
        assert!(removed.contains("other-hook"));
        assert!(!removed.contains("clawtab-hook"));
    }

    #[test]
    fn malformed_hook_config_is_refused() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("settings.json");
        fs::write(&path, "{bad json").expect("fixture");
        let error = install_json_hooks(
            &path,
            "'/tmp/.config/clawtab/hooks/clawtab-hook' claude",
            &[("Stop", "", "stop")],
            false,
        )
        .expect_err("malformed config must fail");
        assert!(error.contains("Refused to modify malformed"));
        assert_eq!(fs::read_to_string(path).expect("unchanged"), "{bad json");
    }

    #[test]
    fn pane_state_aggregates_waiting_above_working() {
        let runtime = HookRuntime::default();
        runtime.apply(HookEventV1 {
            status_url: None,
            hermes_home: None,
            version: 1,
            provider: ProcessProvider::Opencode,
            event: "session.status".to_string(),
            session_id: "working-session".to_string(),
            pane_id: Some("%9".to_string()),
            process_id: Some(1),
            cwd: None,
            occurred_at_ms: 10,
            state: HookAgentState::Working,
            attention: None,
            pending_tool: None,
            ended: false,
            background: Vec::new(),
            earlier_background: Vec::new(),
        });
        runtime.apply(HookEventV1 {
            status_url: None,
            hermes_home: None,
            version: 1,
            provider: ProcessProvider::Opencode,
            event: "permission.asked".to_string(),
            session_id: "waiting-session".to_string(),
            pane_id: Some("%9".to_string()),
            process_id: Some(1),
            cwd: None,
            occurred_at_ms: 11,
            state: HookAgentState::Waiting,
            attention: Some(HookAttention::Permission),
            pending_tool: None,
            ended: false,
            background: Vec::new(),
            earlier_background: Vec::new(),
        });
        let state = runtime
            .pane_state("%9", ProcessProvider::Opencode)
            .expect("pane state");
        assert_eq!(state.state, HookAgentState::Waiting);
        assert_eq!(state.attention, Some(HookAttention::Permission));
    }

    #[test]
    fn stale_process_state_does_not_override_current_idle_session() {
        let runtime = HookRuntime::default();
        runtime.codex_panes.lock().insert(
            "%9".to_string(),
            HashSet::from(["current-idle".to_string()]),
        );
        for (session_id, process_id, occurred_at_ms, state) in [
            ("old-working", 41, 10, HookAgentState::Working),
            ("current-idle", 42, 20, HookAgentState::Idle),
        ] {
            runtime.apply(HookEventV1 {
                status_url: None,
                hermes_home: None,
                version: 1,
                provider: ProcessProvider::Codex,
                event: "test".to_string(),
                session_id: session_id.to_string(),
                pane_id: Some("%9".to_string()),
                process_id: Some(process_id),
                cwd: None,
                occurred_at_ms,
                state,
                attention: None,
                pending_tool: None,
                ended: false,
                background: Vec::new(),
                earlier_background: Vec::new(),
            });
        }

        let live_process_ids = HashSet::from(["42".to_string()]);
        let stale_keys = stale_process_session_keys(
            &runtime.sessions.lock(),
            "%9",
            ProcessProvider::Codex,
            &live_process_ids,
        );
        {
            let mut sessions = runtime.sessions.lock();
            for key in stale_keys {
                sessions.remove(&key);
            }
        }

        let state = runtime
            .pane_state("%9", ProcessProvider::Codex)
            .expect("current pane state");
        assert_eq!(state.state, HookAgentState::Idle);
    }

    #[test]
    fn auto_yes_suppresses_waiting_hook_activity() {
        let activity = activity_from_hook_state(
            "%9",
            ProcessProvider::Codex,
            &HookPaneState {
                event: "permission_request".into(),
                session_id: "session".into(),
                state: HookAgentState::Waiting,
                attention: Some(HookAttention::Permission),
                updated_at_ms: 1700000000123,
                waiting_on_background: false,
            },
            true,
            None,
        );

        assert!(!activity.asking);
        assert_eq!(activity.last_action_at_ms, Some(1700000000123));
    }

    #[test]
    fn upgrades_replace_only_an_installed_outdated_helper() {
        let directory = tempfile::tempdir().unwrap();
        let bundled = directory.path().join("bundled");
        let installed = directory.path().join("installed");
        fs::write(&bundled, "new").unwrap();
        assert!(!super::refresh_helper(&bundled, &installed).unwrap());
        assert!(!installed.exists());
        fs::write(&installed, "old").unwrap();
        assert!(super::refresh_helper(&bundled, &installed).unwrap());
        assert_eq!(fs::read_to_string(&installed).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&installed).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert!(!super::refresh_helper(&bundled, &installed).unwrap());
    }

    #[test]
    fn stops_wait_for_new_background_work_but_not_for_an_earlier_dev_server() {
        let runtime = HookRuntime::default();
        let mut clock = 0;
        let mut send = |name: &str, mut payload: Value| {
            clock += 1;
            payload["session_id"] = "session".into();
            let mut event = HookEventV1::from_provider_payload(
                ProcessProvider::Claude,
                name,
                &payload,
                Some("%9".into()),
                Some(1),
            )
            .unwrap();
            event.occurred_at_ms = clock;
            assert!(consume_event(&runtime, &event, Path::new(""), |_| Ok(())).unwrap());
            runtime
                .pane_state("%9", ProcessProvider::Claude)
                .unwrap()
                .waiting_on_background
        };
        let tasks = |ids: &[&str]| {
            let tasks: Vec<Value> = ids
                .iter()
                .map(|id| json!({"id": id, "type": "shell", "status": "running"}))
                .collect();
            json!({"background_tasks": tasks, "session_crons": []})
        };
        let report = json!({"prompt": "<task-notification>\n<task-id>a</task-id>"});

        send("user_prompt_submit", json!({"prompt": "ship it"}));
        assert!(send("stop", tasks(&["a", "server"])));
        assert!(send(
            "notification",
            json!({"notification_type": "idle_prompt"})
        ));
        // One build reported back; the other work is still running.
        assert!(!send("user_prompt_submit", report.clone()));
        assert!(send("stop", tasks(&["server"])));
        // The answer to a new prompt does not wait for the older server.
        send("user_prompt_submit", json!({"prompt": "fix the title"}));
        assert!(!send("stop", tasks(&["server"])));
        send("user_prompt_submit", json!({"prompt": "build again"}));
        assert!(send("stop", tasks(&["server", "b"])));
        send("user_prompt_submit", report);
        assert!(!send("stop", tasks(&["server"])));

        let cron = |recurring: bool| json!({"background_tasks": [], "session_crons": [{"id": "c", "recurring": recurring}]});
        assert!(send("stop", cron(false)));
        assert!(!send("stop", cron(true)));
        // Older Claude versions and other providers do not send these fields.
        assert!(!send("stop", json!({})));
    }

    #[test]
    fn opening_sessions_and_idle_notifications_preserve_action_time() {
        for (provider, event) in [
            (ProcessProvider::Claude, "session_start"),
            (ProcessProvider::Codex, "session_start"),
            (ProcessProvider::Hermes, "on_session_start"),
            (ProcessProvider::Claude, "notification"),
            (ProcessProvider::Codex, "stop"),
        ] {
            let state = HookPaneState {
                event: event.into(),
                session_id: "session".into(),
                state: HookAgentState::Idle,
                attention: None,
                updated_at_ms: 1700000000123,
                waiting_on_background: false,
            };
            for previous in [None, Some(1700000000000)] {
                let activity = activity_from_hook_state("%9", provider, &state, false, previous);
                assert_eq!(activity.last_action_at_ms, previous);
                assert!(!activity.working);
                assert!(!activity.asking);
            }
        }

        let state = HookPaneState {
            event: "stop".into(),
            session_id: "session".into(),
            state: HookAgentState::Idle,
            attention: None,
            updated_at_ms: 1700000000123,
            waiting_on_background: false,
        };
        let activity = activity_from_hook_state("%9", ProcessProvider::Claude, &state, false, None);
        assert_eq!(activity.last_action_at_ms, Some(state.updated_at_ms));
        assert!(!activity.background);
        let state = HookPaneState {
            waiting_on_background: true,
            ..state
        };
        let activity = activity_from_hook_state("%9", ProcessProvider::Claude, &state, false, None);
        assert!(activity.background && !activity.working);
    }

    #[test]
    fn shared_codex_hooks_follow_displayed_sessions_not_inherited_panes() {
        let runtime = HookRuntime::default();
        runtime.codex_panes.lock().extend([
            ("%71".to_string(), HashSet::from(["first".to_string()])),
            ("%74".to_string(), HashSet::from(["second".to_string()])),
        ]);
        for (session, event) in [("first", "stop"), ("second", "permission_request")] {
            let event = HookEventV1::from_provider_payload(
                ProcessProvider::Codex,
                event,
                &json!({"session_id": session}),
                Some("%3".to_string()),
                Some(70212),
            )
            .expect("event");
            assert_eq!(
                runtime.event_panes(&event),
                [if session == "first" { "%71" } else { "%74" }]
            );
            runtime.apply(event);
        }
        assert!(runtime.pane_state("%3", ProcessProvider::Codex).is_none());
        assert_eq!(
            runtime
                .pane_state("%71", ProcessProvider::Codex)
                .expect("first")
                .state,
            HookAgentState::Idle
        );
        assert_eq!(
            runtime
                .pane_state("%74", ProcessProvider::Codex)
                .expect("second")
                .state,
            HookAgentState::Waiting
        );
        assert_eq!(
            runtime.all_bound_panes(),
            HashSet::from(["%71".to_string(), "%74".to_string()])
        );

        // Switching the displayed session must stop exposing the old hook.
        runtime
            .codex_panes
            .lock()
            .insert("%74".to_string(), HashSet::from(["first".to_string()]));
        assert_eq!(
            runtime
                .pane_state("%74", ProcessProvider::Codex)
                .expect("switched")
                .state,
            HookAgentState::Idle
        );
        let event = HookEventV1::from_provider_payload(
            ProcessProvider::Codex,
            "user_prompt_submit",
            &json!({"session_id": "second"}),
            Some("%3".to_string()),
            Some(70212),
        )
        .expect("new hook for hidden session");
        assert!(runtime.event_panes(&event).is_empty());
        runtime.apply(event);
        assert_eq!(
            runtime
                .pane_state("%74", ProcessProvider::Codex)
                .expect("still first")
                .state,
            HookAgentState::Idle
        );
        // The pane may still exist after its Codex process exits.
        runtime.retain_live_panes(
            &HashSet::from(["%71".to_string(), "%74".to_string()]),
            &HashSet::from(["%71".to_string()]),
            &HashSet::new(),
        );
        assert!(runtime.pane_state("%74", ProcessProvider::Codex).is_none());
    }
}
