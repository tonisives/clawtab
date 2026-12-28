use super::*;

struct Pane {
    id: &'static str,
    window: &'static str,
    active: bool,
    zoomed: bool,
    marker: Marker,
    window_marker: Marker,
}

fn pane(id: &'static str, window: &'static str) -> Pane {
    Pane {
        id,
        window,
        active: false,
        zoomed: false,
        marker: Marker::default(),
        window_marker: Marker::default(),
    }
}

fn agent(marker: Marker) -> Marker {
    Marker {
        present: true,
        ..marker
    }
}

fn activity(pane_id: &str, alert: Option<&str>) -> AgentActivity {
    AgentActivity {
        pane_id: pane_id.to_string(),
        last_action_at_ms: Some(1_700_000_180_000),
        last_input_at_ms: Some(1_700_000_060_999),
        working: false,
        asking: false,
        background: false,
        alert: alert.map(str::to_string),
    }
}

fn row(pane: &Pane) -> PaneRow<'static> {
    let mut row = PaneRow::parse(EMPTY_ROW).unwrap();
    row.pane_id = pane.id;
    row.window_id = pane.window;
    row.active = pane.active;
    row.zoomed = pane.zoomed;
    row.marker = pane.marker;
    row.window_marker = pane.window_marker;
    row
}

const EMPTY_ROW: &str = "%1|CT|10|CT|/tmp|CT|zsh|CT|120|CT|0|CT|main|CT|@1|CT|zsh|CT|0|CT|1|CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT||CT|";

fn updates(panes: &[Pane], markers: &[(&str, Marker)]) -> Vec<String> {
    let rows: Vec<_> = panes.iter().map(row).collect();
    let markers = markers
        .iter()
        .map(|(id, marker)| ((*id).to_string(), *marker))
        .collect();
    marker_commands(&rows, &markers)
        .iter()
        .map(|args| args.join(" "))
        .collect()
}

#[test]
fn alert_asks_for_attention_in_its_pane_but_not_as_a_question() {
    let alert = agent(Marker {
        alert: true,
        ..Marker::default()
    });
    let working = agent(Marker {
        working: true,
        ..Marker::default()
    });
    assert_eq!(
        updates(
            &[pane("%1", "@1"), pane("%2", "@1")],
            &[("%1", alert), ("%2", working)]
        ),
        [
            "set-option -pq -t %1 @clawtab-agent-pane-present 1",
            "set-option -pq -t %1 @clawtab-agent-asking 1",
            "set-option -pq -t %1 @clawtab-agent-pane-alert 1",
            "set-option -pq -t %2 @clawtab-agent-pane-present 1",
            "set-option -pq -t %2 @clawtab-agent-pane-working 1",
            "set-option -wq -t @1 @clawtab-agent-present 1",
            "set-option -wq -t @1 @clawtab-agent-working 1",
            "set-option -wq -t @1 @clawtab-agent-alert 1",
        ]
    );
}

#[test]
fn unchanged_markers_send_nothing_and_a_removed_agent_clears_them() {
    let marker = agent(Marker {
        input_at: 1_700_000_060,
        ..Marker::default()
    });
    let shown = || Pane {
        marker,
        window_marker: marker,
        ..pane("%1", "@1")
    };
    assert!(updates(&[shown()], &[("%1", marker)]).is_empty());
    assert_eq!(
        updates(&[shown()], &[]),
        [
            "set-option -pq -t %1 @clawtab-agent-pane-present 0",
            "set-option -pqu -t %1 @clawtab-agent-pane-last-action-at",
            "set-option -wq -t @1 @clawtab-agent-present 0",
            "set-option -wqu -t @1 @clawtab-agent-last-action-at",
        ]
    );
}

#[test]
fn window_shows_the_newest_message_and_largest_session() {
    let old = agent(Marker {
        input_at: 1_700_000_000,
        size_mb: 590,
        alert: true,
        ..Marker::default()
    });
    let new = agent(Marker {
        input_at: 1_700_000_060,
        size_mb: 1200,
        alert: true,
        ..Marker::default()
    });
    let commands = updates(
        &[pane("%1", "@1"), pane("%2", "@1")],
        &[("%1", old), ("%2", new)],
    );
    for expected in [
        "set-option -pq -t %1 @clawtab-agent-pane-size-mb 590",
        "set-option -wq -t @1 @clawtab-agent-size-mb 1200",
        "set-option -wq -t @1 @clawtab-agent-last-action-at 1700000060",
    ] {
        assert!(
            commands.iter().any(|command| command == expected),
            "{commands:?}"
        );
    }
    // An older remaining agent replaces the newer time of one that left.
    let shown = Pane {
        marker: old,
        window_marker: new,
        ..pane("%1", "@1")
    };
    let commands = updates(&[shown], &[("%1", old)]);
    assert!(commands
        .contains(&"set-option -wq -t @1 @clawtab-agent-last-action-at 1700000000".to_string()));
}

#[test]
fn background_work_marks_the_pane_and_its_window() {
    let mut waiting = activity("%1", None);
    waiting.background = true;
    let marker = Marker::new(&waiting);
    assert!(marker.background && !marker.working);
    let idle = agent(Marker::default());
    let commands = updates(
        &[pane("%1", "@1"), pane("%2", "@1")],
        &[("%1", marker), ("%2", idle)],
    );
    for expected in [
        "set-option -pq -t %1 @clawtab-agent-pane-background 1",
        "set-option -wq -t @1 @clawtab-agent-background 1",
    ] {
        assert!(
            commands.iter().any(|command| command == expected),
            "{commands:?}"
        );
    }
    assert!(!commands
        .iter()
        .any(|command| command.contains("-t %2 @clawtab-agent-pane-background")));
}

#[test]
fn answering_a_question_moves_to_the_next_one_in_that_window() {
    let asking = agent(Marker {
        asking: true,
        ..Marker::default()
    });
    let idle = agent(Marker::default());
    let selected = |zoomed, active| Pane {
        active,
        zoomed,
        marker: asking,
        ..pane("%1", "@1")
    };
    let waiting = |window| Pane {
        marker: asking,
        ..pane("%2", window)
    };
    let moves = |panes: &[Pane]| {
        updates(panes, &[("%1", idle), ("%2", asking)])
            .into_iter()
            .filter(|command| command.starts_with("select-pane"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        moves(&[selected(false, true), waiting("@1")]),
        ["select-pane -t %2"]
    );
    assert!(moves(&[selected(true, true), waiting("@1")]).is_empty());
    assert!(moves(&[selected(false, false), waiting("@1")]).is_empty());
    assert!(moves(&[selected(false, true), waiting("@2")]).is_empty());
}

#[test]
fn marker_ignores_agent_output_times_and_reads_the_session_size() {
    let marker = Marker::new(&activity("%1", None));
    assert_eq!(marker.input_at, 1_700_000_060);
    let mut later = activity("%1", None);
    later.last_action_at_ms = Some(1_800_000_000_000);
    assert_eq!(Marker::new(&later), marker);
    let alert =
        "Selected model is at capacity.\nCodex session file is 1200 MB (warning at 200 MB).";
    assert_eq!(Marker::new(&activity("%1", Some(alert))).size_mb, 1200);
    assert_eq!(
        Marker::new(&activity("%1", Some("Quota exceeded"))).size_mb,
        0
    );
}

#[test]
fn a_custom_name_is_cleared_only_when_the_agent_is_seen_to_have_left() {
    let mut named = pane("%1", "@1");
    named.marker = agent(Marker::default());
    let mut rows = vec![row(&named)];
    rows[0].display_name = "team/weekly-report";
    let name = |agent_left| {
        let name = PaneName {
            agent_left,
            ..PaneName::default()
        };
        HashMap::from([("%1".to_string(), name)])
    };
    let detected = HashMap::from([("%1".to_string(), named.marker)]);
    let none = HashMap::new();

    assert_eq!(named_panes_without_agent(&rows, &none, &name(true)), ["%1"]);
    // An empty detection without a process listing says nothing about the agent.
    assert!(named_panes_without_agent(&rows, &none, &name(false)).is_empty());
    assert!(named_panes_without_agent(&rows, &detected, &name(true)).is_empty());
}

#[test]
fn large_updates_are_split_below_the_tmux_limits() {
    for (count, size) in [(60, 900), (400, 1)] {
        let value = "a".repeat(size);
        let commands: Vec<_> = (0..count)
            .map(|_| command(&["set-option", "-gq", "@x", &value]))
            .collect();
        let batches = batches(&commands);
        assert!(batches.len() > 1);
        let sent: usize = batches
            .iter()
            .map(|batch| batch.iter().filter(|arg| *arg == "set-option").count())
            .sum();
        assert_eq!(sent, count);
        for batch in batches {
            assert!(batch.iter().map(|arg| arg.len() + 1).sum::<usize>() <= MAX_COMMAND_BYTES);
            assert!(batch.len() < MAX_COMMAND_ARGS);
            assert_ne!(batch.last().unwrap(), ";");
        }
    }
}

struct Server(std::path::PathBuf);

impl Server {
    fn command(&self) -> std::process::Command {
        let mut command = std::process::Command::new("tmux");
        command.arg("-u").arg("-S").arg(&self.0);
        command
    }

    fn run(&self, args: &[&str]) -> String {
        let output = self.command().args(args).output().expect("tmux");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_string()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.command().arg("kill-server").output();
    }
}

#[test]
fn tmux_lists_every_field_and_renders_the_border() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server(dir.path().join("tmux.sock"));
    server.run(&[
        "-f",
        "/dev/null",
        "new-session",
        "-d",
        "-x",
        "240",
        "-y",
        "50",
    ]);
    server.run(&[
        "set-option",
        "-g",
        "@clawtab-pane-border-cache-command",
        "x",
    ]);
    server.run(&[
        "set-option",
        "-p",
        "@clawtab-display-name",
        "Tâche #{literal} \\;",
    ]);
    let format = PANE_FIELDS
        .map(|field| format!("#{{{field}}}"))
        .join(SEPARATOR);
    let listed = server.run(&["list-panes", "-a", "-F", &format]);
    let row = PaneRow::parse(&listed).expect("every field");
    assert_eq!((row.width, row.display_name), (240, "Tâche #{literal} ;"));
    let names = HashMap::from([(
        row.pane_id.to_string(),
        PaneName {
            label: row.display_name.to_string(),
            has_session: true,
            ..PaneName::default()
        },
    )]);
    let (commands, windows) = border_commands(&[row], &names, "/nowhere");
    assert_eq!(windows.len(), 1);
    for batch in batches(&commands) {
        server.run(&batch.iter().map(String::as_str).collect::<Vec<_>>());
    }
    // A second look finds nothing to change.
    let listed = server.run(&["list-panes", "-a", "-F", &format]);
    let row = PaneRow::parse(&listed).unwrap();
    assert!(border_commands(&[row], &names, "/nowhere").0.is_empty());

    server.run(&[
        "set-option",
        "-g",
        "pane-border-format",
        "#{E:@clawtab-pane-info}",
    ]);
    let render = || {
        let text = server.run(&["display-message", "-p", "#{E:pane-border-format}"]);
        let mut plain = String::new();
        let mut rest = text.as_str();
        while let Some((before, style)) = rest.split_once("#[") {
            plain.push_str(before);
            rest = style.split_once(']').map_or("", |(_, after)| after);
        }
        plain + rest
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for (seconds, long, short) in [
        (0, "just now", "jn"),
        (90, "1m ago", "1m"),
        (7_230, "2h ago", "2h"),
        (259_230, "3d ago", "3d"),
    ] {
        let at = (now - seconds).to_string();
        server.run(&[
            "set-option",
            "-p",
            "@clawtab-agent-pane-last-action-at",
            &at,
        ]);
        for (width, age) in [("240", long), ("70", short)] {
            server.run(&["resize-window", "-x", width]);
            assert!(
                render().ends_with(&format!("{{literal}} ; | {age}")),
                "{}",
                render()
            );
        }
    }
    server.run(&["set-option", "-pu", "@clawtab-agent-pane-last-action-at"]);
    assert!(render().ends_with("{literal} ;"));
}

#[test]
fn one_tmux_client_reports_repeated_signals() {
    use std::io::{BufRead, BufReader};
    let dir = tempfile::tempdir().unwrap();
    let server = Server(dir.path().join("tmux.sock"));
    server.run(&["-f", "/dev/null", "new-session", "-d"]);
    let hook = format!("wait-for -S {CHANNEL}");
    server.run(&["set-hook", "-g", "window-layout-changed[100]", &hook]);
    let mut waiter = server
        .command()
        .args(wait_commands())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(waiter.stdout.take().unwrap()).lines();
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(200));
        server.run(&["split-window", "-d"]);
        assert_eq!(lines.next().unwrap().unwrap(), "changed");
    }
    assert!(waiter.try_wait().unwrap().is_none());
    let _ = waiter.kill();
    let _ = waiter.wait();
}
