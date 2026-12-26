//! One listing of every pane, shared by the loops that need it.

use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SEPARATOR: &str = "|CT|";
/// The question loop lists the panes every 2 seconds.
const MAX_AGE: Duration = Duration::from_secs(3);
/// The title comes last because it can contain anything.
const FIELDS: [&str; 10] = [
    "pane_id",
    "pane_pid",
    "pane_current_path",
    "session_name",
    "window_name",
    "history_size",
    "pane_width",
    "pane_height",
    "cursor_y",
    "pane_title",
];

type Listing = Arc<Vec<Pane>>;
static LAST: Mutex<Option<(Instant, Listing)>> = Mutex::new(None);

#[derive(Debug, PartialEq)]
pub(crate) struct Pane {
    pub id: String,
    pub pid: String,
    pub path: String,
    pub session: String,
    pub window: String,
    pub history_size: u64,
    pub width: u16,
    pub height: u16,
    pub cursor_y: u16,
    pub title: String,
}

impl Pane {
    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.splitn(FIELDS.len(), SEPARATOR).collect();
        let f: [&str; FIELDS.len()] = fields.try_into().ok()?;
        Some(Self {
            id: f[0].into(),
            pid: f[1].into(),
            path: f[2].into(),
            session: f[3].into(),
            window: f[4].into(),
            history_size: f[5].parse().unwrap_or_default(),
            width: f[6].parse().unwrap_or_default(),
            height: f[7].parse().unwrap_or_default(),
            cursor_y: f[8].parse().unwrap_or_default(),
            title: f[9].into(),
        })
    }
}

/// Panes of linked windows are listed once per session.
pub(crate) fn list() -> Result<Listing, String> {
    read(&mut LAST.lock())
}

/// Like `list`, but a listing from the last seconds will do.
pub(crate) fn recent() -> Result<Listing, String> {
    let mut last = LAST.lock();
    match last.as_ref() {
        Some((at, panes)) if at.elapsed() < MAX_AGE => Ok(Arc::clone(panes)),
        _ => read(&mut last),
    }
}

fn read(last: &mut Option<(Instant, Listing)>) -> Result<Listing, String> {
    let at = Instant::now();
    let format = FIELDS.map(|field| format!("#{{{field}}}")).join(SEPARATOR);
    let output = super::run(&["list-panes", "-a", "-F", &format], "tmux::panes::list")
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        *last = None;
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let panes: Listing = Arc::new(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(Pane::parse)
            .collect(),
    );
    *last = Some((at, Arc::clone(&panes)));
    Ok(panes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_can_contain_the_separator() {
        let pane = Pane::parse("%1|CT|10|CT|/a b|CT|main|CT|zsh|CT|5|CT|80|CT|24|CT|3|CT|x|CT|y");
        assert_eq!(
            pane,
            Some(Pane {
                id: "%1".into(),
                pid: "10".into(),
                path: "/a b".into(),
                session: "main".into(),
                window: "zsh".into(),
                history_size: 5,
                width: 80,
                height: 24,
                cursor_y: 3,
                title: "x|CT|y".into(),
            })
        );
        assert_eq!(Pane::parse("%1|CT|10"), None);
    }
}
