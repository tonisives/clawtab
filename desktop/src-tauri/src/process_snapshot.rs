use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use clawtab_protocol::DetectedProcess;

use crate::config::jobs::{JobStatus, JobsConfig};
use crate::pty::SharedPtyManager;

pub async fn detect_processes_snapshot(
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
    pty_manager: &SharedPtyManager,
) -> Vec<DetectedProcess> {
    let jc = Arc::clone(jobs_config);
    let js = Arc::clone(job_status);
    let live_viewer_panes = pty_manager.lock().active_pane_ids();
    let processes =
        tokio::task::spawn_blocking(move || detect_processes(&jc, &js, live_viewer_panes))
            .await
            .unwrap_or_default();
    log::trace!("DetectProcesses: returning {} processes", processes.len());
    for p in &processes {
        log::trace!(
            "  - pane={} provider={} cmd_version={} session={} window={} group={:?} job={:?} cwd={}",
            p.pane_id, p.provider, p.version, p.tmux_session, p.window_name,
            p.matched_group, p.matched_job, p.cwd
        );
    }
    processes
}

fn detect_processes(
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
    _live_viewer_panes: HashSet<String>,
) -> Vec<DetectedProcess> {
    let stdout = list_panes().unwrap_or_default();
    let pane_lines = stdout.lines().count();
    trace_panes(&stdout, pane_lines);

    let process_snapshot = crate::agent_session::ProcessSnapshot::recent();
    let settings = crate::config::settings::AppSettings::load();
    let running_panes = collect_running_panes(jobs_config, job_status);
    let slug_to_group = collect_slug_to_group(jobs_config);
    let match_entries = collect_match_entries(jobs_config);

    let mut seen = HashSet::new();
    let mut results = Vec::new();
    let mut counters = SkipCounters::default();

    for line in stdout.lines() {
        let Some(row) = parse_row(line) else {
            counters.short += 1;
            continue;
        };
        if is_view_session(row.session) {
            counters.view += 1;
            continue;
        }
        if row.window == "__placeholder" {
            counters.placeholder += 1;
            continue;
        }
        let Some(provider) = resolve_provider(&row, &process_snapshot) else {
            continue;
        };
        if !seen.insert(row.pane_id.to_string()) {
            continue;
        }
        let (matched_group, matched_job) =
            resolve_group_job(&row, &running_panes, &slug_to_group, &match_entries);
        results.push(build_remote(
            &row,
            provider,
            matched_group,
            matched_job,
            &process_snapshot,
            &settings,
        ));
    }

    for info in crate::managed::list()
        .unwrap_or_default()
        .into_iter()
        .filter(|info| info.status == crate::managed::Status::Running)
    {
        let pid = info.child_pid.to_string();
        let row = managed_row(&info, &pid);
        let provider = crate::agent_session::detect_process_provider(&pid, Some(&process_snapshot))
            .unwrap_or(crate::agent_session::ProcessProvider::Shell);
        let (group, job) = resolve_group_job(&row, &running_panes, &slug_to_group, &match_entries);
        let mut process = build_remote(&row, provider, group, job, &process_snapshot, &settings);
        process.execution_id = Some(info.execution_id.clone());
        apply_managed_fallbacks(&mut process, &info);
        results.push(process);
    }

    log::trace!(
        "detect_processes: summary: total_lines={} skipped_short={} skipped_view={} skipped_placeholder={} kept={}",
        pane_lines, counters.short, counters.view, counters.placeholder, results.len()
    );

    results
}

fn managed_row<'a>(info: &'a crate::managed::SessionInfo, pid: &'a str) -> ProcessRow<'a> {
    ProcessRow {
        pane_id: &info.id,
        command: &info.launch.program,
        cwd: &info.launch.cwd,
        session: "",
        window: &info.id,
        pane_pid: pid,
        execution_option: None,
        pane_title: info.launch.metadata.get("title").cloned(),
        display_name: info
            .launch
            .metadata
            .get("display_name")
            .cloned()
            .filter(|name| !name.is_empty()),
        pane_slug_tag: info.launch.metadata.get("slug").cloned(),
    }
}

fn apply_managed_fallbacks(process: &mut DetectedProcess, info: &crate::managed::SessionInfo) {
    // A fresh agent may not have a provider conversation yet. Keep it named and
    // sortable in the remote list using the launch metadata we already own.
    if process
        .display_name
        .as_deref()
        .is_none_or(|name| name.trim().is_empty())
    {
        process.display_name = Some(match info.launch.provider.as_str() {
            "codex" => "Codex".into(),
            "claude" => "Claude Code".into(),
            "opencode" => "OpenCode".into(),
            "antigravity" => "Antigravity".into(),
            "hermes" => "Hermes".into(),
            _ => std::path::Path::new(&info.launch.program)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        });
    }
    if process.session_started_at.is_none() {
        process.session_started_at = i64::try_from(info.started_at)
            .ok()
            .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
            .map(|time| time.to_rfc3339());
    }
}

fn trace_panes(stdout: &str, pane_lines: usize) {
    if pane_lines > 0 {
        let first = stdout.lines().next().unwrap_or("");
        let hex: String = first
            .bytes()
            .take(80)
            .map(|b| format!("{:02x} ", b))
            .collect();
        log::trace!(
            "detect_processes: tmux returned {} pane lines. first_line_hex(80)={}",
            pane_lines,
            hex
        );
    } else {
        log::trace!("detect_processes: tmux returned 0 pane lines");
    }
}

fn list_panes() -> Option<String> {
    let output = crate::debug_spawn::run_logged(
        "tmux",
        &[
            "list-panes", "-a", "-F",
            "#{pane_id}|CT|#{pane_current_command}|CT|#{pane_current_path}|CT|#{session_name}|CT|#{window_name}|CT|#{pane_pid}|CT|#{@clawtab-execution}|CT|#{pane_title}|CT|#{@clawtab-slug}|CT|#{@clawtab-display-name}",
        ],
        "process_snapshot::list_panes",
    );
    match output {
        Ok(o) if o.status.success() => Some(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(o) => {
            log::warn!(
                "detect_processes: tmux list-panes exited {:?}: stderr={}",
                o.status.code(),
                String::from_utf8_lossy(&o.stderr)
            );
            None
        }
        Err(e) => {
            log::warn!("detect_processes: tmux list-panes spawn error: {}", e);
            None
        }
    }
}

fn collect_running_panes(
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> HashMap<String, (String, String)> {
    let config = jobs_config.lock();
    let statuses = job_status.lock();
    statuses
        .iter()
        .filter_map(|(slug, status)| match status {
            JobStatus::Running {
                pane_id: Some(pid), ..
            } => config
                .jobs
                .iter()
                .find(|job| job.slug == *slug)
                .map(|job| (pid.clone(), (job.group.clone(), job.slug.clone()))),
            _ => None,
        })
        .collect()
}

fn collect_slug_to_group(jobs_config: &Arc<Mutex<JobsConfig>>) -> HashMap<String, String> {
    let config = jobs_config.lock();
    config
        .jobs
        .iter()
        .map(|job| (job.slug.clone(), job.group.clone()))
        .collect()
}

fn collect_match_entries(jobs_config: &Arc<Mutex<JobsConfig>>) -> Vec<(String, String, String)> {
    let config = jobs_config.lock();
    config
        .jobs
        .iter()
        .filter_map(|job| {
            if let Some(ref fp) = job.folder_path {
                Some((fp.clone(), job.group.clone(), job.slug.clone()))
            } else {
                job.work_dir
                    .as_ref()
                    .map(|wd| (wd.clone(), job.group.clone(), job.slug.clone()))
            }
        })
        .collect()
}

struct ProcessRow<'a> {
    pane_id: &'a str,
    command: &'a str,
    cwd: &'a str,
    session: &'a str,
    window: &'a str,
    pane_pid: &'a str,
    execution_option: Option<&'a str>,
    pane_slug_tag: Option<String>,
    pane_title: Option<String>,
    display_name: Option<String>,
}

#[derive(Default)]
struct SkipCounters {
    short: u32,
    view: u32,
    placeholder: u32,
}

fn parse_row(line: &str) -> Option<ProcessRow<'_>> {
    let parts: Vec<&str> = line.splitn(10, "|CT|").collect();
    if parts.len() < 8 {
        return None;
    }
    Some(ProcessRow {
        pane_id: parts[0],
        command: parts[1],
        cwd: parts[2],
        session: parts[3],
        window: parts[4],
        pane_pid: parts[5],
        execution_option: Some(parts[6]),
        pane_title: normalize_optional_text(parts[7].to_string()),
        display_name: parts
            .get(9)
            .and_then(|s| normalize_optional_text((*s).to_string())),
        pane_slug_tag: parts
            .get(8)
            .and_then(|s| normalize_optional_text((*s).to_string())),
    })
}

fn resolve_provider(
    row: &ProcessRow<'_>,
    snapshot: &crate::agent_session::ProcessSnapshot,
) -> Option<crate::agent_session::ProcessProvider> {
    let agent_provider =
        crate::agent_session::detect_process_provider(row.pane_pid, Some(snapshot)).or_else(|| {
            provider_from_tmux_command(row.command).or_else(|| {
                is_semver(row.command).then_some(crate::agent_session::ProcessProvider::Claude)
            })
        });
    let is_clawtab_shell_window =
        row.window.starts_with("ct-clawtab-shell-") || row.window.starts_with("clawtab-shell-");
    match (agent_provider, is_clawtab_shell_window) {
        (Some(p), _) => Some(p),
        (None, true) => Some(crate::agent_session::ProcessProvider::Shell),
        (None, false) => None,
    }
}

fn provider_from_tmux_command(command: &str) -> Option<crate::agent_session::ProcessProvider> {
    let lower = command.to_ascii_lowercase();
    if lower == "hermes" {
        Some(crate::agent_session::ProcessProvider::Hermes)
    } else if lower.contains("codex") {
        Some(crate::agent_session::ProcessProvider::Codex)
    } else if lower.contains("opencode") {
        Some(crate::agent_session::ProcessProvider::Opencode)
    } else if lower.contains("claude") {
        Some(crate::agent_session::ProcessProvider::Claude)
    } else {
        None
    }
}

fn resolve_group_job(
    row: &ProcessRow<'_>,
    running_panes: &HashMap<String, (String, String)>,
    slug_to_group: &HashMap<String, String>,
    match_entries: &[(String, String, String)],
) -> (Option<String>, Option<String>) {
    if let Some((group, slug)) = running_panes.get(row.pane_id) {
        return (Some(group.clone()), Some(slug.clone()));
    }
    if let Some(group) = row
        .pane_slug_tag
        .as_ref()
        .and_then(|tag| slug_to_group.get(tag))
    {
        return (Some(group.clone()), row.pane_slug_tag.clone());
    }
    let best = match_entries
        .iter()
        .filter(|(root, _, _)| row.cwd == root || row.cwd.starts_with(&format!("{}/", root)))
        .max_by_key(|(root, _, _)| root.len());
    match best {
        Some((_, group, _)) => (Some(group.clone()), None),
        None => (None, None),
    }
}

fn build_remote(
    row: &ProcessRow<'_>,
    provider: crate::agent_session::ProcessProvider,
    matched_group: Option<String>,
    matched_job: Option<String>,
    snapshot: &crate::agent_session::ProcessSnapshot,
    settings: &crate::config::settings::AppSettings,
) -> DetectedProcess {
    let log_lines = String::new();
    let session_info = crate::agent_session::resolve_session_info_for_provider_with_cwd(
        row.pane_pid,
        Some(provider),
        Some(snapshot),
        Some(row.cwd),
    );
    if crate::managed::is_managed(row.pane_id) && session_info.session_id.is_some() {
        if let Ok(info) = crate::terminal_backend::info(row.pane_id) {
            if info.launch.conversation_id != session_info.session_id {
                let _ = crate::managed::request(
                    row.pane_id,
                    crate::managed::Request::Metadata {
                        values: Default::default(),
                        conversation_id: session_info.session_id.clone(),
                    },
                );
            }
        }
    }
    let override_meta = settings
        .process_overrides
        .get(row.pane_id)
        .filter(|meta| meta.matches_identity(row.pane_pid, session_info.session_id.as_deref()));
    let (can_fork_session, can_send_skills, can_inject_secrets) = match provider {
        crate::agent_session::ProcessProvider::Claude => (true, true, true),
        _ => (false, false, false),
    };
    DetectedProcess {
        backend: if crate::managed::is_managed(row.pane_id) {
            clawtab_protocol::TerminalBackend::Managed
        } else {
            clawtab_protocol::TerminalBackend::Tmux
        },
        execution_id: row.execution_option.and_then(|saved| {
            crate::host::tmux_execution_id(
                row.pane_id,
                row.pane_pid,
                session_info.session_id.as_deref(),
                saved,
            )
        }),
        pane_id: row.pane_id.to_string(),
        cwd: row.cwd.to_string(),
        display_name: row
            .display_name
            .clone()
            .or_else(|| override_meta.and_then(|meta| meta.display_name.clone()))
            .or_else(|| {
                settings
                    .session_task_titles
                    .get(Some(provider), session_info.session_id.as_deref())
                    .map(str::to_owned)
            })
            .or(session_info.title),
        pane_title: row.pane_title.clone(),
        version: if is_semver(row.command) {
            row.command.to_string()
        } else {
            String::new()
        },
        provider: provider.as_str().to_string(),
        model_id: session_info.model_id,
        agent_effort: session_info.agent_effort,
        can_fork_session,
        can_send_skills,
        can_inject_secrets,
        tmux_session: row.session.to_string(),
        window_name: row.window.to_string(),
        matched_group,
        matched_job,
        log_lines,
        first_query: session_info.first_query,
        last_query: session_info.last_query,
        last_user_message_at: session_info.last_user_message_at,
        session_started_at: session_info.session_started_at,
        token_count: session_info.token_count,
    }
}

fn is_semver(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn is_view_session(name: &str) -> bool {
    name.starts_with("clawtab-") && name.contains("-view-")
}

fn normalize_optional_text(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_managed_fallbacks, parse_row};

    #[test]
    fn fresh_managed_agent_has_identity_and_start_time_without_a_conversation() {
        let mut process = serde_json::from_value(serde_json::json!({
            "pane_id": "managed:test", "cwd": "/work", "version": "", "provider": "codex",
            "can_fork_session": false, "can_send_skills": false, "can_inject_secrets": false,
            "tmux_session": "", "window_name": "", "log_lines": "",
        }))
        .unwrap();
        let info = crate::managed::SessionInfo {
            id: "managed:test".into(),
            execution_id: "execution".into(),
            protocol_version: 1,
            launcher_version: "test".into(),
            owner_pid: 0,
            child_pid: 0,
            started_at: 1_700_000_000,
            launch: crate::managed::Launch {
                program: "codex".into(),
                args: Vec::new(),
                cwd: "/work".into(),
                size: Default::default(),
                close_with_terminal: false,
                provider: "codex".into(),
                conversation_id: None,
                metadata: Default::default(),
            },
            status: crate::managed::Status::Running,
            exit_code: None,
        };
        apply_managed_fallbacks(&mut process, &info);
        assert_eq!(process.display_name.as_deref(), Some("Codex"));
        assert_eq!(
            process.session_started_at.as_deref(),
            Some("2023-11-14T22:13:20+00:00")
        );
        assert!(process.first_query.is_none());

        process.display_name = Some("My conversation".into());
        process.session_started_at = Some("2026-10-18 09:00".into());
        apply_managed_fallbacks(&mut process, &info);
        assert_eq!(process.display_name.as_deref(), Some("My conversation"));
        assert_eq!(
            process.session_started_at.as_deref(),
            Some("2026-10-18 09:00")
        );
    }

    #[test]
    fn preserves_saved_name_separately_from_terminal_title() {
        let row = parse_row("%325|CT|codex|CT|/work|CT|main|CT|agent|CT|74826|CT|@1|CT|working title|CT||CT|dust repair").expect("valid pane row");
        assert_eq!(row.display_name.as_deref(), Some("dust repair"));
        assert_eq!(row.pane_title.as_deref(), Some("working title"));
    }

    #[test]
    fn accepts_rows_without_a_saved_name() {
        let row = parse_row("%325|CT|codex|CT|/work|CT|main|CT|agent|CT|74826|CT|@1|CT||CT|")
            .expect("valid legacy row");
        assert!(row.display_name.is_none());
        assert!(row.pane_title.is_none());
    }
}
