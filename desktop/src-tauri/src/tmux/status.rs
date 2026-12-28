//! Publishes agent markers, pane borders and titles as tmux options. tmux renders those
//! options itself, so its status line and borders never start a shell.

use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Notify;

use super::agent_titles::{clean_title, command, title_commands, TitlePane, MANUAL_RENAME_HOOK};
use super::pane_border::{border_text, BorderPane};
use crate::agent_session::{
    detect_process_provider, resolve_session_info_for_provider_with_cwd_fast, ProcessProvider,
    ProcessSnapshot, SessionInfo,
};
use crate::config::settings::AppSettings;
use crate::ipc::AgentActivity;

/// Hooks in clawtab.tmux signal this channel when panes appear or change size.
const CHANNEL: &str = "clawtab-panes";
/// Finds changes without a hook, such as a new directory or session title.
const INTERVAL: Duration = Duration::from_secs(5);
/// Combines the hooks of one action, such as a split.
const SETTLE: Duration = Duration::from_millis(50);
/// tmux rejects commands above 16 KB or 1000 arguments.
const MAX_COMMAND_BYTES: usize = 12_000;
const MAX_COMMAND_ARGS: usize = 900;
const WAITS_PER_CLIENT: usize = 100;
const SEPARATOR: &str = "|CT|";

const PANE_FIELDS: [&str; 36] = [
    "pane_id",
    "pane_pid",
    "pane_current_path",
    "pane_current_command",
    "pane_width",
    "pane_active",
    "session_name",
    "window_id",
    "window_name",
    "window_zoomed_flag",
    "automatic-rename",
    "@clawtab-auto-window-name",
    "@clawtab-manual-window-name",
    "@clawtab-agent-title",
    "@clawtab-display-name",
    "@clawtab-auto-yes",
    "@clawtab-editor-file",
    "@clawtab-pane-border-cache-command",
    "@clawtab-pane-path",
    "@clawtab-pane-info",
    "@clawtab-pane-has-info",
    "@clawtab-daemon-running",
    "@clawtab-agent-pane-present",
    "@clawtab-agent-pane-working",
    "@clawtab-agent-asking",
    "@clawtab-agent-pane-alert",
    "@clawtab-agent-pane-size-mb",
    "@clawtab-agent-pane-last-action-at",
    "@clawtab-agent-pane-background",
    "@clawtab-agent-present",
    "@clawtab-agent-working",
    "@clawtab-agent-question",
    "@clawtab-agent-alert",
    "@clawtab-agent-size-mb",
    "@clawtab-agent-last-action-at",
    "@clawtab-agent-background",
];
const PANE_MARKER: [&str; 7] = [
    "@clawtab-agent-pane-present",
    "@clawtab-agent-pane-working",
    "@clawtab-agent-asking",
    "@clawtab-agent-pane-alert",
    "@clawtab-agent-pane-size-mb",
    "@clawtab-agent-pane-last-action-at",
    "@clawtab-agent-pane-background",
];
const WINDOW_MARKER: [&str; 7] = [
    "@clawtab-agent-present",
    "@clawtab-agent-working",
    "@clawtab-agent-question",
    "@clawtab-agent-alert",
    "@clawtab-agent-size-mb",
    "@clawtab-agent-last-action-at",
    "@clawtab-agent-background",
];

static WAKE: Notify = Notify::const_new();
/// Empty until the first detection finishes, so a restart never looks like every agent left.
static MARKERS: Mutex<Option<HashMap<String, Marker>>> = Mutex::new(None);

type Commands = Vec<Vec<String>>;
type Sessions = HashMap<String, (ProcessProvider, SessionInfo)>;

/// The part of an agent's activity that tmux shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Marker {
    present: bool,
    working: bool,
    asking: bool,
    alert: bool,
    size_mb: u64,
    /// Unix seconds of the last user message, or 0.
    input_at: u64,
    /// Stopped until its background work finishes.
    background: bool,
}

impl Marker {
    fn new(activity: &AgentActivity) -> Self {
        let alert = activity.alert.as_deref().unwrap_or("");
        Self {
            present: true,
            working: activity.working,
            asking: activity.asking,
            alert: !alert.is_empty(),
            size_mb: session_size_mb(alert),
            input_at: activity.last_input_at_ms.unwrap_or(0) / 1000,
            background: activity.background,
        }
    }

    fn parse(values: [&str; 7]) -> Self {
        let number = |value: &str| value.parse().unwrap_or(0);
        Self {
            present: values[0] == "1",
            working: values[1] == "1",
            asking: values[2] == "1",
            alert: values[3] == "1",
            size_mb: number(values[4]),
            input_at: number(values[5]),
            background: values[6] == "1",
        }
    }

    fn values(self) -> [u64; 7] {
        [
            u64::from(self.present),
            u64::from(self.working),
            u64::from(self.asking),
            u64::from(self.alert),
            self.size_mb,
            self.input_at,
            u64::from(self.background),
        ]
    }

    fn add(&mut self, other: Self) {
        self.present |= other.present;
        self.working |= other.working;
        self.asking |= other.asking;
        self.alert |= other.alert;
        self.size_mb = self.size_mb.max(other.size_mb);
        self.input_at = self.input_at.max(other.input_at);
        self.background |= other.background;
    }

    fn commands(self, current: Self, names: [&str; 7], scope: &str, target: &str) -> Commands {
        let changed = names
            .iter()
            .zip(self.values().into_iter().zip(current.values()))
            .filter(|(_, (wanted, current))| wanted != current);
        changed
            .map(|(name, (wanted, _))| {
                if wanted == 0 && name.ends_with("-last-action-at") {
                    command(&["set-option", &format!("{scope}u"), "-t", target, name])
                } else {
                    command(&["set-option", scope, "-t", target, name, &wanted.to_string()])
                }
            })
            .collect()
    }
}

fn session_size_mb(alert: &str) -> u64 {
    alert
        .lines()
        .filter_map(|line| line.strip_prefix("Codex session file is "))
        .find_map(|rest| rest.split_once(" MB")?.0.parse().ok())
        .unwrap_or(0)
}

/// Store a complete detection result.
pub(crate) fn set_activity(activity: &[AgentActivity]) {
    let markers: HashMap<_, _> = activity
        .iter()
        .map(|item| (item.pane_id.clone(), Marker::new(item)))
        .collect();
    let mut stored = MARKERS.lock();
    if stored.as_ref() != Some(&markers) {
        *stored = Some(markers);
        refresh();
    }
}

/// Store activity reported between detections.
pub(crate) fn update_activity(activity: &[AgentActivity]) {
    let detected = MARKERS.lock().is_some();
    if detected {
        set_activity(activity);
    }
}

/// Update now instead of waiting for the next round.
pub fn refresh() {
    WAKE.notify_one();
}

/// Hide the markers, which would go stale without the daemon.
pub fn stop() {
    let _ = super::run(
        &["set-option", "-gq", "@clawtab-daemon-running", "0"],
        "tmux::status::stop",
    );
}

/// Keep the options current. `clear_name` removes the custom name of a pane whose agent left.
pub async fn run(
    settings: Arc<Mutex<AppSettings>>,
    clear_name: impl Fn(&str) + Send + Sync + 'static,
) {
    tokio::spawn(watch_hooks());
    let clear_name = Arc::new(clear_name);
    let mut sessions = Sessions::new();
    let mut next_round = Instant::now();
    loop {
        if Instant::now() >= next_round {
            next_round = Instant::now() + INTERVAL;
            sessions.clear();
        }
        let mut cached = std::mem::take(&mut sessions);
        let settings = Arc::clone(&settings);
        let clear_name = Arc::clone(&clear_name);
        let update = tokio::task::spawn_blocking(move || {
            match sync(&mut cached, &settings) {
                Ok(left) => left.iter().for_each(|pane| clear_name(pane)),
                Err(error) => log::debug!("tmux status update failed: {error}"),
            }
            cached
        });
        match update.await {
            Ok(cached) => sessions = cached,
            Err(error) => log::warn!("tmux status update stopped: {error}"),
        }
        tokio::select! {
            () = tokio::time::sleep_until(next_round.into()) => {}
            () = WAKE.notified() => tokio::time::sleep(SETTLE).await,
        }
    }
}

/// One tmux client reports many signals: it waits, prints a line and waits again.
async fn watch_hooks() {
    loop {
        let started = Instant::now();
        let child = tokio::process::Command::new("tmux")
            .args(wait_commands())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn();
        if let Ok(mut child) = child {
            if let Some(stdout) = child.stdout.take() {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(_)) = lines.next_line().await {
                    refresh();
                }
            }
            let _ = child.wait().await;
        }
        // Without a tmux server the client exits at once.
        if started.elapsed() < Duration::from_secs(1) {
            tokio::time::sleep(INTERVAL).await;
        }
    }
}

fn wait_commands() -> Vec<&'static str> {
    let mut args = Vec::new();
    for _ in 0..WAITS_PER_CLIENT {
        args.extend([
            "wait-for",
            CHANNEL,
            ";",
            "display-message",
            "-p",
            "changed",
            ";",
        ]);
    }
    args.pop();
    args
}

struct PaneRow<'a> {
    pane_id: &'a str,
    pid: &'a str,
    path: &'a str,
    command: &'a str,
    width: usize,
    active: bool,
    session: &'a str,
    window_id: &'a str,
    window_name: &'a str,
    zoomed: bool,
    automatic_rename: bool,
    auto_window_name: &'a str,
    manual_window_name: bool,
    agent_title: &'a str,
    display_name: &'a str,
    auto_yes: bool,
    editor_file: &'a str,
    shows_border: bool,
    border_path: &'a str,
    border_info: &'a str,
    border_has_info: &'a str,
    daemon_running: bool,
    marker: Marker,
    window_marker: Marker,
}

impl<'a> PaneRow<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let fields: Vec<&str> = line.split(SEPARATOR).collect();
        let f: [&str; PANE_FIELDS.len()] = fields.try_into().ok()?;
        Some(Self {
            pane_id: f[0],
            pid: f[1],
            path: f[2],
            command: f[3],
            width: f[4].parse().ok()?,
            active: f[5] == "1",
            session: f[6],
            window_id: f[7],
            window_name: f[8],
            zoomed: f[9] == "1",
            automatic_rename: f[10] == "1",
            auto_window_name: f[11],
            manual_window_name: f[12] == "1",
            agent_title: f[13],
            display_name: f[14],
            auto_yes: f[15] == "1",
            editor_file: f[16],
            shows_border: !f[17].is_empty(),
            border_path: f[18],
            border_info: f[19],
            border_has_info: f[20],
            daemon_running: f[21] == "1",
            marker: Marker::parse([f[22], f[23], f[24], f[25], f[26], f[27], f[28]]),
            window_marker: Marker::parse([f[29], f[30], f[31], f[32], f[33], f[34], f[35]]),
        })
    }

    fn in_view_session(&self) -> bool {
        self.session.starts_with("clawtab-") && self.session.contains("-view-")
    }
}

/// Compare every pane with its options and send only the differences. Returns the named
/// panes whose agent left.
fn sync(sessions: &mut Sessions, settings: &Mutex<AppSettings>) -> Result<Vec<String>, String> {
    let format = PANE_FIELDS
        .map(|field| format!("#{{{field}}}"))
        .join(SEPARATOR);
    let clients = "client|CT|#{client_control_mode}|CT|#{window_id}|CT|#{client_name}";
    // A daemon has no terminal, so tmux would replace non-ASCII text without -u.
    let output = super::run(
        &[
            "-u",
            "list-panes",
            "-a",
            "-F",
            &format,
            ";",
            "list-clients",
            "-F",
            clients,
        ],
        "tmux::status::list",
    )
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Ok(Vec::new());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut rows: Vec<_> = stdout.lines().filter_map(PaneRow::parse).collect();

    let names = pane_names(&rows, sessions, settings);
    let mut commands = Commands::new();
    let titles: Vec<_> = rows
        .iter()
        .filter(|row| !row.in_view_session())
        .map(|row| {
            let name = names.get(row.pane_id);
            TitlePane {
                pane_id: row.pane_id,
                window_id: row.window_id,
                window_name: row.window_name,
                automatic_rename: row.automatic_rename,
                last_window_title: row.auto_window_name,
                manual_window_name: row.manual_window_name,
                cached_title: row.agent_title,
                title: name.and_then(|name| name.title.clone()),
                is_agent: name.is_some_and(|name| name.is_agent),
            }
        })
        .collect();
    let titles = title_commands(&titles);
    if !titles.is_empty() {
        // Tells our own rename from one the user made, even to the same name.
        commands.push(command(&[
            "set-hook",
            "-g",
            "after-rename-window[111]",
            MANUAL_RENAME_HOOK,
        ]));
        commands.extend(titles);
    }

    // Linked windows appear once per session.
    let mut seen = HashSet::new();
    rows.retain(|row| seen.insert(row.pane_id));

    let mut left = Vec::new();
    if let Some(markers) = MARKERS.lock().as_ref() {
        commands.extend(marker_commands(&rows, markers));
        left = named_panes_without_agent(&rows, markers, &names);
        if rows.first().is_some_and(|row| !row.daemon_running) {
            commands.push(command(&[
                "set-option",
                "-gq",
                "@clawtab-daemon-running",
                "1",
            ]));
        }
    }

    let home = dirs::home_dir().unwrap_or_default();
    let (borders, windows) = border_commands(&rows, &names, &home.to_string_lossy());
    commands.extend(borders);
    // A client can close at any time, which would stop the commands after it, so these
    // go last.
    commands.extend(redraw_commands(&stdout, &windows));

    apply(&commands)?;
    Ok(left)
}

fn named_panes_without_agent(
    rows: &[PaneRow<'_>],
    markers: &HashMap<String, Marker>,
    names: &HashMap<String, PaneName>,
) -> Vec<String> {
    rows.iter()
        .filter(|row| {
            row.marker.present
                && !row.display_name.is_empty()
                && !markers.contains_key(row.pane_id)
                && names.get(row.pane_id).is_some_and(|name| name.agent_left)
        })
        .map(|row| row.pane_id.to_string())
        .collect()
}

/// Changing an option does not always redraw the border.
fn redraw_commands(listing: &str, windows: &HashSet<&str>) -> Commands {
    listing
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.splitn(4, SEPARATOR).collect();
            let ["client", control, window, name] = fields[..] else {
                return None;
            };
            (control != "1" && windows.contains(window))
                .then(|| command(&["refresh-client", "-S", "-t", name]))
        })
        .collect()
}

#[derive(Default)]
struct PaneName {
    is_agent: bool,
    /// The pane's process is listed without an agent. False when the listing failed, since
    /// a cleared name cannot be recovered.
    agent_left: bool,
    has_session: bool,
    title: Option<String>,
    /// The title, or a message when the session has no title yet.
    label: String,
}

fn pane_names(
    rows: &[PaneRow<'_>],
    sessions: &mut Sessions,
    settings: &Mutex<AppSettings>,
) -> HashMap<String, PaneName> {
    let snapshot = ProcessSnapshot::recent();
    let (task_titles, overrides) = {
        let settings = settings.lock();
        (
            settings.session_task_titles.clone(),
            settings.process_overrides.clone(),
        )
    };
    let mut names = HashMap::new();
    for row in rows {
        if names.contains_key(row.pane_id) {
            continue;
        }
        let provider = detect_process_provider(row.pid, Some(&snapshot))
            .filter(|provider| *provider != ProcessProvider::Shell);
        let Some(provider) = provider else {
            let name = PaneName {
                agent_left: snapshot.contains(row.pid),
                label: row.display_name.to_string(),
                ..PaneName::default()
            };
            names.insert(row.pane_id.to_string(), name);
            continue;
        };
        if sessions
            .get(row.pid)
            .is_none_or(|(known, _)| *known != provider)
        {
            let info = resolve_session_info_for_provider_with_cwd_fast(
                row.pid,
                Some(provider),
                Some(&snapshot),
                Some(row.path),
            );
            sessions.insert(row.pid.to_string(), (provider, info));
        }
        let info = &sessions[row.pid].1;
        let saved = overrides
            .get(row.pane_id)
            .filter(|saved| saved.matches_identity(row.pid, info.session_id.as_deref()));
        // Explicit pane names take priority over names from the agent.
        let title = (!row.display_name.is_empty())
            .then_some(row.display_name)
            .or_else(|| saved?.display_name.as_deref())
            .or_else(|| task_titles.get(Some(provider), info.session_id.as_deref()))
            .or(info.title.as_deref())
            .and_then(clean_title);
        let label = title
            .as_deref()
            .or_else(|| saved?.first_query.as_deref())
            .or(info.first_query.as_deref())
            .or_else(|| saved?.last_query.as_deref())
            .or(info.last_query.as_deref())
            .unwrap_or_default()
            .to_string();
        let name = PaneName {
            is_agent: true,
            agent_left: false,
            has_session: info.session_started_at.is_some() || info.started_epoch.is_some(),
            title,
            label,
        };
        names.insert(row.pane_id.to_string(), name);
    }
    names
}

fn marker_commands(rows: &[PaneRow<'_>], markers: &HashMap<String, Marker>) -> Commands {
    let mut commands = Commands::new();
    let mut windows: Vec<(&str, Marker, Marker)> = Vec::new();
    // An alert asks for attention like a question does.
    let wanted = |row: &PaneRow<'_>| {
        let marker = markers.get(row.pane_id).copied().unwrap_or_default();
        Marker {
            asking: marker.asking || marker.alert,
            ..marker
        }
    };
    for row in rows {
        commands.extend(wanted(row).commands(row.marker, PANE_MARKER, "-pq", row.pane_id));
        let index = windows
            .iter()
            .position(|(window, ..)| *window == row.window_id)
            .unwrap_or_else(|| {
                windows.push((row.window_id, row.window_marker, Marker::default()));
                windows.len() - 1
            });
        if let Some(marker) = markers.get(row.pane_id) {
            windows[index].2.add(*marker);
        }
    }
    for (window, current, marker) in windows {
        commands.extend(marker.commands(current, WINDOW_MARKER, "-wq", window));
    }
    // Move to the next question in the window once the selected pane is answered. A zoomed
    // window keeps its pane, since selecting another one would unzoom it.
    for answered in rows
        .iter()
        .filter(|row| row.active && !row.zoomed && row.marker.asking && !wanted(row).asking)
    {
        let next = rows
            .iter()
            .find(|row| row.window_id == answered.window_id && wanted(row).asking);
        if let Some(next) = next {
            commands.push(command(&["select-pane", "-t", next.pane_id]));
        }
    }
    commands
}

fn border_commands<'a>(
    rows: &[PaneRow<'a>],
    names: &HashMap<String, PaneName>,
    home: &str,
) -> (Commands, HashSet<&'a str>) {
    let mut commands = Commands::new();
    let mut windows = HashSet::new();
    let unnamed = PaneName::default();
    for row in rows.iter().filter(|row| row.shows_border) {
        let name = names.get(row.pane_id).unwrap_or(&unnamed);
        let text = border_text(&BorderPane {
            pane_id: row.pane_id,
            width: row.width,
            command: row.command,
            path: row.path,
            home,
            editor_file: row.editor_file,
            auto_yes: row.auto_yes,
            title: &name.label,
            has_session: name.has_session,
        });
        let has_info = if text.has_info { "1" } else { "0" };
        for (option, current, wanted) in [
            ("@clawtab-pane-path", row.border_path, text.path.as_str()),
            ("@clawtab-pane-info", row.border_info, text.info.as_str()),
            ("@clawtab-pane-has-info", row.border_has_info, has_info),
        ] {
            if current != wanted {
                windows.insert(row.window_id);
                commands.push(command(&[
                    "set-option",
                    "-pq",
                    "-t",
                    row.pane_id,
                    option,
                    wanted,
                ]));
            }
        }
    }
    (commands, windows)
}

fn apply(commands: &[Vec<String>]) -> Result<(), String> {
    for batch in batches(commands) {
        let args: Vec<_> = batch.iter().map(String::as_str).collect();
        let output = super::run(&args, "tmux::status::apply").map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
    }
    Ok(())
}

fn batches(commands: &[Vec<String>]) -> Vec<Vec<String>> {
    let mut batches: Vec<Vec<String>> = Vec::new();
    let mut used = 0;
    for command in commands {
        let bytes = command.iter().map(|arg| arg.len() + 1).sum::<usize>() + 2;
        match batches.last_mut() {
            Some(batch)
                if used + bytes <= MAX_COMMAND_BYTES
                    && batch.len() + command.len() < MAX_COMMAND_ARGS =>
            {
                batch.push(";".to_string());
                batch.extend_from_slice(command);
                used += bytes;
            }
            _ => {
                batches.push(command.clone());
                used = bytes;
            }
        }
    }
    batches
}

#[cfg(test)]
#[path = "status_tests.rs"]
mod tests;
