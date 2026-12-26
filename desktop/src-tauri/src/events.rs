use crate::ipc::{self, EventSubscribers, IpcEvent};

type SharedRelayHandle = std::sync::Arc<parking_lot::Mutex<Option<crate::relay::RelayHandle>>>;

/// Trait for emitting UI events. Abstracts over Tauri event emission so that
/// background modules (scheduler, relay handler, watcher, reattach) can notify
/// a connected frontend without depending on Tauri directly.
pub trait EventSink: Send + Sync {
    fn emit_jobs_changed(&self);
    fn emit_auto_yes_changed(&self);
    fn emit_pinned_items_changed(&self, items: Vec<String>) {
        let _ = items;
    }
    fn emit_pane_display_name_changed(&self, pane_id: String, display_name: Option<String>) {
        let _ = (pane_id, display_name);
    }
    fn emit_missed_cron_jobs(&self, jobs: Vec<String>);
    fn emit_job_status_changed(&self, name: String, status: crate::config::jobs::JobStatus) {
        let _ = (name, status);
    }
    fn emit_questions_changed(&self) {}
    fn emit_agent_activity_changed(&self, activity: Vec<ipc::AgentActivity>) {
        let _ = activity;
    }
    fn emit_relay_status_changed(&self, status: ipc::IpcRelayStatus) {
        let _ = status;
    }
}

/// Tauri-backed event sink that emits to the webview frontend.
#[cfg(feature = "desktop")]
pub struct TauriEventSink {
    app_handle: tauri::AppHandle,
}

#[cfg(feature = "desktop")]
impl TauriEventSink {
    pub fn new(app_handle: tauri::AppHandle) -> Self {
        Self { app_handle }
    }
}

#[cfg(feature = "desktop")]
impl EventSink for TauriEventSink {
    fn emit_jobs_changed(&self) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("jobs-changed", ());
    }

    fn emit_auto_yes_changed(&self) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("auto-yes-changed", ());
    }

    fn emit_pinned_items_changed(&self, items: Vec<String>) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("pinned-items-changed", items);
    }

    fn emit_pane_display_name_changed(&self, pane_id: String, display_name: Option<String>) {
        use tauri::Emitter;
        let _ = self
            .app_handle
            .emit("pane-display-name-changed", (pane_id, display_name));
    }

    fn emit_missed_cron_jobs(&self, jobs: Vec<String>) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("missed-cron-jobs", jobs);
    }

    fn emit_job_status_changed(&self, name: String, status: crate::config::jobs::JobStatus) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("job-status-changed", (name, status));
    }

    fn emit_questions_changed(&self) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("questions-changed", ());
    }

    fn emit_agent_activity_changed(&self, activity: Vec<ipc::AgentActivity>) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("agent-activity-changed", activity);
    }

    fn emit_relay_status_changed(&self, status: ipc::IpcRelayStatus) {
        use tauri::Emitter;
        let _ = self.app_handle.emit("relay-status-changed", status);
    }
}

/// Broadcasts events to all IPC event subscribers. Used by the daemon.
pub struct IpcBroadcastEventSink {
    subscribers: EventSubscribers,
    relay: Option<SharedRelayHandle>,
}

impl IpcBroadcastEventSink {
    pub fn new(subscribers: EventSubscribers) -> Self {
        Self {
            subscribers,
            relay: None,
        }
    }

    pub fn with_relay(subscribers: EventSubscribers, relay: SharedRelayHandle) -> Self {
        Self {
            subscribers,
            relay: Some(relay),
        }
    }

    fn spawn_broadcast(&self, event: IpcEvent) {
        let subs = self.subscribers.clone();
        tokio::spawn(async move {
            ipc::broadcast_event(&subs, &event).await;
        });
    }
}

impl EventSink for IpcBroadcastEventSink {
    fn emit_jobs_changed(&self) {
        self.spawn_broadcast(IpcEvent::JobsChanged);
    }

    fn emit_auto_yes_changed(&self) {
        if let Some(service) = crate::nfn::service() {
            service.sync_auto_yes();
        }
        self.spawn_broadcast(IpcEvent::AutoYesChanged);
    }

    fn emit_pinned_items_changed(&self, items: Vec<String>) {
        if let Some(service) = crate::nfn::service() {
            service.push(None, false);
        }
        self.spawn_broadcast(IpcEvent::PinnedItemsChanged(items));
    }

    fn emit_pane_display_name_changed(&self, pane_id: String, display_name: Option<String>) {
        crate::tmux::status::refresh();
        self.spawn_broadcast(IpcEvent::PaneDisplayNameChanged {
            pane_id,
            display_name,
        });
    }

    fn emit_missed_cron_jobs(&self, jobs: Vec<String>) {
        self.spawn_broadcast(IpcEvent::MissedCronJobs(jobs));
    }

    fn emit_job_status_changed(&self, name: String, status: crate::config::jobs::JobStatus) {
        self.spawn_broadcast(IpcEvent::JobStatusChanged { name, status });
    }

    fn emit_questions_changed(&self) {
        self.spawn_broadcast(IpcEvent::QuestionsChanged);
    }

    fn emit_agent_activity_changed(&self, activity: Vec<ipc::AgentActivity>) {
        crate::tmux::status::update_activity(&activity);
        self.spawn_broadcast(IpcEvent::AgentActivityChanged(activity.clone()));
        let Some(relay) = self.relay.as_ref() else {
            return;
        };
        let activity = activity
            .into_iter()
            .map(|item| clawtab_protocol::AgentActivity {
                pane_id: item.pane_id,
                working: item.working,
                asking: item.asking,
                alert: item.alert.clone(),
            })
            .collect();
        if let Some(handle) = relay.lock().as_ref() {
            handle.send_message(&clawtab_protocol::DesktopMessage::AgentActivity { activity });
        }
    }

    fn emit_relay_status_changed(&self, status: ipc::IpcRelayStatus) {
        self.spawn_broadcast(IpcEvent::RelayStatusChanged(status));
    }
}

/// Desktop-side loop that connects to the daemon's event server and forwards
/// each IpcEvent to the Tauri frontend via `app_handle.emit`. Reconnects on
/// disconnect.
#[cfg(feature = "desktop")]
#[allow(clippy::too_many_lines)]
pub async fn run_daemon_event_subscription(
    app_handle: tauri::AppHandle,
    jobs_config: std::sync::Arc<parking_lot::Mutex<crate::config::jobs::JobsConfig>>,
) {
    use tauri::Emitter;
    use tokio::io::AsyncBufReadExt;

    loop {
        let reader = match ipc::subscribe_events().await {
            Ok(r) => r,
            Err(e) => {
                log::debug!("Event subscription not yet available: {}", e);
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                continue;
            }
        };

        log::info!("Subscribed to daemon event stream");
        let mut lines = reader.lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => match serde_json::from_str::<IpcEvent>(&line) {
                    Ok(event) => match event {
                        IpcEvent::JobsChanged => {
                            *jobs_config.lock() = crate::config::jobs::JobsConfig::load();
                            let _ = app_handle.emit("jobs-changed", ());
                        }
                        IpcEvent::AutoYesChanged => {
                            let _ = app_handle.emit("auto-yes-changed", ());
                        }
                        IpcEvent::PinnedItemsChanged(items) => {
                            let _ = app_handle.emit("pinned-items-changed", items);
                        }
                        IpcEvent::PaneDisplayNameChanged {
                            pane_id,
                            display_name,
                        } => {
                            let _ = app_handle
                                .emit("pane-display-name-changed", (pane_id, display_name));
                        }
                        IpcEvent::MissedCronJobs(jobs) => {
                            let _ = app_handle.emit("missed-cron-jobs", jobs);
                        }
                        IpcEvent::JobStatusChanged { name, status } => {
                            let _ = app_handle.emit("job-status-changed", (name, status));
                        }
                        IpcEvent::QuestionsChanged => {
                            let _ = app_handle.emit("questions-changed", ());
                        }
                        IpcEvent::AgentActivityChanged(activity) => {
                            let _ = app_handle.emit("agent-activity-changed", activity);
                        }
                        IpcEvent::AgentActionProgress(run) => {
                            let _ = app_handle.emit("agent-action-progress", run);
                        }
                        IpcEvent::RelayStatusChanged(status) => {
                            let _ = app_handle.emit("relay-status-changed", status);
                        }
                        IpcEvent::NfnChanged => {
                            let _ = app_handle.emit("nfn-changed", ());
                        }
                        IpcEvent::Notification { title, body, sound } => {
                            use tauri_plugin_notification::NotificationExt;
                            let builder = app_handle
                                .notification()
                                .builder()
                                .title(&title)
                                .body(&body);
                            let builder = if sound {
                                builder.sound("default")
                            } else {
                                builder
                            };
                            if let Err(e) = builder.show() {
                                log::error!(
                                    "[notifications] failed to show forwarded notification: {}",
                                    e
                                );
                            }
                        }
                    },
                    Err(e) => {
                        log::warn!("Failed to parse IPC event: {} ({:?})", e, line);
                    }
                },
                Ok(None) => {
                    log::info!("Daemon event stream closed, reconnecting");
                    break;
                }
                Err(e) => {
                    log::warn!("Event stream read error: {}, reconnecting", e);
                    break;
                }
            }
        }

        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// No-op event sink for tests or legacy callers. Prefer a real sink.
pub struct NoopEventSink;

impl EventSink for NoopEventSink {
    fn emit_jobs_changed(&self) {}
    fn emit_auto_yes_changed(&self) {}
    fn emit_pinned_items_changed(&self, _items: Vec<String>) {}
    fn emit_pane_display_name_changed(&self, _pane_id: String, _display_name: Option<String>) {}
    fn emit_missed_cron_jobs(&self, _jobs: Vec<String>) {}
}
