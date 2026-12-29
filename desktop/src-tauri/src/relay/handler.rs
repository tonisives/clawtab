use base64::Engine;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

use clawtab_protocol::{
    ClientMessage, DesktopMessage, JobPolicy, JobStatus as RemoteJobStatus, RemoteJob,
};

use crate::agent_session::ProcessProvider;
use crate::config::jobs::{JobStatus, JobType, JobsConfig};
use crate::events::EventSink;
use crate::history::HistoryStore;
use crate::job_context::JobContext;

use crate::pty::{OutputSink, SharedPtyManager};

use super::{job_to_remote, status_to_remote, RelayHandle};

/// Handle a message received from the relay server (forwarded from a mobile client).
/// Returns a JSON response string to send back, or None.
#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
pub async fn handle_incoming(
    text: &str,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &JobContext,
    pty_manager: &SharedPtyManager,
    event_sink: &dyn EventSink,
) -> Option<String> {
    let incoming: serde_json::Value = serde_json::from_str(text).ok()?;
    // Sent by the relay itself, which has no signing identity.
    if matches!(
        incoming["type"].as_str(),
        Some("welcome" | "resend_processes" | "resend_messages")
    ) {
        if let Some(handle) = ctx.relay.lock().as_ref() {
            match incoming["type"].as_str() {
                Some("resend_processes") => handle.resend_processes(),
                Some("resend_messages") => handle.resend_messages(),
                _ => handle.accept_updates(
                    incoming["process_updates"] == true,
                    incoming["message_updates"] == true,
                ),
            }
        }
        return None;
    }
    if incoming["type"] == "message_delivery_receipt" {
        if let (Some(service), Some(id), Some(status)) = (
            crate::nfn::service(),
            incoming["message_id"].as_str(),
            incoming["status"].as_str(),
        ) {
            let mut error = incoming["error"].as_str().map(str::to_owned);
            // Relays without calls deliver the message and say nothing about a ring.
            if incoming["rang"] != true && crate::calls::not_ringing(id) {
                error.get_or_insert_with(|| "No phone is set up for calls".into());
            }
            service.mobile_receipt(id, status, error).await;
        }
        return None;
    }
    if matches!(
        incoming["type"].as_str(),
        Some("secure_peer" | "secure_roster_result")
    ) {
        if crate::host::movement::receive_peer(&incoming, ctx)
            .await
            .is_err()
        {
            log::debug!("Secure peer frame rejected");
        }
        return None;
    }
    let info_request = (incoming["type"] == "host_request"
        && incoming["request"]["action"] == "info")
        || matches!(
            incoming["type"].as_str(),
            Some("unsubscribe_pty" | "unsubscribe_logs")
        );
    let authenticated = if crate::host::security::enabled()
        && (!info_request || !incoming["auth"].is_null())
    {
        let verified = crate::host::security::machine_id().and_then(|id| {
            crate::host::security::verify(
                &incoming["auth"],
                &id,
                chrono::Utc::now().timestamp_millis(),
            )
        });
        match verified {
            Ok(mut verified) => {
                // Transport IDs are assigned by the relay; execution fields come exclusively from signed bytes.
                verified.message["id"] = incoming["id"].clone();
                Some(verified)
            }
            Err(_) => return Some(serde_json::json!({"type":"error","id":incoming["id"],"code":"SECURE_COMMAND_REQUIRED","message":"Verify this client's identity on the machine before issuing secure commands"}).to_string()),
        }
    } else {
        None
    };
    let signed_text = authenticated.as_ref().map(|auth| auth.message.to_string());
    let text = signed_text.as_deref().unwrap_or(text);
    if let Some(pane) = authenticated
        .as_ref()
        .and_then(|auth| command_pane(&auth.message, &ctx.job_status.lock()))
    {
        if !matches!(
            auth_type(authenticated.as_ref()),
            Some("subscribe_pty" | "unsubscribe_pty" | "capture_pane" | "get_pane_stats")
        ) && crate::host::movement::pane_locked(&pane)
        {
            return Some(serde_json::json!({"type":"error","id":incoming["id"],"code":"MOVE_IN_PROGRESS","message":"This conversation is locked while Move verifies the handoff"}).to_string());
        }
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        if let (Some(pane), Some(execution)) =
            (value["pane_id"].as_str(), value["execution_id"].as_str())
        {
            if !crate::host::validate_execution(pane, execution) {
                return Some(serde_json::json!({"type":"error","id":value["id"],"code":"STALE_EXECUTION","message":"execution no longer exists"}).to_string());
            }
        }
    }
    if let Ok(command) = serde_json::from_str::<clawtab_protocol::HostCommand>(text) {
        if command.r#type == "host_request" {
            if let clawtab_protocol::HostRequest::Secure { envelope } = command.request {
                let result = async {
                    let auth = authenticated
                        .as_ref()
                        .ok_or("Authenticated encrypted command required")?;
                    let client = crate::host::security::trusted_client(&auth.client)?;
                    let identity = crate::host::security::Identity::load()?;
                    let plaintext = identity.open(&envelope, &client)?;
                    if plaintext["machine_id"] != crate::host::security::machine_id()? {
                        return Err("Encrypted command addressed to another machine".to_string());
                    }
                    let request: clawtab_protocol::HostRequest =
                        serde_json::from_value(plaintext["request"].clone())
                            .map_err(|_| "Invalid secure request")?;
                    let value = match crate::host::movement::execute(request, ctx).await {
                        Ok(value) => serde_json::json!({"result":value}),
                        Err(error) => serde_json::json!({"error":error}),
                    };
                    identity.seal(
                        &serde_json::json!({"request_id":plaintext["request_id"],"response":value}),
                        &client,
                    )
                }
                .await;
                return Some(match result {
                    Ok(value) => serde_json::json!({"type":"host_response","id":command.id,"result":{"secure":value}}),
                    Err(error) => serde_json::json!({"type":"host_response","id":command.id,"error":error}),
                }.to_string());
            }
            if matches!(
                command.request,
                clawtab_protocol::HostRequest::MoveSource { .. }
                    | clawtab_protocol::HostRequest::MovePreflight { .. }
                    | clawtab_protocol::HostRequest::MoveStart { .. }
                    | clawtab_protocol::HostRequest::MoveStatus { .. }
                    | clawtab_protocol::HostRequest::MoveCancel { .. }
                    | clawtab_protocol::HostRequest::MoveRecover { .. }
                    | clawtab_protocol::HostRequest::MoveRollback { .. }
            ) {
                return Some(serde_json::json!({"type":"host_response","id":command.id,"error":"Move requires encrypted commands"}).to_string());
            }
            let models = match &command.request {
                clawtab_protocol::HostRequest::SetModels { models } => Some(models.clone()),
                _ => None,
            };
            let result = crate::host::execute(command.request).await;
            if result.is_ok() {
                if let Some(models) = models {
                    ctx.settings.lock().enabled_models = models;
                }
            }
            let value = match result {
                Ok(value) => {
                    serde_json::json!({"type":"host_response","id":command.id,"result":value})
                }
                Err(error) => {
                    serde_json::json!({"type":"host_response","id":command.id,"error":error})
                }
            };
            return protected_response(value.to_string(), authenticated.as_ref());
        }
    }
    let raw: serde_json::Value = serde_json::from_str(text).ok()?;
    if let Some(result) = handle_managed_terminal(&raw, ctx) {
        return protected_response(result, authenticated.as_ref());
    }
    let mut operation_result = None;
    if matches!(
        raw["type"].as_str(),
        Some("run_agent" | "run_job" | "create_job")
    ) {
        if let Some(operation_id) = raw["operation_id"].as_str() {
            match crate::host::journal::claim(operation_id, &raw) {
                Ok(crate::host::journal::Claim::New(path)) => operation_result = Some(path),
                Ok(crate::host::journal::Claim::Existing(mut response)) => { response["id"] = raw["id"].clone(); return protected_response(response.to_string(), authenticated.as_ref()); },
                Err(error) => return Some(serde_json::json!({"type":"error","id":raw["id"],"code":"OPERATION_CONFLICT","message":error}).to_string()),
            }
        }
    }
    let msg: ClientMessage = match serde_json::from_str(text) {
        Ok(m) => m,
        Err(_) => {
            log::debug!("Relay: ignoring non-client message");
            return None;
        }
    };

    let response = dispatch_message(msg, jobs_config, ctx, pty_manager, event_sink).await;
    let serialized = serialize_response(response);
    if let (Some(path), Some(response)) = (operation_result, &serialized) {
        if let Err(error) = crate::host::journal::complete(&path, response) {
            log::error!("Could not persist launch acknowledgement: {error}");
        }
    }
    serialized.and_then(|value| protected_response(value, authenticated.as_ref()))
}

fn command_pane(
    message: &serde_json::Value,
    statuses: &HashMap<String, JobStatus>,
) -> Option<String> {
    if !matches!(
        message["type"].as_str(),
        Some("send_input" | "stop_job" | "run_job" | "delete_job")
    ) {
        return message["pane_id"].as_str().map(str::to_owned);
    }
    match statuses.get(message["name"].as_str()?) {
        Some(JobStatus::Running { pane_id, .. }) => pane_id.clone(),
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
fn handle_managed_terminal(raw: &serde_json::Value, ctx: &JobContext) -> Option<String> {
    use crate::managed::{self, Request, Response, Size};
    let pane = command_pane(raw, &ctx.job_status.lock())?;
    if !managed::is_managed(&pane) {
        return None;
    }
    let kind = raw["type"].as_str()?;
    if !matches!(
        kind,
        "take_control"
            | "renew_control"
            | "release_control"
            | "pty_input"
            | "pty_resize"
            | "tmux_pane_key"
            | "send_detected_process_input"
            | "send_input"
            | "start_agent_action"
    ) {
        return None;
    }
    let result = (|| -> Result<serde_json::Value, String> {
        let holder = raw["holder"]
            .as_str()
            .filter(|value| uuid::Uuid::parse_str(value).is_ok())
            .ok_or("terminal holder is missing")?
            .to_owned();
        let epoch = || {
            raw["control_epoch"]
                .as_u64()
                .ok_or_else(|| "terminal control changed; take control again".to_string())
        };
        let size = Size::new(
            raw["cols"].as_u64().unwrap_or(80).min(500) as u16,
            raw["rows"].as_u64().unwrap_or(24).min(300) as u16,
        );
        let request = match kind {
            "take_control" => Request::TakeControl { holder, size },
            "renew_control" => Request::RenewControl {
                holder,
                epoch: epoch()?,
            },
            "release_control" => Request::ReleaseControl {
                holder,
                epoch: epoch()?,
            },
            "pty_resize" => Request::RemoteResize {
                holder,
                epoch: epoch()?,
                size,
            },
            "pty_input" => Request::RemoteInput {
                holder,
                epoch: epoch()?,
                data: base64::engine::general_purpose::STANDARD
                    .decode(raw["data"].as_str().ok_or("missing input")?)
                    .map_err(|_| "invalid input")?,
            },
            "tmux_pane_key" => Request::RemoteInput {
                holder,
                epoch: epoch()?,
                data: crate::terminal_backend::key_bytes(
                    raw["key"].as_str().ok_or("missing key")?,
                )?,
            },
            "send_detected_process_input" | "send_input" => {
                let text = raw["text"].as_str().ok_or("missing input")?;
                let data = if let Some(freetext) = raw["freetext"].as_str() {
                    let mut data = crate::terminal_backend::key_bytes(text)?;
                    data.extend_from_slice(freetext.as_bytes());
                    data.push(b'\r');
                    data
                } else {
                    format!("{text}\r").into_bytes()
                };
                Request::RemoteInput {
                    holder,
                    epoch: epoch()?,
                    data,
                }
            }
            _ => {
                // Other agent actions still use their existing handlers after the owner validates authority.
                managed::request(
                    &pane,
                    Request::RenewControl {
                        holder,
                        epoch: epoch()?,
                    },
                )?;
                return Ok(serde_json::Value::Null);
            }
        };
        let result = managed::request(&pane, request)?;
        if matches!(kind, "take_control" | "renew_control" | "release_control") {
            let snapshot = crate::terminal_backend::snapshot(&pane)?;
            let control = match result {
                Response::Control { control } => control,
                _ => snapshot.control,
            };
            if let Some(relay) = ctx.relay.lock().as_ref() {
                let _ = relay.send_raw(serde_json::json!({"type":"terminal_control","pane_id":pane,"controller":control.holder,"control_epoch":control.epoch,"cols":snapshot.size.cols,"rows":snapshot.size.rows}).to_string());
            }
            Ok(
                serde_json::json!({"type":"control_ack","id":raw["id"],"controller":control.holder,"control_epoch":control.epoch}),
            )
        } else {
            let kind = match kind {
                "send_input" => "send_input_ack",
                "send_detected_process_input" => "send_detected_process_input_ack",
                _ => "sent",
            };
            Ok(serde_json::json!({"type":kind,"id":raw["id"],"success":true}))
        }
    })();
    match result {
        Ok(value) if value.is_null() => None,
        Ok(value) => Some(value.to_string()),
        Err(error) => Some(serde_json::json!({"type":"error","id":raw["id"],"message":error,"code":"TERMINAL_CONTROL_CHANGED"}).to_string()),
    }
}
fn auth_type(auth: Option<&crate::host::security::Authenticated>) -> Option<&str> {
    auth.and_then(|auth| auth.message["type"].as_str())
}
fn protected_response(
    text: String,
    auth: Option<&crate::host::security::Authenticated>,
) -> Option<String> {
    let Some(auth) = auth else {
        return Some(text);
    };
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let envelope = crate::host::security::trusted_client(&auth.client).and_then(|client| {
        crate::host::security::Identity::load()?.seal(
            &serde_json::json!({"request_id":auth.request_id,"response":value}),
            &client,
        )
    });
    Some(match envelope {
        Ok(envelope) => serde_json::json!({"type":"secure_response","id":value["id"],"envelope":envelope}),
        Err(_) => serde_json::json!({"type":"error","id":value["id"],"message":"Could not encrypt command response"}),
    }.to_string())
}

fn serialize_response(response: Option<DesktopMessage>) -> Option<String> {
    let resp = response?;
    match serde_json::to_string(&resp) {
        Ok(json) => {
            log::trace!("Relay response serialized");
            Some(json)
        }
        Err(e) => {
            log::error!("Failed to serialize relay response: {}", e);
            None
        }
    }
}

async fn dispatch_message(
    msg: ClientMessage,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &JobContext,
    pty_manager: &SharedPtyManager,
    event_sink: &dyn EventSink,
) -> Option<DesktopMessage> {
    match msg {
        ClientMessage::GetSettings { id, refresh_models } => {
            Some(handle_get_settings(id, &ctx.settings, refresh_models).await)
        }
        ClientMessage::GetUsage { id } => Some(handle_get_usage(id, ctx).await),
        ClientMessage::DetectProcesses { id } => {
            let processes = crate::process_snapshot::detect_processes_snapshot(
                jobs_config,
                &ctx.job_status,
                pty_manager,
            )
            .await;
            // Other clients follow the shared list, so move it forward first.
            let hash = ctx
                .relay
                .lock()
                .as_ref()
                .map(|handle| handle.send_processes(processes.clone()));
            Some(DesktopMessage::DetectedProcesses {
                id,
                processes,
                hash,
            })
        }
        ClientMessage::SubscribePty {
            id,
            pane_id,
            tmux_session,
            cols,
            rows,
        } => Some(handle_subscribe_pty(
            id,
            pane_id,
            tmux_session,
            cols,
            rows,
            pty_manager,
            &ctx.relay,
        )),
        other => dispatch_sync(other, jobs_config, ctx, pty_manager, event_sink).await,
    }
}

async fn handle_get_usage(id: String, ctx: &JobContext) -> DesktopMessage {
    let explicit_tokens = {
        let secrets = ctx.secrets.lock();
        crate::usage::ZAI_TOKEN_KEYS
            .iter()
            .map(|key| secrets.get(key).cloned())
            .collect()
    };
    let zai_token = crate::usage::resolve_zai_token_from_sources(explicit_tokens);
    let usage = crate::usage::fetch_usage_snapshot(zai_token).await;
    DesktopMessage::UsageResponse { id, usage }
}

async fn dispatch_sync(
    msg: ClientMessage,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &JobContext,
    pty_manager: &SharedPtyManager,
    event_sink: &dyn EventSink,
) -> Option<DesktopMessage> {
    if let Some(resp) = dispatch_agent_action_msg(&msg, ctx) {
        return Some(resp);
    }
    if let Some(resp) = dispatch_job_msg(&msg, jobs_config, ctx, event_sink).await {
        return Some(resp);
    }
    if let Some(resp) = dispatch_process_msg(&msg, ctx, event_sink) {
        return Some(resp);
    }
    dispatch_pty_msg(msg, ctx, pty_manager, event_sink)
}

fn dispatch_agent_action_msg(msg: &ClientMessage, ctx: &JobContext) -> Option<DesktopMessage> {
    match msg {
        ClientMessage::ListAgentActions { id, pane_id } => {
            let settings = ctx.settings.lock().clone();
            let (actions, session) =
                crate::agent_plugins::runtime().list_actions(pane_id, &settings);
            Some(DesktopMessage::AgentActions {
                id: id.clone(),
                pane_id: pane_id.clone(),
                actions,
                session,
            })
        }
        ClientMessage::StartAgentAction {
            id,
            pane_id,
            action_id,
            parameters,
        } => {
            let settings = ctx.settings.lock().clone();
            match crate::agent_plugins::runtime().start(
                pane_id.clone(),
                action_id.clone(),
                parameters.clone(),
                settings,
            ) {
                Ok(run) => Some(DesktopMessage::AgentActionStarted {
                    id: id.clone(),
                    run: Some(run),
                    error: None,
                }),
                Err(error) => Some(DesktopMessage::AgentActionStarted {
                    id: id.clone(),
                    run: None,
                    error: Some(error),
                }),
            }
        }
        ClientMessage::GetAgentActionRun { id, run_id } => {
            let run = crate::agent_plugins::runtime().get_run(run_id);
            Some(DesktopMessage::AgentActionRun {
                id: id.clone(),
                error: run
                    .is_none()
                    .then(|| "Agent action run not found".to_string()),
                run,
            })
        }
        ClientMessage::CancelAgentAction { id, run_id } => {
            match crate::agent_plugins::runtime().cancel(run_id) {
                Ok(run) => Some(DesktopMessage::AgentActionRun {
                    id: id.clone(),
                    run: Some(run),
                    error: None,
                }),
                Err(error) => Some(DesktopMessage::AgentActionRun {
                    id: id.clone(),
                    run: None,
                    error: Some(error),
                }),
            }
        }
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
async fn dispatch_job_msg(
    msg: &ClientMessage,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &JobContext,
    event_sink: &dyn EventSink,
) -> Option<DesktopMessage> {
    let job_status = &ctx.job_status;
    let relay = &ctx.relay;
    match msg {
        ClientMessage::ListJobs { id } => {
            Some(handle_list_jobs(id.clone(), jobs_config, job_status))
        }
        ClientMessage::RunJob {
            id,
            name,
            params,
            provider,
            model,
            effort,
            policy,
            trigger_id,
        } => {
            let result = run_job(
                name,
                params,
                LaunchRequest {
                    provider: provider.clone(),
                    model: model.clone(),
                    effort: effort.clone(),
                    policy: *policy,
                    trigger_id: trigger_id.clone(),
                },
                jobs_config,
                ctx,
            );
            let status = result.as_ref().err().map(|error| error.status.clone());
            let retry_at = result
                .as_ref()
                .err()
                .and_then(|error| error.retry_at.clone());
            let error = result.as_ref().err().map(|error| error.message.clone());
            if let Err(error) = &result {
                report_trigger_failure(ctx, trigger_id.as_deref(), error);
            }
            event_sink.emit_jobs_changed();
            Some(DesktopMessage::RunJobAck {
                id: id.clone(),
                success: result.is_ok(),
                status,
                retry_at,
                error,
            })
        }
        ClientMessage::PauseJob { id, name } => {
            let result = pause_job(name, job_status);
            event_sink.emit_jobs_changed();
            Some(DesktopMessage::PauseJobAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::ResumeJob { id, name } => {
            let result = resume_job(name, job_status);
            event_sink.emit_jobs_changed();
            Some(DesktopMessage::ResumeJobAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::StopJob { id, name } => {
            let result = stop_job(name, job_status, relay);
            event_sink.emit_jobs_changed();
            Some(DesktopMessage::StopJobAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::SendInput {
            id,
            name,
            text,
            freetext,
        } => {
            let result = if let Some(ft) = freetext {
                send_input_freetext(name, text, ft, job_status)
            } else {
                send_input(name, text, job_status)
            };
            Some(DesktopMessage::SendInputAck {
                id: id.clone(),
                success: result.is_ok(),
            })
        }
        ClientMessage::SubscribeLogs { id, name } => {
            Some(handle_subscribe_logs(id.clone(), name, job_status, relay))
        }
        ClientMessage::RunAgent {
            id,
            prompt,
            work_dir,
            provider,
            model,
            effort,
            policy,
            trigger_id,
        } => {
            let result = run_agent(
                prompt,
                work_dir.as_deref(),
                LaunchRequest {
                    provider: provider.clone(),
                    model: model.clone(),
                    effort: effort.clone(),
                    policy: *policy,
                    trigger_id: trigger_id.clone(),
                },
                jobs_config,
                ctx,
            )
            .await;
            let status = result.as_ref().err().map(|error| error.status.clone());
            let retry_at = result
                .as_ref()
                .err()
                .and_then(|error| error.retry_at.clone());
            let error = result.as_ref().err().map(|error| error.message.clone());
            if let Err(error) = &result {
                report_trigger_failure(ctx, trigger_id.as_deref(), error);
            }
            Some(DesktopMessage::RunAgentAck {
                id: id.clone(),
                success: result.is_ok(),
                status,
                retry_at,
                job_id: result.as_ref().ok().map(|r| r.job_id.clone()),
                pane_id: result.as_ref().ok().and_then(|r| r.pane_id.clone()),
                tmux_session: result.as_ref().ok().and_then(|r| r.tmux_session.clone()),
                work_dir: result.as_ref().ok().map(|r| r.work_dir.clone()),
                provider: result.as_ref().ok().map(|r| r.provider.clone()),
                error,
            })
        }
        ClientMessage::CreateJob {
            id,
            name,
            job_type,
            path,
            prompt,
            cron,
            group,
        } => {
            let result = create_job(name, job_type, path, prompt, cron, group, jobs_config);
            if result.is_ok() {
                event_sink.emit_jobs_changed();
            }
            Some(DesktopMessage::CreateJobAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::UpdateJob { id, name, update } => {
            let result = update_job(name, update, jobs_config);
            if result.is_ok() {
                event_sink.emit_jobs_changed();
            }
            Some(DesktopMessage::UpdateJobAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        _ => None,
    }
}

#[allow(clippy::too_many_lines)]
fn dispatch_process_msg(
    msg: &ClientMessage,
    ctx: &JobContext,
    event_sink: &dyn EventSink,
) -> Option<DesktopMessage> {
    let history = &ctx.history;
    match msg {
        ClientMessage::GetRunHistory { id, name, limit } => {
            let runs = get_run_history(name, *limit, history);
            Some(DesktopMessage::RunHistory {
                id: id.clone(),
                runs,
            })
        }
        ClientMessage::GetRunDetail { id, run_id } => {
            let detail = get_run_detail_full(run_id, history);
            Some(DesktopMessage::RunDetailResponse {
                id: id.clone(),
                detail,
            })
        }
        ClientMessage::GetDetectedProcessLogs {
            id,
            tmux_session,
            pane_id,
            lines,
        } => {
            let logs = crate::terminal_backend::capture_pane(
                tmux_session,
                pane_id,
                lines.unwrap_or(200).min(10300),
            )
            .unwrap_or_default();
            Some(DesktopMessage::DetectedProcessLogs {
                id: id.clone(),
                logs,
            })
        }
        ClientMessage::SendDetectedProcessInput { id, pane_id, text } => {
            let result = crate::terminal_backend::send_keys_to_tui_pane(pane_id, text);
            Some(DesktopMessage::SendDetectedProcessInputAck {
                id: id.clone(),
                success: result.is_ok(),
            })
        }
        ClientMessage::StopDetectedProcess { id, pane_id } => {
            let result = crate::terminal_backend::kill_pane(pane_id);
            Some(DesktopMessage::StopDetectedProcessAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::SetPinnedItem { id, key, pinned } => {
            let result = crate::shared_state::set_pinned_item(&ctx.settings, key, *pinned);
            if let Ok(items) = &result {
                if let Some(handle) = ctx.relay.lock().as_ref() {
                    handle.send_message(&DesktopMessage::PinnedItems {
                        items: items.clone(),
                    });
                }
                event_sink.emit_pinned_items_changed(items.clone());
            }
            Some(DesktopMessage::SetPinnedItemAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::MergePinnedItems { id, items } => {
            let result = crate::shared_state::merge_pinned_items(&ctx.settings, items.clone());
            if let Ok(items) = &result {
                if let Some(handle) = ctx.relay.lock().as_ref() {
                    handle.send_message(&DesktopMessage::PinnedItems {
                        items: items.clone(),
                    });
                }
                event_sink.emit_pinned_items_changed(items.clone());
            }
            Some(DesktopMessage::MergePinnedItemsAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::SetPaneDisplayName {
            id,
            pane_id,
            display_name,
        } => {
            let result = crate::shared_state::set_pane_display_name(
                &ctx.settings,
                pane_id,
                display_name.clone(),
            );
            if let Ok(display_name) = &result {
                if let Some(handle) = ctx.relay.lock().as_ref() {
                    handle.send_message(&DesktopMessage::PaneDisplayNameChanged {
                        pane_id: pane_id.clone(),
                        display_name: display_name.clone(),
                    });
                }
                event_sink.emit_pane_display_name_changed(pane_id.clone(), display_name.clone());
            }
            Some(DesktopMessage::SetPaneDisplayNameAck {
                id: id.clone(),
                success: result.is_ok(),
                error: result.err(),
            })
        }
        ClientMessage::AnswerQuestion {
            id,
            pane_id,
            answer,
            freetext,
            ..
        } => {
            let result = if let Some(text) = freetext {
                crate::terminal_backend::send_keys_to_tui_pane_freetext(pane_id, answer, text)
            } else {
                crate::terminal_backend::send_keys_to_tui_pane(pane_id, answer)
            };
            if let Some(handle) = ctx.relay.lock().as_ref() {
                handle.question_answered();
            }
            Some(DesktopMessage::SendDetectedProcessInputAck {
                id: id.clone(),
                success: result.is_ok(),
            })
        }
        _ => None,
    }
}

fn dispatch_pty_msg(
    msg: ClientMessage,
    ctx: &JobContext,
    pty_manager: &SharedPtyManager,
    event_sink: &dyn EventSink,
) -> Option<DesktopMessage> {
    match msg {
        ClientMessage::SetAutoYesPanes { pane_ids, .. } => {
            handle_set_auto_yes_panes(
                pane_ids,
                &ctx.auto_yes_panes,
                &ctx.relay,
                event_sink,
                &ctx.hook_runtime,
            );
            None
        }
        ClientMessage::UnsubscribePty { pane_id } => {
            if let Err(e) = pty_manager.lock().release(&pane_id) {
                log::warn!(
                    "Relay: failed to release unsubscribed PTY {}: {}",
                    pane_id,
                    e
                );
            }
            None
        }
        ClientMessage::PtyInput { pane_id, data } => {
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&data) {
                let _ = pty_manager.lock().write(&pane_id, &bytes);
            }
            None
        }
        ClientMessage::TmuxPaneKey { pane_id, key } => {
            let result =
                if key == "copy-halfpage-up" || key == "copy-halfpage-down" || key == "copy-cancel"
                {
                    let command = match key.as_str() {
                        "copy-halfpage-up" => "halfpage-up",
                        "copy-halfpage-down" => "halfpage-down",
                        _ => "cancel",
                    };
                    crate::terminal_backend::enter_copy_mode(&pane_id).and_then(|_| {
                        crate::terminal_backend::send_copy_mode_command_to_pane(&pane_id, command)
                    })
                } else if key == "copy-mode" {
                    crate::terminal_backend::enter_copy_mode(&pane_id)
                } else {
                    crate::terminal_backend::send_key_to_pane(&pane_id, &key)
                };
            if let Err(e) = result {
                log::warn!(
                    "Relay: failed to send tmux pane key {} to {}: {}",
                    key,
                    pane_id,
                    e
                );
            }
            None
        }
        ClientMessage::PtyResize {
            pane_id,
            cols,
            rows,
        } => {
            if let Some((cols, rows)) = sanitize_pty_size(cols, rows) {
                let _ = pty_manager.lock().resize(&pane_id, cols, rows);
            }
            None
        }
        _ => None,
    }
}

fn sanitize_pty_size(cols: u32, rows: u32) -> Option<(u16, u16)> {
    if cols == 0 || rows == 0 {
        return None;
    }
    Some((
        cols.min(u16::MAX as u32) as u16,
        rows.min(u16::MAX as u32) as u16,
    ))
}

fn handle_list_jobs(
    id: String,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> DesktopMessage {
    let jobs = jobs_config.lock().jobs.clone();
    let statuses = job_status.lock().clone();
    let remote_jobs: Vec<RemoteJob> = jobs.iter().map(job_to_remote).collect();
    let remote_statuses: HashMap<String, RemoteJobStatus> = statuses
        .into_iter()
        .map(|(k, v)| (k, status_to_remote(&v)))
        .collect();
    log::info!(
        "ListJobs: returning {} jobs, {} statuses (id={})",
        remote_jobs.len(),
        remote_statuses.len(),
        id
    );
    DesktopMessage::JobsList {
        id,
        jobs: remote_jobs,
        statuses: remote_statuses,
    }
}

fn handle_subscribe_logs(
    id: String,
    name: &str,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
    relay: &Arc<Mutex<Option<RelayHandle>>>,
) -> DesktopMessage {
    let statuses = job_status.lock();
    if let Some(JobStatus::Running {
        pane_id: Some(pane_id),
        tmux_session: Some(session),
        ..
    }) = statuses.get(name)
    {
        if let Ok(content) = crate::terminal_backend::capture_pane(session, pane_id, 200) {
            let content = content.trim().to_string();
            if !content.is_empty() {
                super::push_log_chunk(relay, name, &content);
            }
        }
    }
    drop(statuses);
    DesktopMessage::SubscribeLogsAck { id, success: true }
}

async fn handle_get_settings(
    id: String,
    settings: &Arc<Mutex<crate::config::settings::AppSettings>>,
    refresh_models: bool,
) -> DesktopMessage {
    let catalog = crate::agent_models::detect_catalog(refresh_models).await;
    let s = settings.lock();
    let enabled_models = s.enabled_models.clone();
    let disabled_models = s.disabled_models.clone();
    let default_provider = s.default_provider.as_str().to_string();
    let default_model = s.default_model.clone();
    DesktopMessage::SettingsResponse {
        id,
        enabled_models,
        disabled_models,
        detected_models: catalog.models,
        model_detection_errors: catalog.errors,
        default_provider,
        default_model,
    }
}

fn handle_set_auto_yes_panes(
    pane_ids: Vec<String>,
    auto_yes_panes: &Arc<Mutex<std::collections::HashSet<String>>>,
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    event_sink: &dyn EventSink,
    hook_runtime: &crate::agent_hooks::HookRuntime,
) {
    log::info!("[handler] SetAutoYesPanes received: {:?}", pane_ids);
    let pane_set: std::collections::HashSet<String> = pane_ids.iter().cloned().collect();
    *auto_yes_panes.lock() = pane_set.clone();
    if let Err(error) = crate::terminal_backend::sync_auto_yes_bell_monitoring(&pane_set) {
        log::warn!(
            "failed to sync auto-yes terminal bell suppression: {}",
            error
        );
    }
    hook_runtime.wake_question_detection();
    event_sink.emit_auto_yes_changed();
    let msg = DesktopMessage::AutoYesPanes { pane_ids };
    let guard = relay.lock();
    if let Some(handle) = guard.as_ref() {
        handle.send_message(&msg);
    }
}

fn handle_subscribe_pty(
    id: String,
    pane_id: String,
    tmux_session: String,
    cols: u32,
    rows: u32,
    pty_manager: &SharedPtyManager,
    relay: &Arc<Mutex<Option<RelayHandle>>>,
) -> DesktopMessage {
    let relay_for_pty = Arc::clone(relay);
    let (tx, rx) = std::sync::mpsc::sync_channel::<(String, Vec<u8>)>(64);
    let (cols, rows) = sanitize_pty_size(cols, rows).unwrap_or((80, 24));
    let result = pty_manager.lock().spawn(
        &pane_id,
        &tmux_session,
        cols,
        rows,
        "default",
        OutputSink::Relay(tx, Arc::clone(relay)),
    );
    if result.is_ok() {
        let pane_id_clone = pane_id.clone();
        std::thread::spawn(move || {
            while let Ok((pid, data)) = rx.recv() {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
                let msg = DesktopMessage::PtyOutput {
                    pane_id: pid,
                    data: encoded,
                };
                let guard = relay_for_pty.lock();
                if let Some(handle) = guard.as_ref() {
                    handle.send_message(&msg);
                }
            }
            log::debug!("PTY relay forwarder exited for {}", pane_id_clone);
        });
    }
    DesktopMessage::SubscribePtyAck {
        id,
        success: result.is_ok(),
    }
}

#[derive(Debug)]
struct LaunchFailure {
    status: String,
    message: String,
    retry_at: Option<String>,
}

impl LaunchFailure {
    fn rejected(message: impl Into<String>) -> Self {
        Self {
            status: "rejected".into(),
            message: message.into(),
            retry_at: None,
        }
    }

    fn from_resource(error: crate::resource_policy::ResourceRejection) -> Self {
        Self {
            status: error.status.into(),
            message: error.message,
            retry_at: error.retry_at.map(|time| time.to_rfc3339()),
        }
    }
}

struct LaunchRequest {
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    policy: Option<JobPolicy>,
    trigger_id: Option<String>,
}

#[derive(Debug)]
struct ResolvedLaunchOptions {
    provider: Option<ProcessProvider>,
    model: Option<String>,
    effort: Option<String>,
}

fn report_trigger_failure(ctx: &JobContext, trigger_id: Option<&str>, error: &LaunchFailure) {
    let Some(trigger_id) = trigger_id else {
        return;
    };
    crate::relay::push_trigger_result(
        &ctx.relay,
        trigger_id,
        crate::relay::TriggerResultPayload {
            status: error.status.clone(),
            exit_code: None,
            result: None,
            error: Some(error.message.clone()),
            result_status: Some("not_requested".into()),
            retry_at: error.retry_at.clone(),
        },
    );
}

fn validate_trigger_id(trigger_id: Option<&str>) -> Result<(), LaunchFailure> {
    if let Some(trigger_id) = trigger_id {
        uuid::Uuid::parse_str(trigger_id)
            .map_err(|_| LaunchFailure::rejected("trigger id is not a valid UUID"))?;
    }
    Ok(())
}

fn resolve_launch_options(
    provider: Option<&str>,
    model: Option<String>,
    effort: Option<String>,
    policy: Option<JobPolicy>,
) -> Result<ResolvedLaunchOptions, LaunchFailure> {
    if policy == Some(JobPolicy::CrmSocialResearch) {
        if provider.is_some_and(|value| value != "codex") {
            return Err(LaunchFailure::rejected(
                "CRM social policy requires the Codex provider",
            ));
        }
        if model
            .as_deref()
            .is_some_and(|value| value != "gpt-5.6-luna")
        {
            return Err(LaunchFailure::rejected(
                "CRM social policy requires model gpt-5.6-luna",
            ));
        }
        if effort
            .as_deref()
            .is_some_and(|value| !matches!(value, "medium" | "max"))
        {
            return Err(LaunchFailure::rejected(
                "CRM social policy requires medium or max effort",
            ));
        }
        return Ok(ResolvedLaunchOptions {
            provider: Some(ProcessProvider::Codex),
            model: Some(model.unwrap_or_else(|| "gpt-5.6-luna".into())),
            effort: Some(effort.unwrap_or_else(|| "medium".into())),
        });
    }

    parse_process_provider(provider)
        .map(|provider| ResolvedLaunchOptions {
            provider,
            model,
            effort,
        })
        .map_err(LaunchFailure::rejected)
}

fn acquire_resource(
    ctx: &JobContext,
    policy: Option<JobPolicy>,
) -> Result<Option<crate::resource_policy::ResourceLease>, LaunchFailure> {
    policy
        .map(|policy| {
            ctx.resource_policies
                .try_acquire(policy)
                .map_err(LaunchFailure::from_resource)
        })
        .transpose()
}

fn run_job(
    name: &str,
    params: &HashMap<String, String>,
    launch: LaunchRequest,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &JobContext,
) -> Result<(), LaunchFailure> {
    let LaunchRequest {
        provider,
        model,
        effort,
        policy,
        trigger_id,
    } = launch;
    validate_trigger_id(trigger_id.as_deref())?;
    let mut job = {
        let config = jobs_config.lock();
        config
            .jobs
            .iter()
            .find(|j| j.slug == name)
            .cloned()
            .ok_or_else(|| LaunchFailure::rejected(format!("job not found: {}", name)))?
    };

    if policy.is_some() && matches!(job.job_type, JobType::Binary) {
        return Err(LaunchFailure::rejected(
            "CRM social policy can only run agent or folder jobs",
        ));
    }
    let options = resolve_launch_options(provider.as_deref(), model, effort, policy)?;
    if options.provider.is_some() {
        job.agent_provider = options.provider;
    }
    if options.model.is_some() {
        job.agent_model = options.model;
    }
    if options.effort.is_some() {
        job.agent_effort = options.effort;
    }
    let resource_lease = acquire_resource(ctx, policy)?;
    let hosted_lease = crate::hosted::admit().map_err(LaunchFailure::rejected)?;

    let ctx = ctx.clone();
    let params = params.clone();
    let trigger = if trigger_id.is_some() {
        "trigger"
    } else {
        "remote"
    };

    tokio::spawn(async move {
        crate::scheduler::executor::execute_job(
            &job,
            &ctx,
            trigger,
            &params,
            crate::scheduler::executor::ExecuteOpts {
                trigger_id,
                policy,
                resource_lease,
                hosted_lease,
                ..Default::default()
            },
        )
        .await;
    });

    Ok(())
}

fn pause_job(
    name: &str,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> Result<(), String> {
    let mut status = job_status.lock();
    match status.get(name) {
        Some(JobStatus::Running { .. }) => {
            status.insert(name.to_string(), JobStatus::Paused);
            Ok(())
        }
        _ => Err("job is not running".to_string()),
    }
}

fn resume_job(
    name: &str,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> Result<(), String> {
    let mut status = job_status.lock();
    match status.get(name) {
        Some(JobStatus::Paused) => {
            status.insert(name.to_string(), JobStatus::Idle);
            Ok(())
        }
        _ => Err("job is not paused".to_string()),
    }
}

fn stop_job(
    name: &str,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
    relay: &Arc<Mutex<Option<RelayHandle>>>,
) -> Result<(), String> {
    let mut status = job_status.lock();
    match status.get(name).cloned() {
        Some(JobStatus::Running {
            pane_id: Some(pane_id),
            ..
        }) => {
            let _ = crate::terminal_backend::kill_pane(&pane_id);
            let next_status = JobStatus::Idle;
            status.insert(name.to_string(), next_status.clone());
            drop(status);
            crate::relay::push_status_update(relay, name, &next_status);
            Ok(())
        }
        Some(JobStatus::Running { .. }) => {
            drop(status);
            match crate::scheduler::executor::binary_runtime::stop(name) {
                Ok(true) => {
                    let next_status = JobStatus::Idle;
                    job_status
                        .lock()
                        .insert(name.to_string(), next_status.clone());
                    crate::relay::push_status_update(relay, name, &next_status);
                    Ok(())
                }
                Ok(false) => Err("job has no tracked process".to_string()),
                Err(e) => Err(e),
            }
        }
        Some(JobStatus::Paused) => {
            let next_status = JobStatus::Idle;
            status.insert(name.to_string(), next_status.clone());
            drop(status);
            crate::relay::push_status_update(relay, name, &next_status);
            Ok(())
        }
        _ => Err("job is not running".to_string()),
    }
}

fn send_input(
    name: &str,
    text: &str,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> Result<(), String> {
    let statuses = job_status.lock();
    match statuses.get(name) {
        Some(JobStatus::Running {
            pane_id: Some(pane_id),
            ..
        }) => crate::terminal_backend::send_keys_to_tui_pane(pane_id, text),
        Some(JobStatus::Running { .. }) => Err("job has no tmux pane".to_string()),
        _ => Err("job is not running".to_string()),
    }
}

fn send_input_freetext(
    name: &str,
    keystroke: &str,
    freetext: &str,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> Result<(), String> {
    let statuses = job_status.lock();
    match statuses.get(name) {
        Some(JobStatus::Running {
            pane_id: Some(pane_id),
            ..
        }) => crate::terminal_backend::send_keys_to_tui_pane_freetext(pane_id, keystroke, freetext),
        Some(JobStatus::Running { .. }) => Err("job has no tmux pane".to_string()),
        _ => Err("job is not running".to_string()),
    }
}

fn get_run_history(
    name: &str,
    limit: u32,
    history: &Arc<Mutex<HistoryStore>>,
) -> Vec<clawtab_protocol::RunRecord> {
    let h = history.lock();
    match h.get_by_job_id_summaries(name, limit as usize) {
        Ok(runs) => runs
            .into_iter()
            .map(|r| clawtab_protocol::RunRecord {
                id: r.id,
                job_id: r.job_id,
                started_at: r.started_at,
                finished_at: r.finished_at,
                exit_code: r.exit_code,
                trigger: r.trigger,
            })
            .collect(),
        Err(e) => {
            log::error!("Failed to get run history for {}: {}", name, e);
            vec![]
        }
    }
}

struct RunAgentRelayResult {
    job_id: String,
    pane_id: Option<String>,
    tmux_session: Option<String>,
    work_dir: String,
    provider: String,
}

async fn run_agent(
    prompt: &str,
    work_dir: Option<&str>,
    launch: LaunchRequest,
    jobs_config: &Arc<Mutex<JobsConfig>>,
    ctx: &JobContext,
) -> Result<RunAgentRelayResult, LaunchFailure> {
    let LaunchRequest {
        provider,
        model,
        effort,
        policy,
        trigger_id,
    } = launch;
    validate_trigger_id(trigger_id.as_deref())?;
    let (s, jobs) = {
        let s = ctx.settings.lock().clone();
        let j = jobs_config.lock().jobs.clone();
        (s, j)
    };
    let options = resolve_launch_options(provider.as_deref(), model, effort, policy)?;
    let job = crate::agent::build_agent_job(
        prompt,
        None,
        &s,
        &jobs,
        work_dir,
        options.provider,
        options.model,
        options.effort,
    )
    .map_err(LaunchFailure::rejected)?;
    let resource_lease = acquire_resource(ctx, policy)?;
    let hosted_lease = crate::hosted::admit().map_err(LaunchFailure::rejected)?;
    let job_id = job.name.clone();
    let work_dir = job
        .work_dir
        .clone()
        .unwrap_or_else(|| s.default_work_dir.clone());
    let provider = job.agent_provider.unwrap_or(s.default_provider);
    let provider_name = provider.as_str().to_string();

    let ctx = ctx.clone();
    let trigger = if trigger_id.is_some() {
        "trigger"
    } else {
        "remote"
    };
    let (pane_tx, pane_rx) = tokio::sync::oneshot::channel();

    tokio::spawn(async move {
        crate::scheduler::executor::execute_job(
            &job,
            &ctx,
            trigger,
            &HashMap::new(),
            crate::scheduler::executor::ExecuteOpts {
                trigger_id,
                pane_tx: Some(pane_tx),
                policy,
                resource_lease,
                hosted_lease,
                ..Default::default()
            },
        )
        .await;
    });

    let (pane_id, tmux_session) =
        match tokio::time::timeout(std::time::Duration::from_secs(10), pane_rx).await {
            Ok(Ok((pane_id, tmux_session))) => (Some(pane_id), Some(tmux_session)),
            _ => {
                return Err(LaunchFailure::rejected(
                    "Could not start the session. Check workspace capacity and provider setup.",
                ))
            }
        };

    Ok(RunAgentRelayResult {
        job_id,
        pane_id,
        tmux_session,
        work_dir,
        provider: provider_name,
    })
}

fn parse_process_provider(provider: Option<&str>) -> Result<Option<ProcessProvider>, String> {
    match provider {
        None => Ok(None),
        Some("claude") => Ok(Some(ProcessProvider::Claude)),
        Some("codex") => Ok(Some(ProcessProvider::Codex)),
        Some("opencode") => Ok(Some(ProcessProvider::Opencode)),
        Some("antigravity") => Ok(Some(ProcessProvider::Antigravity)),
        Some("hermes") => Ok(Some(ProcessProvider::Hermes)),
        Some("shell") => Ok(Some(ProcessProvider::Shell)),
        Some(other) => Err(format!("unsupported agent provider '{}'", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::{command_pane, parse_process_provider, resolve_launch_options};
    use crate::agent_session::ProcessProvider;
    use crate::config::jobs::JobStatus;
    use clawtab_protocol::JobPolicy;
    use std::collections::HashMap;

    #[test]
    fn job_mutations_resolve_the_pane_for_move_locking() {
        let statuses = HashMap::from([(
            "fixture".into(),
            JobStatus::Running {
                run_id: "fixture-run".into(),
                started_at: "fixture-start".into(),
                pane_id: Some("%12".into()),
                tmux_session: Some("fixture-session".into()),
            },
        )]);
        for kind in ["send_input", "stop_job", "run_job", "delete_job"] {
            assert_eq!(
                command_pane(
                    &serde_json::json!({"type":kind,"name":"fixture"}),
                    &statuses
                ),
                Some("%12".into())
            );
            assert_eq!(
                command_pane(
                    &serde_json::json!({"type":kind,"name":"fixture","pane_id":"%99"}),
                    &statuses
                ),
                Some("%12".into())
            );
        }
        assert_eq!(
            command_pane(
                &serde_json::json!({"type":"subscribe_logs","name":"fixture"}),
                &statuses
            ),
            None
        );
    }

    #[test]
    fn parses_mobile_agent_providers() {
        assert_eq!(parse_process_provider(None).unwrap(), None);
        assert_eq!(
            parse_process_provider(Some("hermes")).unwrap(),
            Some(ProcessProvider::Hermes)
        );
        assert_eq!(
            parse_process_provider(Some("claude")).unwrap(),
            Some(ProcessProvider::Claude)
        );
        assert_eq!(
            parse_process_provider(Some("codex")).unwrap(),
            Some(ProcessProvider::Codex)
        );
        assert_eq!(
            parse_process_provider(Some("opencode")).unwrap(),
            Some(ProcessProvider::Opencode)
        );
        assert_eq!(
            parse_process_provider(Some("antigravity")).unwrap(),
            Some(ProcessProvider::Antigravity)
        );
        assert_eq!(
            parse_process_provider(Some("shell")).unwrap(),
            Some(ProcessProvider::Shell)
        );
    }

    #[test]
    fn rejects_unknown_mobile_agent_provider() {
        assert_eq!(
            parse_process_provider(Some("cursor")).unwrap_err(),
            "unsupported agent provider 'cursor'"
        );
    }

    #[test]
    fn crm_policy_resolves_safe_codex_defaults() {
        let options = resolve_launch_options(None, None, None, Some(JobPolicy::CrmSocialResearch))
            .expect("CRM defaults are valid");
        assert_eq!(options.provider, Some(ProcessProvider::Codex));
        assert_eq!(options.model.as_deref(), Some("gpt-5.6-luna"));
        assert_eq!(options.effort.as_deref(), Some("medium"));
    }

    #[test]
    fn crm_policy_rejects_non_codex_provider() {
        let error = resolve_launch_options(
            Some("claude"),
            Some("gpt-5.6-luna".into()),
            Some("max".into()),
            Some(JobPolicy::CrmSocialResearch),
        )
        .expect_err("CRM policy must reject non-Codex providers");
        assert_eq!(error.status, "rejected");
    }
}

fn create_job(
    name: &str,
    job_type: &str,
    path: &str,
    prompt: &str,
    cron: &str,
    group: &str,
    jobs_config: &Arc<Mutex<JobsConfig>>,
) -> Result<(), String> {
    if name.trim().is_empty() || name.len() > 100 {
        return Err("job name required (maximum 100 characters)".into());
    }
    if !matches!(job_type, "job" | "claude" | "binary") {
        return Err("unsupported job type".into());
    }
    if !cron.trim().is_empty() && crate::scheduler::parse_cron(cron).is_none() {
        return Err("invalid cron schedule".into());
    }
    let input = crate::host::resolve_path(path)?;
    let folder = if job_type == "binary" {
        if !input.is_file() {
            return Err("script file does not exist".into());
        }
        input
            .parent()
            .ok_or("script folder unavailable")?
            .to_owned()
    } else {
        input.clone()
    };
    if !folder.is_dir() {
        return Err("job working directory does not exist".into());
    }
    let mut config = jobs_config.lock();
    let slug = crate::config::jobs::derive_slug(path, Some(name), &config.jobs);
    if config.jobs.iter().any(|j| j.slug == slug || j.name == name) {
        return Err("job already exists".into());
    }
    let job:crate::config::jobs::Job=serde_json::from_value(serde_json::json!({
        "name":name,"job_type":job_type,"enabled":true,"path":if job_type=="binary"{input.to_string_lossy().into_owned()}else{String::new()},"cron":cron,"work_dir":folder,
        "folder_path":folder,"job_id":name,"group":if group.trim().is_empty(){"default"}else{group},"slug":slug,
        "added_at":chrono::Utc::now().to_rfc3339(),"notify_target":"app",
        "agent_provider":if job_type=="binary"{None}else{Some("codex")},
        "agent_model":if job_type=="binary"{None}else{Some("gpt-6.1-sol")},
        "agent_effort":if job_type=="binary"{None}else{Some("medium")}
    })).map_err(|e|e.to_string())?;
    config.save_job(&job)?;
    let prompt_path =
        crate::config::jobs::central_job_md_path(&slug).ok_or("job directory unavailable")?;
    std::fs::write(prompt_path, prompt).map_err(|e| e.to_string())?;
    config.jobs.push(job);
    Ok(())
}

#[allow(clippy::cognitive_complexity, clippy::too_many_lines)]
fn update_job(
    name: &str,
    update: &clawtab_protocol::JobUpdate,
    jobs_config: &Arc<Mutex<JobsConfig>>,
) -> Result<(), String> {
    let mut config = jobs_config.lock();
    let job_index = config
        .jobs
        .iter()
        .position(|job| job.slug == name || job.name == name)
        .ok_or_else(|| format!("Job not found: {}", name))?;
    let mut job = config.jobs[job_index].clone();

    if let Some(enabled) = update.enabled {
        job.enabled = enabled;
    }
    if let Some(zone) = &update.cron_timezone {
        if let Some(zone) = zone {
            zone.parse::<chrono_tz::Tz>()
                .map_err(|_| "invalid cron timezone")?;
        }
        job.cron_timezone = zone.clone();
    }
    if let Some(cron) = &update.cron {
        if !cron.trim().is_empty() && crate::scheduler::parse_cron(cron).is_none() {
            return Err("invalid cron schedule".into());
        }
        job.cron = cron.clone();
    }
    if let Some(schedule) = &update.schedule {
        job.schedule = schedule.clone();
    }
    if let Some(run_once) = &update.run_once {
        job.run_once = run_once
            .as_ref()
            .map(|once| {
                chrono::DateTime::parse_from_rfc3339(&once.at)
                    .map(|at| crate::config::jobs::RunOnceSchedule {
                        at,
                        remove_after_start: once.remove_after_start,
                    })
                    .map_err(|error| format!("invalid one-time date: {error}"))
            })
            .transpose()?;
    }
    if let Some(group) = &update.group {
        job.group = if group.trim().is_empty() {
            "default".to_string()
        } else {
            group.clone()
        };
    }
    if let Some(work_dir) = &update.work_dir {
        job.work_dir = work_dir.clone();
    }
    if let Some(backend) = update.terminal_backend {
        job.terminal_backend = backend;
    }
    if let Some(tmux_session) = &update.tmux_session {
        job.tmux_session = tmux_session.clone();
    }
    if let Some(aerospace_workspace) = &update.aerospace_workspace {
        job.aerospace_workspace = aerospace_workspace.clone();
    }
    if let Some(notify_target) = &update.notify_target {
        job.notify_target = match notify_target.as_deref() {
            None | Some("none") => crate::config::jobs::NotifyTarget::None,
            Some("app") => crate::config::jobs::NotifyTarget::App,
            Some("telegram") => crate::config::jobs::NotifyTarget::Telegram,
            Some(other) => return Err(format!("unsupported notification target '{}'", other)),
        };
    }
    if let Some(telegram_chat_id) = &update.telegram_chat_id {
        job.telegram_chat_id = *telegram_chat_id;
    }
    if let Some(notify) = &update.notify {
        job.notify = crate::config::jobs::JobNotify {
            start: notify.start,
            working: notify.working,
            logs: notify.logs,
            finish: notify.finish,
        };
    }
    if let Some(kill_on_end) = update.kill_on_end {
        job.kill_on_end = kill_on_end;
    }
    if let Some(auto_yes) = update.auto_yes {
        job.auto_yes = auto_yes;
    }
    if let Some(max_history) = update.max_history {
        job.max_history = max_history.max(1);
    }
    if let Some(agent_provider) = &update.agent_provider {
        job.agent_provider = parse_process_provider(agent_provider.as_deref())?;
    }
    if let Some(agent_model) = &update.agent_model {
        job.agent_model = agent_model.clone();
    }
    if let Some(agent_effort) = &update.agent_effort {
        job.agent_effort = agent_effort.clone();
    }

    config.save_job(&job)?;
    *config = JobsConfig::load();
    Ok(())
}

fn get_run_detail_full(
    run_id: &str,
    history: &Arc<Mutex<HistoryStore>>,
) -> Option<clawtab_protocol::RunDetail> {
    let h = history.lock();
    match h.get_by_id_bounded(run_id, 2 * 1024 * 1024) {
        Ok(Some(r)) => Some(clawtab_protocol::RunDetail {
            id: r.id,
            job_id: r.job_id,
            started_at: r.started_at,
            finished_at: r.finished_at,
            exit_code: r.exit_code,
            trigger: r.trigger,
            stdout: r.stdout,
            stderr: r.stderr,
        }),
        _ => None,
    }
}
