use super::{native, settings, store::Store, templates, types::*};
mod delivery;
use crate::{
    ipc::{self, EventSubscribers, IpcEvent},
    job_context::JobContext,
};
use clawtab_protocol::ClaudeQuestion;
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, OnceLock,
};

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

pub fn service() -> Option<&'static Arc<Service>> {
    SERVICE.get()
}

#[derive(Clone, PartialEq, serde::Deserialize)]
pub(super) struct PaneFocusWatch {
    revision: u64,
    pane: Option<MessagePane>,
}

#[derive(Clone, PartialEq, serde::Deserialize)]
struct MessagePane {
    pane_id: String,
    pane_pid: Option<String>,
    tmux_socket: Option<String>,
}

pub struct Service {
    store: Store,
    ctx: JobContext,
    questions: Arc<Mutex<Vec<ClaudeQuestion>>>,
    subscribers: EventSubscribers,
    platform: Mutex<PlatformState>,
    viewed: Mutex<HashMap<String, (Option<String>, i64)>>,
    pane_focus: Mutex<Option<(PaneFocusWatch, bool)>>,
    mutation: tokio::sync::Mutex<()>,
    template_changes: Arc<tokio::sync::Notify>,
    seen_questions: Mutex<HashSet<String>>,
    seen_alerts: Mutex<HashMap<String, String>>,
    questions_ready: AtomicBool,
}

pub fn initialize(
    ctx: JobContext,
    questions: Arc<Mutex<Vec<ClaudeQuestion>>>,
    subscribers: EventSubscribers,
) -> Result<Arc<Service>, String> {
    let path = crate::config::config_dir()
        .ok_or("Could not determine ClawTab config directory")?
        .join("notifications.sqlite");
    let service = Arc::new(Service {
        store: Store::open(&path)?,
        ctx,
        questions,
        subscribers,
        platform: Default::default(),
        viewed: Default::default(),
        pane_focus: Default::default(),
        mutation: Default::default(),
        template_changes: Arc::new(tokio::sync::Notify::new()),
        seen_questions: Default::default(),
        seen_alerts: Default::default(),
        questions_ready: AtomicBool::new(false),
    });
    service.recover_job_sessions();
    SERVICE
        .set(service.clone())
        .map_err(|_| "Notifications already initialized")?;
    Ok(service)
}

pub fn viewed_pane(pane_id: &str) -> bool {
    service().is_some_and(|s| s.is_viewed(pane_id))
}

fn template_watcher(
    changes: Arc<tokio::sync::Notify>,
) -> notify::Result<notify::RecommendedWatcher> {
    notify::recommended_watcher(move |event: Result<notify::Event, notify::Error>| {
        if let Ok(event) = event {
            // Reading templates while publishing a snapshot emits Linux access
            // events. Those must not trigger another snapshot of the same files.
            if matches!(
                event.kind,
                notify::EventKind::Create(_)
                    | notify::EventKind::Modify(_)
                    | notify::EventKind::Remove(_)
            ) {
                changes.notify_one();
            }
        }
    })
}

impl Service {
    fn recover_job_sessions(&self) {
        let mut offset = 0;
        while let Ok(records) = self.store.list(offset) {
            if records.is_empty() {
                break;
            }
            offset += records.len();
            for mut record in records {
                if !job_notice(&record) || record.request.source.session_id.is_some() {
                    continue;
                }
                let Some(run_id) = record.request.source.run_id.as_deref() else {
                    continue;
                };
                let source = {
                    let history = self.ctx.history.lock();
                    let Ok(Some(run)) = history.get_by_id_bounded(run_id, 1) else {
                        continue;
                    };
                    job_source_from_history(&history, &run)
                };
                if attach_job_session(&mut record, source) {
                    if let Err(error) = self.store.save(&mut record) {
                        log::warn!("[nfn] Could not recover job session: {error}");
                    }
                }
            }
        }
    }

    #[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
    pub async fn run(self: Arc<Self>) {
        use notify::Watcher;
        {
            let mut settings = self.ctx.settings.lock();
            match super::settings::ensure(&settings.enhanced_notifications) {
                Ok(value) => settings.enhanced_notifications = value,
                Err(error) => log::warn!("[nfn] Could not initialize notifications.yaml: {error}"),
            }
        }
        let _ = std::fs::create_dir_all(templates::directory());
        let mut watcher = template_watcher(self.template_changes.clone()).ok();
        if let Some(watcher) = watcher.as_mut() {
            let _ = watcher.watch(&templates::directory(), notify::RecursiveMode::NonRecursive);
        }
        let mut ticks = 0_u32;
        let mut auto_yes_panes = self.ctx.auto_yes_panes.lock().clone();
        let mut settings_error = None;
        let mut last_todos = Value::Null;
        loop {
            tokio::select! {
                () = tokio::time::sleep(std::time::Duration::from_secs(1)) => {},
                () = self.template_changes.notified() => { self.push(None, false); },
            }
            ticks = ticks.wrapping_add(1);
            if ticks.is_multiple_of(3) {
                let todos = super::todos::snapshot();
                if todos != last_todos {
                    last_todos = todos.clone();
                    native::push(json!({"type":"todos", "todos":todos}));
                }
            }
            let current_settings = self.ctx.settings.lock().enhanced_notifications.clone();
            match super::settings::load(&current_settings) {
                Ok(mut value) => {
                    settings_error = None;
                    if value.silence.is_some() && !value.silenced(now()) {
                        value.silence = None;
                        if let Err(error) = super::settings::save(&value) {
                            log::warn!("[nfn] Could not end message silence: {error}");
                        }
                    }
                    if value != current_settings {
                        self.ctx.settings.lock().enhanced_notifications = value;
                        self.changed();
                    }
                }
                Err(error) => {
                    if settings_error.as_ref() != Some(&error) {
                        log::warn!("[nfn] Could not reload notifications.yaml: {error}");
                    }
                    settings_error = Some(error);
                }
            }
            // Session discovery must not hold the action lock while checking
            // every pending card. Re-read records after taking the lock below.
            let records = self.store.pending().unwrap_or_default();
            let check_identity = ticks.is_multiple_of(10);
            let service = self.clone();
            let (invalid, completion_sources, seen) = tokio::task::spawn_blocking(move || {
                service.refresh_pane_focus();
                let seen = service.viewed_completions(&records);
                let mut invalid =
                    closed_pending_sources(&records, || pane_ids(crate::tmux::panes::recent()));
                if !invalid.is_empty() {
                    // The pane may be newer than the last listing.
                    invalid =
                        closed_pending_sources(&records, || pane_ids(crate::tmux::panes::list()));
                }
                if check_identity {
                    invalid.extend(invalid_pending_sources(&records));
                }
                let mut sources = HashMap::new();
                if check_identity {
                    for record in &records {
                        if record.request.data["event"] != "agent_finished" {
                            continue;
                        }
                        if let Some(pane) = record
                            .request
                            .source
                            .pane_id
                            .as_deref()
                            .filter(|pane| pane.starts_with('%'))
                        {
                            sources
                                .entry(pane.to_string())
                                .or_insert_with(|| resolve_source(pane, None).ok());
                        }
                    }
                }
                (invalid, sources, seen)
            })
            .await
            .unwrap_or_default();
            let _guard = self.mutation.lock().await;
            self.skip_mobile(&seen);
            match self.store.activate_due(now()) {
                Ok(records) => {
                    for record in records {
                        self.announce(&record);
                    }
                }
                Err(error) => log::warn!("[nfn] Could not activate scheduled messages: {error}"),
            }
            let current_auto_yes = self.ctx.auto_yes_panes.lock().clone();
            let mut changed = current_auto_yes != auto_yes_panes;
            auto_yes_panes = current_auto_yes;
            let current: HashSet<String> = self.questions.lock().iter().map(question_key).collect();
            let current_questions = self
                .questions_ready
                .load(Ordering::Relaxed)
                .then_some(&current);
            if let Ok(records) = self.store.pending() {
                for mut record in records {
                    let invalid_source = invalid.contains(&record.id);
                    let labels_changed = record
                        .request
                        .source
                        .pane_id
                        .as_ref()
                        .and_then(|pane| completion_sources.get(pane))
                        .and_then(Option::as_ref)
                        .is_some_and(|source| refresh_completion_labels(&mut record, source));
                    if !refresh_pending_record(
                        &mut record,
                        current_questions,
                        &auto_yes_panes,
                        now(),
                        |_| !invalid_source,
                    ) && !labels_changed
                    {
                        continue;
                    }
                    if let Err(error) = self.store.save(&mut record) {
                        log::warn!("[nfn] {error}");
                        continue;
                    }
                    changed = true;
                }
            }
            if changed {
                self.changed();
            }
            drop(_guard);
            self.dispatch_pending();
        }
    }

    pub fn sync_questions(&self, questions: &[ClaudeQuestion]) {
        self.questions_ready.store(true, Ordering::Relaxed);
        let Ok(_guard) = self.mutation.try_lock() else {
            return;
        };
        let current: HashSet<String> = questions.iter().map(question_key).collect();
        let auto_yes_panes = self.ctx.auto_yes_panes.lock().clone();
        let mut changed = self.refresh_questions(Some(&current), &auto_yes_panes);
        let mut seen = self.seen_questions.lock();
        seen.retain(|id| current.contains(id));
        for question in questions {
            if crate::questions::auto_yes_applies(question, &auto_yes_panes) {
                continue;
            }
            let key = question_key(question);
            if !seen.insert(key.clone()) {
                continue;
            }
            let mut request = request_for_question(question, key.clone());
            // The files are usually in the text above the question.
            let reply = crate::agent_session::latest_agent_message(&request.source);
            super::files::attach(&mut request, reply.as_deref());
            match self.store.send(request, Some(key.clone())) {
                Ok(_) => changed = true,
                Err(error) => {
                    seen.remove(&key);
                    log::warn!("[nfn] question registration failed: {error}");
                }
            }
        }
        drop(seen);
        if changed {
            self.changed();
        }
    }

    pub fn sync_auto_yes(&self) {
        let Ok(_guard) = self.mutation.try_lock() else {
            return;
        };
        let auto_yes_panes = self.ctx.auto_yes_panes.lock().clone();
        if self.refresh_questions(None, &auto_yes_panes) {
            self.changed();
        }
    }

    fn refresh_questions(
        &self,
        questions: Option<&HashSet<String>>,
        auto_yes_panes: &HashSet<String>,
    ) -> bool {
        let mut changed = false;
        for mut record in self.store.pending().unwrap_or_default() {
            if record.question_id.is_none()
                || !refresh_pending_record(&mut record, questions, auto_yes_panes, now(), |_| true)
            {
                continue;
            }
            match self.store.save(&mut record) {
                Ok(()) => changed = true,
                Err(error) => log::warn!("[nfn] {error}"),
            }
        }
        changed
    }

    pub fn announce_question(&self, question: &ClaudeQuestion) {
        if let Ok(records) = self.store.pending() {
            if let Some(record) = records
                .iter()
                .find(|r| r.question_id.as_ref() == Some(&question_key(question)))
            {
                self.announce(record);
            }
        }
    }

    pub fn sync_activity(&self, activity: &[crate::ipc::AgentActivity]) {
        // The next activity poll retries without consuming seen alerts while busy.
        let Ok(_guard) = self.mutation.try_lock() else {
            return;
        };
        let mut changed = match resolve_resumed_completions(&self.store, activity) {
            Ok(changed) => changed,
            Err(error) => {
                log::warn!("[nfn] completion synchronization failed: {error}");
                false
            }
        };
        let result = super::alerts::sync(
            &self.store,
            activity,
            &mut self.seen_alerts.lock(),
            |pane| {
                resolve_source(pane, None).unwrap_or_else(|_| NfnSource {
                    pane_id: Some(pane.into()),
                    ..Default::default()
                })
            },
        );
        match result {
            Ok(changes) => {
                for record in &changes.created {
                    self.announce(record);
                }
                changed |= changes.changed;
            }
            Err(error) => log::warn!("[nfn] alert synchronization failed: {error}"),
        }
        if changed {
            self.changed();
        }
    }

    pub fn job_notification(&self, slug: &str, event: &str, run_id: Option<&str>) {
        self.job_message(slug, event, run_id, vec!["desktop".into()], None);
    }

    pub fn job_message(
        &self,
        slug: &str,
        event: &str,
        run_id: Option<&str>,
        channels: Vec<String>,
        chat: Option<i64>,
    ) {
        let request = {
            let history = self.ctx.history.lock();
            job_request_from_history(&history, slug, event, run_id)
        };
        self.queue_job_message(request, channels, chat);
    }

    pub(crate) fn job_message_from_history(
        &self,
        history: &crate::history::HistoryStore,
        slug: &str,
        event: &str,
        run_id: &str,
        channels: Vec<String>,
        chat: Option<i64>,
    ) {
        let request = job_request_from_history(history, slug, event, Some(run_id));
        self.queue_job_message(request, channels, chat);
    }

    fn queue_job_message(&self, mut request: NfnRequest, channels: Vec<String>, chat: Option<i64>) {
        request.channels = channels;
        request.telegram_chat_id = chat;
        match self.store.send(request, None) {
            Ok((record, true)) => self.announce(&record),
            Ok(_) => {}
            Err(error) => log::warn!("[nfn] {error}"),
        }
    }

    pub fn agent_completed(&self, expected: &NfnSource) {
        let Some(pane) = expected.pane_id.as_deref() else {
            return;
        };
        let settings = self.ctx.settings.lock().clone();
        if !settings.notify_agent_completion_local && !settings.notify_agent_completion_remote {
            return;
        }
        let Ok(mut source) = resolve_source(pane, None) else {
            return;
        };
        if source.agent_pid != expected.agent_pid
            || source.agent_started_at != expected.agent_started_at
            || expected
                .session_id
                .as_ref()
                .is_some_and(|id| source.session_id.as_ref() != Some(id))
        {
            return;
        }
        source.group = source.group.or_else(|| expected.group.clone());
        let mut request = request_for_completion(source);
        if let Some(message) = crate::agent_session::latest_agent_message(&request.source) {
            super::files::attach(&mut request, Some(&message));
            request.data["latest_agent_message"] = Value::String(message);
        }
        match self.store.send(request, None) {
            Ok((record, true)) => {
                self.announce(&record);
            }
            Ok(_) => {}
            Err(error) => log::warn!("[nfn] agent completion notification failed: {error}"),
        }
    }

    fn announce(&self, record: &NfnRecord) {
        if !record.pending() || record.ignored {
            return;
        }
        let settings = self.ctx.settings.lock().clone();
        let enabled = record.request.channel("desktop") && local_enabled(&settings, record);
        let viewed = record
            .request
            .source
            .pane_id
            .as_deref()
            .is_some_and(|pane| self.is_viewed(pane));
        let route = delivery(
            &settings.enhanced_notifications,
            &self.platform.lock(),
            enabled,
            viewed,
        );
        if route.overlay {
            self.push(Some(&record.id), route.sound);
        }
        if route.native {
            crate::notifications::IpcNotifier::new(self.subscribers.clone()).dispatch_native(
                record.request.title.clone(),
                record.request.body.clone(),
                settings.enhanced_notifications.sound,
            );
        }
        self.broadcast();
        self.dispatch_pending();
    }

    pub fn push(&self, arrival: Option<&str>, sound: bool) {
        let settings = self.ctx.settings.lock();
        let platform = self.platform.lock();
        let pending: Vec<_> = self
            .store
            .pending()
            .unwrap_or_default()
            .into_iter()
            .filter(|record| {
                record.request.channel("desktop")
                    && local_enabled(&settings, record)
                    && record.dismissed_at.is_none()
                    && !record.ignored
            })
            .collect();
        let count = pending.len();
        let mut records = pending_surface_page(pending, &settings.pinned_items);
        for record in self.store.list(0).unwrap_or_default() {
            if record.request.channel("desktop")
                && local_enabled(&settings, &record)
                && !records.iter().any(|r| r.id == record.id)
            {
                records.push(record);
            }
        }
        let todos = super::todos::snapshot();
        let has_todos = todos["items"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        let visible = settings.enhanced_notifications.delivery != "native"
            && !settings.enhanced_notifications.silenced(now())
            && (!records.is_empty() || has_todos)
            && (settings.enhanced_notifications.focus == "independent"
                || (platform.focused == Some(false) && platform.authorized == Some(true)));
        let auto_yes_panes: Vec<_> = self.ctx.auto_yes_panes.lock().iter().cloned().collect();
        native::push(
            json!({"type":"snapshot", "records":surface_records(records, &settings.pinned_items), "pending_count":count, "arrival":arrival, "sound":sound,
            "settings": settings.enhanced_notifications, "templates":templates::list(), "visible":visible,
            "platform":*platform, "auto_yes_panes":auto_yes_panes, "todos":todos, "ignored_jobs":self.store.ignored_job_successes().unwrap_or_default(), "ignored_agents":self.store.ignored_agents().unwrap_or_default()}),
        );
    }

    fn broadcast(&self) {
        if let Some(handle) = self.ctx.relay.lock().as_ref() {
            self.publish_messages(handle);
        }
        let subscribers = self.subscribers.clone();
        tokio::spawn(async move {
            ipc::broadcast_event(&subscribers, &IpcEvent::NfnChanged).await;
        });
    }

    fn changed(&self) {
        self.push(None, false);
        self.broadcast();
    }

    #[cfg(target_os = "macos")]
    pub(super) fn watch_message_pane(&self, watch: PaneFocusWatch) {
        *self.pane_focus.lock() = watch.pane.is_some().then_some((watch, false));
    }

    fn refresh_pane_focus(&self) {
        let Some((watch, was_focused)) = self.pane_focus.lock().clone() else {
            return;
        };
        let Some(pane) = watch.pane.as_ref() else {
            return;
        };
        let frontmost = self.platform.lock().frontmost_pid;
        // Keep the previous match while the user focuses the bar itself.
        if frontmost == Some(std::process::id()) {
            return;
        }
        let focused = frontmost.is_some_and(|pid| message_pane_focused(pane, pid));
        if focused == was_focused {
            return;
        }
        let mut state = self.pane_focus.lock();
        if let Some((_, current_focus)) = state.as_mut().filter(|(current, _)| *current == watch) {
            *current_focus = focused;
            native::push(json!({"type":"pane_focus", "revision":watch.revision, "active":focused}));
        }
    }

    pub fn is_viewed(&self, pane_id: &str) -> bool {
        self.viewed_panes().contains(pane_id)
    }

    /// Panes on screen in the frontmost app while the user is active.
    fn viewed_panes(&self) -> HashSet<String> {
        let platform = self.platform.lock().clone();
        let Some(frontmost) = platform.frontmost_pid.filter(|_| platform.user_active) else {
            return HashSet::new();
        };
        let mut panes: HashSet<String> = self
            .viewed
            .lock()
            .iter()
            .filter(|(window, (_, at))| {
                now() - at < 35000
                    && window.split(':').next().and_then(|pid| pid.parse().ok()) == Some(frontmost)
            })
            .filter_map(|(_, (pane, _))| pane.clone())
            .collect();
        panes.extend(terminal_viewed_pane(frontmost));
        panes
    }

    pub async fn execute(&self, command: NfnCommand) -> Result<Value, String> {
        let operation = match &command {
            NfnCommand::Focus { .. } => Some("focus"),
            NfnCommand::AutoYes { .. } => Some("auto_yes"),
            NfnCommand::Respond { .. } => Some("respond"),
            _ => None,
        };
        let started = std::time::Instant::now();
        let result = self.execute_inner(command).await;
        if let Some(operation) = operation {
            log::info!(
                "[nfn] {operation} {} in {} ms",
                if result.is_ok() {
                    "completed"
                } else {
                    "failed"
                },
                started.elapsed().as_millis()
            );
        }
        result
    }

    async fn refresh_todo_agents(&self) -> Result<Value, String> {
        let live = tokio::task::spawn_blocking(super::todos::live_agents)
            .await
            .map_err(|error| error.to_string())??;
        let value = {
            let _guard = self.mutation.lock().await;
            super::todos::refresh(&live)?
        };
        self.changed();
        Ok(value)
    }

    #[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
    async fn execute_inner(&self, command: NfnCommand) -> Result<Value, String> {
        match command {
            NfnCommand::Scheduled { offset } => {
                return Ok(json!({"records":self.store.scheduled(offset)?}))
            }
            NfnCommand::Todos => return Ok(super::todos::snapshot()),
            NfnCommand::TodoRefresh => {
                return self.refresh_todo_agents().await;
            }
            NfnCommand::TodoLink { note, agents } => {
                let _guard = self.mutation.lock().await;
                let value = super::todos::link(note, agents)?;
                self.changed();
                return Ok(value);
            }
            NfnCommand::TodoAdd { text, group } => {
                let _guard = self.mutation.lock().await;
                let value = super::todos::add(&text, &group)?;
                self.changed();
                return Ok(value);
            }
            NfnCommand::TodoUpdate { id, checked } => {
                let _guard = self.mutation.lock().await;
                let value = super::todos::update(&id, checked)?;
                self.changed();
                return Ok(value);
            }
            NfnCommand::TodoStart { id, cwd } => {
                let _guard = self.mutation.lock().await;
                let value = super::todos::start(&id, &cwd)?;
                self.changed();
                return Ok(value);
            }
            NfnCommand::TodoFocus { id } => {
                self.refresh_todo_agents().await?;
                let agent = super::todos::agent(&id)?;
                if agent["connected"] == false {
                    return Err(
                        "Agent not found. Reopen the same conversation, then refresh agents."
                            .into(),
                    );
                }
                let pane = agent["pane"].as_str().ok_or("Agent has no tmux pane")?;
                let window = tmux(&["display-message", "-p", "-t", pane, "#{window_id}"])?;
                if agent["window_id"]
                    .as_str()
                    .is_some_and(|expected| expected != window)
                {
                    return Err("The linked agent window has closed".into());
                }
                let source = resolve_source(pane, None)?;
                if agent["thread"]
                    .as_str()
                    .is_some_and(|thread| source.session_id.as_deref() != Some(thread))
                {
                    return Err(
                        "The agent changed during refresh. Refresh agents and try again.".into(),
                    );
                }
                focus_source(&source).await?;
                return Ok(json!({"focused":true}));
            }
            NfnCommand::Get { id } => {
                return Ok(surface_record(
                    self.store.get(&id)?,
                    &self.ctx.settings.lock().pinned_items,
                ))
            }
            NfnCommand::List {
                offset,
                pending_only,
                query,
            } => {
                return Ok(
                    json!({"records":surface_records(self.store.search(offset, pending_only, &query)?, &self.ctx.settings.lock().pinned_items),"offset":offset,"next_offset":offset+50}),
                )
            }
            NfnCommand::Templates => return Ok(templates::list()),
            NfnCommand::IgnoredAgents => {
                return Ok(
                    json!({"agents":self.store.ignored_agents()?,"jobs":self.store.ignored_job_successes()?}),
                )
            }
            NfnCommand::Info => {
                let auto_yes_panes: Vec<_> =
                    self.ctx.auto_yes_panes.lock().iter().cloned().collect();
                let settings = self.ctx.settings.lock();
                let pending = pending_surface_page(self.store.pending()?, &settings.pinned_items);
                return Ok(
                    json!({"records":surface_records(pending, &settings.pinned_items),"pending_count":self.store.pending_count()?,"settings":settings.enhanced_notifications,"platform":*self.platform.lock(),"templates":templates::list(),"auto_yes_panes":auto_yes_panes}),
                );
            }
            NfnCommand::Validate { yaml } => {
                return Ok(json!({"template": templates::parse(&yaml)?}))
            }
            NfnCommand::SaveTemplate { yaml } => {
                let template = templates::save(&yaml)?;
                self.changed();
                return Ok(json!({"template": template}));
            }
            NfnCommand::OpenFile { id, index } => {
                let file = super::files::get(&self.store.get(&id)?.request.data, index)?;
                let opener = if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                };
                let opened = tokio::process::Command::new(opener)
                    .arg(&file.path)
                    .status()
                    .await
                    .map_err(|error| error.to_string())?;
                if !opened.success() {
                    return Err(format!("{} could not be opened", file.name));
                }
                return Ok(json!({"opened": true}));
            }
            NfnCommand::Context { id } => return self.context(&id).await,
            NfnCommand::PaneContext { pane_id } => {
                let log = crate::terminal_backend::capture_pane_recent_ansi(&pane_id, 200)?;
                return Ok(json!({"log":log,"source":{"pane_id":pane_id}}));
            }
            NfnCommand::PaneInput { pane_id, text } => {
                return send_shell_input(&pane_id, &text).await;
            }
            NfnCommand::ShellInput { id, text } => {
                let record = self.store.get(&id)?;
                validate_source(&record.request.source)?;
                let pane = record
                    .request
                    .source
                    .pane_id
                    .as_deref()
                    .ok_or("Message has no shell")?;
                return send_shell_input(pane, &text).await;
            }
            NfnCommand::Platform { state } => {
                *self.platform.lock() = state;
                self.push(None, false);
                self.dispatch_pending();
                return Ok(json!({}));
            }
            NfnCommand::ViewedPane { pane_id, window_id } => {
                let mut viewed = self.viewed.lock();
                viewed.retain(|_, (_, at)| now() - *at < 35000);
                if pane_id.is_some() {
                    let pid = window_id.split(':').next().unwrap_or("");
                    viewed.retain(|key, _| key.split(':').next() != Some(pid));
                }
                viewed.insert(window_id, (pane_id, now()));
                return Ok(json!({}));
            }
            NfnCommand::Reveal { id } => {
                let record =
                    surface_record(self.store.get(&id)?, &self.ctx.settings.lock().pinned_items);
                if !cfg!(target_os = "macos") {
                    return Err("Message focus requires the macOS desktop message bar".into());
                }
                self.push(None, false);
                native::push(json!({"type":"open_record", "id":id, "record":record, "focus":true}));
                return Ok(json!({"id":id,"focused":true}));
            }
            NfnCommand::Show => {
                self.push(None, false);
                native::push(json!({"type":"show"}));
                return Ok(json!({}));
            }
            NfnCommand::Settings => {
                if cfg!(target_os = "macos") {
                    self.push(None, false);
                    native::push(json!({"type":"settings"}));
                } else {
                    open_notification_settings().await?;
                }
                return Ok(json!({"opened":true}));
            }
            NfnCommand::SaveSettings { patch } => {
                let next = {
                    let mut config = self.ctx.settings.lock();
                    let current = settings::load(&config.enhanced_notifications)?;
                    let next = settings::parse(&patch.to_string(), &current)?;
                    settings::save(&next)?;
                    config.enhanced_notifications = next.clone();
                    next
                };
                self.changed();
                return Ok(json!({"settings":next}));
            }
            NfnCommand::SetPosition { display, position } => {
                let mut config = self.ctx.settings.lock();
                let mut next = settings::load(&config.enhanced_notifications)?;
                next.placement = "custom".into();
                next.display = display;
                next.position = Some(position);
                settings::save(&next)?;
                config.enhanced_notifications = next;
                drop(config);
                self.changed();
                return Ok(json!({"saved":true}));
            }
            NfnCommand::OpenBrowser { id } => {
                let record = self.store.get(&id)?;
                open_browser(&record.request.source).await?;
                return Ok(json!({"opened":true}));
            }
            NfnCommand::OpenJob { id } => {
                let record = self.store.get(&id)?;
                let job = record
                    .request
                    .source
                    .job_id
                    .as_deref()
                    .ok_or("This notification has no job")?;
                reveal_job(job).await?;
                return Ok(json!({"opened":true}));
            }
            NfnCommand::SessionTargets { id } => {
                let record = self.store.get(&id)?;
                return Ok(json!({"targets": session_targets(&record.request.source)?}));
            }
            NfnCommand::Resume { id, card_id } => {
                let _guard = self.mutation.lock().await;
                let record = self.store.get(&id)?;
                if let Some(card_id) = card_id {
                    let item = record.request.data["sections"]
                        .as_array()
                        .and_then(|sections| {
                            sections
                                .iter()
                                .filter_map(|section| section["cards"].as_array())
                                .flatten()
                                .find(|card| card["id"].as_str() == Some(&card_id))
                        })
                        .ok_or("Message card not found")?;
                    let mut target = record.clone();
                    if let Some(source) = item.get("source") {
                        target.request.source =
                            serde_json::from_value(source.clone()).map_err(|e| e.to_string())?;
                    }
                    target.request.data["opened_session_pane"] =
                        item["opened_session_pane"].clone();
                    let targets = session_targets(&target.request.source)?;
                    if let Some(pane) = targets
                        .first()
                        .and_then(|target| target["pane_id"].as_str())
                    {
                        target.request.source.pane_id = Some(pane.into());
                    } else {
                        self.open_saved_session(&target, false, Some(&card_id))
                            .await?;
                        let saved = self.store.get(&id)?;
                        target.request.source.pane_id = saved.request.data["sections"]
                            .as_array()
                            .and_then(|sections| {
                                sections
                                    .iter()
                                    .filter_map(|section| section["cards"].as_array())
                                    .flatten()
                                    .find(|card| card["id"].as_str() == Some(&card_id))
                            })
                            .and_then(|card| card["opened_session_pane"].as_str())
                            .map(str::to_owned);
                    }
                    return Ok(json!({"source":target.request.source}));
                }
                if record.request.deliver_at.is_none() || record.request.source.session_id.is_none()
                {
                    return Err("Only a linked reminder can resume a saved session".into());
                }
                let targets = session_targets(&record.request.source)?;
                if !targets.is_empty() {
                    return Ok(json!({"targets":targets}));
                }
                self.open_saved_session(&record, false, None).await?;
                let mut record = self.store.get(&id)?;
                record.request.source.pane_id = record.request.data["opened_session_pane"]
                    .as_str()
                    .map(str::to_owned);
                return Ok(
                    json!({"record":surface_record(record, &self.ctx.settings.lock().pinned_items)}),
                );
            }
            NfnCommand::Focus {
                id,
                pane_id,
                card_id,
            } => {
                let record = self.store.get(&id)?;
                if let Some(card_id) = card_id {
                    let item = record.request.data["sections"]
                        .as_array()
                        .and_then(|sections| {
                            sections
                                .iter()
                                .filter_map(|section| section["cards"].as_array())
                                .flatten()
                                .find(|card| card["id"].as_str() == Some(&card_id))
                        })
                        .ok_or("Message card not found")?;
                    let mut target = record.clone();
                    if let Some(source) = item.get("source") {
                        target.request.source =
                            serde_json::from_value(source.clone()).map_err(|e| e.to_string())?;
                    }
                    target.request.data["opened_session_pane"] =
                        item["opened_session_pane"].clone();
                    if saved_conversation(&target) {
                        self.open_saved_session(&target, true, Some(&card_id))
                            .await?;
                    } else {
                        validate_source(&target.request.source)?;
                        focus_source(&target.request.source).await?;
                    }
                    return Ok(json!({"focused":true,"record":self.store.get(&id)?}));
                }
                if let Some(pane) = pane_id {
                    if record.request.source.pane_id.as_deref() != Some(&pane) {
                        return Err("Open the recorded agent pane".into());
                    }
                    let source = record.request.source.clone();
                    if !same_conversation(&record.request.source, &source) {
                        return Err(
                            "This pane is no longer showing the message's conversation".into()
                        );
                    }
                    validate_direct_source(&source)?;
                    focus_source(&source).await?;
                    return Ok(json!({"focused":true}));
                }
                let result = self.focus_notification(&record).await?;
                if result.get("record").is_some() {
                    self.changed();
                }
                return Ok(result);
            }
            NfnCommand::AutoYes { id } => {
                let record = self.store.get(&id)?;
                validate_source(&record.request.source)?;
                let pane = record
                    .request
                    .source
                    .pane_id
                    .ok_or("This request has no agent")?;
                match ipc::send_command(ipc::IpcCommand::ToggleAutoYes {
                    pane_id: pane.clone(),
                })
                .await?
                {
                    ipc::IpcResponse::Error(error) => return Err(error),
                    _ => {
                        let auto_yes = self.ctx.auto_yes_panes.lock().contains(&pane);
                        self.changed();
                        return Ok(json!({"auto_yes":auto_yes}));
                    }
                }
            }
            NfnCommand::Model { id, model, effort } => {
                let record = self.store.get(&id)?;
                validate_source(&record.request.source)?;
                let pane = record
                    .request
                    .source
                    .pane_id
                    .ok_or("This request has no agent")?;
                if let ipc::IpcResponse::Error(error) =
                    ipc::send_command(ipc::IpcCommand::SetCodexModel {
                        pane_id: pane,
                        model,
                        effort,
                    })
                    .await?
                {
                    return Err(error);
                }
                return Ok(json!({"ok":true}));
            }
            NfnCommand::Plugin {
                id,
                action_id,
                parameters,
            } => {
                let record = self.store.get(&id)?;
                validate_source(&record.request.source)?;
                let pane = record
                    .request
                    .source
                    .pane_id
                    .ok_or("This request has no agent")?;
                let settings = self.ctx.settings.lock().clone();
                let run =
                    crate::agent_plugins::runtime().start(pane, action_id, parameters, settings)?;
                return Ok(json!({"run":run}));
            }
            _ => {}
        }
        if let NfnCommand::Respond { id, action_id, .. } = &command {
            let record = self.store.get(id)?;
            if record
                .request
                .actions
                .iter()
                .any(|action| action.id == *action_id && action.kind == "focus")
            {
                return self.focus_notification(&record).await;
            }
        }
        let operation = match &command {
            NfnCommand::Read { .. } => "read",
            NfnCommand::Dismiss { .. } => "dismiss",
            NfnCommand::Ignore { .. } => "ignore",
            _ => "cancel",
        };
        let handling_card = matches!(&command, NfnCommand::HandleCard { .. });
        let _guard = self.mutation.lock().await;
        let result = match command {
            NfnCommand::IgnoreJobSuccess { job_id, ignored } => {
                let records = self.store.set_job_success_ignored(&job_id, ignored)?;
                json!({"records":records,"jobs":self.store.ignored_job_successes()?})
            }
            NfnCommand::Ignore { id } | NfnCommand::Unignore { id } => {
                let records = self.store.set_ignored(&id, operation == "ignore")?;
                json!({"records":records,"agents":self.store.ignored_agents()?})
            }
            NfnCommand::KillSession { id } => {
                let record = self.store.get(&id)?;
                let source = &record.request.source;
                close_message_session(source, validate_source, crate::terminal_backend::kill_pane)?;
                let records = self.store.dismiss_many(&[id])?;
                self.store.supersede_previous(&record)?;
                serde_json::to_value(&records[0]).map_err(|error| error.to_string())?
            }
            NfnCommand::DismissCard { id, card_id } | NfnCommand::HandleCard { id, card_id } => {
                let mut record = self.store.get(&id)?;
                {
                    let card = record.request.data["sections"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|section| section["cards"].as_array())
                        .flatten()
                        .find(|card| card["id"].as_str() == Some(&card_id))
                        .ok_or("Draft not found")?;
                    if !card[if handling_card {
                        "handled_at"
                    } else {
                        "dismissed_at"
                    }]
                    .is_null()
                    {
                        return serde_json::to_value(record).map_err(|error| error.to_string());
                    }
                    let job = card["source"]["job_id"].as_str().or(record
                        .request
                        .source
                        .job_id
                        .as_deref());
                    let command = job.and_then(|job| {
                        self.ctx
                            .settings
                            .lock()
                            .enhanced_notifications
                            .card_handle_commands
                            .get(job)
                            .cloned()
                    });
                    if let Some(command) = command.filter(|_| {
                        super::card_handler::should_run(card, handling_card)
                    }) {
                        super::card_handler::run(
                            &command,
                            &json!({
                                "message_id": id, "card": card, "source": record.request.source,
                                "action": if handling_card { "handled" } else { "dismissed" }
                            }),
                        )
                        .await?;
                    }
                }
                let sections = record.request.data["sections"]
                    .as_array_mut()
                    .ok_or("No draft sections")?;
                let mut found = false;
                let mut remaining = false;
                for section in sections {
                    if let Some(cards) = section["cards"].as_array_mut() {
                        for card in cards {
                            if card["id"].as_str() == Some(&card_id) {
                                card[if handling_card {
                                    "handled_at"
                                } else {
                                    "dismissed_at"
                                }] = json!(now());
                                found = true;
                            }
                            remaining |= card["dismissed_at"].is_null();
                        }
                    }
                }
                if !found {
                    return Err("Draft not found".into());
                }
                if !remaining && !handling_card {
                    record.dismissed_at = Some(now());
                    record.read_at = Some(now());
                }
                self.store.save(&mut record)?;
                serde_json::to_value(record).map_err(|e| e.to_string())?
            }
            NfnCommand::DismissMany { ids } => {
                if ids.len() > 10000 {
                    return Err("Select up to 10000 notifications at a time".into());
                }
                let mut records = self.store.dismiss_many(&ids)?;
                for record in records.clone() {
                    records.extend(self.store.supersede_previous(&record)?);
                }
                json!({"records":records})
            }
            NfnCommand::Update { id, patch } => {
                let record = self.store.update(&id, patch)?;
                serde_json::to_value(record).map_err(|e| e.to_string())?
            }
            NfnCommand::Send { mut request } => {
                request.validate()?;
                if request.channels.iter().any(|channel| channel == "telegram") {
                    let config = self
                        .ctx
                        .settings
                        .lock()
                        .telegram
                        .clone()
                        .filter(|config| config.is_configured())
                        .ok_or("Telegram is not configured")?;
                    if request
                        .telegram_chat_id
                        .is_some_and(|chat| !config.chat_ids.contains(&chat))
                    {
                        return Err("Telegram chat is not configured".into());
                    }
                }
                if let Some(agent) = &request.source.agent {
                    if agent.r#type == "tmux" || agent.r#type == "clawtab" {
                        request.source.pane_id = request
                            .source
                            .pane_id
                            .clone()
                            .or_else(|| agent.data.get("paneId").cloned());
                    }
                }
                if let Some(pane) = request.source.pane_id.clone() {
                    let source = resolve_source_at(
                        &pane,
                        request.source.client_tty.clone(),
                        request.source.tmux_socket.as_deref(),
                    )?;
                    if request
                        .source
                        .session_id
                        .as_ref()
                        .is_some_and(|id| source.session_id.as_ref() != Some(id))
                    {
                        return Err("Agent session changed before request submission".into());
                    }
                    request.source =
                        merge_reported_source(source, std::mem::take(&mut request.source));
                }
                bind_message_agent(
                    &mut request.source,
                    &self.ctx.settings.lock().enhanced_notifications,
                )?;
                if request.response_destination == "agent_message"
                    && request.source.agent_pid.is_none()
                {
                    return Err("agent_message requires a running supported agent".into());
                }
                prepare_reminder(&mut request, now())?;
                crate::calls::prepare(&mut request, &self.ctx);
                super::files::attach(&mut request, None);
                let (record, created) = self.store.send(*request, None)?;
                if created {
                    crate::calls::start(&record, &self.ctx);
                    self.announce(&record);
                }
                serde_json::to_value(record).map_err(|e| e.to_string())?
            }
            NfnCommand::Read { id } | NfnCommand::Dismiss { id } | NfnCommand::Cancel { id } => {
                let mut record = self.store.get(&id)?;
                match operation {
                    "read" => {
                        record.read_at = Some(now());
                    }
                    "dismiss" => {
                        record.dismissed_at = Some(now());
                        record.read_at = Some(now());
                        if record.request.deliver_at.is_some() && record.pending() {
                            record.status = "resolved".into();
                        } else if record.status == "scheduled" {
                            record.status = "cancelled".into();
                        }
                    }
                    _ => {
                        if record.status == "delivering" {
                            return Err("A response is being delivered".into());
                        }
                        if record.pending() || record.status == "scheduled" {
                            record.status = "cancelled".into();
                        }
                    }
                }
                self.store.save(&mut record)?;
                if operation == "dismiss" {
                    self.store.supersede_previous(&record)?;
                }
                crate::calls::settled(&record, &self.ctx);
                serde_json::to_value(record).map_err(|e| e.to_string())?
            }
            NfnCommand::Respond {
                id,
                action_id,
                text,
                decisions,
            } => self.respond(&id, &action_id, text, decisions).await?,
            _ => return Err("Unsupported notification operation".into()),
        };
        self.changed();
        Ok(result)
    }

    async fn focus_notification(&self, record: &NfnRecord) -> Result<Value, String> {
        if job_notice(record) || record.request.deliver_at.is_some() {
            self.open_saved_session(record, true, None).await?;
            return Ok(json!({"focused":true,"record":self.store.get(&record.id)?}));
        }
        if let Some(agent) = &record.request.source.agent {
            if agent.r#type != "tmux" && agent.r#type != "clawtab" {
                let definition = self
                    .ctx
                    .settings
                    .lock()
                    .enhanced_notifications
                    .agent_definitions
                    .get(&agent.r#type)
                    .cloned()
                    .ok_or("Unknown agent type")?;
                let command = definition
                    .focus_command
                    .ok_or("This agent type has no focus command")?;
                let mut child = tokio::process::Command::new("/bin/sh");
                child
                    .args(["-c", &command])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .env("CWT_AGENT_ID", &agent.id)
                    .env("CWT_AGENT_TYPE", &agent.r#type)
                    .env(
                        "CWT_AGENT_DATA",
                        serde_json::to_string(&agent.data).map_err(|e| e.to_string())?,
                    )
                    .env(
                        "CWT_AGENT_ORIGIN",
                        serde_json::to_string(&record.request.source).map_err(|e| e.to_string())?,
                    )
                    .kill_on_drop(true);
                let output =
                    tokio::time::timeout(std::time::Duration::from_secs(10), child.output())
                        .await
                        .map_err(|_| "Agent focus command timed out")?
                        .map_err(|e| e.to_string())?;
                if !output.status.success() {
                    return Err("Agent focus command failed".into());
                }
                return Ok(json!({"focused":true}));
            }
        }
        if record.request.source.pane_id.is_some() {
            let started = std::time::Instant::now();
            validate_direct_source(&record.request.source)?;
            log::info!(
                "[nfn] direct focus validation in {} ms",
                started.elapsed().as_millis()
            );
            let started = std::time::Instant::now();
            focus_source(&record.request.source).await?;
            log::info!(
                "[nfn] direct terminal switch in {} ms",
                started.elapsed().as_millis()
            );
            return Ok(json!({"focused":true}));
        }
        if resumable_notice(record) {
            self.open_saved_session(record, true, None).await?;
        } else {
            validate_source(&record.request.source)?;
            focus_source(&record.request.source).await?;
        }
        Ok(json!({"focused":true, "record":self.store.get(&record.id)?}))
    }

    fn save_opened_session(
        &self,
        record: &NfnRecord,
        card_id: Option<&str>,
        pane: &str,
    ) -> Result<(), String> {
        let mut updated = self.store.get(&record.id)?;
        if let Some(id) = card_id {
            let item = updated.request.data["sections"]
                .as_array_mut()
                .and_then(|sections| {
                    sections
                        .iter_mut()
                        .filter_map(|section| section["cards"].as_array_mut())
                        .flatten()
                        .find(|card| card["id"].as_str() == Some(id))
                })
                .ok_or("Message card not found")?;
            item["opened_session_pane"] = json!(pane);
        } else {
            updated.request.data["opened_session_pane"] = json!(pane);
        }
        self.store.save(&mut updated)
    }

    #[allow(clippy::too_many_lines)]
    async fn open_saved_session(
        &self,
        record: &NfnRecord,
        focus: bool,
        card_id: Option<&str>,
    ) -> Result<(), String> {
        let mut source = record.request.source.clone();
        if let Some(pane) = record.request.data["opened_session_pane"]
            .as_str()
            .filter(|pane| crate::terminal_backend::pane_exists(pane))
        {
            if matches!(
                crate::terminal_backend::pane_process_state(pane)?,
                crate::tmux::PaneProcessState::Running
            ) {
                source.pane_id = Some(pane.into());
                let current = resolve_source_identity(
                    pane,
                    &crate::agent_session::ProcessSnapshot::capture(),
                )?;
                if current.session_id.is_some() && current.session_id != source.session_id {
                    return Err("The originating agent session has changed".into());
                }
                return if focus {
                    focus_source(&source).await
                } else {
                    Ok(())
                };
            }
        }
        if let Some(pane) = source
            .pane_id
            .as_deref()
            .filter(|pane| crate::terminal_backend::pane_exists(pane))
        {
            if matches!(
                crate::terminal_backend::pane_process_state(pane)?,
                crate::tmux::PaneProcessState::Running
            ) {
                match validate_source(&source) {
                    Ok(()) => {
                        return if focus {
                            focus_source(&source).await
                        } else {
                            Ok(())
                        }
                    }
                    Err(error) => {
                        let finished = source.run_id.as_deref().is_some_and(|run| {
                            self.ctx
                                .history
                                .lock()
                                .get_by_id_bounded(run, 1)
                                .ok()
                                .flatten()
                                .is_some_and(|run| run.finished_at.is_some())
                        });
                        if !saved_conversation(record)
                            && (source.session_id.is_none()
                                || (!finished && record.request.deliver_at.is_none()))
                        {
                            return Err(error);
                        }
                    }
                }
            }
            if source.session_id.is_none() {
                return if focus {
                    focus_source(&source).await
                } else {
                    Ok(())
                };
            }
        }
        let command = session_resume_command(&source)?;
        if source
            .pane_id
            .as_deref()
            .is_some_and(crate::managed::is_managed)
            && !source
                .group
                .as_deref()
                .is_some_and(crate::tmux::session_exists)
        {
            let info = crate::managed::launch(
                crate::managed::Launch {
                    program: "/bin/zsh".into(),
                    args: vec!["-lc".into(), command],
                    cwd: source
                        .cwd
                        .clone()
                        .ok_or("This job has no recorded working directory")?,
                    size: Default::default(),
                    close_with_terminal: false,
                    provider: source.provider.clone().unwrap_or_default(),
                    conversation_id: source.session_id.clone(),
                    metadata: Default::default(),
                },
                &[],
            )?;
            self.save_opened_session(record, card_id, &info.id)?;
            source.pane_id = Some(info.id);
            return if focus {
                focus_source(&source).await
            } else {
                Ok(())
            };
        }
        let session = source
            .group
            .clone()
            .filter(|group| crate::tmux::session_exists(group))
            .unwrap_or_else(|| self.ctx.settings.lock().default_tmux_session.clone());
        if !crate::tmux::session_exists(&session) {
            crate::tmux::create_session(&session)?;
        }
        let pane = crate::tmux::create_window_with_cwd(
            &session,
            &crate::tmux::next_ct_window_name(&session, "session"),
            source.cwd.as_deref(),
            &[],
        )?;
        if let Err(error) = crate::tmux::send_keys_to_pane(&session, &pane, &command) {
            let _ = crate::tmux::kill_pane(&pane);
            return Err(error);
        }
        self.save_opened_session(record, card_id, &pane)?;
        source.pane_id = Some(pane);
        if focus {
            focus_source(&source).await
        } else {
            Ok(())
        }
    }

    async fn saved_reply_source(&self, record: &NfnRecord) -> Result<NfnSource, String> {
        if record.request.source.session_id.is_none() {
            return Err("This message has no linked agent session".into());
        }
        let targets = session_targets(&record.request.source)?;
        if targets.len() > 1 {
            return Err("Open the message and select a session pane before replying".into());
        }
        let pane = if let Some(target) = targets.first() {
            target["pane_id"]
                .as_str()
                .ok_or("Session target has no pane")?
                .to_owned()
        } else {
            self.open_saved_session(record, false, None).await?;
            self.store.get(&record.id)?.request.data["opened_session_pane"]
                .as_str()
                .ok_or("Could not open the saved session")?
                .to_owned()
        };
        for _ in 0..60 {
            if let Ok(source) = resolve_source(&pane, None) {
                if same_conversation(&record.request.source, &source)
                    && validate_source(&source).is_ok()
                    && crate::agent_plugins::notification_reply_ready(&pane)?
                {
                    return Ok(source);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        Err("The session is still starting. Your reply has not been sent; try again when it is ready".into())
    }

    #[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
    async fn respond(
        &self,
        id: &str,
        action_id: &str,
        text: Option<String>,
        decisions: Option<Vec<SocialDecision>>,
    ) -> Result<Value, String> {
        if text.as_ref().is_some_and(|text| text.len() > 32768) {
            return Err("Reply exceeds 32 KiB".into());
        }
        if action_id == "reply" && text.as_ref().is_none_or(|text| text.trim().is_empty()) {
            return Err("Enter a reply before sending".into());
        }
        let mut record = self.store.get(id)?;
        if record.status == "scheduled" {
            return Err("This reminder has not been delivered yet".into());
        }
        if record
            .request
            .actions
            .iter()
            .any(|action| action.id == action_id && action.kind == "focus")
        {
            return self.focus_notification(&record).await;
        }
        if history_reply(&record, action_id) {
            let source = self.saved_reply_source(&record).await?;
            let pane = source.pane_id.as_deref().ok_or("Agent is unavailable")?;
            crate::agent_plugins::submit_notification_reply(pane, text.as_deref().unwrap_or(""))?;
            return Ok(json!({"record":self.store.get(id)?, "replied":true}));
        }
        record.request.validate_decisions(decisions.as_deref())?;
        if !record.request.needs_response() && action_id == "acknowledge" {
            let dismissed = self.store.dismiss_many(&[id.to_string()])?;
            self.store.supersede_previous(&record)?;
            return Ok(json!({"record":dismissed[0]}));
        }
        if !record.pending() {
            return Err(format!("Request is {}", record.status));
        }
        if record
            .request
            .expires_at
            .is_some_and(|until| until <= now())
        {
            return Err("Request has expired".into());
        }
        let action = if action_id == "reply" {
            NfnAction {
                id: "reply".into(),
                label: "Reply".into(),
                ..Default::default()
            }
        } else {
            record
                .request
                .actions
                .iter()
                .find(|a| a.id == action_id)
                .cloned()
                .ok_or("Unknown response action")?
        };
        if action.kind != "choice" {
            validate_source(&record.request.source)?;
            let pane = record
                .request
                .source
                .pane_id
                .as_deref()
                .ok_or("Action requires an agent")?;
            return match action.kind.as_str() {
                "auto_yes" => {
                    match ipc::send_command(ipc::IpcCommand::ToggleAutoYes {
                        pane_id: pane.into(),
                    })
                    .await?
                    {
                        ipc::IpcResponse::Error(e) => Err(e),
                        _ => Ok(json!({"ok":true})),
                    }
                }
                "model" => {
                    match ipc::send_command(ipc::IpcCommand::SetCodexModel {
                        pane_id: pane.into(),
                        model: action.value,
                        effort: action
                            .parameters
                            .get("effort")
                            .cloned()
                            .unwrap_or_else(|| "high".into()),
                    })
                    .await?
                    {
                        ipc::IpcResponse::Error(error) => Err(error),
                        _ => Ok(json!({"ok":true})),
                    }
                }
                "plugin" => {
                    let settings = self.ctx.settings.lock().clone();
                    let run = crate::agent_plugins::runtime().start(
                        pane.into(),
                        action.value,
                        action.parameters.into_iter().collect(),
                        settings,
                    )?;
                    Ok(json!({"run":run}))
                }
                _ => Err("Unsupported action".into()),
            };
        }
        if action_id == "reply" && record.request.deliver_at.is_some() {
            record.request.source = self.saved_reply_source(&record).await?;
            self.store.save(&mut record)?;
        }
        if record.request.source.pane_id.is_some() {
            validate_source(&record.request.source)?;
        }
        let question = if let Some(question_id) = &record.question_id {
            let question = self
                .questions
                .lock()
                .iter()
                .find(|q| {
                    &question_key(q) == question_id
                        && Some(&q.pane_id) == record.request.source.pane_id.as_ref()
                })
                .cloned()
                .ok_or("This agent prompt has already changed")?;
            let question = crate::questions::validate_live_question(
                &question,
                record.request.source.provider.as_deref(),
            )?;
            if action_id != "reply" && text.as_ref().is_some_and(|text| !text.trim().is_empty()) {
                return Err("Send the reply first, or clear it before choosing an option".into());
            }
            Some(question)
        } else {
            None
        };
        record = self.store.claim(id)?;
        self.push(None, false);
        let delivery_result = if let Some(question) = question {
            let pane = &question.pane_id;
            if action_id == "reply" {
                match question.options.iter().find(|option| {
                    let label = option.label.to_lowercase();
                    label.contains("type something")
                        || label.contains("other")
                        || label.contains("custom")
                }) {
                    Some(option) => crate::terminal_backend::send_keys_to_tui_pane_freetext(
                        pane,
                        &option.number,
                        text.as_deref().unwrap_or(""),
                    ),
                    None => Err(
                        "This prompt has no text answer. Choose an option or focus the agent."
                            .into(),
                    ),
                }
            } else if question.input_mode == "select" {
                match question
                    .options
                    .iter()
                    .find(|option| option.number == action.value)
                {
                    Some(option) => crate::terminal_backend::send_mouse_click_to_pane(
                        pane,
                        option.col,
                        question.button_row,
                    ),
                    None => Err("This prompt option has changed".into()),
                }
            } else if claude_digit_choice(&record, &action.value) {
                crate::terminal_backend::send_literal_to_pane(pane, &action.value)
            } else {
                crate::terminal_backend::send_keys_to_tui_pane(pane, &action.value)
            }
        } else if reply_targets_agent(&record, action_id) {
            let pane = record
                .request
                .source
                .pane_id
                .as_deref()
                .ok_or("Agent is unavailable")?;
            let mut message = format!(
                "Notification {} ({})\nDecision: {}{}",
                record.request.title,
                record.id,
                action.label,
                text.as_ref()
                    .filter(|text| !text.is_empty())
                    .map(|text| format!("\n{text}"))
                    .unwrap_or_default()
            );
            if let Some(decisions) = &decisions {
                message.push_str(&format!(
                    "\nPlatform decisions: {}",
                    serde_json::to_string(decisions).map_err(|e| e.to_string())?
                ));
            }
            crate::agent_plugins::submit_notification_reply(pane, &message)
        } else {
            Ok(())
        };
        match delivery_result {
            Ok(()) => {
                record.status = "resolved".into();
                record.error = None;
                record.response = Some(NfnResponse {
                    request_id: id.into(),
                    action_id: action_id.into(),
                    text,
                    decisions,
                    status: "resolved".into(),
                    responded_at: now(),
                });
                self.store.save(&mut record)?;
                self.store.supersede_previous(&record)?;
                crate::calls::settled(&record, &self.ctx);
            }
            Err(error) => {
                record.status = "pending".into();
                record.error = Some(error.clone());
                self.store.save(&mut record)?;
                self.changed();
                return Err(error);
            }
        }
        serde_json::to_value(record).map_err(|e| e.to_string())
    }

    async fn context(&self, id: &str) -> Result<Value, String> {
        let record = self.store.get(id)?;
        let source = &record.request.source;
        let mut log = String::new();
        let mut plugins = json!([]);
        let mut source = source.clone();
        let mut auto_yes = false;
        let live_source = if resumable_notice(&record) || record.request.deliver_at.is_some() {
            validate_source(&source).is_ok()
        } else {
            validate_source(&source)?;
            true
        };
        if let Some(pane) = source.pane_id.as_deref().filter(|_| live_source) {
            log = crate::terminal_backend::capture_pane_recent_ansi(pane, 200)?;
            auto_yes = self.ctx.auto_yes_panes.lock().contains(pane);
            let settings = self.ctx.settings.lock().clone();
            let (actions, session) = crate::agent_plugins::runtime().list_actions(pane, &settings);
            plugins = json!(actions);
            if let Some(session) = session {
                source.model = session.model;
            }
        } else if let Some(run) = &source.run_id {
            if let Some(path) = self.ctx.history.lock().get_log_path(run)? {
                log = tail(&path)?;
            }
        } else if let Some(job) = &source.job_id {
            let run = self
                .ctx
                .history
                .lock()
                .get_by_job_id_summaries(job, 1)?
                .into_iter()
                .next();
            if let Some(path) = run.and_then(|run| run.log_path) {
                log = tail(&path)?;
            }
        }
        let models = source
            .provider
            .as_ref()
            .and_then(|provider| {
                self.ctx
                    .settings
                    .lock()
                    .enabled_models
                    .get(provider)
                    .cloned()
            })
            .unwrap_or_default();
        Ok(
            json!({"type":"context","id":id,"source":source,"log":log,"auto_yes":auto_yes,"models":models,"plugins":plugins}),
        )
    }
}

/// Claude acts on the digit itself. A following Enter would answer its next
/// prompt, or undo the checkbox that the digit just changed.
fn claude_digit_choice(record: &NfnRecord, value: &str) -> bool {
    record.request.source.provider.as_deref() == Some("claude")
        && matches!(value.as_bytes(), [digit] if digit.is_ascii_digit())
}

/// Send input and return the screen once the program has reacted to it. Remote
/// shells can then show a key press without asking for the output separately.
async fn send_shell_input(pane: &str, text: &str) -> Result<Value, String> {
    let capture = || crate::terminal_backend::capture_pane_recent_ansi(pane, 200).ok();
    let before = capture();
    crate::terminal_backend::send_literal_to_pane(pane, text)?;
    let mut log = None;
    for _ in 0..8 {
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        log = capture();
        if log != before {
            break;
        }
    }
    Ok(json!({"sent": true, "log": log}))
}

fn resumable_notice(record: &NfnRecord) -> bool {
    job_notice(record)
        || (record.request.deliver_at.is_some() && record.request.source.session_id.is_some())
        || saved_conversation(record)
}

fn saved_conversation(record: &NfnRecord) -> bool {
    session_resume_command(&record.request.source).is_ok()
}

fn history_reply(record: &NfnRecord, action_id: &str) -> bool {
    action_id == "reply"
        && (!record.pending() || record.dismissed_at.is_some() || record.ignored)
        && saved_conversation(record)
}

fn requires_live_source(record: &NfnRecord) -> bool {
    // Successful job cards belong to the agent that produced them. Failed job
    // recovery and scheduled reminders remain available after the process exits.
    !record.request.independent_review()
        && (!(job_notice(record)
            || (record.request.deliver_at.is_some() && record.request.source.session_id.is_some()))
            || (job_notice(record)
                && record.request.kind == "completed"
                && record.request.source.pane_id.is_some()))
}

fn prepare_reminder(request: &mut NfnRequest, timestamp: i64) -> Result<(), String> {
    let Some(due) = request.deliver_at else {
        return Ok(());
    };
    if due <= timestamp {
        return Err("Reminder time must be in the future".into());
    }
    if request.dedupe_key.is_some() {
        return Err("Scheduled reminders do not use dedupe keys".into());
    }
    let linked = request.data["reminder_as_user"] != true && request.source.session_id.is_some();
    if linked {
        session_resume_command(&request.source)?;
    } else {
        request.source = Default::default();
    }
    let name = if linked {
        request
            .source
            .agent_title
            .clone()
            .or(request.source.task.clone())
            .or(request.source.provider.clone())
            .unwrap_or_else(|| "Agent".into())
    } else {
        "You".into()
    };
    request.data["reminder"] = json!({"created_at":timestamp,"creator":if linked { "agent" } else { "user" },"creator_label":name,"source":request.source});
    request.actions = Vec::new();
    if linked {
        request.actions.push(NfnAction {
            id: "focus".into(),
            label: "Open".into(),
            kind: "focus".into(),
            ..Default::default()
        });
    }
    request.actions.push(NfnAction {
        id: "acknowledge".into(),
        label: "Got it".into(),
        ..Default::default()
    });
    request.validate()
}

fn job_notice(record: &NfnRecord) -> bool {
    record.question_id.is_none()
        && record.request.template == "update"
        && record.request.source.job_id.is_some()
        && record.request.data["event"] != "agent_finished"
}

fn local_enabled(settings: &crate::config::settings::AppSettings, record: &NfnRecord) -> bool {
    if record.request.data["event"] == "agent_finished" {
        settings.notify_agent_completion_local
    } else if record.request.data["event"] == "agent_alert" {
        settings.notify_questions_local
    } else if record.request.source.job_id.is_some() && record.question_id.is_none() {
        !record
            .request
            .data
            .get("event")
            .and_then(Value::as_str)
            .is_some_and(|event| event.starts_with("failed"))
            || settings.notify_job_failures_local
    } else {
        settings.notify_questions_local
    }
}

fn refresh_pending_record(
    record: &mut NfnRecord,
    questions: Option<&HashSet<String>>,
    auto_yes_panes: &HashSet<String>,
    timestamp: i64,
    source_valid: impl FnOnce(&NfnSource) -> bool,
) -> bool {
    if record.status != "pending" {
        return false;
    }
    if record
        .request
        .expires_at
        .is_some_and(|until| until <= timestamp)
    {
        record.status = "expired".into();
    } else if let Some(id) = &record.question_id {
        // Auto-yes takes over approvals immediately, even before the next scan.
        // Planning forms remain pending until the user answers them.
        // Session metadata can be temporarily unavailable during title changes.
        let manual = record.request.data["requires_manual_answer"].as_bool() == Some(true);
        let automatic = !manual
            && record
                .request
                .source
                .pane_id
                .as_ref()
                .is_some_and(|pane| auto_yes_panes.contains(pane));
        if !automatic && !questions.is_some_and(|questions| !questions.contains(id)) {
            return false;
        }
        record.status = "resolved".into();
    } else if !requires_live_source(record) || record.request.deliver_at.is_some() {
        return false;
    } else if record.request.source.pane_id.is_some() && !source_valid(&record.request.source) {
        record.status = "expired".into();
        record.error = Some("The originating agent session is no longer available".into());
    } else {
        return false;
    }
    true
}

fn refresh_completion_labels(record: &mut NfnRecord, current: &NfnSource) -> bool {
    if record.request.data["event"] != "agent_finished"
        || !same_source(&record.request.source, current)
    {
        return false;
    }
    let source = &mut record.request.source;
    if source.group == current.group
        && source.window_name == current.window_name
        && source.window_panes == current.window_panes
        && source.pane_title == current.pane_title
    {
        return false;
    }
    source.group = current.group.clone();
    source.window_name = current.window_name.clone();
    source.window_panes = current.window_panes;
    source.pane_title = current.pane_title.clone();
    true
}

fn resolve_resumed_completions(
    store: &Store,
    activity: &[crate::ipc::AgentActivity],
) -> Result<bool, String> {
    let active: HashMap<_, _> = activity
        .iter()
        .map(|item| (item.pane_id.as_str(), item))
        .collect();
    if active.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    for mut record in store.pending()? {
        if record.status == "pending"
            && record.request.data["event"] == "agent_finished"
            && record
                .request
                .source
                .pane_id
                .as_deref()
                .and_then(|pane| active.get(pane))
                .is_some_and(|item| {
                    item.working
                        || item.asking
                        // A new prompt can arrive and finish between activity polls,
                        // or while an alert masks the working state.
                        || item.last_action_at_ms.is_some_and(|timestamp| {
                            i64::try_from(timestamp).is_ok_and(|at| at > record.created_at)
                        })
                })
        {
            record.status = "resolved".into();
            store.save(&mut record)?;
            changed = true;
        }
    }
    Ok(changed)
}

fn request_for_completion(source: NfnSource) -> NfnRequest {
    let name = [
        source.task.as_deref(),
        source.window_name.as_deref(),
        source.pane_title.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find(|name| !name.trim().is_empty())
    .unwrap_or("Agent");
    NfnRequest {
        title: format!("{name} finished"),
        body: "The agent finished its turn and is ready for your next message.".into(),
        template: "update".into(),
        data: json!({"event":"agent_finished"}),
        source,
        actions: vec![
            NfnAction {
                id: "focus".into(),
                label: "Open session".into(),
                kind: "focus".into(),
                ..Default::default()
            },
            NfnAction {
                id: "acknowledge".into(),
                label: "Got it".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}

fn question_key(question: &ClaudeQuestion) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    crate::questions::prompt_context_key(&question.context_lines).hash(&mut hasher);
    format!("question:{}:{:x}", question.question_id, hasher.finish())
}

/// Without a matched job, `matched_group` only means that some job's folder
/// contains the pane's directory, so the session the pane runs in wins.
fn question_group(question: &ClaudeQuestion, pane_group: Option<String>) -> Option<String> {
    let job_group = question.matched_group.clone();
    let session = Some(question.tmux_session.clone());
    let candidates = if question.matched_job.is_some() {
        [job_group, pane_group, session]
    } else {
        [pane_group, session, job_group]
    };
    candidates
        .into_iter()
        .flatten()
        .find(|group| !group.trim().is_empty())
}

fn request_for_question(question: &ClaudeQuestion, dedupe_key: String) -> NfnRequest {
    let mut source = resolve_source(&question.pane_id, None).unwrap_or_else(|_| NfnSource {
        pane_id: Some(question.pane_id.clone()),
        cwd: Some(question.cwd.clone()),
        ..Default::default()
    });
    source.group = question_group(question, source.group.take());
    if source.window_name.is_none() && !question.window_name.trim().is_empty() {
        source.window_name = Some(question.window_name.clone());
    }
    NfnRequest {
        title: source
            .task
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                question.matched_job.clone().unwrap_or_else(|| {
                    std::path::Path::new(&question.cwd)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Agent approval".into())
                })
            }),
        body: question.context_lines.clone(),
        template: "agent-approval".into(),
        data: json!({
            "question_id": question.question_id,
            "requires_manual_answer": question.requires_manual_answer,
        }),
        source,
        dedupe_key: Some(dedupe_key),
        actions: question
            .options
            .iter()
            .map(|option| NfnAction {
                id: format!("option-{}", option.number),
                label: option.label.clone(),
                value: option.number.clone(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn tmux_at(socket: Option<&str>, args: &[&str]) -> Result<String, String> {
    let mut scoped = Vec::new();
    if let Some(socket) = socket {
        scoped.extend(["-S", socket]);
    }
    scoped.extend_from_slice(args);
    tmux(&scoped)
}

pub(super) fn tmux(args: &[&str]) -> Result<String, String> {
    let output = std::process::Command::new("tmux")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
}

fn session_resume_command(source: &NfnSource) -> Result<String, String> {
    let session = source
        .session_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or("This job has no recorded agent session")?;
    let quote = |value: &str| format!("'{}'", value.replace('\'', "'\\''"));
    let session = quote(session);
    Ok(match source.provider.as_deref() {
        Some("claude") => format!("claude --resume {session}"),
        Some("codex") => format!("codex resume {session}"),
        Some("opencode") => format!("opencode --session {session}"),
        Some("antigravity") => format!("agy --conversation {session}"),
        Some("hermes") => {
            let home = source
                .provider_home
                .as_deref()
                .ok_or("This job has no recorded Hermes profile")?;
            let profile = if std::path::Path::new(home)
                .parent()
                .and_then(std::path::Path::file_name)
                .is_some_and(|name| name == "profiles")
            {
                ""
            } else {
                " --profile default"
            };
            format!(
                "HERMES_HOME={} hermes{profile} chat --resume {session}",
                quote(home)
            )
        }
        _ => return Err("This provider does not support session resume".into()),
    })
}

fn job_request_from_history(
    history: &crate::history::HistoryStore,
    slug: &str,
    event: &str,
    run_id: Option<&str>,
) -> NfnRequest {
    let run = match run_id {
        Some(id) => history.get_by_id_bounded(id, 1).ok().flatten(),
        None => history
            .get_by_job_id_summaries(slug, 1)
            .ok()
            .and_then(|runs| runs.into_iter().next()),
    };
    let source = run
        .as_ref()
        .map(|run| job_source_from_history(history, run))
        .unwrap_or_default();
    job_request(
        slug,
        event,
        run_id.or_else(|| run.as_ref().map(|run| run.id.as_str())),
        source,
    )
}

fn job_source_from_history(
    history: &crate::history::HistoryStore,
    run: &crate::history::RunRecord,
) -> NfnSource {
    let mut source = history
        .notification_source(&run.id)
        .ok()
        .flatten()
        .unwrap_or_default();
    source.job_id = Some(run.job_id.clone());
    source.run_id = Some(run.id.clone());
    if source.session_id.is_some() {
        return source;
    }
    if source.cwd.is_none() {
        let job = crate::config::jobs::JobsConfig::jobs_dir_public()
            .and_then(|dir| std::fs::read_to_string(dir.join(&run.job_id).join("job.yaml")).ok())
            .and_then(|yaml| crate::config::jobs::Job::from_yaml(&yaml).ok());
        if let Some(job) = job {
            source.group = Some(crate::config::jobs::job_group(&job).into());
            source.cwd = job.work_dir.or(job.folder_path);
        }
    }
    if let Ok(Some(recovered)) = history.recover_notification_source(&run.id, source.clone()) {
        return recovered;
    }
    if run.finished_at.is_none() {
        if let Some(live) = run
            .pane_id
            .as_deref()
            .and_then(|pane| resolve_source(pane, None).ok())
        {
            return live;
        }
    }
    // Finished runs must not bind to a pane ID that tmux has since reused.
    source.pane_id = None;
    source
}

fn attach_job_session(record: &mut NfnRecord, source: NfnSource) -> bool {
    if !job_notice(record)
        || record.request.source.session_id.is_some()
        || record.request.source.job_id != source.job_id
        || record.request.source.run_id != source.run_id
        || session_resume_command(&source).is_err()
    {
        return false;
    }
    record.request.source = source;
    if !record
        .request
        .actions
        .iter()
        .any(|action| action.kind == "focus")
    {
        record.request.actions.insert(
            0,
            NfnAction {
                id: "focus".into(),
                label: "Open session".into(),
                kind: "focus".into(),
                ..Default::default()
            },
        );
    }
    true
}

fn job_request(slug: &str, event: &str, run_id: Option<&str>, mut source: NfnSource) -> NfnRequest {
    source.job_id = Some(slug.into());
    source.run_id = run_id.map(str::to_owned);
    let mut actions = Vec::new();
    if source.pane_id.is_some() || session_resume_command(&source).is_ok() {
        actions.push(NfnAction {
            id: "focus".into(),
            label: "Open session".into(),
            kind: "focus".into(),
            ..Default::default()
        });
    }
    actions.push(NfnAction {
        id: "acknowledge".into(),
        label: "Got it".into(),
        ..Default::default()
    });
    let kind = if event.starts_with("failed") {
        "failed"
    } else if matches!(event, "completed" | "finished") {
        "completed"
    } else {
        "update"
    };
    let event_key = if kind == "update" { event } else { kind };
    let mut body = format!("Job {slug} {event}");
    if let Some(run_id) = run_id {
        body.push_str(&format!("\nRun: {run_id}"));
    }
    if kind == "failed" {
        body.push_str(&format!("\nRestart: cwt jobs restart {slug}"));
    }
    NfnRequest {
        kind: kind.into(),
        title: format!("{slug} {event}"),
        body,
        template: "update".into(),
        data: json!({"event":event}),
        actions,
        source,
        dedupe_key: Some(format!("job:{}:{event_key}", run_id.unwrap_or("unknown"))),
        ..Default::default()
    }
}

fn merge_reported_source(mut source: NfnSource, reported: NfnSource) -> NfnSource {
    source.agent = reported.agent;
    source.tmux_socket = reported.tmux_socket.or(source.tmux_socket);
    source.browser_pane_id = reported.browser_pane_id;
    source.browser_session = reported.browser_session;
    source.task = reported.task.or(source.task);
    source.group = reported.group.or(source.group);
    source.agent_title = reported.agent_title;
    source.job_id = reported.job_id;
    source.run_id = reported.run_id;
    source
}

pub fn resolve_source(pane: &str, client_tty: Option<String>) -> Result<NfnSource, String> {
    resolve_source_at(pane, client_tty, None)
}

#[allow(clippy::too_many_lines)]
fn resolve_source_at(
    pane: &str,
    client_tty: Option<String>,
    socket: Option<&str>,
) -> Result<NfnSource, String> {
    let tmux = |args: &[&str]| tmux_at(socket, args);
    let (pid, cwd, labels) = if crate::managed::is_managed(pane) {
        (
            crate::terminal_backend::pane_pid(pane)?,
            crate::terminal_backend::get_pane_path(pane)?,
            None,
        )
    } else {
        let details = tmux(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_pid}\n#{window_panes}\n#{window_name}\n#{pane_title}\n#{pane_current_path}",
        ])?;
        let mut parts = details.splitn(5, '\n').map(str::to_owned);
        let mut next = || parts.next().unwrap_or_default();
        let (pid, labels) = (next(), [next(), next(), next()]);
        (pid, next(), Some(labels))
    };
    if pid.is_empty() {
        return Err(format!("Pane {pane} is no longer available"));
    }
    let snapshot = crate::agent_session::ProcessSnapshot::capture();
    let provider = crate::agent_session::detect_process_provider(&pid, Some(&snapshot));
    let agent_pid = crate::agent_session::provider_process_pid(&pid, &snapshot);
    let provider_home = (provider == Some(crate::agent_session::ProcessProvider::Hermes))
        .then(|| crate::agent_session::hermes::identity_for_pane(&pid, Some(&snapshot)))
        .flatten()
        .map(|identity| identity.home.to_string_lossy().into_owned());
    let info = crate::agent_session::resolve_session_info_for_provider_with_cwd(
        &pid,
        provider,
        Some(&snapshot),
        Some(&cwd),
    );
    let settings = crate::config::settings::AppSettings::load();
    let task_title = settings
        .session_task_titles
        .get(provider, info.session_id.as_deref())
        .map(str::to_owned);
    let meta = settings
        .process_overrides
        .get(pane)
        .filter(|meta| meta.matches_identity(&pid, info.session_id.as_deref()))
        .cloned();
    let mut source = NfnSource {
        pane_id: Some(pane.into()),
        tmux_socket: socket.map(str::to_owned),
        pane_pid: Some(pid.clone()),
        process_started_at: snapshot.start_epoch_for_pid(&pid),
        agent_started_at: agent_pid
            .as_ref()
            .and_then(|pid| snapshot.start_epoch_for_pid(pid)),
        agent_pid,
        provider: provider.map(|p| p.as_str().into()),
        provider_home,
        session_id: info.session_id,
        model: info.model_id,
        cwd: Some(cwd.clone()),
        task: meta
            .as_ref()
            .and_then(|meta| meta.display_name.clone())
            .or(task_title)
            .or(info.title),
        group: meta.and_then(|meta| meta.group_override),
        client_tty,
        ..Default::default()
    };
    if let Some([window_panes, window_name, pane_title]) = labels {
        source.window_panes = window_panes.parse().ok();
        source.window_name = Some(window_name).filter(|name| !name.trim().is_empty());
        source.pane_title = Some(pane_title).filter(|title| !title.trim().is_empty());
        if source.group.is_none() {
            source.group = crate::tmux::resolve_real_session_for_pane(pane).ok();
        }
        if let Ok(clients) = tmux(&[
            "list-clients",
            "-t",
            pane,
            "-F",
            "#{client_activity}|#{client_tty}|#{client_pid}",
        ]) {
            let selected = clients
                .lines()
                .filter_map(|line| {
                    let values: Vec<_> = line.split('|').collect();
                    (values.len() == 3).then_some(values)
                })
                .filter(|parts| source.client_tty.as_ref().is_none_or(|tty| tty == parts[1]))
                .max_by_key(|parts| parts[0].parse::<u64>().unwrap_or(0));
            if let Some(parts) = selected {
                source.client_tty = Some(parts[1].into());
                source.origin_pid = parts[2].parse().ok().and_then(terminal_app_pid);
            }
        }
    }
    if let Ok(output) = std::process::Command::new("git")
        .args(["-C", &cwd, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
    {
        if output.status.success() {
            source.branch = Some(String::from_utf8_lossy(&output.stdout).trim().into());
            source.worktree = Some(cwd);
        }
    }
    Ok(source)
}

fn same_conversation(source: &NfnSource, current: &NfnSource) -> bool {
    source
        .session_id
        .as_ref()
        .is_some_and(|id| current.session_id.as_ref() == Some(id))
        && source.provider == current.provider
        && source.provider_home == current.provider_home
}

fn session_targets(source: &NfnSource) -> Result<Vec<Value>, String> {
    if source.session_id.is_none() || source.provider.is_none() {
        return Ok(Vec::new());
    }
    let mut panes: Vec<String> = tmux(&["list-panes", "-a", "-F", "#{pane_id}"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    panes.extend(
        crate::managed::list()
            .unwrap_or_default()
            .into_iter()
            .map(|info| info.id),
    );
    panes.sort();
    panes.dedup();
    let snapshot = crate::agent_session::ProcessSnapshot::capture();
    let mut targets = Vec::new();
    for pane in panes {
        let Ok(identity) = resolve_source_identity(&pane, &snapshot) else {
            continue;
        };
        if !same_conversation(source, &identity) {
            continue;
        }
        let Ok(current) = resolve_source(&pane, None) else {
            continue;
        };
        if !same_conversation(source, &current) {
            continue;
        }
        targets.push(json!({
            "pane_id":pane,
            "group":current.group,
            "window_name":current.window_name,
            "title":current.task.or(current.pane_title),
            "program":if crate::managed::is_managed(&pane) { "ClawTab" } else { "tmux" },
            "origin":source.pane_id.as_deref() == Some(pane.as_str()),
        }));
    }
    Ok(targets)
}

fn close_message_session(
    source: &NfnSource,
    mut validate: impl FnMut(&NfnSource) -> Result<(), String>,
    kill: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    let Some(pane) = source.pane_id.as_deref() else {
        return Ok(());
    };
    // A missing or replaced session is already closed. Never kill its replacement.
    if validate(source).is_err() {
        return Ok(());
    }
    if let Err(error) = kill(pane) {
        // The session may exit between validation and the kill request.
        if validate(source).is_ok() {
            return Err(error);
        }
    }
    Ok(())
}

fn bind_message_agent(source: &mut NfnSource, settings: &NfnSettings) -> Result<(), String> {
    if source.agent.is_none() {
        if let Some(pane) = source.pane_id.as_ref() {
            source.agent = Some(MessageAgent {
                id: source.session_id.clone().unwrap_or_else(|| pane.clone()),
                r#type: if crate::managed::is_managed(pane) {
                    "clawtab"
                } else {
                    "tmux"
                }
                .into(),
                data: [("paneId".into(), pane.clone())].into(),
            });
        }
    }
    if let Some(agent) = source.agent.as_mut() {
        if agent.r#type.is_empty() && source.pane_id.is_some() {
            agent.r#type = if source
                .pane_id
                .as_deref()
                .is_some_and(crate::managed::is_managed)
            {
                "clawtab"
            } else {
                "tmux"
            }
            .into();
        }
        if agent.r#type == "tmux" || agent.r#type == "clawtab" {
            if agent.id.trim().is_empty() {
                agent.id = source
                    .session_id
                    .clone()
                    .or(source.pane_id.clone())
                    .unwrap_or_default();
            }
            if let Some(pane) = source.pane_id.clone() {
                agent.data.entry("paneId".into()).or_insert(pane);
            }
        }
        if agent.id.trim().is_empty() || agent.r#type.trim().is_empty() {
            return Err("Agent id and type must be nonempty".into());
        }
        if agent.r#type == "tmux" || agent.r#type == "clawtab" {
            if agent.data.get("paneId") != source.pane_id.as_ref() {
                return Err("Agent requires data.paneId matching source.pane_id".into());
            }
        } else {
            let definition = settings
                .agent_definitions
                .get(&agent.r#type)
                .ok_or("Unknown agent type; configure agent_definitions in notifications.yaml")?;
            for field in &definition.required_fields {
                if agent
                    .data
                    .get(field)
                    .is_none_or(|value| value.trim().is_empty())
                {
                    return Err(format!("Agent {} requires data.{field}", agent.r#type));
                }
            }
        }
    } else if settings.require_agent_identity
        && source.provider.is_some()
        && source.job_id.is_none()
    {
        return Err(
            "Agent identification required: provide source.agent with id, type and data".into(),
        );
    }
    Ok(())
}

fn validate_direct_source(source: &NfnSource) -> Result<(), String> {
    let tmux = |args: &[&str]| tmux_at(source.tmux_socket.as_deref(), args);
    let pane = source
        .pane_id
        .as_deref()
        .ok_or("This message has no recorded agent pane")?;
    if crate::managed::is_managed(pane) {
        let info = crate::terminal_backend::info(pane)?;
        if info.status != crate::managed::Status::Running
            || source.pane_pid.as_deref() != Some(info.child_pid.to_string().as_str())
            || source.process_started_at != Some(info.started_at as i64)
            || info
                .launch
                .conversation_id
                .as_ref()
                .zip(source.session_id.as_ref())
                .is_some_and(|(a, b)| a != b)
        {
            return Err("The recorded agent process has changed".into());
        }
        if let Some(pid) = source
            .agent_pid
            .as_deref()
            .filter(|pid| *pid != info.child_pid.to_string())
        {
            let snapshot = crate::agent_session::ProcessSnapshot::capture_pids(&[pid]);
            if snapshot.command_for_pid(pid).is_none()
                || source
                    .agent_started_at
                    .is_some_and(|time| snapshot.start_epoch_for_pid(pid) != Some(time))
            {
                return Err("The recorded agent process has changed".into());
            }
        }
        return Ok(());
    }
    if source.pane_pid.is_none()
        || (if crate::managed::is_managed(pane) {
            crate::terminal_backend::pane_pid(pane)
        } else {
            tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"])
        })
        .ok()
        .as_ref()
            != source.pane_pid.as_ref()
    {
        return Err("The recorded agent pane has changed".into());
    }
    if source.provider.as_deref() == Some("codex") {
        if let Some(session) = source.session_id.as_deref() {
            let title = tmux(&["display-message", "-p", "-t", pane, "#{pane_title}"])?;
            if !crate::agent_session::codex_title_matches(session, &title) {
                return Err("The recorded agent conversation has changed".into());
            }
        }
    }
    let pids: Vec<&str> = [source.pane_pid.as_deref(), source.agent_pid.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let snapshot = crate::agent_session::ProcessSnapshot::capture_pids(&pids);
    for (pid, started) in [
        (source.pane_pid.as_deref(), source.process_started_at),
        (source.agent_pid.as_deref(), source.agent_started_at),
    ] {
        if let Some(pid) = pid {
            if snapshot.command_for_pid(pid).is_none()
                || started.is_some_and(|time| snapshot.start_epoch_for_pid(pid) != Some(time))
            {
                return Err("The recorded agent process has changed".into());
            }
        }
    }
    Ok(())
}

fn validate_source(source: &NfnSource) -> Result<(), String> {
    SourceValidator::default().validate(source)
}

#[derive(Default)]
struct SourceValidator {
    snapshot: Option<crate::agent_session::ProcessSnapshot>,
    sources: HashMap<String, Result<NfnSource, String>>,
}

impl SourceValidator {
    fn validate(&mut self, source: &NfnSource) -> Result<(), String> {
        let Some(pane) = &source.pane_id else {
            return Ok(());
        };
        let current = self.sources.entry(pane.clone()).or_insert_with(|| {
            let snapshot = self
                .snapshot
                .get_or_insert_with(crate::agent_session::ProcessSnapshot::capture);
            resolve_source_identity(pane, snapshot)
        });
        let current = current.as_ref().map_err(Clone::clone)?;
        if !same_source(source, current) {
            return Err("The originating agent session has changed".into());
        }
        Ok(())
    }
}

fn resolve_source_identity(
    pane: &str,
    snapshot: &crate::agent_session::ProcessSnapshot,
) -> Result<NfnSource, String> {
    use crate::agent_session::{self, ProcessProvider};
    let pid = crate::terminal_backend::pane_pid(pane)?;
    let provider = agent_session::detect_process_provider(&pid, Some(snapshot));
    let agent_pid = agent_session::provider_process_pid(&pid, snapshot);
    let cwd = if provider == Some(ProcessProvider::Opencode) {
        Some(crate::terminal_backend::get_pane_path(pane)?)
    } else {
        None
    };
    let session_id = match provider {
        Some(provider) => {
            agent_session::resolve_session_identity(&pid, provider, snapshot, cwd.as_deref())
        }
        None => {
            agent_session::resolve_session_info_for_provider_with_cwd_fast(
                &pid,
                None,
                Some(snapshot),
                cwd.as_deref(),
            )
            .session_id
        }
    };
    let provider_home = (provider == Some(ProcessProvider::Hermes))
        .then(|| agent_session::hermes::identity_for_pane(&pid, Some(snapshot)))
        .flatten()
        .map(|identity| identity.home.to_string_lossy().into_owned());
    Ok(NfnSource {
        pane_id: Some(pane.into()),
        pane_pid: Some(pid.clone()),
        process_started_at: snapshot.start_epoch_for_pid(&pid),
        agent_started_at: agent_pid
            .as_ref()
            .and_then(|pid| snapshot.start_epoch_for_pid(pid)),
        agent_pid,
        provider: provider.map(|provider| provider.as_str().into()),
        provider_home,
        session_id,
        ..Default::default()
    })
}

fn invalid_pending_sources(records: &[NfnRecord]) -> HashSet<String> {
    let mut validator = SourceValidator::default();
    records
        .iter()
        .filter(|record| {
            record.status == "pending"
                && record.question_id.is_none()
                && requires_live_source(record)
        })
        .filter(|record| validator.validate(&record.request.source).is_err())
        .map(|record| record.id.clone())
        .collect()
}

fn pane_ids(panes: Result<Arc<Vec<crate::tmux::panes::Pane>>, String>) -> Result<String, String> {
    let ids: Vec<_> = panes?.iter().map(|pane| pane.id.clone()).collect();
    Ok(ids.join("\n"))
}

fn closed_pending_sources(
    records: &[NfnRecord],
    list_panes: impl FnOnce() -> Result<String, String>,
) -> HashSet<String> {
    let candidates: Vec<_> = records
        .iter()
        .filter(|record| {
            record.status == "pending"
                && record.dismissed_at.is_none()
                && !record.ignored
                && record.question_id.is_none()
                && requires_live_source(record)
        })
        .filter_map(|record| {
            let pane = record.request.source.pane_id.as_deref()?;
            pane.starts_with('%').then_some((record, pane))
        })
        .collect();
    if candidates.is_empty() {
        return HashSet::new();
    }
    // One tmux query catches closed windows without repeating process/session
    // discovery for every card on every tick. Retry failed queries next tick.
    let panes = match list_panes() {
        Ok(panes) => panes,
        Err(error) if error.starts_with("no server running on ") || error == "no sessions" => {
            String::new()
        }
        Err(_) => return HashSet::new(),
    };
    let live: HashSet<_> = panes.lines().map(str::trim).collect();
    candidates
        .into_iter()
        .filter(|(_, pane)| !live.contains(pane))
        .map(|(record, _)| record.id.clone())
        .collect()
}

fn same_source(source: &NfnSource, current: &NfnSource) -> bool {
    source.pane_pid == current.pane_pid
        && source.process_started_at == current.process_started_at
        && source.agent_pid == current.agent_pid
        && source.agent_started_at == current.agent_started_at
        && source.provider == current.provider
        && source
            .session_id
            .as_ref()
            .is_none_or(|id| current.session_id.as_ref() == Some(id))
}

fn reply_targets_agent(record: &NfnRecord, action_id: &str) -> bool {
    record.request.response_destination == "agent_message"
        || (action_id == "reply"
            && record.request.template == "update"
            && record.request.source.pane_id.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_digit_choices_are_sent_without_enter() {
        let mut record = pending_permission();
        record.request.source.provider = Some("claude".into());
        assert!(claude_digit_choice(&record, "2"));
        assert!(!claude_digit_choice(&record, "12"));
        assert!(!claude_digit_choice(&record, "y"));
        record.request.source.provider = Some("codex".into());
        assert!(!claude_digit_choice(&record, "2"));
    }

    #[test]
    fn message_pane_requires_the_foreground_terminal_and_active_pane() {
        let pane = MessagePane {
            pane_id: "%42".into(),
            pane_pid: Some("100".into()),
            tmux_socket: None,
        };
        let frontmost = |pid| pid == 10 || pid == 11;
        let focused = "0|10|%42|100|attached,focused,UTF-8|1";
        assert!(message_pane_in_clients(&pane, focused, frontmost));
        for clients in [
            "0|10|%42|101|attached,focused|1",
            "0|10|%42|100|attached|1",
            "0|20|%42|100|attached,focused|1",
            "1|10|%42|100|attached,focused|1",
            "0|10|%42|100|attached|0\n0|11|%43|101|attached|0",
        ] {
            assert!(!message_pane_in_clients(&pane, clients, frontmost));
        }
        for clients in [
            "0|10|%42|100|attached|0".into(),
            format!("{focused}\n0|11|%43|101|attached|1"),
            format!("{focused}\n0|20|%43|101|attached,focused|1"),
        ] {
            assert!(message_pane_in_clients(&pane, &clients, frontmost));
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn template_watcher_ignores_snapshot_reads() {
        use notify::Watcher;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.yaml");
        std::fs::write(&path, "version: 1\n").unwrap();
        let changes = Arc::new(tokio::sync::Notify::new());
        let mut watcher = template_watcher(changes.clone()).unwrap();
        watcher
            .watch(dir.path(), notify::RecursiveMode::NonRecursive)
            .unwrap();

        for _ in 0..10 {
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            std::fs::read_to_string(&path).unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(200), changes.notified())
                .await
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn template_watcher_notices_atomic_replacements_and_deletions() {
        use notify::Watcher;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.yaml");
        let temporary = dir.path().join("custom.tmp");
        std::fs::write(&path, "old").unwrap();
        std::fs::write(&temporary, "new").unwrap();
        let changes = Arc::new(tokio::sync::Notify::new());
        let mut watcher = template_watcher(changes.clone()).unwrap();
        watcher
            .watch(dir.path(), notify::RecursiveMode::NonRecursive)
            .unwrap();

        std::fs::rename(&temporary, &path).unwrap();
        tokio::time::timeout(Duration::from_secs(2), changes.notified())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        while tokio::time::timeout(Duration::from_millis(100), changes.notified())
            .await
            .is_ok()
        {}
        std::fs::remove_file(&path).unwrap();
        tokio::time::timeout(Duration::from_secs(2), changes.notified())
            .await
            .unwrap();
    }

    #[test]
    fn typed_agents_validate_custom_fields_and_preserve_plain_messages() {
        let mut settings = NfnSettings::default();
        let mut plain = NfnSource::default();
        assert!(bind_message_agent(&mut plain, &settings).is_ok());
        let mut missing = NfnSource {
            provider: Some("codex".into()),
            ..Default::default()
        };
        assert!(bind_message_agent(&mut missing, &settings).is_err());
        settings.require_agent_identity = false;
        assert!(bind_message_agent(&mut missing, &settings).is_ok());
        settings.require_agent_identity = true;
        let mut terminal = NfnSource {
            pane_id: Some("%7".into()),
            ..Default::default()
        };
        bind_message_agent(&mut terminal, &settings).unwrap();
        assert_eq!(terminal.agent.as_ref().unwrap().data["paneId"], "%7");
        let mut custom = NfnSource {
            agent: Some(MessageAgent {
                id: "task".into(),
                r#type: "editor".into(),
                data: Default::default(),
            }),
            ..Default::default()
        };
        assert!(bind_message_agent(&mut custom, &settings).is_err());
        settings.agent_definitions.insert(
            "editor".into(),
            AgentDefinition {
                required_fields: vec!["workspace".into()],
                ..Default::default()
            },
        );
        assert!(bind_message_agent(&mut custom, &settings).is_err());
        custom
            .agent
            .as_mut()
            .unwrap()
            .data
            .insert("workspace".into(), "project".into());
        bind_message_agent(&mut custom, &settings).unwrap();
        terminal
            .agent
            .as_mut()
            .unwrap()
            .data
            .insert("paneId".into(), "%8".into());
        assert!(bind_message_agent(&mut terminal, &settings).is_err());
    }

    #[test]
    fn pinned_surface_records_follow_pane_and_job_pins() {
        let mut record = pending_permission();
        assert_eq!(surface_record(record.clone(), &[])["pinned"], false);
        assert_eq!(
            surface_record(record.clone(), &["pane:%10".into()])["pinned"],
            true
        );
        assert_eq!(
            surface_record(record.clone(), &["pane:%11".into()])["pinned"],
            false
        );
        record.request.source.job_id = Some("project/check".into());
        assert_eq!(
            surface_record(record, &["job:project/check".into()])["pinned"],
            true
        );
    }

    #[test]
    fn pinned_completions_outside_first_page_reach_the_surface() {
        let mut records: Vec<_> = (0..60)
            .map(|index| {
                let mut record = pending_permission();
                record.id = index.to_string();
                record.request.source.pane_id = Some(format!("%{index}"));
                record
            })
            .collect();
        records[55].request.data = json!({"event":"agent_finished"});
        records[56].request.data = json!({"event":"agent_finished"});
        let page = pending_surface_page(records, &["pane:%55".into(), "pane:%57".into()]);
        assert_eq!(page.len(), 51);
        assert_eq!(page[49].id, "49");
        assert_eq!(page[50].id, "55");
    }

    #[test]
    fn independent_reviews_survive_the_producing_agent_closing() {
        for social in [false, true] {
            let mut record = pending_permission();
            record.question_id = None;
            record.request.kind = "update".into();
            record.request.template = if social { "social-review" } else { "update" }.into();
            if !social {
                record.request.data = json!({"outreach":{"body":"Draft"}});
            }
            assert!(!requires_live_source(&record));
            assert!(!refresh_pending_record(
                &mut record,
                None,
                &HashSet::new(),
                now(),
                |_| false
            ));
            assert_eq!(record.status, "pending");
            record.request.expires_at = Some(now() - 1);
            assert!(refresh_pending_record(
                &mut record,
                None,
                &HashSet::new(),
                now(),
                |_| false
            ));
            assert_eq!(record.status, "expired");
        }
    }

    #[test]
    fn history_sessions_can_resume_and_reply_without_replaying_decisions() {
        let mut record = pending_permission();
        record.request.source.provider = Some("codex".into());
        record.request.source.session_id = Some("saved-session".into());
        assert!(resumable_notice(&record));
        assert!(requires_live_source(&record));
        assert!(!history_reply(&record, "reply"));
        for status in ["resolved", "expired", "superseded", "cancelled"] {
            record.status = status.into();
            assert!(history_reply(&record, "reply"));
            assert!(!history_reply(&record, "approve"));
            assert!(!history_reply(&record, "acknowledge"));
        }
        record.status = "pending".into();
        record.dismissed_at = Some(now());
        assert!(history_reply(&record, "reply"));
        record.request.source.session_id = None;
        assert!(!history_reply(&record, "reply"));
    }

    #[test]
    fn scheduled_reminders_keep_creator_and_session_and_do_not_expire_when_the_agent_closes() {
        let mut request = NfnRequest {
            kind: "update".into(),
            template: "update".into(),
            title: "Check embedding budget".into(),
            deliver_at: Some(now() + 86400000),
            source: NfnSource {
                pane_id: Some("%49".into()),
                session_id: Some("saved-session".into()),
                provider: Some("codex".into()),
                agent_title: Some("Backlog check".into()),
                cwd: Some("/project".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        prepare_reminder(&mut request, now()).unwrap();
        assert_eq!(request.data["reminder"]["creator_label"], "Backlog check");
        assert_eq!(
            request.data["reminder"]["source"]["session_id"],
            "saved-session"
        );
        assert_eq!(
            request
                .actions
                .iter()
                .map(|a| a.label.as_str())
                .collect::<Vec<_>>(),
            ["Open", "Got it"]
        );
        let mut record = pending_permission();
        record.request = request.clone();
        record.question_id = None;
        assert!(!refresh_pending_record(
            &mut record,
            None,
            &HashSet::new(),
            now(),
            |_| false
        ));
        assert!(reply_targets_agent(&record, "reply"));
        assert!(!reply_targets_agent(&record, "acknowledge"));
        request.data["reminder_as_user"] = json!(true);
        prepare_reminder(&mut request, now()).unwrap();
        assert!(request.source.session_id.is_none());
        assert_eq!(request.data["reminder"]["creator"], "user");
        assert_eq!(request.actions.len(), 1);
    }

    #[test]
    fn conversation_targets_match_across_panes_but_not_providers_or_homes() {
        let source = NfnSource {
            pane_id: Some("%12".into()),
            provider: Some("codex".into()),
            session_id: Some("conversation".into()),
            ..Default::default()
        };
        let mut other = source.clone();
        other.pane_id = Some("%10".into());
        other.agent_pid = Some("different-process".into());
        assert!(same_conversation(&source, &other));
        other.session_id = Some("replacement".into());
        assert!(!same_conversation(&source, &other));
        other.session_id = source.session_id.clone();
        other.provider = Some("claude".into());
        assert!(!same_conversation(&source, &other));
        other.provider = source.provider.clone();
        other.provider_home = Some("/another/home".into());
        assert!(!same_conversation(&source, &other));
        assert!(!same_conversation(
            &NfnSource::default(),
            &NfnSource::default()
        ));
    }

    #[test]
    fn update_replies_target_the_originating_agent() {
        let mut record = pending_permission();
        record.request.template = "update".into();
        record.request.response_destination = "result".into();
        record.request.source.pane_id = Some("%17".into());
        assert!(reply_targets_agent(&record, "reply"));
        assert!(!reply_targets_agent(&record, "acknowledge"));
        record.request.source.pane_id = None;
        assert!(!reply_targets_agent(&record, "reply"));
        record.request.template = "question".into();
        record.request.source.pane_id = Some("%17".into());
        assert!(!reply_targets_agent(&record, "reply"));
        record.request.response_destination = "agent_message".into();
        assert!(reply_targets_agent(&record, "reply"));
    }

    #[test]
    fn failed_jobs_keep_their_session_and_remain_openable_after_exit() {
        let source = NfnSource {
            pane_id: Some("%17".into()),
            session_id: Some("conversation-17".into()),
            provider: Some("codex".into()),
            cwd: Some("/workspace/project".into()),
            ..Default::default()
        };
        let request = job_request("project/job", "failed (exit 143)", Some("run-17"), source);
        assert_eq!(request.kind, "failed");
        assert_eq!(request.dedupe_key.as_deref(), Some("job:run-17:failed"));
        assert!(request.body.contains("failed (exit 143)"));
        assert_eq!(
            request.source.session_id.as_deref(),
            Some("conversation-17")
        );
        assert_eq!(request.source.run_id.as_deref(), Some("run-17"));
        assert_eq!(request.actions[0].kind, "focus");
        assert_eq!(
            session_resume_command(&request.source).unwrap(),
            "codex resume 'conversation-17'"
        );
        let mut record = pending_permission();
        record.question_id = None;
        record.request = request;
        assert!(!refresh_pending_record(
            &mut record,
            None,
            &HashSet::new(),
            20_000,
            |_| panic!("job sessions outlive their process")
        ));
        assert_eq!(record.status, "pending");
    }

    #[test]
    fn jobs_without_agent_sessions_keep_the_job_action_and_resume_quotes_ids() {
        let request = job_request(
            "project/script",
            "failed",
            Some("run-script"),
            NfnSource::default(),
        );
        assert_eq!(request.actions.len(), 1);
        assert_eq!(request.actions[0].id, "acknowledge");
        assert!(session_resume_command(&request.source).is_err());
        let source = NfnSource {
            provider: Some("claude".into()),
            session_id: Some("session'; touch /tmp/incorrect".into()),
            ..Default::default()
        };
        assert_eq!(
            session_resume_command(&source).unwrap(),
            "claude --resume 'session'\\''; touch /tmp/incorrect'"
        );
    }

    #[test]
    fn failed_jobs_can_resume_saved_sessions_without_a_terminal_pane() {
        let source = NfnSource {
            session_id: Some("binary-conversation".into()),
            provider: Some("codex".into()),
            cwd: Some("/workspace/project".into()),
            ..Default::default()
        };
        let request = job_request(
            "project/script",
            "failed (exit 1)",
            Some("run-script"),
            source,
        );
        assert!(request.source.pane_id.is_none());
        assert_eq!(request.actions[0].kind, "focus");
        assert_eq!(
            session_resume_command(&request.source).unwrap(),
            "codex resume 'binary-conversation'"
        );

        for provider in ["shell", "unknown", "hermes"] {
            let source = NfnSource {
                session_id: Some("conversation".into()),
                provider: Some(provider.into()),
                ..Default::default()
            };
            let request = job_request("project/script", "failed", None, source);
            assert_eq!(request.actions.len(), 1, "{provider}");
            assert_eq!(request.actions[0].id, "acknowledge");
        }
        let source = NfnSource {
            session_id: Some(" ".into()),
            provider: Some("codex".into()),
            ..Default::default()
        };
        assert_eq!(
            job_request("project/script", "failed", None, source)
                .actions
                .len(),
            1
        );
    }

    #[test]
    fn recovered_job_cards_gain_a_session_action_without_reopening_history() {
        let mut record = pending_permission();
        record.question_id = None;
        record.request = job_request(
            "project/repair",
            "failed (exit 1)",
            Some("failed-run"),
            NfnSource::default(),
        );
        record.dismissed_at = Some(100);
        record.read_at = Some(90);
        let source = NfnSource {
            job_id: Some("project/repair".into()),
            run_id: Some("failed-run".into()),
            provider: Some("codex".into()),
            session_id: Some("repair-session".into()),
            cwd: Some("/workspace/project".into()),
            ..Default::default()
        };
        let mut other_run = source.clone();
        other_run.run_id = Some("newer-run".into());
        assert!(!attach_job_session(&mut record, other_run));
        assert!(attach_job_session(&mut record, source.clone()));
        assert_eq!(record.request.actions[0].kind, "focus");
        assert_eq!(record.request.source, source);
        assert_eq!(record.dismissed_at, Some(100));
        assert_eq!(record.read_at, Some(90));
        assert_eq!(record.status, "pending");
        assert!(record.response.is_none());
        assert!(!attach_job_session(&mut record, source));
        assert_eq!(record.request.actions.len(), 2);
    }

    fn pending_permission() -> NfnRecord {
        serde_json::from_value(json!({
            "id": "permission", "status": "pending", "created_at": 0, "updated_at": 0,
            "question_id": "live-prompt",
            "request": {"title": "Run checks?", "source": {"pane_id": "%10"}}
        }))
        .unwrap()
    }

    #[test]
    fn successful_job_cards_expire_when_the_agent_stops_even_if_the_pane_stays_open() {
        let source = NfnSource {
            pane_id: Some("%10".into()),
            pane_pid: Some("100".into()),
            agent_pid: Some("200".into()),
            provider: Some("codex".into()),
            session_id: Some("conversation".into()),
            ..Default::default()
        };
        for read_at in [None, Some(now())] {
            let mut record = pending_permission();
            record.question_id = None;
            record.read_at = read_at;
            record.request = job_request("project/job", "completed", Some("run"), source.clone());
            assert!(requires_live_source(&record));
            assert!(closed_pending_sources(&[record.clone()], || Ok("%10\n".into())).is_empty());
            assert_eq!(
                closed_pending_sources(&[record.clone()], || Ok("%11\n".into())),
                HashSet::from([record.id.clone()])
            );
            assert!(!refresh_pending_record(
                &mut record,
                None,
                &HashSet::new(),
                now(),
                |_| true
            ));
            // Exiting Codex leaves the shell and its tmux pane alive.
            let shell = NfnSource {
                pane_id: source.pane_id.clone(),
                pane_pid: source.pane_pid.clone(),
                ..Default::default()
            };
            assert!(refresh_pending_record(
                &mut record,
                None,
                &HashSet::new(),
                now(),
                |saved| { same_source(saved, &shell) }
            ));
            assert_eq!(record.status, "expired");
            assert_eq!(record.read_at, read_at);
            assert!(!record.pending());
        }
        let mut unbound = pending_permission();
        unbound.question_id = None;
        unbound.request = job_request(
            "project/job",
            "completed",
            Some("run"),
            NfnSource::default(),
        );
        assert!(!requires_live_source(&unbound));
        assert!(!refresh_pending_record(
            &mut unbound,
            None,
            &HashSet::new(),
            now(),
            |_| false
        ));
    }

    #[test]
    fn closed_tmux_windows_expire_completions_before_the_identity_scan() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("notifications.sqlite")).unwrap();
        let source = NfnSource {
            pane_id: Some("%10".into()),
            job_id: Some("project/job".into()),
            ..Default::default()
        };
        let (completion, _) = store
            .send(request_for_completion(source.clone()), None)
            .unwrap();
        let (job, _) = store
            .send(
                job_request("project/job", "failed", Some("run"), source),
                None,
            )
            .unwrap();
        let (live, _) = store
            .send(
                request_for_completion(NfnSource {
                    pane_id: Some("%11".into()),
                    ..Default::default()
                }),
                None,
            )
            .unwrap();
        let records = store.pending().unwrap();
        let invalid = closed_pending_sources(&records, || Ok("%11\n%100\n".into()));
        assert_eq!(invalid, HashSet::from([completion.id.clone()]));
        assert_eq!(
            closed_pending_sources(&records, || {
                Err("no server running on /tmp/tmux-test/default".into())
            }),
            HashSet::from([completion.id.clone(), live.id.clone()])
        );
        for mut record in records {
            let invalid_source = invalid.contains(&record.id);
            if refresh_pending_record(&mut record, None, &HashSet::new(), now(), |_| {
                !invalid_source
            }) {
                store.save(&mut record).unwrap();
            }
        }
        assert_eq!(store.get(&completion.id).unwrap().status, "expired");
        assert_eq!(store.get(&job.id).unwrap().status, "pending");
        assert_eq!(store.get(&live.id).unwrap().status, "pending");
        assert_eq!(store.pending_count().unwrap(), 2);
        assert!(closed_pending_sources(&store.pending().unwrap(), || {
            Err("tmux unavailable".into())
        })
        .is_empty());
    }

    #[test]
    fn closed_pane_scan_skips_prompts_failed_jobs_and_managed_sessions() {
        let prompt = pending_permission();
        let mut job = prompt.clone();
        job.question_id = None;
        job.request = job_request(
            "project/job",
            "failed",
            Some("run"),
            NfnSource {
                pane_id: Some("%10".into()),
                ..Default::default()
            },
        );
        let mut managed = prompt.clone();
        managed.question_id = None;
        managed.request.source.pane_id = Some("managed-session".into());
        assert!(
            closed_pending_sources(&[prompt, job, managed], || panic!("no tmux candidates"))
                .is_empty()
        );
    }

    #[test]
    fn hermes_job_resume_keeps_its_profile() {
        let mut source = NfnSource {
            provider: Some("hermes".into()),
            provider_home: Some("/home/me/.hermes/profiles/work".into()),
            session_id: Some("conversation".into()),
            ..Default::default()
        };
        assert_eq!(
            session_resume_command(&source).unwrap(),
            "HERMES_HOME='/home/me/.hermes/profiles/work' hermes chat --resume 'conversation'"
        );
        source.provider_home = Some("/home/me/.hermes".into());
        assert_eq!(
            session_resume_command(&source).unwrap(),
            "HERMES_HOME='/home/me/.hermes' hermes --profile default chat --resume 'conversation'"
        );
    }

    #[test]
    fn live_permissions_survive_metadata_lookup_failures_and_resolve_with_the_prompt() {
        let mut record = pending_permission();
        let questions = HashSet::from(["live-prompt".into()]);
        for timestamp in [10_000, 20_000, 300_000] {
            assert!(!refresh_pending_record(
                &mut record,
                Some(&questions),
                &HashSet::new(),
                timestamp,
                |_| { panic!("live permission lifetime must not depend on session metadata") }
            ));
            assert_eq!(record.status, "pending");
            assert!(record.error.is_none());
        }
        assert!(!refresh_pending_record(
            &mut record,
            None,
            &HashSet::new(),
            310_000,
            |_| false
        ));
        assert!(refresh_pending_record(
            &mut record,
            Some(&HashSet::new()),
            &HashSet::new(),
            320_000,
            |_| false
        ));
        assert_eq!(record.status, "resolved");
    }

    #[test]
    fn auto_yes_resolves_live_permissions_before_the_next_prompt_scan() {
        let questions = HashSet::from(["live-prompt".into()]);
        let auto_yes = HashSet::from(["%10".into()]);
        for current in [None, Some(&questions)] {
            let mut record = pending_permission();
            assert!(refresh_pending_record(
                &mut record,
                current,
                &auto_yes,
                10_000,
                |_| panic!("auto-yes does not depend on session metadata")
            ));
            assert_eq!(record.status, "resolved");
            assert!(record.response.is_none());
            assert!(!refresh_pending_record(
                &mut record,
                Some(&questions),
                &HashSet::new(),
                20_000,
                |_| true
            ));
            assert_eq!(record.status, "resolved");
        }
    }

    #[test]
    fn auto_yes_only_handles_detected_pending_permissions_for_its_pane() {
        let questions = HashSet::from(["live-prompt".into()]);
        let auto_yes = HashSet::from(["%10".into()]);
        let mut other_pane = pending_permission();
        other_pane.request.source.pane_id = Some("%11".into());
        let mut explicit_request = pending_permission();
        explicit_request.question_id = None;
        let mut delivering = pending_permission();
        delivering.status = "delivering".into();
        for mut record in [other_pane, explicit_request, delivering] {
            let before = record.clone();
            assert!(!refresh_pending_record(
                &mut record,
                Some(&questions),
                &auto_yes,
                10_000,
                |_| true
            ));
            assert_eq!(record, before);
        }
    }

    #[test]
    fn auto_yes_keeps_planning_questions_pending_until_the_form_closes() {
        let questions = HashSet::from(["live-prompt".into()]);
        let auto_yes = HashSet::from(["%10".into()]);
        for current in [None, Some(&questions)] {
            let mut record = pending_permission();
            record.request.data["requires_manual_answer"] = json!(true);
            assert!(!refresh_pending_record(
                &mut record,
                current,
                &auto_yes,
                10_000,
                |_| panic!("planning question lifetime does not depend on session metadata")
            ));
            assert_eq!(record.status, "pending");
            assert!(refresh_pending_record(
                &mut record,
                Some(&HashSet::new()),
                &auto_yes,
                20_000,
                |_| true
            ));
            assert_eq!(record.status, "resolved");
        }
    }

    #[test]
    fn auto_yes_handling_survives_restart_and_keeps_the_permission_in_history() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("notifications.sqlite");
        let id = {
            let store = Store::open(&path).unwrap();
            let permission = pending_permission();
            let (mut record, _) = store
                .send(permission.request, permission.question_id)
                .unwrap();
            assert!(refresh_pending_record(
                &mut record,
                None,
                &HashSet::from(["%10".into()]),
                now(),
                |_| true
            ));
            store.save(&mut record).unwrap();
            assert_eq!(store.pending_count().unwrap(), 0);
            record.id
        };
        let store = Store::open(&path).unwrap();
        assert!(store.pending_page(0).unwrap().is_empty());
        assert_eq!(store.get(&id).unwrap().status, "resolved");
        assert_eq!(store.list(0).unwrap()[0].id, id);
    }

    #[test]
    fn explicit_expiry_and_non_prompt_source_checks_still_apply() {
        let auto_yes = HashSet::new();
        let mut record = pending_permission();
        record.request.expires_at = Some(5_000);
        assert!(refresh_pending_record(
            &mut record,
            None,
            &auto_yes,
            5_000,
            |_| true
        ));
        assert_eq!(record.status, "expired");

        let mut record = pending_permission();
        record.question_id = None;
        assert!(!refresh_pending_record(
            &mut record,
            None,
            &auto_yes,
            10_000,
            |_| true
        ));
        assert!(refresh_pending_record(
            &mut record,
            None,
            &auto_yes,
            20_000,
            |_| false
        ));
        assert_eq!(record.status, "expired");
        assert!(record.error.is_some());

        let mut record = pending_permission();
        record.question_id = None;
        record.request.source.job_id = Some("project/job".into());
        assert!(refresh_pending_record(
            &mut record,
            None,
            &auto_yes,
            20_000,
            |_| false
        ));
        assert_eq!(record.status, "expired");
    }

    #[test]
    fn completions_use_update_cards_and_their_own_notification_settings() {
        let source = NfnSource {
            pane_id: Some("%13".into()),
            session_id: Some("conversation".into()),
            task: Some("Fix notifications".into()),
            ..Default::default()
        };
        let request = request_for_completion(source.clone());
        assert_eq!(request.source, source);
        assert_eq!(request.title, "Fix notifications finished");
        assert_eq!(request.template, "update");
        assert_eq!(request.data["event"], "agent_finished");
        assert_eq!(request.actions[0].kind, "focus");
        assert_eq!(request.actions[1].id, "acknowledge");
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("notifications.sqlite")).unwrap();
        let (record, _) = store.send(request, None).unwrap();
        assert!(record.question_id.is_none());
        let mut settings: crate::config::settings::AppSettings =
            serde_json::from_str("{}").unwrap();
        settings.notify_questions_local = false;
        assert!(settings.notify_agent_completion_remote);
        assert!(local_enabled(&settings, &record));
        settings.notify_agent_completion_local = false;
        settings.notify_questions_local = true;
        assert!(!local_enabled(&settings, &record));
        // An unread update must not deduplicate the next completion.
        assert!(store.send(request_for_completion(source), None).unwrap().1);
    }

    #[test]
    fn resuming_an_agent_resolves_its_read_and_unread_completions_only() {
        use crate::ipc::AgentActivity;

        for (working, asking) in [(true, false), (false, true)] {
            let directory = tempfile::tempdir().unwrap();
            let store = Store::open(&directory.path().join("notifications.sqlite")).unwrap();
            let source = NfnSource {
                pane_id: Some("%13".into()),
                session_id: Some("conversation".into()),
                ..Default::default()
            };
            let mut completions = Vec::new();
            for read_at in [None, Some(now())] {
                let (mut record, _) = store
                    .send(request_for_completion(source.clone()), None)
                    .unwrap();
                record.read_at = read_at;
                store.save(&mut record).unwrap();
                completions.push(record);
            }
            let (other, _) = store
                .send(
                    request_for_completion(NfnSource {
                        pane_id: Some("%14".into()),
                        ..Default::default()
                    }),
                    None,
                )
                .unwrap();
            let (update, _) = store
                .send(
                    NfnRequest {
                        title: "Review this change".into(),
                        template: "update".into(),
                        source: source.clone(),
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
            let (question, _) = store
                .send(
                    NfnRequest {
                        title: "Allow this command?".into(),
                        source: source.clone(),
                        ..Default::default()
                    },
                    Some("live-prompt".into()),
                )
                .unwrap();
            let mut activity = vec![AgentActivity {
                pane_id: "%13".into(),
                working: false,
                asking: false,
                background: false,
                last_action_at_ms: None,
                last_input_at_ms: None,
                alert: None,
            }];
            assert!(!resolve_resumed_completions(&store, &activity).unwrap());
            assert!(!resolve_resumed_completions(&store, &[]).unwrap());
            activity[0].working = working;
            activity[0].asking = asking;
            assert!(resolve_resumed_completions(&store, &activity).unwrap());
            assert!(!resolve_resumed_completions(&store, &activity).unwrap());
            for completion in completions {
                let resolved = store.get(&completion.id).unwrap();
                assert_eq!(resolved.status, "resolved");
                assert_eq!(resolved.read_at, completion.read_at);
            }
            for record in [other, update, question] {
                assert_eq!(store.get(&record.id).unwrap().status, "pending");
            }
            let (next_turn, _) = store.send(request_for_completion(source), None).unwrap();
            assert!(next_turn.pending());
        }
    }

    #[test]
    fn new_actions_resolve_completions_even_when_the_agent_is_not_marked_working() {
        use crate::ipc::AgentActivity;

        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("notifications.sqlite")).unwrap();
        let source = NfnSource {
            pane_id: Some("%13".into()),
            ..Default::default()
        };
        let (completion, _) = store
            .send(request_for_completion(source.clone()), None)
            .unwrap();
        let (other, _) = store
            .send(
                request_for_completion(NfnSource {
                    pane_id: Some("%14".into()),
                    ..Default::default()
                }),
                None,
            )
            .unwrap();
        let (update, _) = store
            .send(
                NfnRequest {
                    title: "Review this change".into(),
                    template: "update".into(),
                    source: source.clone(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let mut activity = vec![AgentActivity {
            pane_id: "%13".into(),
            working: false,
            asking: false,
            background: false,
            last_action_at_ms: None,
            last_input_at_ms: None,
            alert: Some("Context compacting".into()),
        }];
        for timestamp in [
            None,
            Some(completion.created_at as u64 - 1),
            Some(completion.created_at as u64),
        ] {
            activity[0].last_action_at_ms = timestamp;
            assert!(!resolve_resumed_completions(&store, &activity).unwrap());
        }
        activity[0].last_action_at_ms = Some(completion.created_at as u64 + 1);
        assert!(resolve_resumed_completions(&store, &activity).unwrap());
        assert_eq!(store.get(&completion.id).unwrap().status, "resolved");
        assert!(store.get(&completion.id).unwrap().response.is_none());
        for record in [other, update] {
            assert_eq!(store.get(&record.id).unwrap().status, "pending");
        }
        // The action that cleared the previous turn must not clear the next completion.
        let (mut next, _) = store.send(request_for_completion(source), None).unwrap();
        next.created_at = completion.created_at + 2;
        store.save(&mut next).unwrap();
        assert!(!resolve_resumed_completions(&store, &activity).unwrap());
        assert!(store.get(&next.id).unwrap().pending());
    }

    #[test]
    fn completion_labels_follow_the_same_agent_when_its_pane_moves() {
        let original = NfnSource {
            pane_id: Some("%61".into()),
            pane_pid: Some("73589".into()),
            agent_pid: Some("74970".into()),
            session_id: Some("tskr-conversation".into()),
            provider: Some("codex".into()),
            group: Some("clawtab".into()),
            window_name: Some("mobile".into()),
            task: Some("Add iOS idea validation".into()),
            ..Default::default()
        };
        let mut record = pending_permission();
        record.request.data = json!({"event":"agent_finished"});
        record.request.source = original.clone();
        let mut current = original.clone();
        current.group = Some("tskr".into());
        current.window_name = Some("Add iOS idea validation".into());
        current.window_panes = Some(3);
        current.pane_title = Some("Add idea validation to iOS and web | tskr".into());
        assert!(refresh_completion_labels(&mut record, &current));
        assert_eq!(record.request.source.group.as_deref(), Some("tskr"));
        assert_eq!(record.request.source.window_name, current.window_name);
        assert_eq!(record.request.source.window_panes, Some(3));
        assert_eq!(record.request.source.pane_id, original.pane_id);
        assert_eq!(record.request.source.session_id, original.session_id);
        assert_eq!(record.request.source.task, original.task);
        assert!(!refresh_completion_labels(&mut record, &current));
        current.session_id = Some("replacement-conversation".into());
        current.group = Some("other-project".into());
        assert!(!refresh_completion_labels(&mut record, &current));
        assert_eq!(record.request.source.group.as_deref(), Some("tskr"));
        record.request.data = json!({"event":"custom-update"});
        current.session_id = original.session_id;
        assert!(!refresh_completion_labels(&mut record, &current));
    }

    #[test]
    fn question_cards_name_the_pane_session_unless_a_job_owns_the_pane() {
        let mut question: ClaudeQuestion = serde_json::from_value(json!({
            "pane_id": "%1", "question_id": "q", "cwd": "/tmp/project",
            "tmux_session": "work", "window_name": "policies",
            "context_lines": "Do you want to proceed?", "options": [], "matched_group": "jobs",
        }))
        .unwrap();
        let group = |question: &ClaudeQuestion, pane: Option<&str>| {
            question_group(question, pane.map(str::to_owned))
        };
        assert_eq!(group(&question, Some("work")).as_deref(), Some("work"));
        assert_eq!(group(&question, Some("mine")).as_deref(), Some("mine"));
        assert_eq!(group(&question, None).as_deref(), Some("work"));
        question.matched_job = Some("jobs/cleanup".into());
        assert_eq!(group(&question, Some("work")).as_deref(), Some("jobs"));
        question.matched_job = None;
        question.tmux_session = String::new();
        assert_eq!(group(&question, None).as_deref(), Some("jobs"));
    }

    #[test]
    fn reported_labels_preserve_the_bound_agent_and_tmux_metadata() {
        let source = NfnSource {
            pane_id: Some("%1".into()),
            agent_pid: Some("42".into()),
            group: Some("project".into()),
            window_name: Some("Current tmux title".into()),
            ..Default::default()
        };
        let unchanged = merge_reported_source(source.clone(), NfnSource::default());
        assert_eq!(unchanged.group, source.group);
        let reported = serde_json::from_value(json!({"group":"Custom group", "agent_title":"Reported title", "agent_pid":"wrong", "window_name":"wrong"})).unwrap();
        let merged = merge_reported_source(source, reported);
        assert_eq!(merged.group.as_deref(), Some("Custom group"));
        assert_eq!(merged.agent_title.as_deref(), Some("Reported title"));
        assert_eq!(merged.window_name.as_deref(), Some("Current tmux title"));
        assert_eq!(merged.agent_pid.as_deref(), Some("42"));
    }

    #[test]
    fn job_folder_rejects_paths_outside_the_job_directory() {
        for job in ["", "/tmp", "../outside", "project/../../outside"] {
            assert!(job_directory(job).is_err());
        }
    }
    #[test]
    fn focus_finds_a_terminal_when_the_agent_session_is_detached() {
        let clients = "10|/dev/ttys001|101|$1\n20|/dev/ttys002|202|$2";
        let selected = select_terminal_client(clients, None, "$4").unwrap();
        assert_eq!(selected.tty, "/dev/ttys002");
        assert_eq!(selected.pid, 202);
        assert_eq!(
            select_terminal_client(clients, Some("/dev/closed"), "$1")
                .unwrap()
                .tty,
            "/dev/ttys001"
        );
        assert_eq!(
            select_terminal_client(clients, Some("/dev/ttys001"), "$2")
                .unwrap()
                .tty,
            "/dev/ttys001"
        );
        assert!(select_terminal_client("", None, "$4").is_none());
    }

    #[test]
    fn source_binding_rejects_an_agent_restart_inside_the_same_shell() {
        let source = NfnSource {
            pane_pid: Some("10".into()),
            process_started_at: Some(1),
            agent_pid: Some("20".into()),
            agent_started_at: Some(2),
            provider: Some("codex".into()),
            ..Default::default()
        };
        let mut current = source.clone();
        assert!(same_source(&source, &current));
        current.agent_pid = Some("21".into());
        assert!(!same_source(&source, &current));
        current = source.clone();
        current.agent_started_at = Some(3);
        assert!(!same_source(&source, &current));
        current = source.clone();
        current.provider = Some("claude".into());
        assert!(!same_source(&source, &current));
        let mut source = source;
        source.session_id = Some("session-1".into());
        current = source.clone();
        current.session_id = Some("session-2".into());
        assert!(!same_source(&source, &current));
    }

    #[test]
    fn closing_message_sessions_accepts_missing_and_replaced_sessions() {
        let source = NfnSource {
            pane_id: Some("%1".into()),
            ..Default::default()
        };
        for error in [
            "tmux returned an invalid pane process id",
            "The originating agent session has changed",
        ] {
            assert!(close_message_session(
                &source,
                |_| Err(error.into()),
                |_| panic!("must not kill a missing or replacement session")
            )
            .is_ok());
        }
        assert!(close_message_session(
            &NfnSource::default(),
            |_| panic!("no pane"),
            |_| panic!("no pane")
        )
        .is_ok());
        assert!(close_message_session(
            &source,
            |_| Ok(()),
            |pane| {
                assert_eq!(pane, "%1");
                Ok(())
            }
        )
        .is_ok());
        assert!(close_message_session(&source, |_| Ok(()), |_| Err("kill failed".into())).is_err());
        let mut checks = 0;
        assert!(close_message_session(
            &source,
            |_| {
                checks += 1;
                if checks == 1 {
                    Ok(())
                } else {
                    Err("closed".into())
                }
            },
            |_| Err("pane disappeared".into())
        )
        .is_ok());
    }

    #[test]
    fn source_checks_reuse_pane_identity_without_loading_card_metadata() {
        let source = NfnSource {
            pane_id: Some("%1".into()),
            pane_pid: Some("10".into()),
            process_started_at: Some(1),
            agent_pid: Some("20".into()),
            agent_started_at: Some(2),
            provider: Some("codex".into()),
            session_id: Some("session-1".into()),
            ..Default::default()
        };
        let mut validator = SourceValidator::default();
        validator.sources.insert("%1".into(), Ok(source.clone()));
        for index in 0..225 {
            let mut record_source = source.clone();
            record_source.task = Some(format!("Historical card {index}"));
            record_source.cwd = Some("/no-longer-mounted/worktree".into());
            record_source.client_tty = Some("/dev/closed-terminal".into());
            assert!(validator.validate(&record_source).is_ok());
        }
        let mut stale = source;
        stale.session_id = Some("session-2".into());
        assert!(validator.validate(&stale).is_err());
        assert!(
            validator.snapshot.is_none(),
            "cached panes need no new process snapshot"
        );
    }
}

fn record_pinned(record: &NfnRecord, pins: &[String]) -> bool {
    let source = &record.request.source;
    pins.iter().any(|key| {
        key.strip_prefix("pane:")
            .is_some_and(|pane| source.pane_id.as_deref() == Some(pane))
            || key
                .strip_prefix("job:")
                .is_some_and(|job| source.job_id.as_deref() == Some(job))
    })
}

fn pending_surface_page(records: Vec<NfnRecord>, pins: &[String]) -> Vec<NfnRecord> {
    records
        .into_iter()
        .filter(|record| record.dismissed_at.is_none() && !record.ignored)
        .enumerate()
        .filter_map(|(index, record)| {
            (index < 50
                || (record_pinned(&record, pins)
                    && record.request.data["event"] == "agent_finished"))
                .then_some(record)
        })
        .collect()
}

fn surface_record(record: NfnRecord, pins: &[String]) -> Value {
    let job_available = record
        .request
        .source
        .job_id
        .as_deref()
        .is_none_or(|job| job_directory(job).is_ok());
    let pinned = record_pinned(&record, pins);
    let mut value = json!(record);
    value["pinned"] = json!(pinned);
    value["details_available"] = json!(job_available);
    value
}

fn surface_records(records: Vec<NfnRecord>, pins: &[String]) -> Vec<Value> {
    records
        .into_iter()
        .map(|record| surface_record(record, pins))
        .collect()
}

fn job_directory(job: &str) -> Result<std::path::PathBuf, String> {
    if job.is_empty()
        || std::path::Path::new(job)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err("Invalid job identifier".into());
    }
    let directory = crate::config::jobs::JobsConfig::jobs_dir_public()
        .ok_or("Could not determine job directory")?
        .join(job);
    if !directory.is_dir() {
        return Err("This job folder no longer exists".into());
    }
    Ok(directory)
}

async fn bmux_command(args: &[&str]) -> Result<Value, String> {
    let executable = crate::tools::which("bmux").ok_or("BMUX is not installed")?;
    let mut command = tokio::process::Command::new(executable);
    // The CLI uses /usr/bin/env node; GUI launch environments may omit its directory.
    let mut paths: Vec<_> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    for binary in ["node", "bmux"] {
        if let Some(path) = crate::tools::which(binary) {
            if let Some(directory) = std::path::Path::new(&path).parent() {
                if !paths.iter().any(|path| path == directory) {
                    paths.push(directory.to_path_buf());
                }
            }
        }
    }
    if let Ok(path) = std::env::join_paths(paths) {
        command.env("PATH", path);
    }
    command.args(args).kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(15), command.output())
        .await
        .map_err(|_| "BMUX did not respond".to_string())?
        .map_err(|error| format!("Could not open BMUX: {error}"))?;
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "BMUX returned an invalid response".to_string())?;
    if !output.status.success() || value["ok"] != true {
        return Err(value["error"]
            .as_str()
            .unwrap_or("Could not open browser session")
            .to_string());
    }
    Ok(value["result"].clone())
}

async fn open_browser(source: &NfnSource) -> Result<(), String> {
    let pane = source
        .browser_pane_id
        .as_deref()
        .ok_or("This message has no browser pane")?;
    let session = source
        .browser_session
        .as_deref()
        .ok_or("This message has no browser session")?;
    let client = bmux_command(&["attach-session", "-t", session]).await?;
    let id = client["id"]
        .as_str()
        .ok_or("BMUX returned no browser client")?;
    bmux_command(&["select-pane", "-c", id, "-t", pane]).await?;
    Ok(())
}

async fn reveal_job(job: &str) -> Result<(), String> {
    let directory = job_directory(job)?;
    #[cfg(target_os = "macos")]
    let status = tokio::process::Command::new("open")
        .arg("-R")
        .arg(directory)
        .status()
        .await;
    #[cfg(not(target_os = "macos"))]
    let status = tokio::process::Command::new("xdg-open")
        .arg(directory)
        .status()
        .await;
    if !status.map_err(|e| e.to_string())?.success() {
        return Err("Could not open the job folder".into());
    }
    Ok(())
}

async fn open_notification_settings() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = tokio::process::Command::new("open");
        command.args(["-b", "cc.clawtab"]);
        command
    };
    #[cfg(not(target_os = "macos"))]
    let mut command = tokio::process::Command::new("xdg-open");
    if !command
        .arg("clawtab://settings/notifications")
        .status()
        .await
        .map_err(|e| e.to_string())?
        .success()
    {
        return Err("Could not open notification settings".into());
    }
    Ok(())
}

async fn focus_source(source: &NfnSource) -> Result<(), String> {
    let tmux = |args: &[&str]| tmux_at(source.tmux_socket.as_deref(), args);
    let pane = source
        .pane_id
        .as_deref()
        .ok_or("This request has no agent pane")?;
    if crate::managed::is_managed(pane) {
        return match ipc::send_desktop_command(ipc::DesktopIpcCommand::OpenPane {
            pane_id: pane.into(),
        })
        .await?
        {
            ipc::IpcResponse::Error(error) => Err(error),
            _ => {
                native::activate_clawtab();
                Ok(())
            }
        };
    }
    let session = tmux(&["display-message", "-t", pane, "-p", "#{session_id}"])?;
    let clients = tmux(&[
        "list-clients",
        "-F",
        "#{client_activity}|#{client_tty}|#{client_pid}|#{session_id}",
    ])?;
    let client = select_terminal_client(&clients, source.client_tty.as_deref(), &session)
        .ok_or("No terminal is attached to tmux. Attach a terminal, then open the agent again.")?;
    let origin = terminal_app_pid(client.pid);
    tmux(&[
        "switch-client",
        "-c",
        client.tty,
        "-t",
        &session,
        ";",
        "select-window",
        "-t",
        pane,
        ";",
        "select-pane",
        "-t",
        pane,
    ])?;
    if let Some(pid) = origin {
        native::activate(pid);
    }
    Ok(())
}

struct TerminalClient<'a> {
    tty: &'a str,
    pid: u32,
}

fn select_terminal_client<'a>(
    clients: &'a str,
    preferred_tty: Option<&str>,
    target_session: &str,
) -> Option<TerminalClient<'a>> {
    clients
        .lines()
        .filter_map(|line| {
            let parts: Vec<_> = line.split('|').collect();
            if parts.len() != 4 || parts[1].is_empty() {
                return None;
            }
            Some((
                (
                    preferred_tty == Some(parts[1]),
                    parts[3] == target_session,
                    parts[0].parse::<u64>().ok()?,
                ),
                TerminalClient {
                    tty: parts[1],
                    pid: parts[2].parse().ok()?,
                },
            ))
        })
        .max_by_key(|(priority, _)| *priority)
        .map(|(_, client)| client)
}

fn terminal_app_pid(mut pid: u32) -> Option<u32> {
    for _ in 0..20 {
        let (parent, program) = crate::agent_session::parent_and_program(pid)?;
        if program.contains(".app/Contents/MacOS/") {
            return Some(pid);
        }
        if parent <= 1 || parent == pid {
            return None;
        }
        pid = parent;
    }
    None
}

/// The active tmux pane in the frontmost terminal, unless its windows show
/// different panes.
fn terminal_viewed_pane(frontmost: u32) -> Option<String> {
    let clients = tmux(&["list-clients", "-F", "#{client_pid}|#{pane_id}"]).ok()?;
    let mut panes = clients
        .lines()
        .filter_map(|line| {
            let (pid, pane) = line.split_once('|')?;
            Some((pid.parse::<u32>().ok()?, pane))
        })
        .filter(|(pid, _)| terminal_app_pid(*pid) == Some(frontmost))
        .map(|(_, pane)| pane);
    let first = panes.next()?;
    panes.all(|pane| pane == first).then(|| first.to_string())
}

fn message_pane_focused(pane: &MessagePane, frontmost: u32) -> bool {
    let Ok(clients) = tmux_at(
        pane.tmux_socket.as_deref(),
        &[
            "list-clients",
            "-F",
            "#{client_control_mode}|#{client_pid}|#{pane_id}|#{pane_pid}|#{client_flags}|#{focus-events}",
        ],
    ) else {
        return false;
    };
    message_pane_in_clients(pane, &clients, |pid| terminal_app_pid(pid) == Some(frontmost))
}

fn message_pane_in_clients(
    pane: &MessagePane,
    clients: &str,
    is_frontmost: impl Fn(u32) -> bool,
) -> bool {
    let candidates: Vec<_> = clients
        .lines()
        .filter_map(|line| {
            let [control, pid, pane_id, pane_pid, flags, focus_events] =
                line.split('|').collect::<Vec<_>>().try_into().ok()?;
            if control != "0"
                || (focus_events == "1" && !flags.split(',').any(|flag| flag == "focused"))
            {
                return None;
            }
            let matches = pane_id == pane.pane_id
                && pane
                    .pane_pid
                    .as_deref()
                    .is_none_or(|expected| expected == pane_pid);
            Some((pid.parse().ok()?, matches))
        })
        .collect();
    // Skip terminal ancestry checks when none of the active clients could match.
    candidates.iter().any(|&(_, matches)| matches) && {
        let mut foreground = candidates
            .into_iter()
            .filter(|&(pid, _)| is_frontmost(pid))
            .map(|(_, matches)| matches);
        foreground.next() == Some(true) && foreground.all(|matches| matches)
    }
}

fn tail(path: &str) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let length = file.metadata().map_err(|e| e.to_string())?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(64 * 1024)))
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(64 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<_> = text.lines().rev().take(200).collect();
    Ok(lines.into_iter().rev().collect::<Vec<_>>().join("\n"))
}
