use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use tokio::time::{Instant, MissedTickBehavior};

use crate::config::jobs::{JobNotify, JobStatus, NotifyTarget};
use crate::history::HistoryStore;
use crate::relay::RelayHandle;
use crate::terminal_backend as tmux;

const POLL_INTERVAL_SECS: u64 = 2;
const CAPTURE_LINES: u32 = 80;

pub struct TelegramStream {
    pub bot_token: String,
    pub chat_id: i64,
}

pub struct MonitorParams {
    pub tmux_session: String,
    pub pane_id: String,
    pub run_id: String,
    pub job_id: String,
    pub group_name: String,
    pub slug: String,
    pub agent_group: Option<String>,
    pub agent_prompt_path: Option<std::path::PathBuf>,
    pub retired_one_shot: bool,
    pub kill_on_end: bool,
    pub telegram: Option<TelegramStream>,
    pub notify: JobNotify,
    pub notify_target: NotifyTarget,
    pub history: Arc<Mutex<HistoryStore>>,
    pub job_status: Arc<Mutex<HashMap<String, JobStatus>>>,
    pub notify_on_success: bool,
    pub settings: Arc<Mutex<crate::config::settings::AppSettings>>,
    pub telegram_chat_id: Option<i64>,
    pub relay: Arc<Mutex<Option<RelayHandle>>>,
    pub notifier: Option<Arc<dyn crate::notifications::Notifier>>,
    /// When true, skip the "job started" notification (used for reattach).
    pub is_reattach: bool,
    /// Pane IDs currently open in ClawTab's UI. Used to suppress `kill_on_end`
    /// when the user is looking at the pane.
    pub protected_panes: Arc<Mutex<HashSet<String>>>,
    /// External trigger id, set when this run was started via the triggers
    /// crate webhook. When set, the monitor reads `result_file` on finish and
    /// pushes a `DesktopMessage::TriggerResult` to the relay.
    pub trigger_id: Option<String>,
    pub result_file: Option<std::path::PathBuf>,
    /// Held from admission until this monitor finishes the pane.
    pub resource_lease: Option<crate::resource_policy::ResourceLease>,
}

fn format_elapsed(secs: u64) -> String {
    let mins = secs / 60;
    let s = secs % 60;
    format!("{}:{:02}", mins, s)
}

const IDLE_SEND_THRESHOLD: u32 = 5; // 5 ticks * 2s = 10 seconds
const MAX_LOG_LINES: usize = 40;
const MAX_ACCUMULATED_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_PENDING_LOG_BYTES: usize = 256 * 1024;

struct PollState {
    last_content: String,
    pending_diff: String,
    accumulated_log: String,
    stale_ticks: u32,
    idle_ticks: u32,
    source_saved: bool,
}

#[allow(clippy::too_many_lines)]
pub async fn monitor_pane(params: MonitorParams) {
    if params.resource_lease.is_some() || params.trigger_id.is_some() {
        let _ = std::process::Command::new("tmux")
            .args([
                "set-option",
                "-p",
                "-t",
                &params.pane_id,
                "@clawtab-move-restricted",
                "1",
            ])
            .output();
    }
    let use_telegram = params.notify_target == NotifyTarget::Telegram;
    let use_app = params.notify_target == NotifyTarget::App;
    let started_at = std::time::Instant::now();

    let initial_output = capture_trimmed(&params.tmux_session, &params.pane_id);
    let source_saved = capture_notification_source(&params, Some(&initial_output));
    notify_start(&params, use_telegram, use_app).await;
    let working_message_id = init_working_message(&params, use_telegram).await;

    let mut state = PollState {
        last_content: initial_output,
        pending_diff: String::new(),
        accumulated_log: String::new(),
        stale_ticks: 0,
        idle_ticks: 0,
        source_saved,
    };

    let completion = monitor_until_exit(
        &params,
        use_telegram,
        working_message_id,
        started_at,
        &mut state,
    )
    .await;
    let exit_code = completion.exit_code();

    finalize_telegram(&params, use_telegram, working_message_id).await;
    let full_output = compute_full_output(&params, state.accumulated_log);
    if !state.source_saved {
        capture_notification_source(&params, Some(&full_output));
    }
    if let Some(path) = save_log_file(
        &params.slug,
        &params.run_id,
        &full_output,
        params.agent_group.as_deref(),
        params.retired_one_shot,
    ) {
        let h = params.history.lock();
        let _ = h.update_log_path(&params.run_id, &path.to_string_lossy());
    }
    if crate::host::movement::retiring_pane(&params.pane_id) {
        let finished_at = Utc::now().to_rfc3339();
        let output =
            format!("{full_output}\nConversation moved to another machine; continue there.");
        let _ =
            params
                .history
                .lock()
                .update_finished(&params.run_id, &finished_at, None, &output, "");
        params
            .job_status
            .lock()
            .insert(params.slug.clone(), JobStatus::Idle);
        crate::relay::push_status_update(&params.relay, &params.slug, &JobStatus::Idle);
        if let Some(path) = params.agent_prompt_path.as_deref() {
            crate::agent::remove_agent_prompt(path);
        }
        return;
    }
    let trigger_result = params
        .trigger_id
        .as_ref()
        .map(|_| collect_trigger_result(&params, exit_code));
    let succeeded = exit_code == Some(0)
        && trigger_result
            .as_ref()
            .is_none_or(|result| result.status == "succeeded");
    if completion != PaneCompletion::Closed {
        maybe_kill_pane(&params);
    }
    finish_run(
        &params,
        &full_output,
        completion,
        use_telegram,
        use_app,
        succeeded,
    )
    .await;
    if let (Some(trigger_id), Some(result)) = (&params.trigger_id, trigger_result) {
        crate::relay::push_trigger_result(&params.relay, trigger_id, result);
    }
    if let Some(path) = params.agent_prompt_path.as_deref() {
        crate::agent::remove_agent_prompt(path);
    }

    log::info!(
        "[{}] Monitor finished for job '{}'",
        params.run_id,
        params.job_id
    );
}

fn capture_notification_source(params: &MonitorParams, output: Option<&str>) -> bool {
    let saved = params
        .history
        .lock()
        .notification_source(&params.run_id)
        .ok()
        .flatten();
    let Some(mut source) = crate::nfn::resolve_source(&params.pane_id, None)
        .ok()
        .or(saved)
    else {
        return false;
    };
    if source.session_id.is_none() {
        if let Some((provider, session)) =
            output.and_then(crate::agent_session::session_from_output)
        {
            source.provider = Some(provider.as_str().into());
            source.session_id = Some(session);
        }
    }
    source.job_id = Some(params.slug.clone());
    source.run_id = Some(params.run_id.clone());
    let has_session = source.session_id.is_some();
    match params
        .history
        .lock()
        .save_notification_source(&params.run_id, &source)
    {
        Ok(()) => has_session,
        Err(error) => {
            log::warn!("[{}] {error}", params.run_id);
            false
        }
    }
}

async fn notify_start(params: &MonitorParams, use_telegram: bool, use_app: bool) {
    if !params.notify.start || params.is_reattach {
        return;
    }
    let use_telegram = if use_telegram {
        if let Some(service) = crate::nfn::service() {
            service.job_message(
                &params.slug,
                "started",
                Some(&params.run_id),
                vec!["telegram".into()],
                params.telegram_chat_id,
            );
            false
        } else {
            true
        }
    } else {
        false
    };
    if use_telegram {
        if let Some(ref tg) = params.telegram {
            let text = crate::telegram::format_job_status_message(
                &params.group_name,
                &params.job_id,
                "started",
                None,
            );
            if let Err(e) = crate::telegram::send_message(&tg.bot_token, tg.chat_id, &text).await {
                log::error!(
                    "[{}] Failed to send start notification: {}",
                    params.run_id,
                    e
                );
            }
        }
    }
    if use_app {
        crate::relay::push_job_notification(&params.relay, &params.slug, "started", &params.run_id);
        if let Some(ref n) = params.notifier {
            n.notify_job_run(&params.slug, "started", &params.run_id);
        }
    }
}

async fn init_working_message(params: &MonitorParams, use_telegram: bool) -> Option<i64> {
    if !params.notify.working || !use_telegram || params.is_reattach {
        return None;
    }
    let tg = params.telegram.as_ref()?;
    match crate::telegram::send_message_returning_id(&tg.bot_token, tg.chat_id, "Working... 0:00")
        .await
    {
        Ok(mid) => Some(mid),
        Err(e) => {
            log::error!("[{}] Failed to send working message: {}", params.run_id, e);
            None
        }
    }
}

fn capture_trimmed(session: &str, pane_id: &str) -> String {
    tmux::capture_pane(session, pane_id, CAPTURE_LINES)
        .unwrap_or_default()
        .lines()
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaneCompletion {
    Exited(Option<i32>),
    Closed,
}

impl PaneCompletion {
    pub(super) fn exit_code(self) -> Option<i32> {
        match self {
            Self::Exited(code) => code,
            Self::Closed => None,
        }
    }
}

pub(super) fn pane_completion(
    state: Result<tmux::PaneProcessState, String>,
) -> Option<PaneCompletion> {
    match state {
        Ok(tmux::PaneProcessState::Exited(code)) => Some(PaneCompletion::Exited(code)),
        Ok(tmux::PaneProcessState::Missing) => Some(PaneCompletion::Closed),
        Ok(tmux::PaneProcessState::Running) | Err(_) => None,
    }
}

#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
async fn monitor_until_exit(
    params: &MonitorParams,
    use_telegram: bool,
    working_message_id: Option<i64>,
    started_at: std::time::Instant,
    state: &mut PollState,
) -> PaneCompletion {
    let pane = &params.pane_id;
    let wait_for_exit = || crate::tmux::wait_for_pane_exit(pane);
    let wait_for_output =
        || crate::tmux::capture_pane_on_activity(pane, CAPTURE_LINES, POLL_INTERVAL_SECS);
    let mut exit_event = std::pin::pin!(wait_for_exit());
    let mut output_event = std::pin::pin!(wait_for_output());
    let mut exit_events = true;
    let mut output_events = true;

    let mut reconcile_tick = monitor_interval(crate::tmux::PANE_RECONCILE_INTERVAL);
    let mut log_tick = monitor_interval(Duration::from_secs(POLL_INTERVAL_SECS));
    let mut working_tick = monitor_interval(Duration::from_secs(4 * POLL_INTERVAL_SECS));
    let show_working = params.notify.working && use_telegram && params.telegram.is_some();
    let mut changed_since_tick = false;

    // The command can finish before the monitor attaches, especially on reattach.
    let already_done = pane_completion(tmux::pane_process_state(pane));
    let completion = if let Some(completion) = already_done {
        completion
    } else {
        loop {
            tokio::select! {
                result = exit_event.as_mut(), if exit_events => {
                    let completion = pane_completion(tmux::pane_process_state(pane));
                    if let Some(completion) = completion {
                        break completion;
                    }
                    if let Err(error) = result {
                        exit_events = false;
                        log::debug!("[{}] tmux exit events unavailable: {error}", params.run_id);
                    } else {
                        exit_event.set(wait_for_exit());
                    }
                }
                result = output_event.as_mut(), if output_events => {
                    match result {
                        Ok(captured) => {
                            output_event.set(wait_for_output());
                            changed_since_tick |= record_capture(params, use_telegram, state, captured);
                        }
                        Err(error) => {
                            output_events = false;
                            log::debug!("[{}] tmux output events unavailable: {error}", params.run_id);
                        }
                    }
                }
                _ = reconcile_tick.tick() => {
                    let completion = pane_completion(crate::tmux::reconcile_pane_process_state(pane));
                    if let Some(completion) = completion {
                        break completion;
                    }
                    // Take an occasional sample for output during listener handoff
                    // or screen changes that do not emit an activity event.
                    if output_events {
                        if let Some(captured) = capture_or_break(params) {
                            changed_since_tick |= record_capture(params, use_telegram, state, captured);
                        }
                    }
                }
                _ = log_tick.tick(), if !output_events || !state.pending_diff.is_empty() => {
                    if !output_events {
                        if let Some(captured) = capture_or_break(params) {
                            changed_since_tick |= record_capture(params, use_telegram, state, captured);
                        }
                    }
                    if !changed_since_tick {
                        state.idle_ticks += 1;
                        if params.notify.logs && use_telegram {
                            maybe_flush_stale_pending(params, state).await;
                        }
                    }
                    changed_since_tick = false;
                    maybe_flush_idle_logs(params, use_telegram, state).await;
                }
                _ = working_tick.tick(), if show_working => {
                    update_working_message(params, working_message_id, started_at).await;
                }
            }
        }
    };

    if completion != PaneCompletion::Closed {
        if let Some(captured) = capture_or_break(params) {
            record_capture(params, use_telegram, state, captured);
        }
    }
    completion
}

fn monitor_interval(period: Duration) -> tokio::time::Interval {
    let mut timer = tokio::time::interval_at(Instant::now() + period, period);
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    timer
}

fn capture_or_break(params: &MonitorParams) -> Option<String> {
    match tmux::capture_pane(&params.tmux_session, &params.pane_id, CAPTURE_LINES) {
        Ok(c) => Some(c),
        Err(e) => {
            log::warn!(
                "[{}] Failed to capture pane {}: {}",
                params.run_id,
                params.pane_id,
                e
            );
            None
        }
    }
}

async fn update_working_message(
    params: &MonitorParams,
    working_message_id: Option<i64>,
    started_at: std::time::Instant,
) {
    let Some(tg) = params.telegram.as_ref() else {
        return;
    };
    let elapsed = started_at.elapsed().as_secs();
    let working_text = format!("Working... {}", format_elapsed(elapsed));
    if let Some(mid) = working_message_id {
        if let Err(e) =
            crate::telegram::edit_message_text(&tg.bot_token, tg.chat_id, mid, &working_text).await
        {
            log::warn!(
                "[{}] Failed to update working message: {}",
                params.run_id,
                e
            );
        }
    }
    let _ = crate::telegram::send_chat_action(&tg.bot_token, tg.chat_id, "typing").await;
}

fn record_capture(
    params: &MonitorParams,
    use_telegram: bool,
    state: &mut PollState,
    captured: String,
) -> bool {
    let trimmed = captured
        .lines()
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string();
    if !state.source_saved {
        state.source_saved = capture_notification_source(params, Some(&trimmed));
    }
    if trimmed == state.last_content || trimmed.is_empty() {
        return false;
    }
    let new_content = diff_content(&state.last_content, &trimmed);
    state.last_content = trimmed;
    state.stale_ticks = 0;
    update_idle_ticks_for_content(state, &new_content);
    accumulate_and_push_log(params, state, &new_content, use_telegram);
    true
}

fn update_idle_ticks_for_content(state: &mut PollState, new_content: &str) {
    let is_substantial = new_content
        .lines()
        .any(|line| line.chars().filter(|c| !c.is_whitespace()).count() >= 5);
    if is_substantial {
        state.idle_ticks = 0;
    } else {
        state.idle_ticks += 1;
    }
}

fn accumulate_and_push_log(
    params: &MonitorParams,
    state: &mut PollState,
    new_content: &str,
    use_telegram: bool,
) {
    if new_content.is_empty() {
        return;
    }
    if !state.accumulated_log.is_empty() {
        state.accumulated_log.push('\n');
    }
    state.accumulated_log.push_str(new_content);
    truncate_to_tail(&mut state.accumulated_log, MAX_ACCUMULATED_LOG_BYTES);
    crate::relay::push_log_chunk(&params.relay, &params.slug, new_content);
    if params.notify.logs && use_telegram {
        if state.pending_diff.is_empty() {
            state.pending_diff = new_content.to_string();
        } else {
            state.pending_diff.push('\n');
            state.pending_diff.push_str(new_content);
        }
        truncate_to_tail(&mut state.pending_diff, MAX_PENDING_LOG_BYTES);
    }
}

fn truncate_to_tail(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut remove = value.len() - max_bytes;
    while !value.is_char_boundary(remove) {
        remove += 1;
    }
    value.drain(..remove);
}

async fn maybe_flush_stale_pending(params: &MonitorParams, state: &mut PollState) {
    state.stale_ticks += 1;
    if state.stale_ticks < 2 || state.pending_diff.is_empty() {
        return;
    }
    if let Some(ref tg) = params.telegram {
        let msg = format!("<pre>{}</pre>", html_escape(&state.pending_diff));
        if let Err(e) = crate::telegram::send_message(&tg.bot_token, tg.chat_id, &msg).await {
            log::error!("[{}] Failed to send log snapshot: {}", params.run_id, e);
        }
    }
    state.pending_diff.clear();
    state.stale_ticks = 0;
    state.idle_ticks = 0;
}

async fn maybe_flush_idle_logs(params: &MonitorParams, use_telegram: bool, state: &mut PollState) {
    if !params.notify.logs
        || !use_telegram
        || state.idle_ticks < IDLE_SEND_THRESHOLD
        || state.pending_diff.is_empty()
    {
        return;
    }
    if let Some(ref tg) = params.telegram {
        let tail_lines: Vec<&str> = state.pending_diff.lines().collect();
        let start = tail_lines.len().saturating_sub(MAX_LOG_LINES);
        let snippet = tail_lines[start..].join("\n");
        if !snippet.trim().is_empty() {
            let msg = format!("<pre>{}</pre>", html_escape(&snippet));
            if let Err(e) = crate::telegram::send_message(&tg.bot_token, tg.chat_id, &msg).await {
                log::error!(
                    "[{}] Failed to send idle log snapshot: {}",
                    params.run_id,
                    e
                );
            }
        }
    }
    state.pending_diff.clear();
    state.idle_ticks = 0;
    state.stale_ticks = 0;
}

async fn finalize_telegram(
    params: &MonitorParams,
    use_telegram: bool,
    working_message_id: Option<i64>,
) {
    if !use_telegram {
        return;
    }
    if let (Some(tg), Some(mid)) = (params.telegram.as_ref(), working_message_id) {
        if let Err(e) = crate::telegram::delete_message(&tg.bot_token, tg.chat_id, mid).await {
            log::warn!(
                "[{}] Failed to delete working message: {}",
                params.run_id,
                e
            );
        }
    }
}

fn compute_full_output(params: &MonitorParams, accumulated_log: String) -> String {
    let full_output = tmux::capture_pane_full(&params.pane_id)
        .unwrap_or_default()
        .trim()
        .to_string();
    if full_output.is_empty() && !accumulated_log.is_empty() {
        log::info!(
            "[{}] Full pane capture was empty, using accumulated log ({} bytes)",
            params.run_id,
            accumulated_log.len(),
        );
        accumulated_log
    } else {
        full_output
    }
}

fn maybe_kill_pane(params: &MonitorParams) {
    if !params.kill_on_end {
        return;
    }
    let is_protected = params.protected_panes.lock().contains(&params.pane_id);
    if is_protected {
        log::warn!(
            "[{}] Skipping kill_on_end for pane {} - pane is open in ClawTab",
            params.run_id,
            params.pane_id,
        );
    } else if let Err(e) = tmux::kill_pane(&params.pane_id) {
        log::warn!(
            "[{}] Failed to kill pane {}: {}",
            params.run_id,
            params.pane_id,
            e
        );
    }
}

fn persist_finish(
    params: &MonitorParams,
    full_output: &str,
    exit_code: Option<i32>,
    succeeded: bool,
) {
    let finished_at = Utc::now().to_rfc3339();
    let new_status = if succeeded {
        JobStatus::Success {
            last_run: finished_at,
        }
    } else {
        JobStatus::Failed {
            last_run: finished_at,
            exit_code: exit_code.unwrap_or(-1),
        }
    };
    persist_run_status(params, full_output, exit_code, new_status);
}

async fn finish_run(
    params: &MonitorParams,
    full_output: &str,
    completion: PaneCompletion,
    use_telegram: bool,
    use_app: bool,
    succeeded: bool,
) {
    if completion == PaneCompletion::Closed {
        persist_run_status(params, full_output, None, JobStatus::Idle);
        return;
    }
    let exit_code = completion.exit_code();
    persist_finish(params, full_output, exit_code, succeeded);
    notify_finish(params, use_telegram, use_app, exit_code, succeeded).await;
}

fn persist_run_status(
    params: &MonitorParams,
    full_output: &str,
    exit_code: Option<i32>,
    new_status: JobStatus,
) {
    let finished_at = Utc::now().to_rfc3339();
    {
        let h = params.history.lock();
        if let Err(e) = h.update_finished(&params.run_id, &finished_at, exit_code, full_output, "")
        {
            log::error!("[{}] Failed to update history: {}", params.run_id, e);
        }
    }
    let mut status = params.job_status.lock();
    status.insert(params.slug.clone(), new_status.clone());
    drop(status);
    crate::relay::push_status_update(&params.relay, &params.slug, &new_status);
}

#[allow(clippy::too_many_lines)]
async fn notify_finish(
    params: &MonitorParams,
    use_telegram: bool,
    use_app: bool,
    exit_code: Option<i32>,
    succeeded: bool,
) {
    if params.notify.is_silent(&params.notify_target) {
        return;
    }
    if !succeeded {
        let local_enabled = params.settings.lock().notify_job_failures_local;
        crate::notifications::notify_job_failure(
            params.notifier.as_deref(),
            local_enabled,
            &params.slug,
            &params.run_id,
            exit_code,
        );
        let config = params.settings.lock().telegram.clone();
        crate::telegram::failure::enqueue(
            &params.history.lock(),
            config.as_ref(),
            crate::telegram::failure::JobFailure {
                run_id: &params.run_id,
                group: &params.group_name,
                job_id: &params.job_id,
                slug: &params.slug,
                chat_id: params.telegram_chat_id,
                exit_code,
            },
        );
    }
    if !params.notify.finish {
        return;
    }
    let status = if succeeded { "completed" } else { "failed" };
    let use_telegram = if use_telegram && succeeded && params.notify_on_success {
        if let Some(service) = crate::nfn::service() {
            service.job_message(
                &params.slug,
                status,
                Some(&params.run_id),
                vec!["telegram".into()],
                params.telegram_chat_id,
            );
            false
        } else {
            true
        }
    } else {
        use_telegram
    };
    if use_telegram && succeeded {
        if let Some(ref tg) = params.telegram {
            if params.notify_on_success {
                let text = crate::telegram::format_job_status_message(
                    &params.group_name,
                    &params.job_id,
                    status,
                    exit_code,
                );
                if let Err(e) =
                    crate::telegram::send_message(&tg.bot_token, tg.chat_id, &text).await
                {
                    log::error!(
                        "[{}] Failed to send completion notification: {}",
                        params.run_id,
                        e
                    );
                }
            }
        }
    }
    if use_app {
        let event = if succeeded {
            status.to_string()
        } else {
            exit_code
                .map(|code| format!("failed (exit {code})"))
                .unwrap_or_else(|| "failed".into())
        };
        crate::relay::push_job_notification(&params.relay, &params.slug, &event, &params.run_id);
        if succeeded {
            if let Some(ref n) = params.notifier {
                n.notify_job_run(&params.slug, status, &params.run_id);
            }
        }
    }
}

fn collect_trigger_result(
    params: &MonitorParams,
    exit_code: Option<i32>,
) -> crate::relay::TriggerResultPayload {
    let collected = super::executor::collect_result_file(params.result_file.as_deref());
    let success = trigger_succeeded(params.resource_lease.is_some(), exit_code, collected.status);
    crate::relay::TriggerResultPayload {
        status: if success {
            "succeeded".into()
        } else {
            "failed".into()
        },
        exit_code,
        result: collected.value,
        error: collected.error,
        result_status: Some(collected.status.into()),
        retry_at: None,
    }
}

#[cfg(test)]
#[path = "monitor_failure_tests.rs"]
mod failure_tests;

#[cfg(test)]
#[path = "monitor_lifecycle_tests.rs"]
mod lifecycle_tests;

fn trigger_succeeded(guarded: bool, exit_code: Option<i32>, result_status: &str) -> bool {
    exit_code == Some(0)
        && !matches!(result_status, "invalid_json" | "unreadable")
        && (!guarded || result_status == "valid")
}

pub(crate) fn save_log_file(
    slug: &str,
    run_id: &str,
    content: &str,
    agent_group: Option<&str>,
    retired_one_shot: bool,
) -> Option<std::path::PathBuf> {
    let config_dir = crate::config::config_dir()?;
    let dir = match agent_group {
        Some(group) => crate::agent::agent_logs_dir(group),
        None if retired_one_shot => config_dir.join("run-logs").join(slug),
        None => config_dir.join("jobs").join(slug).join("logs"),
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::error!("Failed to create log dir {}: {}", dir.display(), e);
        return None;
    }
    let path = dir.join(format!("{}.log", run_id));
    if let Err(e) = std::fs::write(&path, content) {
        log::error!("Failed to write log file {}: {}", path.display(), e);
        None
    } else {
        log::info!("Saved log to {}", path.display());
        Some(path)
    }
}

fn diff_content(previous: &str, current: &str) -> String {
    if previous.is_empty() {
        return current.to_string();
    }

    let prev_lines: Vec<&str> = previous.lines().collect();
    let curr_lines: Vec<&str> = current.lines().collect();

    // Try multiple anchor candidates from the end of previous capture.
    // If the last line is a common/empty string, try earlier lines.
    for anchor in prev_lines.iter().rev().filter(|l| !l.is_empty()) {
        if let Some(pos) = curr_lines.iter().rposition(|l| l == anchor) {
            return if pos + 1 < curr_lines.len() {
                curr_lines[pos + 1..].join("\n")
            } else {
                String::new()
            };
        }
    }

    // No anchor found -- buffer scrolled completely past the previous capture.
    // Return empty to avoid re-sending content that likely overlaps with what
    // was already sent in earlier ticks.
    String::new()
}

fn html_escape(s: &str) -> String {
    crate::telegram::strip_ansi(s)
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
