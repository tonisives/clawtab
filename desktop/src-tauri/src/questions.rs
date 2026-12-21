use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clawtab_protocol::{ClaudeQuestion, QuestionOption};

use crate::agent_hooks::{HookAgentState, HookPaneState, HookRuntime};
use crate::agent_session::{
    detect_process_provider, ProcessProvider, ProcessSnapshot, SessionActivity,
};
use crate::config::jobs::{JobStatus, JobsConfig};
use crate::config::settings::AppSettings;
use crate::ipc::AgentActivity;
use crate::relay::RelayHandle;

mod completions;
#[cfg(test)]
mod hermes_live_tests;

type DetectedAgent = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    u64,
    u16,
    u16,
    ProcessProvider,
    bool,
);

const RECENT_ACTIVITY_WINDOW: Duration = Duration::from_secs(8);
const PROCESS_SNAPSHOT_INTERVAL: Duration = Duration::from_secs(5);
const HOOK_SCREEN_FALLBACK_INTERVAL: Duration = Duration::from_secs(10);

/// Strip ANSI escape sequences from text.
pub(crate) fn strip_ansi(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                // CSI sequences: ESC [ ... (letter)
                Some(&'[') => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        chars.next();
                        if next.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
                // OSC sequences: ESC ] ... (ST or BEL)
                Some(&']') => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        chars.next();
                        if next == '\x07' {
                            break;
                        } // BEL
                        if next == '\x1b' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                // Other ESC sequences (ESC + single char like ESC ( B)
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// Parse numbered options from interactive terminal output.
/// Matches lines like "1. Fix the bug" or "  > 2. Skip this step"
/// Only returns options if the output looks like an interactive prompt
/// (contains prompt indicators like navigation hints or approval text.)
pub fn parse_numbered_options(text: &str) -> Vec<QuestionOption> {
    let text = &strip_ansi(text);
    let is_codex_plan_confirmation = text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(12)
        .any(|line| {
            let lower = line.to_lowercase();
            lower.contains("press enter to confirm") || lower.contains("implement this plan?")
        });

    // Collect all contiguous groups of numbered items, keep only the last group.
    // This avoids picking up numbered plans/lists that appear before the actual prompt.
    // Scan the full capture: wrapped approval options can exceed 30 terminal rows.
    let mut groups: Vec<Vec<QuestionOption>> = Vec::new();
    let mut current_group: Vec<QuestionOption> = Vec::new();

    for line in text.lines() {
        let trimmed =
            line.trim_start_matches(|c: char| c.is_whitespace() || ">~`|›»❯▸▶".contains(c));
        if let Some(rest) = trimmed.strip_prefix(|c: char| c.is_ascii_digit()) {
            let digit_end = rest.find(". ");
            if let Some(dot_pos) = digit_end {
                let number_str = &trimmed[..trimmed.len() - rest.len() + dot_pos];
                if number_str.chars().all(|c| c.is_ascii_digit()) {
                    let mut label = rest[dot_pos + 2..].trim().to_string();
                    if !label.is_empty() {
                        if is_codex_plan_confirmation {
                            if let Some(description_start) = label.find("  ") {
                                label.truncate(description_start);
                            }
                        }
                        // Truncate long labels (e.g. "Yes, and don't ask again: mkdir -p ...")
                        if label.len() > 60 {
                            let mut end = 60;
                            while end > 0 && !label.is_char_boundary(end) {
                                end -= 1;
                            }
                            label = format!("{}...", label[..end].trim_end());
                        }
                        // A new first option starts a new menu, even when earlier
                        // numbered output and the prompt heading are indented.
                        if number_str == "1" {
                            current_group.clear();
                        }
                        current_group.push(QuestionOption {
                            number: number_str.to_string(),
                            label,
                            selected: false,
                            col: 0,
                        });
                        continue;
                    }
                }
            }
        }
        // A composer below printed options means that menu is transcript text.
        if line.trim_start().starts_with(['›', '❯']) {
            groups.clear();
            current_group.clear();
            continue;
        }
        // Only break the group on lines that look like real content (not
        // description lines, separators, or blanks between numbered options).
        // Description lines are indented text under an option, separator lines
        // are made of box-drawing chars / dashes, and blank lines appear between
        // option sections (e.g. before "Chat about this").
        if !current_group.is_empty() {
            let stripped = line.trim();
            let is_blank = stripped.is_empty();
            let is_separator =
                !stripped.is_empty() && stripped.chars().all(|c| "─━═-—–_│|┊┆".contains(c));
            let is_indented_desc = line.starts_with("  ") || line.starts_with('\t');
            if !is_blank && !is_separator && !is_indented_desc {
                groups.push(std::mem::take(&mut current_group));
            }
        }
    }
    if !current_group.is_empty() {
        groups.push(current_group);
    }

    let options = groups.into_iter().last().unwrap_or_default();

    if options.is_empty() {
        return options;
    }

    if !has_interactive_prompt_indicator(text) {
        return Vec::new();
    }

    options
}

fn parse_live_numbered_options(text: &str, provider: Option<ProcessProvider>) -> Vec<QuestionOption> {
    let options = parse_numbered_options(text);
    // A short Claude pane can show the prompt heading, one choice and its
    // keyboard hint while the rest of the menu is clipped.
    if provider == Some(ProcessProvider::Claude)
        && !matches!(options.as_slice(), [first, second, ..] if first.number == "1" && second.number == "2")
    {
        return Vec::new();
    }
    options
}

/// Check whether the terminal output contains indicators of an interactive prompt.
/// Claude/Codex use two common kinds of numbered prompts:
///   Option menus: "Enter to select · ↑/↓ to navigate · Esc to cancel"
///   Tool permissions: "Esc to cancel · Tab to amend · ctrl+e to explain"
/// Both should be detected so notification cards appear for all interactive prompts.
/// Checks the last 12 non-empty lines (not just the very last) to handle trailing
/// whitespace or invisible characters left by TUI rendering.
fn has_interactive_prompt_indicator(text: &str) -> bool {
    if is_codex_mcp_permission(text) || requires_manual_answer(text) {
        return true;
    }
    let tail: Vec<String> = text
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(12)
        .map(|line| line.to_lowercase())
        .collect();

    for lower in &tail {
        if lower.contains("enter to select")
            || lower.contains("to navigate")
            || lower.contains("tab to amend")
            || lower.contains("esc to cancel")
            || lower.contains("press enter to confirm")
            || lower.contains("implement this plan?")
        {
            return true;
        }
    }

    let joined = tail.join("\n");
    joined.contains("would you like to run the following command")
        || joined.contains("would you like to run this command")
        || joined.contains("yes, proceed (y)")
}

/// MCP permissions use a Field form, while user decisions use a Question form.
/// Inspect its heading so transcript text and tool arguments cannot turn a
/// permission into a planning question.
fn is_codex_mcp_permission(screen: &str) -> bool {
    let plain = strip_ansi(screen);
    let lines: Vec<_> = plain
        .lines()
        .map(|line| line.trim().trim_start_matches(['•', '›', '>']).trim())
        .collect();
    let Some(field) = lines.iter().rposition(|line| {
        line.starts_with("Field ")
            || line.starts_with("Question ")
            || line.eq_ignore_ascii_case("Implement this plan?")
    }) else {
        return false;
    };
    let Some((current, total)) = lines[field]
        .strip_prefix("Field ")
        .and_then(|progress| progress.split_once('/'))
    else {
        return false;
    };
    if [current, total]
        .iter()
        .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    let heading = lines[field + 1..]
        .iter()
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    heading.starts_with("Allow the ") && heading.contains(" MCP server to run tool ")
}

/// Codex user-input forms and plan confirmations need a deliberate answer,
/// including when their choices happen to be Yes and No.
fn requires_manual_answer(screen: &str) -> bool {
    if is_codex_mcp_permission(screen) {
        return false;
    }
    strip_ansi(screen)
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(12)
        .any(|line| {
            let lower = line.trim().to_lowercase();
            if lower.contains("to navigate questions")
                || lower.contains("to submit answer")
                || lower.contains("next question")
                || lower.contains("prev question")
                || lower.contains("submit with unanswered questions?")
                || lower.contains("implement this plan?")
            {
                return true;
            }
            let heading = lower.trim_start_matches(['•', '›', '>']).trim();
            let Some(progress) = heading
                .strip_prefix("question ")
                .and_then(|rest| rest.split_whitespace().next())
            else {
                return false;
            };
            progress.split_once('/').is_some_and(|(current, total)| {
                !current.is_empty()
                    && current.bytes().all(|byte| byte.is_ascii_digit())
                    && !total.is_empty()
                    && total.bytes().all(|byte| byte.is_ascii_digit())
            })
        })
}

pub(crate) fn auto_yes_applies(
    question: &ClaudeQuestion,
    auto_yes_panes: &HashSet<String>,
) -> bool {
    !question.requires_manual_answer && auto_yes_panes.contains(&question.pane_id)
}

/// Only inspect the latest output block above the composer. Older failures in
/// the transcript must not turn a recovered session back into an alert.
fn terminal_alert(screen: &str, provider: ProcessProvider) -> Option<String> {
    if codex_working_status(screen) || claude_working_status(screen) == Some(true) {
        return None;
    }
    let plain = strip_ansi(screen);
    let lines: Vec<&str> = plain.lines().map(str::trim).collect();
    let composer = lines
        .iter()
        .rposition(|line| line.starts_with('\u{203a}') || line.starts_with('\u{276f}'));
    let end = composer.unwrap_or(lines.len());
    let output = &lines[..end];
    let mut blocks = output
        .rsplit(|line| line.is_empty() || line.chars().all(|ch| "─━═".contains(ch)))
        .filter(|block| !block.is_empty());
    let mut block = blocks.next()?;
    if block.first() == Some(&"\u{2022} Queued follow-up inputs") {
        block = blocks.next()?;
    }
    let message = block.join(" ");
    let lower = message.to_lowercase();
    let is_error = match provider {
        ProcessProvider::Codex => message.starts_with('\u{25a0}'),
        ProcessProvider::Claude => {
            lower.starts_with("api error:")
                || lower.starts_with("you've hit your limit")
                || lower.starts_with("you’ve hit your limit")
                || lower.starts_with("usage limit reached")
        }
        _ => {
            lower.starts_with("error:")
                || lower.starts_with("api error:")
                || lower.starts_with("provider error:")
        }
    };
    let actionable = [
        "at capacity",
        "overloaded",
        "rate limit",
        "rate_limit",
        "usage limit",
        "hit your limit",
        "quota",
        "insufficient_quota",
        "too many requests",
        "authentication",
        "unauthorized",
        "invalid api key",
        "invalid_api_key",
        "failed to connect",
        "connection",
        "network",
        "timed out",
        "timeout",
        "stream disconnected",
        "stream error",
        "internal server error",
        "service unavailable",
        "context window",
        "context length",
        "api error:",
        "please try again",
        "please try a different model",
    ]
    .iter()
    .any(|pattern| lower.contains(pattern));
    (is_error && actionable).then(|| message.chars().take(500).collect())
}

/// Check whether stripped terminal output looks like an opencode select-box prompt.
/// Opencode shows buttons like "Allow once  Allow always  Reject" with a hint line
/// containing keyboard shortcut hints like "⇆ select  enter confirm".
/// We require "enter confirm" as the specific pattern to avoid false positives from
/// prose text that incidentally contains "select" and "confirm".
fn has_opencode_prompt_indicator(text: &str) -> bool {
    let tail: Vec<String> = text
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(12)
        .map(|line| line.to_lowercase())
        .collect();

    for lower in &tail {
        // "enter confirm" is the specific opencode keyboard hint pattern
        if lower.contains("enter confirm") {
            return true;
        }
    }
    false
}

/// Parse opencode-style select-box buttons from raw ANSI terminal output.
///
/// Opencode renders permission prompts as horizontally-arranged buttons on a single
/// line, with the selected button highlighted (orange bg: 48;2;245;167;66).
/// The same line also contains keyboard hints like "ctrl+f fullscreen  ⇆ select  enter confirm".
///
/// Returns a tuple of (options, button_row_index) where button_row_index is the
/// 0-indexed line number in the captured text.
pub fn parse_opencode_buttons(ansi_text: &str) -> (Vec<QuestionOption>, u16) {
    let stripped = strip_ansi(ansi_text);
    if !has_opencode_prompt_indicator(&stripped) {
        return (Vec::new(), 0);
    }

    // Find the line that contains the buttons + hint text
    let lines: Vec<&str> = ansi_text.lines().collect();
    let stripped_lines: Vec<String> = lines.iter().map(|l| strip_ansi(l)).collect();

    let mut button_line_idx = None;
    for (i, sl) in stripped_lines.iter().enumerate().rev() {
        let lower = sl.to_lowercase();
        if lower.contains("select") && lower.contains("confirm") {
            button_line_idx = Some(i);
            break;
        }
    }

    let Some(line_idx) = button_line_idx else {
        return (Vec::new(), 0);
    };

    let ansi_line = lines[line_idx];
    let clean_line = &stripped_lines[line_idx];

    // The button area ends before the first keyboard hint.
    // Find "ctrl+" which marks the start of keyboard hints.
    let button_area_end = clean_line
        .to_lowercase()
        .find("ctrl+")
        .unwrap_or(clean_line.len());
    let button_area = &clean_line[..button_area_end];

    // Extract button labels: non-empty trimmed words separated by 2+ spaces.
    // Skip the leading border character (┃ or similar).
    let content = button_area.trim_start_matches(|c: char| c.is_whitespace() || "┃│|".contains(c));
    let mut labels: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut space_run = 0;
    for ch in content.chars() {
        if ch == ' ' {
            space_run += 1;
            if space_run >= 2 && !current.is_empty() {
                labels.push(current.trim().to_string());
                current.clear();
            }
        } else {
            if space_run >= 1 && !current.is_empty() {
                current.push(' ');
            }
            space_run = 0;
            current.push(ch);
        }
    }
    if !current.trim().is_empty() {
        labels.push(current.trim().to_string());
    }

    // Filter out empty labels
    labels.retain(|l| !l.is_empty());

    if labels.is_empty() {
        return (Vec::new(), 0);
    }

    // Now determine column positions and selected state from the ANSI line.
    // Walk through the ANSI text, tracking display column and current background color.
    let selected_bg = "48;2;245;167;66"; // orange
    let mut options: Vec<QuestionOption> = Vec::new();

    for (idx, label) in labels.iter().enumerate() {
        // Find the column position of this label in the stripped line
        let col = find_label_column(
            clean_line,
            label,
            if idx > 0 {
                options
                    .last()
                    .map(|o| (o.col as usize) + options.last().map(|o| o.label.len()).unwrap_or(0))
                    .unwrap_or(0)
            } else {
                0
            },
        );

        // Check if this label's position in the ANSI line has the selected background
        let is_selected = is_label_highlighted(ansi_line, label, selected_bg);

        options.push(QuestionOption {
            number: idx.to_string(),
            label: label.clone(),
            selected: is_selected,
            col: col as u16,
        });
    }

    (options, line_idx as u16)
}

/// Find the display column of a label in a stripped line, starting search from `start_col`.
fn find_label_column(line: &str, label: &str, start_col: usize) -> usize {
    // Find the label text in the line after start_col
    if let Some(pos) = line[start_col..].find(label) {
        start_col + pos
    } else if let Some(pos) = line.find(label) {
        pos
    } else {
        0
    }
}

/// Check whether a label appears with a highlighted background in the ANSI line.
/// Walks the ANSI text looking for the label text and checking if the active
/// background color at that point matches the highlight color.
fn is_label_highlighted(ansi_line: &str, label: &str, highlight_bg: &str) -> bool {
    let mut current_bg = String::new();
    let mut visible_text = String::new();
    let mut chars = ansi_line.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                let mut seq = String::new();
                while let Some(&next) = chars.peek() {
                    chars.next();
                    if next.is_ascii_alphabetic() {
                        if next == 'm' {
                            // CSI m sequence - color codes
                            // Check for background color setting
                            if seq.contains(highlight_bg) {
                                current_bg = highlight_bg.to_string();
                            } else if seq.starts_with("48;") || seq == "0" || seq.is_empty() {
                                // Reset or different bg
                                if seq.contains("48;") && !seq.contains(highlight_bg) {
                                    current_bg.clear();
                                }
                                if seq == "0" || seq.is_empty() {
                                    current_bg.clear();
                                }
                            }
                        }
                        break;
                    }
                    seq.push(next);
                }
            } else {
                // Other ESC sequence
                chars.next();
            }
        } else {
            visible_text.push(c);
            // Check if visible_text ends with label and bg was highlighted
            if visible_text.ends_with(label) && current_bg == highlight_bg {
                return true;
            }
        }
    }
    false
}

/// Build a stable question_id from pane_id and sorted option labels.
fn make_question_id(pane_id: &str, options: &[QuestionOption]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for opt in options {
        opt.number.hash(&mut hasher);
        opt.label.hash(&mut hasher);
    }
    let hash = hasher.finish();
    format!("{}:{:x}", pane_id, hash)
}

pub(crate) fn prompt_context_key(text: &str) -> String {
    let plain = strip_ansi(text);
    // Claude redraws the command box at the new width when the pane resizes.
    let command_frame = plain
        .lines()
        .find(|line| !line.trim().is_empty())
        .filter(|line| is_claude_bash_heading(line))
        .and_then(|_| {
            let mut rules = plain
                .lines()
                .enumerate()
                .filter_map(|(index, line)| horizontal_rule(line.trim(), '╌').then_some(index));
            Some((rules.next()?, rules.next()?))
        });
    let mut context = plain
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let line = line.trim();
            if let Some((top, bottom)) = command_frame {
                if index == top || index == bottom {
                    return None;
                }
                if (top..bottom).contains(&index) {
                    return Some(line.strip_prefix('│').unwrap_or(line).trim());
                }
            }
            Some(line.trim_start_matches(['›', '❯', '▸', '▶', '>']).trim())
        })
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    // Claude redraws the approval countdown every second while the request stays the same.
    const COUNTDOWN_PREFIX: &str = "\u{26a0} Claude Code will automatically block this request in ";
    const COUNTDOWN_SUFFIX: &str = ", to avoid holding up an unattended session";
    if let Some(start) = context.rfind(COUNTDOWN_PREFIX) {
        let start = start + COUNTDOWN_PREFIX.len();
        if let Some((duration, _)) = context[start..].split_once(COUNTDOWN_SUFFIX) {
            if duration.split_once(':').is_some_and(|(minutes, seconds)| {
                !minutes.is_empty()
                    && minutes.bytes().all(|byte| byte.is_ascii_digit())
                    && seconds.len() == 2
                    && seconds.bytes().all(|byte| byte.is_ascii_digit())
            }) {
                context.replace_range(start..start + duration.len(), "MM:SS");
            }
        }
    }
    context
}

fn make_context_question_id(pane_id: &str, options: &[QuestionOption], context: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    prompt_context_key(context).hash(&mut hash);
    format!("{}:{:x}", make_question_id(pane_id, options), hash.finish())
}

/// Recheck the visible prompt immediately before a notification sends input.
pub(crate) fn validate_live_question(
    question: &ClaudeQuestion,
    provider: Option<&str>,
) -> Result<ClaudeQuestion, String> {
    let (screen, _) = crate::terminal_backend::capture_pane_visible(&question.pane_id)?;
    validate_question_screen(question, provider, &screen)
}

fn validate_question_screen(
    question: &ClaudeQuestion,
    provider: Option<&str>,
    screen: &str,
) -> Result<ClaudeQuestion, String> {
    let (options, row) = if provider == Some("hermes") {
        (parse_hermes_options(screen).unwrap_or_default(), 0)
    } else if question.input_mode == "select" {
        parse_opencode_buttons(screen)
    } else {
        (
            parse_live_numbered_options(screen, provider.and_then(ProcessProvider::from_name)),
            0,
        )
    };
    let same_options = options.len() == question.options.len()
        && options
            .iter()
            .zip(&question.options)
            .all(|(live, previous)| live.number == previous.number && live.label == previous.label);
    // Detection trims the capture; compare the same context without shifting
    // mouse-button coordinates in the full live screen.
    if !same_options
        || prompt_context_key(&last_context_lines(screen.trim()))
            != prompt_context_key(&question.context_lines)
    {
        return Err("The visible agent prompt has changed. Focus the agent to review it.".into());
    }
    let mut live = question.clone();
    live.options = options;
    live.button_row = row;
    live.requires_manual_answer = requires_manual_answer(screen);
    Ok(live)
}

/// Full cached question info for a pane, so we can re-send from cache on transient misses.
struct CachedQuestion {
    question: ClaudeQuestion,
    miss_count: u32,
}

/// Find the best affirmative option from a list of question options.
/// Prefers session/one-time approvals over persistent allowlist entries.
fn find_yes_option(options: &[QuestionOption]) -> Option<String> {
    const AFFIRMATIVE_PREFIXES: &[&str] = &[
        "yes", "allow", "approve", "proceed", "confirm", "ok", "okay",
    ];

    let mut best: Option<(&QuestionOption, i32)> = None;

    for opt in options {
        let lower = opt.label.to_lowercase();
        let trimmed = lower.trim_start_matches(|c: char| !c.is_alphanumeric());

        let has_affirmative_prefix = AFFIRMATIVE_PREFIXES.iter().any(|p| {
            trimmed
                .strip_prefix(p)
                .map(|rest| rest.is_empty() || !rest.starts_with(|c: char| c.is_alphanumeric()))
                .unwrap_or(false)
        });

        if !has_affirmative_prefix {
            continue;
        }

        let mut score = 100;

        if lower.contains("during this session") || lower.contains("this session") {
            score += 80;
        }
        if lower.contains(" once") || lower.starts_with("once ") || lower.contains(" this time") {
            score += 40;
        }
        if lower.contains("don't ask again")
            || lower.contains("do not ask again")
            || lower.contains("always")
            || lower.contains("all future")
            || lower.contains("remember")
            || lower.contains("for commands that start with")
        {
            score -= 70;
        }

        if score <= 0 {
            continue;
        }

        match best {
            Some((_, best_score)) if score <= best_score => {}
            _ => best = Some((opt, score)),
        }
    }

    best.map(|(opt, _)| opt.number.clone())
}

/// Runs the question detection loop. The idle path is intentionally conservative:
/// question detection is expensive because it scans tmux panes and captures output,
/// so we back off heavily when there are no active prompts to watch.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub async fn question_detection_loop(
    settings: Arc<Mutex<AppSettings>>,
    jobs_config: Arc<Mutex<JobsConfig>>,
    job_status: Arc<Mutex<HashMap<String, JobStatus>>>,
    relay: Arc<Mutex<Option<RelayHandle>>>,
    active_questions: Arc<Mutex<Vec<ClaudeQuestion>>>,
    agent_activity: Arc<Mutex<Vec<AgentActivity>>>,
    auto_yes_panes: Arc<Mutex<HashSet<String>>>,
    notifier: Arc<dyn crate::notifications::Notifier>,
    notification_state: Arc<Mutex<crate::notifications::NotificationState>>,
    event_sink: Arc<dyn crate::events::EventSink>,
    hook_runtime: HookRuntime,
) {
    let mut question_cache: HashMap<String, CachedQuestion> = HashMap::new();
    let mut activity_tracker = ActivityTracker::default();
    let mut completion_tracker = completions::Tracker::default();
    let mut last_sent_ids: HashSet<String> = HashSet::new();
    let mut ticks_since_send: u32 = 0;
    let mut auto_answered_ids: HashMap<String, u32> = HashMap::new();
    let mut local_notifications_initialized = false;
    let mut question_signature = String::new();
    let mut pane_captures = HashMap::new();
    let mut bell_synced_auto_yes_panes = HashSet::new();
    let mut titles_synced_at: Option<Instant> = None;

    loop {
        let process_snapshot = ProcessSnapshot::recent();
        if titles_synced_at.is_none_or(|time| time.elapsed() >= PROCESS_SNAPSHOT_INTERVAL) {
            let task_titles = settings.lock().session_task_titles.clone();
            if let Err(error) =
                crate::terminal_backend::sync_agent_titles(&process_snapshot, &task_titles)
            {
                log::debug!("failed to sync agent titles: {}", error);
            }
            titles_synced_at = Some(Instant::now());
        }
        let mut immediate_captures = auto_yes_panes.lock().clone();
        immediate_captures.extend(question_cache.keys().cloned());
        let detection = detect_question_processes(
            &jobs_config,
            &job_status,
            &hook_runtime,
            &process_snapshot,
            &immediate_captures,
            &mut pane_captures,
        );
        let processes = detection.processes;
        log::debug!("[questions] detected {} claude processes", processes.len());

        let codex_panes = processes
            .iter()
            .filter(|process| process.12 == ProcessProvider::Codex)
            .map(|process| process.0.clone())
            .collect();
        let hermes_panes = processes
            .iter()
            .filter(|process| process.12 == ProcessProvider::Hermes)
            .map(|process| process.0.clone())
            .collect();
        hook_runtime.retain_live_panes(&detection.all_pane_ids, &codex_panes, &hermes_panes);

        prune_stale_auto_yes_panes(&auto_yes_panes, &detection.all_pane_ids);

        let detected_panes =
            update_question_cache_with_hooks(&processes, &mut question_cache, &hook_runtime);
        evict_stale_cache_entries(&mut question_cache, &detected_panes, &processes);

        // Keep automatic approvals internal. Planning questions remain visible
        // even when Auto Yes is enabled for their pane.
        let questions: Vec<ClaudeQuestion> = question_cache
            .values()
            .map(|c| c.question.clone())
            .collect();

        let yes_panes = auto_yes_panes.lock().clone();
        if yes_panes != bell_synced_auto_yes_panes {
            match crate::terminal_backend::sync_auto_yes_bell_monitoring(&yes_panes) {
                Ok(()) => bell_synced_auto_yes_panes = yes_panes.clone(),
                Err(error) => {
                    log::warn!(
                        "failed to sync auto-yes terminal bell suppression: {}",
                        error
                    )
                }
            }
        }
        auto_answer_questions(&questions, &yes_panes, &mut auto_answered_ids);
        retain_auto_answered_for_present(&questions, &mut auto_answered_ids);

        let visible_questions = filter_auto_yes_questions(&questions, &yes_panes);
        log::debug!(
            "[questions] detected {} questions, exposing {} after auto-yes filtering",
            questions.len(),
            visible_questions.len()
        );
        let next_question_signature = serde_json::to_string(&visible_questions).unwrap_or_default();
        *active_questions.lock() = visible_questions.clone();
        if let Some(service) = crate::nfn::service() {
            service.sync_questions(&visible_questions);
        }
        if next_question_signature != question_signature {
            question_signature = next_question_signature;
            event_sink.emit_questions_changed();
        }

        let asking_panes: HashSet<String> = visible_questions
            .iter()
            .map(|question| question.pane_id.clone())
            .collect();
        let settings_snapshot = settings.lock().clone();
        let mut activity = activity_tracker.update_with_hooks(
            &processes,
            &asking_panes,
            Instant::now(),
            &hook_runtime,
            &detection.session_activity,
        );
        let completed = completion_tracker.update(
            &processes,
            &activity,
            &hook_runtime,
            &detection.agent_processes,
        );
        if let Some(service) = crate::nfn::service() {
            for source in completed {
                service.agent_completed(&source);
            }
        }
        for item in &mut activity {
            if let Some(warning) = crate::agent_session::session_file_size_alert(
                detection
                    .session_activity
                    .get(&item.pane_id)
                    .and_then(|info| info.file_size_bytes),
                settings_snapshot.session_file_warning_mb,
            ) {
                item.alert = Some(match item.alert.take() {
                    Some(alert) => format!("{}\n{}", alert, warning),
                    None => warning,
                });
            }
        }
        let activity_changed = {
            let mut stored_activity = agent_activity.lock();
            if *stored_activity != activity {
                *stored_activity = activity.clone();
                true
            } else {
                false
            }
        };
        if let Some(service) = crate::nfn::service() {
            service.sync_activity(&activity);
        }
        if activity_changed {
            event_sink.emit_agent_activity_changed(activity);
        }

        let notifiable_questions = filter_visible_questions(&visible_questions);

        if !local_notifications_initialized {
            crate::notifications::mark_questions_seen(&visible_questions, &notification_state);
            local_notifications_initialized = true;
        } else if settings_snapshot.notify_questions_local {
            crate::notifications::notify_new_questions(
                notifier.as_ref(),
                &notifiable_questions,
                &visible_questions,
                &notification_state,
                &auto_yes_panes,
            );
        } else {
            crate::notifications::mark_questions_seen(&visible_questions, &notification_state);
        }

        let apns_questions =
            if settings_snapshot.notify_questions_remote && crate::nfn::service().is_none() {
                notifiable_questions
            } else {
                Vec::new()
            };
        send_relay_questions(
            visible_questions,
            apns_questions,
            &auto_yes_panes,
            &relay,
            &mut last_sent_ids,
            &mut ticks_since_send,
        );

        let sleep_ms = pick_sleep_ms(&auto_yes_panes, &question_cache, &processes, &hook_runtime);
        tokio::select! {
            () = tokio::time::sleep(std::time::Duration::from_millis(sleep_ms)) => {}
            () = hook_runtime.notified() => {}
        }
    }
}

fn filter_auto_yes_questions(
    questions: &[ClaudeQuestion],
    auto_yes_panes: &HashSet<String>,
) -> Vec<ClaudeQuestion> {
    questions
        .iter()
        .filter(|question| !auto_yes_applies(question, auto_yes_panes))
        .cloned()
        .collect()
}

fn filter_visible_questions(questions: &[ClaudeQuestion]) -> Vec<ClaudeQuestion> {
    questions
        .iter()
        .filter(|q| !should_suppress_question_notification(q))
        .cloned()
        .collect()
}

fn should_suppress_question_notification(question: &ClaudeQuestion) -> bool {
    if crate::nfn::service().is_some() {
        return crate::nfn::viewed_pane(&question.pane_id);
    }
    if !is_user_active() {
        return false;
    }

    if is_clawtab_frontmost() {
        log::debug!(
            "[questions] suppressing notification for {} because ClawTab is frontmost",
            question.question_id
        );
        return true;
    }

    match crate::terminal_backend::is_active_attached_pane(&question.pane_id) {
        Ok(true) => {
            log::debug!(
                "[questions] suppressing notification for {} because pane {} is active in tmux",
                question.question_id,
                question.pane_id
            );
            true
        }
        Ok(false) => false,
        Err(e) => {
            log::debug!(
                "[questions] tmux active-pane suppression check failed for {}: {}",
                question.pane_id,
                e
            );
            false
        }
    }
}

#[cfg(target_os = "macos")]
fn is_clawtab_frontmost() -> bool {
    let output = std::process::Command::new("osascript")
        .args([
            "-e",
            "tell application \"System Events\" to get bundle identifier of first application process whose frontmost is true",
        ])
        .output();
    let Ok(output) = output else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let bundle_id = String::from_utf8_lossy(&output.stdout);
    matches!(
        bundle_id.trim(),
        "cc.clawtab" | "cc.clawtab.engine" | "com.tonisives.clawtab"
    )
}

#[cfg(not(target_os = "macos"))]
fn is_clawtab_frontmost() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn is_user_active() -> bool {
    const ACTIVE_IDLE_SECONDS: u64 = 60;
    let output = std::process::Command::new("ioreg")
        .args(["-c", "IOHIDSystem"])
        .output();
    let Ok(output) = output else {
        return true;
    };
    if !output.status.success() {
        return true;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(raw) = stdout
        .lines()
        .find_map(|line| line.split("HIDIdleTime").nth(1))
        .and_then(|tail| tail.split('=').nth(1))
        .map(str::trim)
    else {
        return true;
    };
    let Ok(nanos) = raw.parse::<u64>() else {
        return true;
    };
    nanos / 1_000_000_000 < ACTIVE_IDLE_SECONDS
}

#[cfg(not(target_os = "macos"))]
fn is_user_active() -> bool {
    false
}

fn prune_stale_auto_yes_panes(
    auto_yes_panes: &Arc<Mutex<HashSet<String>>>,
    all_pane_ids: &HashSet<String>,
) {
    if all_pane_ids.is_empty() {
        return;
    }
    let mut yes_panes = auto_yes_panes.lock();
    let before = yes_panes.len();
    yes_panes.retain(|id| all_pane_ids.contains(id));
    if yes_panes.len() < before {
        log::info!(
            "[questions] pruned {} stale auto-yes pane(s)",
            before - yes_panes.len()
        );
    }
}

#[cfg(test)]
fn update_question_cache(
    processes: &[DetectedAgent],
    question_cache: &mut HashMap<String, CachedQuestion>,
) -> HashSet<String> {
    update_question_cache_with_hooks(processes, question_cache, &HookRuntime::default())
}

fn update_question_cache_with_hooks(
    processes: &[DetectedAgent],
    question_cache: &mut HashMap<String, CachedQuestion>,
    hooks: &HookRuntime,
) -> HashSet<String> {
    let mut detected = HashSet::new();
    for (
        pane_id,
        cwd,
        tmux_session,
        window_name,
        log_lines,
        matched_group,
        matched_job,
        _activity_history,
        _activity_visible,
        _history_size,
        _pane_width,
        _pane_height,
        provider,
        _hook_backed,
    ) in processes
    {
        if *provider == ProcessProvider::Hermes {
            if !hooks
                .pane_state(pane_id, *provider)
                .is_some_and(|state| state.state == HookAgentState::Waiting)
            {
                question_cache.remove(pane_id);
                continue;
            }
            if let Some(options) = parse_hermes_options(log_lines) {
                let context_lines = last_context_lines(log_lines);
                let question = ClaudeQuestion {
                    pane_id: pane_id.clone(),
                    cwd: cwd.clone(),
                    tmux_session: tmux_session.clone(),
                    window_name: window_name.clone(),
                    question_id: format!(
                        "{}:{}",
                        make_context_question_id(pane_id, &options, &context_lines),
                        hooks
                            .pane_state(pane_id, *provider)
                            .map_or(0, |state| state.updated_at_ms)
                    ),
                    context_lines,
                    options,
                    requires_manual_answer: requires_manual_answer(log_lines),
                    input_mode: "command".into(),
                    button_row: 0,
                    matched_group: matched_group.clone(),
                    matched_job: matched_job.clone(),
                };
                detected.insert(pane_id.clone());
                question_cache.insert(
                    pane_id.clone(),
                    CachedQuestion {
                        question,
                        miss_count: 0,
                    },
                );
                continue;
            }
            // Complex pickers remain available through the remote terminal;
            // another provider's mouse/menu parser cannot identify their keys.
            question_cache.remove(pane_id);
            continue;
        }
        if try_numbered_question(
            pane_id,
            cwd,
            tmux_session,
            window_name,
            log_lines,
            *provider,
            matched_group,
            matched_job,
            &mut detected,
            question_cache,
        ) {
            continue;
        }
        try_opencode_question(
            pane_id,
            cwd,
            tmux_session,
            window_name,
            log_lines,
            matched_group,
            matched_job,
            &mut detected,
            question_cache,
        );
    }
    detected
}

/// Classic Hermes prints a session-scoped control command. Preserve its prompt
/// ID in the answer so an old notification cannot approve a newer request.
fn parse_hermes_options(screen: &str) -> Option<Vec<QuestionOption>> {
    let plain = strip_ansi(screen);
    let command_line = plain
        .lines()
        .rev()
        .map(str::trim)
        .take(40)
        .find(|line| line.starts_with("/approve ") || line.starts_with("/answer "));
    let Some(line) = command_line else {
        // Current classic CLI draws modal choices inside a bordered panel.
        // Its number keys submit immediately; a following Enter could answer
        // the next question in a batch, so preserve that input mode in the value.
        let normalized = plain
            .lines()
            .map(|line| line.trim().trim_matches(['│', '║']).trim())
            .collect::<Vec<_>>()
            .join("\n")
            .replace("Enter to confirm", "Press Enter to confirm")
            .replace("Enter to lock", "Press Enter to confirm")
            .replace("Enter confirm", "Press Enter to confirm");
        let mut options = parse_numbered_options(&normalized);
        if options.is_empty() {
            return None;
        }
        for option in &mut options {
            option.number = format!(
                "hermes-option:{}",
                if option.number == "10" {
                    "0"
                } else {
                    &option.number
                }
            );
            if option.label.to_lowercase().contains("type your own")
                || option.label.to_lowercase().contains("other (type")
            {
                option.label = "Type something".into();
            }
        }
        return Some(options);
    };
    let mut parts = line.split_whitespace();
    let command = parts.next()?;
    let id = parts.next()?;
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
    {
        return None;
    }
    let choices = parts.next()?.strip_prefix('<')?.strip_suffix('>')?;
    if parts.next().is_some() {
        return None;
    }
    let option = |value: &str, label: &str| QuestionOption {
        number: format!("{command} {id} {value}"),
        label: label.into(),
        selected: false,
        col: 0,
    };
    if command == "/answer" {
        return Some(vec![option("", "Type something")]);
    }
    let options: Option<Vec<_>> = choices
        .split('|')
        .map(|choice| {
            Some(option(
                choice,
                match choice {
                    "once" => "Allow once",
                    "session" => "Allow for this session",
                    "always" => "Always allow",
                    "deny" => "Deny",
                    _ => return None,
                },
            ))
        })
        .collect();
    options.filter(|options| !options.is_empty())
}

#[allow(clippy::too_many_arguments)]
fn try_numbered_question(
    pane_id: &str,
    cwd: &str,
    tmux_session: &str,
    window_name: &str,
    log_lines: &str,
    provider: ProcessProvider,
    matched_group: &Option<String>,
    matched_job: &Option<String>,
    detected: &mut HashSet<String>,
    cache: &mut HashMap<String, CachedQuestion>,
) -> bool {
    let options = parse_live_numbered_options(log_lines, Some(provider));
    if options.is_empty() {
        return false;
    }
    log::debug!(
        "[questions] pane {} ({}): {} numbered options",
        pane_id,
        cwd,
        options.len()
    );
    detected.insert(pane_id.to_string());
    let context_lines = last_context_lines(log_lines);
    let question_id = make_context_question_id(pane_id, &options, &context_lines);
    let q = ClaudeQuestion {
        pane_id: pane_id.to_string(),
        cwd: cwd.to_string(),
        tmux_session: tmux_session.to_string(),
        window_name: window_name.to_string(),
        question_id,
        context_lines,
        options,
        requires_manual_answer: requires_manual_answer(log_lines),
        input_mode: String::new(),
        button_row: 0,
        matched_group: matched_group.clone(),
        matched_job: matched_job.clone(),
    };
    cache.insert(
        pane_id.to_string(),
        CachedQuestion {
            question: q,
            miss_count: 0,
        },
    );
    true
}

#[allow(clippy::too_many_arguments)]
fn try_opencode_question(
    pane_id: &str,
    cwd: &str,
    tmux_session: &str,
    window_name: &str,
    log_lines: &str,
    matched_group: &Option<String>,
    matched_job: &Option<String>,
    detected: &mut HashSet<String>,
    cache: &mut HashMap<String, CachedQuestion>,
) {
    let stripped_log = strip_ansi(log_lines);
    if !has_opencode_prompt_indicator(&stripped_log) {
        return;
    }
    let (full_text, _pane_height) = match crate::terminal_backend::capture_pane_visible(pane_id) {
        Ok(v) => v,
        Err(e) => {
            log::warn!("[questions] failed to capture full pane {}: {}", pane_id, e);
            return;
        }
    };
    let (buttons, button_line_idx) = parse_opencode_buttons(&full_text);
    if buttons.is_empty() {
        return;
    }
    log::debug!(
        "[questions] pane {} ({}): {} opencode buttons at row {}",
        pane_id,
        cwd,
        buttons.len(),
        button_line_idx
    );
    detected.insert(pane_id.to_string());
    let context_lines = last_context_lines(log_lines);
    let question_id = make_context_question_id(pane_id, &buttons, &context_lines);
    let q = ClaudeQuestion {
        pane_id: pane_id.to_string(),
        cwd: cwd.to_string(),
        tmux_session: tmux_session.to_string(),
        window_name: window_name.to_string(),
        question_id,
        context_lines,
        options: buttons,
        requires_manual_answer: requires_manual_answer(log_lines),
        input_mode: "select".to_string(),
        button_row: button_line_idx,
        matched_group: matched_group.clone(),
        matched_job: matched_job.clone(),
    };
    cache.insert(
        pane_id.to_string(),
        CachedQuestion {
            question: q,
            miss_count: 0,
        },
    );
}

fn evict_stale_cache_entries(
    cache: &mut HashMap<String, CachedQuestion>,
    detected: &HashSet<String>,
    processes: &[DetectedAgent],
) {
    let captured_panes: HashSet<&str> = processes
        .iter()
        .filter(|process| !process.4.trim().is_empty())
        .map(|process| process.0.as_str())
        .collect();
    cache.retain(|pane_id, entry| {
        if detected.contains(pane_id) {
            return true;
        }
        // A captured screen without a question confirms that the prompt is gone.
        // Keep the grace period only when capture was skipped, empty, or failed.
        if captured_panes.contains(pane_id.as_str()) {
            return false;
        }
        entry.miss_count += 1;
        entry.miss_count < 5
    });
}

fn auto_answer_questions(
    questions: &[ClaudeQuestion],
    auto_yes_panes: &HashSet<String>,
    auto_answered_ids: &mut HashMap<String, u32>,
) {
    if auto_yes_panes.is_empty() {
        return;
    }
    log::debug!(
        "[questions] auto-yes panes: {:?}, questions: {}",
        auto_yes_panes,
        questions.len()
    );
    for q in questions {
        if !auto_yes_applies(q, auto_yes_panes) {
            log::debug!(
                "[questions] pane {} question requires a manual answer or auto-yes is off, skipping",
                q.pane_id
            );
            continue;
        }
        if let Some(ticks) = auto_answered_ids.get(&q.question_id) {
            if *ticks < 6 {
                log::debug!(
                    "[questions] question {} already auto-answered ({} ticks ago), skipping",
                    q.question_id,
                    ticks
                );
                continue;
            }
            log::debug!(
                "[questions] question {} still present after {} ticks, retrying auto-answer",
                q.question_id,
                ticks
            );
        }
        try_send_auto_answer(q, auto_answered_ids);
    }
}

fn try_send_auto_answer(q: &ClaudeQuestion, auto_answered_ids: &mut HashMap<String, u32>) {
    if q.requires_manual_answer {
        return;
    }
    let provider = (q.input_mode == "command").then_some("hermes");
    let live = match validate_live_question(q, provider) {
        Ok(live) if !live.requires_manual_answer => live,
        Ok(_) => return,
        Err(error) => {
            log::debug!("[questions] skipping changed auto-yes prompt: {error}");
            return;
        }
    };
    let q = &live;
    let options_summary: Vec<String> = q
        .options
        .iter()
        .map(|o| format!("{}={}", o.number, o.label))
        .collect();
    log::debug!(
        "[questions] checking auto-yes for pane {} question {} options: {:?}",
        q.pane_id,
        q.question_id,
        options_summary
    );
    let Some(opt) = find_yes_option(&q.options) else {
        log::warn!(
            "[questions] no yes option found for pane {} question {}, options: {:?}",
            q.pane_id,
            q.question_id,
            options_summary
        );
        return;
    };
    log::info!(
        "[questions] auto-answering pane {} question {} with option {}",
        q.pane_id,
        q.question_id,
        opt
    );
    let send_result = if q.input_mode == "select" {
        if let Some(target_opt) = q.options.iter().find(|o| o.number == opt) {
            crate::terminal_backend::send_mouse_click_to_pane(
                &q.pane_id,
                target_opt.col,
                q.button_row,
            )
        } else {
            Err("option not found".to_string())
        }
    } else {
        crate::terminal_backend::send_keys_to_tui_pane(&q.pane_id, &opt)
    };
    match send_result {
        Ok(()) => {
            auto_answered_ids.insert(q.question_id.clone(), 0);
        }
        Err(e) => {
            log::error!("[questions] auto-answer send_keys failed: {}", e);
        }
    }
}

fn retain_auto_answered_for_present(
    questions: &[ClaudeQuestion],
    auto_answered_ids: &mut HashMap<String, u32>,
) {
    let current_qids: HashSet<String> = questions.iter().map(|q| q.question_id.clone()).collect();
    auto_answered_ids.retain(|id, ticks| {
        if !current_qids.contains(id) {
            return false;
        }
        *ticks += 1;
        true
    });
}

fn send_relay_questions(
    questions: Vec<ClaudeQuestion>,
    apns_questions: Vec<ClaudeQuestion>,
    auto_yes_panes: &Arc<Mutex<HashSet<String>>>,
    relay: &Arc<Mutex<Option<RelayHandle>>>,
    last_sent_ids: &mut HashSet<String>,
    ticks_since_send: &mut u32,
) {
    let relay_questions: Vec<ClaudeQuestion> = {
        let yes_panes = auto_yes_panes.lock();
        questions
            .into_iter()
            .filter(|q| !auto_yes_applies(q, &yes_panes))
            .collect()
    };
    let apns_questions: Vec<ClaudeQuestion> = {
        let yes_panes = auto_yes_panes.lock();
        apns_questions
            .into_iter()
            .filter(|q| !auto_yes_applies(q, &yes_panes))
            .collect()
    };
    let current_ids: HashSet<String> = relay_questions
        .iter()
        .map(|q| q.question_id.clone())
        .collect();
    *ticks_since_send += 1;
    let changed = current_ids != *last_sent_ids;
    let periodic_resend = !relay_questions.is_empty() && *ticks_since_send >= 2;
    if !changed && !periodic_resend {
        return;
    }
    *last_sent_ids = current_ids;
    *ticks_since_send = 0;
    let msg = clawtab_protocol::DesktopMessage::ClaudeQuestions {
        questions: relay_questions,
        apns_questions: Some(apns_questions),
    };
    let guard = relay.lock();
    if let Some(handle) = guard.as_ref() {
        handle.send_message(&msg);
    }
}

fn pick_sleep_ms(
    auto_yes_panes: &Arc<Mutex<HashSet<String>>>,
    question_cache: &HashMap<String, CachedQuestion>,
    processes: &[DetectedAgent],
    hook_runtime: &HookRuntime,
) -> u64 {
    let has_auto_yes = !auto_yes_panes.lock().is_empty();
    if hook_runtime.recent_attention(Duration::from_secs(1)) {
        250
    } else if has_auto_yes {
        750
    } else if !question_cache.is_empty()
        || processes.iter().any(|process| !process.13)
        || processes.iter().any(|process| {
            hook_runtime
                .pane_state(&process.0, process.12)
                .is_some_and(|state| state.state == HookAgentState::Working)
        })
    {
        2000
    } else if !processes.is_empty() {
        5000
    } else {
        15000
    }
}

fn horizontal_rule(line: &str, glyph: char) -> bool {
    line.starts_with(glyph) && line.chars().all(|character| character == glyph)
}

fn is_claude_bash_heading(line: &str) -> bool {
    // Claude can append the agent name and keyboard hints after a middle dot.
    let title = line.split_once('·').map_or(line, |(title, _)| title);
    matches!(title.trim(), "Bash command" | "Bash command (unsandboxed)")
}

fn claude_bash_approval(lines: &[String]) -> Option<(usize, usize)> {
    let question = lines
        .iter()
        .rposition(|line| line.trim() == "Do you want to proceed?")?;
    let start = lines[..question]
        .iter()
        .rposition(|line| horizontal_rule(line.trim(), '─'))
        .map_or(0, |index| index + 1);
    let heading = (start..question).find(|&index| !lines[index].trim().is_empty())?;
    is_claude_bash_heading(&lines[heading]).then_some((heading, question))
}

/// Extract the prompt from terminal output for the notification card.
/// Includes numbered options and their descriptions so the card mirrors the terminal.
/// Strips terminal instruction lines but preserves bottom padding so the last
/// option is not visually flush against the edge.
fn last_context_lines(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let plain_lines: Vec<String> = lines.iter().map(|line| strip_ansi(line)).collect();
    // The transcript above a Claude approval can animate while the command
    // and choices are unchanged. Start at the approval panel's heading.
    let (start, hint_start) =
        claude_bash_approval(&plain_lines).unwrap_or((lines.len().saturating_sub(30), 0));
    let keep: Vec<bool> = plain_lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index < start {
                return false;
            }
            let lower = line.trim().to_lowercase();
            index < hint_start
                || !(lower.contains("enter to select")
                    || lower.contains("to navigate")
                    || lower.contains("esc to cancel")
                    || lower.contains("enter confirm"))
        })
        .collect();
    let meaningful = |index: &usize| keep[*index] && !plain_lines[*index].trim().is_empty();
    let Some(first) = (0..lines.len()).find(meaningful) else {
        return String::new();
    };
    let last = (first..lines.len()).rfind(meaningful).unwrap();
    let mut context = String::new();
    for (index, line) in lines.iter().enumerate().take(last + 1) {
        if index >= first && keep[index] {
            context.push_str(line);
            context.push('\n');
        } else {
            // Carry styling across trimmed history and filtered instruction lines.
            for escape in line.split('\x1b').skip(1) {
                if let Some(csi) = escape.strip_prefix('[') {
                    if let Some(end) = csi.find(|c: char| ('@'..='~').contains(&c)) {
                        if csi.as_bytes()[end] == b'm' {
                            context.push_str("\x1b[");
                            context.push_str(&csi[..=end]);
                        }
                    }
                }
            }
        }
    }
    context
}

#[derive(Default)]
struct ActivityTracker {
    last_history: HashMap<String, String>,
    last_visible: HashMap<String, String>,
    last_visible_text: HashMap<String, String>,
    visible_color_streak: HashMap<String, u8>,
    last_history_size: HashMap<String, u64>,
    last_layout: HashMap<String, (u16, u16)>,
    last_changed: HashMap<String, Instant>,
    last_action_at_ms: HashMap<String, u64>,
    last_action_output: HashMap<String, String>,
    last_input_at_ms: HashMap<String, u64>,
}

/// Codex emits `PermissionRequest`, but no matching permission-resolved event
/// while an approved tool keeps running. Treat a hook's waiting state as asking
/// only while terminal parsing still sees the prompt; afterwards the session is
/// working until Codex emits its normal stop/idle lifecycle event.
fn resolved_hook_activity(state: HookAgentState, asking: bool) -> (bool, bool) {
    if asking {
        return (false, true);
    }
    match state {
        HookAgentState::Working | HookAgentState::Waiting => (true, false),
        HookAgentState::Idle => (false, false),
    }
}

fn normalize_activity_history(text: &str) -> String {
    strip_ansi(text)
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn normalize_activity_visible(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Codex can keep working without adding scrollback or changing colors. Its
/// live status sits above the composer and optional queued-input panel.
fn codex_working_status(screen: &str) -> bool {
    let plain = strip_ansi(screen);
    let lines: Vec<&str> = plain.lines().map(str::trim).collect();
    let Some(composer) = lines.iter().rposition(|line| line.starts_with('\u{203a}')) else {
        return false;
    };
    let mut blocks = lines[..composer]
        .rsplit(|line| line.is_empty())
        .filter(|block| !block.is_empty());
    let Some(mut status) = blocks.next() else {
        return false;
    };
    if status.first() == Some(&"\u{2022} Queued follow-up inputs") {
        let Some(previous) = blocks.next() else {
            return false;
        };
        status = previous;
    }
    // A narrow pane can wrap the interrupt hint onto the following row.
    status
        .first()
        .is_some_and(|line| line.starts_with('\u{2022}'))
        && status.join(" ").contains("esc to interrupt")
}

/// Claude's bordered composer separates its live footer from transcript output.
/// Vim mode can hide the interrupt hint, so also inspect the live spinner block
/// immediately above the composer. Completed-turn summaries have no ellipsis.
/// A recognized idle screen also clears recent activity.
fn claude_working_status(screen: &str) -> Option<bool> {
    let plain = strip_ansi(screen);
    let lines: Vec<&str> = plain.lines().map(str::trim).collect();
    let composer = lines
        .iter()
        .rposition(|line| line.starts_with('\u{276f}'))?;
    let is_border =
        |line: &&str| line.chars().count() >= 3 && line.chars().all(|ch| ch == '\u{2500}');
    if !lines[..composer].last().is_some_and(is_border) {
        return None;
    }
    let footer = composer + 1 + lines[composer + 1..].iter().position(is_border)? + 1;
    let spinner = lines[..composer - 1]
        .rsplit(|line| line.is_empty())
        .find(|block| !block.is_empty())
        .is_some_and(|block| {
            let status = block.join(" ");
            block
                .first()
                .and_then(|line| line.chars().next())
                .is_some_and(|ch| {
                    matches!(
                        ch,
                        '\u{00b7}' | '\u{2722}' | '\u{2733}' | '\u{2736}' | '\u{273b}' | '\u{273d}'
                    )
                })
                && (status.contains('\u{2026}') || status.contains("..."))
        });
    Some(spinner || lines[footer..].join(" ").contains("esc to interrupt"))
}

// Compare transcript output without the live composer, footer, or spinner timer.
fn action_output(screen: &str, visible: &str, provider: ProcessProvider) -> String {
    let plain = strip_ansi(screen);
    let lines: Vec<&str> = plain.lines().collect();
    let marker = match provider {
        ProcessProvider::Claude => '\u{276f}',
        ProcessProvider::Codex => '\u{203a}',
        _ => return normalize_activity_history(visible),
    };
    let Some(mut end) = lines
        .iter()
        .rposition(|line| line.trim_start().starts_with(marker))
    else {
        return normalize_activity_history(visible);
    };
    if provider == ProcessProvider::Claude && end > 0 {
        let border = lines[end - 1].trim();
        if border.chars().count() >= 3 && border.chars().all(|ch| ch == '\u{2500}') {
            end -= 1;
        }
    }
    let working = match provider {
        ProcessProvider::Claude => claude_working_status(screen) == Some(true),
        ProcessProvider::Codex => codex_working_status(screen),
        _ => false,
    };
    if working {
        // Codex can put queued user inputs between its spinner and composer.
        loop {
            while end > 0 && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            let start = lines[..end]
                .iter()
                .rposition(|line| line.trim().is_empty())
                .map_or(0, |index| index + 1);
            let queued = lines
                .get(start)
                .is_some_and(|line| line.trim() == "\u{2022} Queued follow-up inputs");
            end = start;
            if !queued {
                break;
            }
        }
    }
    normalize_activity_history(&lines[..end].join("\n"))
}

impl ActivityTracker {
    #[cfg(test)]
    fn update(
        &mut self,
        processes: &[DetectedAgent],
        asking_panes: &HashSet<String>,
        now: Instant,
    ) -> Vec<AgentActivity> {
        self.update_with_hooks(
            processes,
            asking_panes,
            now,
            &HookRuntime::default(),
            &HashMap::new(),
        )
    }

    #[allow(clippy::too_many_lines)]
    fn update_with_hooks(
        &mut self,
        processes: &[DetectedAgent],
        asking_panes: &HashSet<String>,
        now: Instant,
        hook_runtime: &HookRuntime,
        session_activity: &HashMap<String, SessionActivity>,
    ) -> Vec<AgentActivity> {
        let mut seen_panes = HashSet::new();
        let mut activity = Vec::with_capacity(processes.len());

        for (
            pane_id,
            _,
            _,
            _,
            screen,
            _,
            _,
            activity_history,
            activity_visible,
            history_size,
            pane_width,
            pane_height,
            provider,
            _hook_backed,
        ) in processes
        {
            seen_panes.insert(pane_id.clone());
            let alert = terminal_alert(screen, *provider);
            let normalized_history = normalize_activity_history(activity_history);
            let normalized_visible = normalize_activity_visible(activity_visible);
            let visible_text = normalize_activity_history(&normalized_visible);

            let history_changed = self
                .last_history
                .get(pane_id)
                .is_some_and(|previous| previous != &normalized_history);
            let history_grew = self
                .last_history_size
                .get(pane_id)
                .is_some_and(|previous| history_size > previous);
            let layout_changed = self
                .last_layout
                .get(pane_id)
                .is_some_and(|previous| previous != &(*pane_width, *pane_height));
            let color_only_change = self
                .last_visible
                .get(pane_id)
                .is_some_and(|previous| previous != &normalized_visible)
                && self
                    .last_visible_text
                    .get(pane_id)
                    .is_some_and(|previous| previous == &visible_text)
                && !visible_text.is_empty();
            let color_streak = if color_only_change {
                self.visible_color_streak
                    .get(pane_id)
                    .copied()
                    .unwrap_or_default()
                    .saturating_add(1)
            } else {
                0
            };
            if layout_changed {
                self.last_changed.remove(pane_id);
            } else if history_changed || history_grew || color_streak >= 2 {
                self.last_changed.insert(pane_id.clone(), now);
            }
            self.last_history
                .insert(pane_id.clone(), normalized_history);
            self.last_visible
                .insert(pane_id.clone(), normalized_visible);
            self.last_visible_text.insert(pane_id.clone(), visible_text);
            self.visible_color_streak
                .insert(pane_id.clone(), color_streak);
            self.last_history_size
                .insert(pane_id.clone(), *history_size);
            self.last_layout
                .insert(pane_id.clone(), (*pane_width, *pane_height));

            let output = action_output(screen, activity_visible, *provider);
            let output_changed = !output.is_empty()
                && self
                    .last_action_output
                    .get(pane_id)
                    .is_some_and(|previous| previous != &output);
            if !output.is_empty() {
                self.last_action_output.insert(pane_id.clone(), output);
            }
            // Text/progress changes are actions. Spinner repaints, typing, and
            // window reflows must not continually reset the action timestamp.
            if let Some(timestamp) = session_activity
                .get(pane_id)
                .and_then(|info| info.last_action_at_ms)
            {
                // Recorded actions survive daemon restarts and ignore idle TUI redraws.
                self.last_action_at_ms.insert(pane_id.clone(), timestamp);
            } else if !layout_changed && (history_changed || history_grew || output_changed) {
                let timestamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64;
                self.last_action_at_ms.insert(pane_id.clone(), timestamp);
            }
            if let Some(timestamp) = session_activity
                .get(pane_id)
                .and_then(|info| info.last_input_at_ms)
            {
                self.last_input_at_ms.insert(pane_id.clone(), timestamp);
            }
            if let Some(hook_state) = hook_runtime.pane_state(pane_id, *provider) {
                if let Some(timestamp) = hook_state.last_action_at_ms(*provider) {
                    self.last_action_at_ms
                        .entry(pane_id.clone())
                        .and_modify(|previous| *previous = (*previous).max(timestamp))
                        .or_insert(timestamp);
                }
                let asking = asking_panes.contains(pane_id)
                    || (*provider == ProcessProvider::Hermes
                        && hook_state.state == HookAgentState::Waiting);
                let (working, asking) = resolved_hook_activity(hook_state.state, asking);
                activity.push(AgentActivity {
                    pane_id: pane_id.clone(),
                    last_action_at_ms: self.last_action_at_ms.get(pane_id).copied(),
                    last_input_at_ms: self.last_input_at_ms.get(pane_id).copied(),
                    working: working && alert.is_none(),
                    asking,
                    alert,
                });
                continue;
            }
            let recently_active = self.last_changed.get(pane_id).is_some_and(|changed_at| {
                now.duration_since(*changed_at) <= RECENT_ACTIVITY_WINDOW
            });
            let asking = asking_panes.contains(pane_id);
            let working = match provider {
                ProcessProvider::Claude => claude_working_status(screen).unwrap_or(recently_active),
                ProcessProvider::Codex => recently_active || codex_working_status(screen),
                _ => recently_active,
            };
            activity.push(AgentActivity {
                pane_id: pane_id.clone(),
                last_action_at_ms: self.last_action_at_ms.get(pane_id).copied(),
                last_input_at_ms: self.last_input_at_ms.get(pane_id).copied(),
                working: working && !asking && alert.is_none(),
                asking,
                alert,
            });
        }

        self.last_history
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_visible
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_visible_text
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.visible_color_streak
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_history_size
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_layout
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_changed
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_action_at_ms
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_action_output
            .retain(|pane_id, _| seen_panes.contains(pane_id));
        self.last_input_at_ms
            .retain(|pane_id, _| seen_panes.contains(pane_id));

        activity.sort_by(|left, right| left.pane_id.cmp(&right.pane_id));
        activity
    }
}

struct DetectionResult {
    processes: Vec<DetectedAgent>,
    session_activity: HashMap<String, SessionActivity>,
    agent_processes: HashMap<String, completions::ProcessIdentity>,
    /// All pane IDs that currently exist in tmux (not just Claude processes).
    all_pane_ids: HashSet<String>,
}

struct PaneCapture {
    at: Instant,
    owner: completions::ProcessIdentity,
    hook: HookPaneState,
    visible: String,
    cursor: u16,
    layout: (u64, u16, u16),
}

impl PaneCapture {
    fn reusable(
        &self,
        owner: Option<&completions::ProcessIdentity>,
        hook: Option<&HookPaneState>,
        now: Instant,
    ) -> bool {
        owner == Some(&self.owner)
            && hook == Some(&self.hook)
            && self.hook.state != HookAgentState::Waiting
            && self.hook.attention.is_none()
            && now.duration_since(self.at) < HOOK_SCREEN_FALLBACK_INTERVAL
    }

    fn restore(&self, process: &mut DetectedAgent) {
        (process.9, process.10, process.11) = self.layout;
        record_pane_capture(process, &self.visible, self.cursor);
    }
}

fn store_pane_capture(
    captures: &mut HashMap<String, PaneCapture>,
    process: &mut DetectedAgent,
    owner: Option<&completions::ProcessIdentity>,
    hook: Option<HookPaneState>,
    visible: String,
    cursor: u16,
) {
    record_pane_capture(process, &visible, cursor);
    if !visible.trim().is_empty() {
        if let (Some(owner), Some(hook)) = (owner, hook) {
            captures.insert(
                process.0.clone(),
                PaneCapture {
                    at: Instant::now(),
                    owner: owner.clone(),
                    hook,
                    visible,
                    cursor,
                    layout: (process.9, process.10, process.11),
                },
            );
        }
    }
}

fn detect_questions_is_view_session(name: &str) -> bool {
    name.starts_with("clawtab-") && name.contains("-view-")
}

const DETECT_QUESTIONS_SEP: &str = "|||";

fn list_panes_for_questions() -> Option<String> {
    use std::process::Command;
    let format_str = format!(
        "#{{pane_id}}{0}#{{pane_current_command}}{0}#{{pane_current_path}}{0}#{{session_name}}{0}#{{window_name}}{0}#{{pane_pid}}{0}#{{history_size}}{0}#{{pane_width}}{0}#{{pane_height}}{0}#{{cursor_y}}{0}#{{pane_title}}",
        DETECT_QUESTIONS_SEP
    );
    match Command::new("tmux")
        .args(["list-panes", "-a", "-F", &format_str])
        .output()
    {
        Ok(o) if o.status.success() => Some(String::from_utf8_lossy(&o.stdout).to_string()),
        _ => None,
    }
}

fn collect_q_running_panes(
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
) -> HashMap<String, (String, String)> {
    // Release job status before taking config: process detection reads them
    // in the opposite order, which otherwise deadlocks the auto-yes loop.
    let statuses = job_status.lock().clone();
    let config = jobs_config.lock();
    statuses
        .iter()
        .filter_map(|(slug, s)| {
            if let JobStatus::Running {
                pane_id: Some(pid), ..
            } = s
            {
                let job = config.jobs.iter().find(|j| j.slug == *slug);
                let group = job.map(|j| j.group.clone());
                Some((pid.clone(), (slug.clone(), group.unwrap_or_default())))
            } else {
                None
            }
        })
        .collect()
}

fn collect_q_match_entries(jobs_config: &Arc<Mutex<JobsConfig>>) -> Vec<(String, String, String)> {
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

fn resolve_q_group_job(
    pane_id: &str,
    cwd: &str,
    running_panes: &HashMap<String, (String, String)>,
    match_entries: &[(String, String, String)],
) -> (Option<String>, Option<String>) {
    if let Some((job_id, group)) = running_panes.get(pane_id) {
        return (Some(group.clone()), Some(job_id.clone()));
    }
    for (root, group, _name) in match_entries {
        if cwd == root || cwd.starts_with(&format!("{}/", root)) {
            return (Some(group.clone()), None);
        }
    }
    (None, None)
}

fn session_activity_for_pane(
    codex_thread: Option<&str>,
    pane_pid: &str,
    provider: ProcessProvider,
    snapshot: &ProcessSnapshot,
) -> SessionActivity {
    codex_thread
        .and_then(crate::agent_session::codex_session_activity_for_thread)
        .unwrap_or_else(|| SessionActivity {
            last_input_at_ms: crate::agent_session::last_input_at_ms(pane_pid, provider, snapshot),
            ..SessionActivity::default()
        })
}

/// Detect Claude processes and return their details for question parsing.
#[allow(clippy::too_many_lines)]
fn detect_question_processes(
    jobs_config: &Arc<Mutex<JobsConfig>>,
    job_status: &Arc<Mutex<HashMap<String, JobStatus>>>,
    hook_runtime: &HookRuntime,
    process_snapshot: &ProcessSnapshot,
    immediate_captures: &HashSet<String>,
    pane_captures: &mut HashMap<String, PaneCapture>,
) -> DetectionResult {
    let now = Instant::now();
    let stdout = list_panes_for_questions().unwrap_or_default();

    let running_panes = collect_q_running_panes(jobs_config, job_status);
    let match_entries = collect_q_match_entries(jobs_config);

    let mut session_activity = HashMap::new();
    let mut agent_processes = HashMap::new();
    let mut all_pane_ids = HashSet::new();
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    let mut capture_requests = Vec::new();

    for line in stdout.lines() {
        let parts: Vec<&str> = line.splitn(11, DETECT_QUESTIONS_SEP).collect();
        if parts.len() < 11 {
            continue;
        }
        let (
            pane_id,
            _command,
            cwd,
            session,
            window,
            pane_pid,
            history_size,
            pane_width,
            pane_height,
            cursor_y,
            pane_title,
        ) = (
            parts[0], parts[1], parts[2], parts[3], parts[4], parts[5], parts[6], parts[7],
            parts[8], parts[9], parts[10],
        );

        all_pane_ids.insert(pane_id.to_string());
        if detect_questions_is_view_session(session) || !seen.insert(pane_id) {
            continue;
        }

        let Some(provider) = detect_process_provider(pane_pid, Some(process_snapshot)) else {
            continue;
        };
        let thread_id = hook_runtime.bind_process_to_pane(
            pane_id,
            pane_pid,
            provider,
            process_snapshot,
            pane_title,
            cwd,
        );
        session_activity.insert(
            pane_id.to_string(),
            session_activity_for_pane(thread_id.as_deref(), pane_pid, provider, process_snapshot),
        );
        log::debug!(
            "[questions] pane {} pid {} detected as {:?}",
            pane_id,
            pane_pid,
            provider
        );

        if let Some(identity) = completions::process_identity(pane_pid, process_snapshot) {
            agent_processes.insert(pane_id.to_string(), identity);
        }

        let (matched_group, matched_job) =
            resolve_q_group_job(pane_id, cwd, &running_panes, &match_entries);

        let history_size = history_size.parse().unwrap_or_default();
        let pane_width = pane_width.parse().unwrap_or_default();
        let pane_height = pane_height.parse().unwrap_or_default();
        let cursor_y = cursor_y.parse().unwrap_or_default();
        let hook_state = hook_runtime.pane_state(pane_id, provider);
        let mut process = (
            pane_id.to_string(),
            cwd.to_string(),
            session.to_string(),
            window.to_string(),
            String::new(),
            matched_group,
            matched_job,
            String::new(),
            String::new(),
            history_size,
            pane_width,
            pane_height,
            provider,
            hook_state.is_some(),
        );
        if provider != ProcessProvider::Shell {
            let cached = pane_captures.get(pane_id).filter(|entry| {
                !immediate_captures.contains(pane_id)
                    && entry.reusable(agent_processes.get(pane_id), hook_state.as_ref(), now)
                    && entry.layout == (history_size, pane_width, pane_height)
            });
            if let Some(cached) = cached {
                cached.restore(&mut process);
            } else {
                pane_captures.remove(pane_id);
                capture_requests.push((results.len(), pane_id, pane_height, cursor_y, hook_state));
            }
        }
        results.push(process);
    }

    for info in crate::managed::list()
        .unwrap_or_default()
        .into_iter()
        .filter(|info| info.status == crate::managed::Status::Running)
    {
        all_pane_ids.insert(info.id.clone());
        let pane_pid = info.child_pid.to_string();
        let Some(provider) = detect_process_provider(&pane_pid, Some(process_snapshot))
            .filter(|provider| *provider != ProcessProvider::Shell)
        else {
            continue;
        };
        if let Some(identity) = completions::process_identity(&pane_pid, process_snapshot) {
            agent_processes.insert(info.id.clone(), identity);
        }
        let thread_id = hook_runtime.bind_process_to_pane(
            &info.id,
            &pane_pid,
            provider,
            process_snapshot,
            info.launch.metadata.get("title").map_or("", String::as_str),
            &info.launch.cwd,
        );
        session_activity.insert(
            info.id.clone(),
            session_activity_for_pane(thread_id.as_deref(), &pane_pid, provider, process_snapshot),
        );
        let (group, job) =
            resolve_q_group_job(&info.id, &info.launch.cwd, &running_panes, &match_entries);
        let hook_state = hook_runtime.pane_state(&info.id, provider);
        let mut process = (
            info.id.clone(),
            info.launch.cwd,
            String::new(),
            info.id.clone(),
            String::new(),
            group,
            job,
            String::new(),
            String::new(),
            0,
            0,
            0,
            provider,
            hook_state.is_some(),
        );
        let owner = agent_processes.get(&info.id);
        let cached = pane_captures.get(&info.id).filter(|entry| {
            !immediate_captures.contains(&info.id)
                && entry.reusable(owner, hook_state.as_ref(), now)
        });
        if let Some(cached) = cached {
            cached.restore(&mut process);
        } else {
            pane_captures.remove(&info.id);
            if let Ok(screen) = crate::terminal_backend::snapshot(&info.id) {
                (process.9, process.10, process.11) =
                    (screen.output_revision, screen.size.cols, screen.size.rows);
                if let Ok(visible) =
                    crate::terminal_backend::capture_pane_screen(&info.id, screen.size.rows)
                {
                    store_pane_capture(
                        pane_captures,
                        &mut process,
                        owner,
                        hook_state,
                        visible,
                        screen.cursor_row,
                    );
                }
            }
        }
        results.push(process);
    }

    let tmux_requests: Vec<(&str, u16)> = capture_requests
        .iter()
        .map(|(_, pane_id, pane_height, _, _)| (*pane_id, *pane_height))
        .collect();
    let captures =
        crate::terminal_backend::capture_pane_screens(&tmux_requests).unwrap_or_else(|error| {
            log::debug!("[questions] batched pane capture failed: {}", error);
            tmux_requests
                .iter()
                .map(|(pane_id, pane_height)| {
                    crate::terminal_backend::capture_pane_screen(pane_id, *pane_height)
                        .unwrap_or_default()
                })
                .collect()
        });
    for ((result_index, pane_id, _, cursor_y, hook), visible) in
        capture_requests.into_iter().zip(captures)
    {
        // The visible screen contains interactive prompts and TUI repaint
        // activity. Scrollback growth is already available through
        // `history_size`, so a separate history capture would only duplicate
        // work in the hot polling loop.
        store_pane_capture(
            pane_captures,
            &mut results[result_index],
            agent_processes.get(pane_id),
            hook,
            visible,
            cursor_y,
        );
    }
    pane_captures.retain(|pane_id, _| agent_processes.contains_key(pane_id));

    DetectionResult {
        processes: results,
        session_activity,
        agent_processes,
        all_pane_ids,
    }
}

/// Question detection needs the cursor row because it may contain a prompt hint.
/// Activity tracking excludes it so typing does not count as agent output.
fn record_pane_capture(process: &mut DetectedAgent, visible: &str, cursor_y: u16) {
    process.8 = visible
        .lines()
        .enumerate()
        .filter_map(|(index, line)| (index != usize::from(cursor_y)).then_some(line))
        .collect::<Vec<_>>()
        .join("\n");
    process.4 = visible.trim().to_string();
}

#[cfg(test)]
mod tests {
    #[test]
    fn notification_identity_tracks_the_command_and_ignores_selection_styling() {
        let first = "Run cargo check?\n› 1. Yes\n  2. No";
        let restyled = "\x1b[32mRun cargo check?\x1b[0m\n  1. Yes\n› 2. No";
        let changed = "Run cargo build?\n› 1. Yes\n  2. No";
        let options = super::parse_numbered_options(&format!("{first}\nEnter to select"));
        assert_eq!(
            super::make_context_question_id("%1", &options, first),
            super::make_context_question_id("%1", &options, restyled)
        );
        assert_ne!(
            super::make_context_question_id("%1", &options, first),
            super::make_context_question_id("%1", &options, changed)
        );
    }

    #[test]
    fn notification_context_preserves_colors_and_return_line_breaks() {
        let preview = super::last_context_lines(
            "\x1b[32m$ cargo check\x1b[0m\r\n\x1b[38;2;1;2;3mFinished\x1b[0m\rWould you like to run this command?\r1. Yes\r2. No",
        );
        assert_eq!(preview, "\x1b[32m$ cargo check\x1b[0m\n\x1b[38;2;1;2;3mFinished\x1b[0m\nWould you like to run this command?\n1. Yes\n2. No\n");
        assert_eq!(super::parse_numbered_options(&preview).len(), 2);
    }

    #[test]
    fn notification_context_carries_styles_from_trimmed_and_filtered_lines() {
        let input = format!(
            "\x1b[31mold output\n{}Allow?\n\x1b[0mEnter to select\n1. Yes\n2. No\n\x1b[0m \n",
            "history\n".repeat(30)
        );
        let preview = super::last_context_lines(&input);
        assert!(preview.starts_with("\x1b[31mhistory\n"));
        assert!(!preview.contains("old output"));
        assert!(!preview.contains("Enter to select"));
        assert!(preview.ends_with("Allow?\n\x1b[0m1. Yes\n2. No\n"));
    }

    #[test]
    fn notification_context_trims_styled_empty_lines_and_keeps_indentation() {
        assert_eq!(
            super::last_context_lines("\x1b[32m \r\n  command\n\x1b[0m \n"),
            "\x1b[32m  command\n"
        );
        assert_eq!(super::last_context_lines("\x1b[31m \n\x1b[0m"), "");
    }

    #[test]
    fn hermes_approval_options_preserve_prompt_identity_and_safe_default() {
        let options = super::parse_hermes_options("ClawTab harmless test approval\nprintf HERMES_TOOL_OK\n/approve req_123 <once|session|always|deny>\n> ").unwrap();
        assert_eq!(options[0].number, "/approve req_123 once");
        assert_eq!(options[3].label, "Deny");
        assert_eq!(
            super::find_yes_option(&options).as_deref(),
            Some("/approve req_123 session")
        );
        let new = super::parse_hermes_options("/approve req_456 <once|deny>").unwrap();
        assert_ne!(
            super::make_question_id("%1", &options),
            super::make_question_id("%1", &new)
        );
        assert!(super::parse_hermes_options("/approve id <once|unknown>").is_none());
        assert!(super::parse_hermes_options("/approve id;quit <once|deny>").is_none());
        assert!(super::parse_hermes_options("example: /approve id <once|deny>").is_none());
    }

    #[test]
    fn hermes_cli_and_tui_modals_use_immediate_choice_keys() {
        for screen in [
            "│ 1. Allow once │\n│ 2. Allow for this session │\n│ 3. Add to permanent allowlist │\n↑/↓ to select, Enter to confirm",
            "║ ▸ 1. Allow once ║\n║ 2. Allow this session ║\n║ 3. Always allow ║\n║ ↑/↓ select · Enter confirm · 1-3 quick pick ║",
        ] {
            let options = super::parse_hermes_options(screen).unwrap();
            assert_eq!(options[0].number, "hermes-option:1");
            assert_eq!(options[0].label, "Allow once");
            assert_eq!(super::find_yes_option(&options).as_deref(), Some("hermes-option:2"));
        }
        let choices = super::parse_hermes_options("│ 1. Blue (Recommended) │\n│ 2. Green │\n│ 3. Other (type your answer) │\n↑/↓ to select, Enter to lock, Tab next question").unwrap();
        assert_eq!(choices[2].label, "Type something");
        assert!(super::find_yes_option(&choices).is_none());
        assert!(super::parse_hermes_options("1. A plan item\n2. Another plan item").is_none());
    }

    #[test]
    fn hermes_clarification_is_never_automatically_answered() {
        let options =
            super::parse_hermes_options("Choose a test color\n/answer req_123 <Blue|Green>")
                .unwrap();
        assert_eq!(options[0].number, "/answer req_123 ");
        assert_eq!(options[0].label, "Type something");
        assert!(super::find_yes_option(&options).is_none());
    }

    use super::{
        collect_q_running_panes, evict_stale_cache_entries, filter_auto_yes_questions,
        find_yes_option, parse_numbered_options, parse_opencode_buttons, record_pane_capture,
        resolved_hook_activity, terminal_alert, update_question_cache, ActivityTracker,
        DetectedAgent, HookAgentState, ProcessProvider,
    };
    use clawtab_protocol::{ClaudeQuestion, QuestionOption};
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    #[test]
    fn running_pane_lookup_does_not_deadlock_with_process_detection() {
        use crate::config::jobs::JobsConfig;
        use parking_lot::Mutex;
        use std::collections::HashMap;
        use std::sync::{mpsc, Arc, Barrier};

        let config = Arc::new(Mutex::new(JobsConfig::default()));
        let statuses = Arc::new(Mutex::new(HashMap::new()));
        let start = Arc::new(Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel();

        let question_worker = {
            let config = Arc::clone(&config);
            let statuses = Arc::clone(&statuses);
            let start = Arc::clone(&start);
            let done_tx = done_tx.clone();
            std::thread::spawn(move || {
                start.wait();
                for _ in 0..10_000 {
                    assert!(collect_q_running_panes(&config, &statuses).is_empty());
                }
                done_tx.send(()).unwrap();
            })
        };
        let process_worker = std::thread::spawn(move || {
            start.wait();
            for _ in 0..10_000 {
                // Process detection reads config before job status.
                let _config = config.lock();
                std::thread::yield_now();
                let _statuses = statuses.lock();
            }
            done_tx.send(()).unwrap();
        });

        for _ in 0..2 {
            done_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("job locks deadlocked");
        }
        question_worker.join().unwrap();
        process_worker.join().unwrap();
    }

    fn agent_with_layout(
        pane_id: &str,
        log_lines: &str,
        activity_history: &str,
        history_size: u64,
        pane_width: u16,
        pane_height: u16,
    ) -> DetectedAgent {
        agent_with_layout_and_visible(
            pane_id,
            log_lines,
            activity_history,
            "",
            history_size,
            pane_width,
            pane_height,
        )
    }

    fn agent_with_layout_and_visible(
        pane_id: &str,
        log_lines: &str,
        activity_history: &str,
        activity_visible: &str,
        history_size: u64,
        pane_width: u16,
        pane_height: u16,
    ) -> DetectedAgent {
        (
            pane_id.to_string(),
            "/tmp/project".to_string(),
            "main".to_string(),
            "agent".to_string(),
            log_lines.to_string(),
            None,
            None,
            activity_history.to_string(),
            activity_visible.to_string(),
            history_size,
            pane_width,
            pane_height,
            ProcessProvider::Claude,
            false,
        )
    }

    fn agent_with_history(pane_id: &str, log_lines: &str, activity_history: &str) -> DetectedAgent {
        agent_with_layout(pane_id, log_lines, activity_history, 0, 0, 0)
    }

    fn agent(pane_id: &str, log_lines: &str) -> DetectedAgent {
        agent_with_history(pane_id, log_lines, log_lines)
    }

    #[test]
    fn terminal_alerts_detect_provider_failures_and_wrapping() {
        for message in [
            "\u{25a0} Selected model is at capacity. Please try a different model.",
            "\u{25a0} Selected model is at capacity. Please try a\n  different model.",
            "\x1b[31m\u{25a0} Rate limit reached. Please try again.\x1b[0m",
            "\u{25a0} stream disconnected before completion: connection reset",
            "\u{25a0} Quota exceeded",
        ] {
            let screen = format!("Earlier response\n\n{message}\n\n\u{203a} Ask Codex to do anything\n  ? for shortcuts");
            assert!(
                terminal_alert(&screen, ProcessProvider::Codex).is_some(),
                "{message}"
            );
        }
        assert!(terminal_alert(
            "API Error: 529 overloaded\n\n────\n\u{276f} \n────",
            ProcessProvider::Claude
        )
        .is_some());
        assert!(terminal_alert(
            "You've hit your limit · resets 5pm\n\n────\n\u{276f} \n────",
            ProcessProvider::Claude
        )
        .is_some());
        assert!(terminal_alert(
            "Error: provider connection failed",
            ProcessProvider::Opencode
        )
        .is_some());
    }

    #[test]
    fn terminal_alerts_ignore_prose_old_errors_and_resumed_work() {
        for screen in [
            "The selected model is at capacity. Please try a different model.\n\n\u{203a} ",
            "\u{25a0} Selected model is at capacity.\n\nTask finished successfully\n\n\u{203a} ",
            "\u{25a0} Selected model is at capacity.\n\n\u{2022} Working (2s · esc to interrupt)\n\n\u{203a} ",
            "\u{203a} explain this error: Selected model is at capacity.",
        ] {
            assert_eq!(terminal_alert(screen, ProcessProvider::Codex), None, "{screen}");
        }
        assert_eq!(
            terminal_alert(
                "API Error: overloaded\n\nRecovered successfully\n\n────\n\u{276f} \n────",
                ProcessProvider::Claude
            ),
            None
        );
    }

    #[test]
    fn alert_overrides_activity_without_becoming_an_answerable_question() {
        let mut tracker = ActivityTracker::default();
        let mut process = agent("%1", "\u{25a0} Selected model is at capacity.\n\n\u{203a} ");
        process.12 = ProcessProvider::Codex;
        let initial = tracker.update(&[process.clone()], &HashSet::new(), Instant::now());
        assert!(initial[0].alert.is_some());
        assert!(!initial[0].working);
        assert!(!initial[0].asking);
        process.4 = "\u{25a0} Selected model is at capacity.\n\n\u{2022} Working (2s · esc to interrupt)\n\n\u{203a} ".into();
        let resumed = tracker.update(&[process], &HashSet::new(), Instant::now());
        assert!(resumed[0].working);
        assert_eq!(resumed[0].alert, None);
    }

    #[test]
    fn tracks_output_changes_and_expiry() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();

        let initial = tracker.update(&[agent("%1", "same")], &no_questions, now);
        assert!(!initial[0].working);

        let unchanged = tracker.update(
            &[agent("%1", "same")],
            &no_questions,
            now + Duration::from_secs(2),
        );
        assert!(!unchanged[0].working);

        let changed = tracker.update(
            &[agent("%1", "changed")],
            &no_questions,
            now + Duration::from_secs(2),
        );
        assert!(changed[0].working);

        let expired = tracker.update(
            &[agent("%1", "changed")],
            &no_questions,
            now + Duration::from_secs(11),
        );
        assert!(!expired[0].working);
    }

    #[test]
    fn claude_live_footer_tracks_busy_idle_and_questions() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let busy = "Tool output\n\nReticulating (4m 46s)\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}\n  auto mode on (shift+tab to cycle) / esc to interrupt / agents";
        let mut process = agent_with_layout("%165", "", "", 100, 80, 24);
        record_pane_capture(&mut process, busy, 5);
        for elapsed in [0, 2, 60, 1_500] {
            let activity = tracker.update(
                std::slice::from_ref(&process),
                &HashSet::new(),
                now + Duration::from_secs(elapsed),
            );
            assert!(activity[0].working);
            assert!(!activity[0].asking);
        }

        let activity = tracker.update(
            std::slice::from_ref(&process),
            &HashSet::from(["%165".to_string()]),
            now + Duration::from_secs(1_501),
        );
        assert!(!activity[0].working);
        assert!(activity[0].asking);

        // Finishing a tool can grow scrollback just as Claude becomes idle.
        // The footer must take precedence over the recent-output heuristic.
        process.9 += 1;
        record_pane_capture(
            &mut process,
            "Task finished\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}\n  auto mode on (shift+tab to cycle) / agents",
            3,
        );
        let activity = tracker.update(
            &[process],
            &HashSet::new(),
            now + Duration::from_secs(1_502),
        );
        assert!(!activity[0].working);
        assert!(!activity[0].asking);
    }

    #[test]
    fn claude_live_footer_handles_wrapping_and_ignores_input_and_transcript() {
        assert_eq!(
            super::claude_working_status(
                "Thinking\n\u{2500}\u{2500}\u{2500}\n\u{276f} queued follow-up\n  second input row\n\u{2500}\u{2500}\u{2500}\n\x1b[2m  auto mode on / esc to\ninterrupt / agents\x1b[0m"
            ),
            Some(true)
        );
        assert_eq!(
            super::claude_working_status(
                "Previously: esc to interrupt\n\u{2500}\u{2500}\u{2500}\n\u{276f} explain esc to interrupt\n\u{2500}\u{2500}\u{2500}\n  auto mode on"
            ),
            Some(false)
        );
        for screen in [
            "Reticulating (4m 46s) / esc to interrupt",
            "Transcript\n\u{276f} example prompt\nesc to interrupt",
            "\u{2500}\u{2500}\u{2500}\n\u{276f} truncated input box",
            "\u{2500}\u{2500}\u{2500}\n\u{276f} prompt\n\u{2500}\u{2500}\u{2500}\n  auto mode on\n\nQuoted example:\n\u{276f} esc to interrupt",
        ] {
            assert_eq!(super::claude_working_status(screen), None);
        }
    }

    #[test]
    fn claude_live_spinner_stays_working_when_vim_mode_hides_interrupt_hint() {
        let screen = "Tool still running\n\n\u{2722} Beboppin'\u{2026} (4m 23s / 10.2k tokens)\n  Tip: Ask a side question without interrupting\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}\n  -- INSERT -- auto mode on (shift+tab to cycle) / agents";
        let mut process = agent_with_layout("%165", "", "", 100, 80, 24);
        record_pane_capture(&mut process, screen, 6);
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        for elapsed in [0, 2, 60, 1_500] {
            let activity = tracker.update(
                std::slice::from_ref(&process),
                &HashSet::new(),
                now + Duration::from_secs(elapsed),
            );
            assert!(activity[0].working);
            assert!(!activity[0].asking);
        }

        process.9 += 1;
        record_pane_capture(
            &mut process,
            "Task finished\n\n\u{273b} Cooked for 10m 50s / done 6:36 PM\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}\n  -- INSERT -- auto mode on",
            5,
        );
        let activity = tracker.update(
            &[process],
            &HashSet::new(),
            now + Duration::from_secs(1_501),
        );
        assert!(!activity[0].working);
    }

    #[test]
    fn claude_live_spinner_uses_only_the_current_status_block() {
        for marker in [
            '\u{00b7}', '\u{2722}', '\u{2733}', '\u{2736}', '\u{273b}', '\u{273d}',
        ] {
            let screen = format!(
                "Tool output\n\n{marker} Thinking... (1m\n30s / 1k tokens)\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}\n  -- NORMAL -- auto mode on"
            );
            assert_eq!(super::claude_working_status(&screen), Some(true));
        }
        for transcript in [
            "\u{2722} Thinking\u{2026} (2s)\n\nTask finished",
            "Example: \u{2722} Thinking\u{2026} (2s)",
            "\u{273b} Cooked for 10m 50s / done 6:36 PM",
        ] {
            let screen = format!(
                "{transcript}\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} explain \u{2722} Thinking\u{2026}\n\u{2500}\u{2500}\u{2500}\n  -- INSERT -- auto mode on"
            );
            assert_eq!(super::claude_working_status(&screen), Some(false));
        }
    }

    #[test]
    fn codex_live_status_stays_working_without_output_or_color_changes() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let screen = "Tool output\n\n\x1b[2m\u{2022} Working (24m 17s \u{2022} esc to interrupt)\x1b[0m\n  2 background terminals running\n\n\u{203a} Ask Codex to do anything\n\nVim: Insert";
        let mut process = agent_with_layout("%34", "", "", 100, 80, 24);
        process.12 = ProcessProvider::Codex;
        record_pane_capture(&mut process, screen, 5);
        for elapsed in [0, 2, 60, 1_500] {
            let activity = tracker.update(
                &[process.clone()],
                &HashSet::new(),
                now + Duration::from_secs(elapsed),
            );
            assert!(activity[0].working);
            assert!(!activity[0].asking);
        }
        let activity = tracker.update(
            &[process.clone()],
            &HashSet::from(["%34".to_string()]),
            now + Duration::from_secs(1_501),
        );
        assert!(!activity[0].working);
        assert!(activity[0].asking);

        record_pane_capture(
            &mut process,
            "Task finished\n\n\u{203a} Ask Codex to do anything\n\nVim: Insert",
            2,
        );
        let activity = tracker.update(
            &[process],
            &HashSet::new(),
            now + Duration::from_secs(1_502),
        );
        assert!(!activity[0].working);
    }

    #[test]
    fn codex_working_status_ignores_transcript_and_composer_text() {
        for screen in [
            "\u{2022} Working (2s \u{2022} esc to interrupt)\n\nTask finished\n\n\u{203a} Ask Codex to do anything",
            "Task finished\n\n\u{203a} explain esc to interrupt\n  \u{2022} Working (2s \u{2022} esc to interrupt)",
            "\u{2022} Working (2s \u{2022} esc to interrupt)",
        ] {
            assert!(!super::codex_working_status(screen));
        }
        let mut other_provider = agent(
            "%1",
            "\u{2022} Working (2s \u{2022} esc to interrupt)\n\n\u{203a} prompt",
        );
        other_provider.12 = ProcessProvider::Claude;
        let activity =
            ActivityTracker::default().update(&[other_provider], &HashSet::new(), Instant::now());
        assert!(!activity[0].working);
    }

    #[test]
    fn codex_working_status_handles_queued_questions_and_wrapped_hints() {
        for screen in [
            "\u{2022} Working (9m 30s \u{2022} esc to interrupt)\n\n\u{2022} Queued follow-up inputs\n  ? 1 question\n    shift+left to answer\n\n\u{203a} Ask Codex to do anything",
            "\u{2022} Working (9m 30s \u{2022} esc to\ninterrupt)\n\n\u{203a} Ask Codex to do anything",
        ] {
            assert!(super::codex_working_status(screen));
        }
        assert!(!super::codex_working_status(
            "\u{2022} Working (2s \u{2022} esc to interrupt)\n\nTask finished\n\n\u{2022} Queued follow-up inputs\n  ? 1 question\n\n\u{203a} Ask Codex to do anything"
        ));
    }

    #[test]
    fn recorded_action_time_survives_redraws_and_tracker_restarts() {
        use crate::agent_hooks::HookRuntime;
        use crate::agent_session::SessionActivity;
        use std::collections::HashMap;

        let now = Instant::now();
        let mut process = agent_with_layout("%1", "ready", "old output", 20, 120, 40);
        process.12 = ProcessProvider::Codex;
        let mut sessions = HashMap::from([(
            "%1".to_string(),
            SessionActivity {
                last_action_at_ms: Some(1_700_000_000_000),
                ..SessionActivity::default()
            },
        )]);
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();
        let hooks = HookRuntime::default();
        let first =
            tracker.update_with_hooks(&[process.clone()], &no_questions, now, &hooks, &sessions);
        assert_eq!(first[0].last_action_at_ms, Some(1700000000000));

        process.7 = "old output after a TUI redraw".into();
        let redrawn =
            tracker.update_with_hooks(&[process.clone()], &no_questions, now, &hooks, &sessions);
        assert_eq!(redrawn[0].last_action_at_ms, first[0].last_action_at_ms);
        let restarted = ActivityTracker::default().update_with_hooks(
            &[process.clone()],
            &no_questions,
            now,
            &hooks,
            &sessions,
        );
        assert_eq!(restarted[0].last_action_at_ms, first[0].last_action_at_ms);

        sessions.get_mut("%1").unwrap().last_action_at_ms = Some(1700000060000);
        let changed = tracker.update_with_hooks(&[process], &no_questions, now, &hooks, &sessions);
        assert_eq!(changed[0].last_action_at_ms, Some(1700000060000));
    }

    #[test]
    fn input_time_ignores_agent_output() {
        use crate::agent_hooks::HookRuntime;
        use crate::agent_session::SessionActivity;
        use std::collections::HashMap;

        let now = Instant::now();
        let hooks = HookRuntime::default();
        let no_questions = HashSet::new();
        let input = |time| {
            HashMap::from([(
                "%1".to_string(),
                SessionActivity {
                    last_input_at_ms: time,
                    ..SessionActivity::default()
                },
            )])
        };
        let mut tracker = ActivityTracker::default();
        let mut process = agent_with_layout("%1", "ready", "old output", 20, 120, 40);
        // A session file caught mid-write keeps the known time.
        for (output, recorded, expected) in [
            ("old output", Some(1000), Some(1000)),
            ("new output", Some(1000), Some(1000)),
            ("more output", None, Some(1000)),
            ("more output", Some(2000), Some(2000)),
        ] {
            process.7 = output.into();
            let activity = tracker.update_with_hooks(
                &[process.clone()],
                &no_questions,
                now,
                &hooks,
                &input(recorded),
            );
            assert_eq!(activity[0].last_input_at_ms, expected);
        }
        tracker.update(&[], &no_questions, now);
        assert!(tracker.last_input_at_ms.is_empty());
    }

    #[test]
    fn action_time_changes_only_for_agent_output_and_events() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();
        let original = agent_with_layout_and_visible(
            "%1",
            "ready",
            "output",
            "\x1b[31mThinking\x1b[0m",
            20,
            120,
            40,
        );
        assert_eq!(
            tracker.update(&[original.clone()], &no_questions, now)[0].last_action_at_ms,
            None
        );
        tracker.last_action_at_ms.insert("%1".into(), 1000);
        let mut repaint = original.clone();
        repaint.8 = "\x1b[32mThinking\x1b[0m".into();
        let mut resized = repaint.clone();
        resized.7 = "reflowed output".into();
        resized.10 = 80;
        for process in [original, repaint, resized.clone()] {
            assert_eq!(
                tracker.update(&[process], &no_questions, now)[0].last_action_at_ms,
                Some(1000)
            );
        }
        resized.7 = "new tool output".into();
        let changed = tracker.update(&[resized.clone()], &no_questions, now)[0].last_action_at_ms;
        assert!(changed.is_some_and(|time| time > 1000));
        assert_eq!(
            tracker.update(&[resized], &no_questions, now + Duration::from_secs(600))[0]
                .last_action_at_ms,
            changed
        );
        tracker.update(&[], &no_questions, now);
        assert!(tracker.last_action_at_ms.is_empty());
    }

    #[test]
    fn visible_output_updates_action_time_without_scrollback_growth() {
        for (provider, initial, repainted, changed) in [
            (ProcessProvider::Codex,
             "Tool output\n\n\u{2022} Working (2s \u{2022} esc to interrupt)\n\n\u{203a} prompt\nVim: Insert",
             "Tool output\n\n\u{2022} Working (8s \u{2022} esc to interrupt)\n\n\u{2022} Queued follow-up inputs\n  ? 1 question\n\n\u{203a} changed prompt\nmore input\nVim: Insert",
             "New tool output\n\n\u{2022} Working (9s \u{2022} esc to interrupt)\n\n\u{203a} prompt\nVim: Insert"),
            (ProcessProvider::Claude,
             "Tool output\n\n\u{2722} Thinking\u{2026} (2s)\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} prompt\n\u{2500}\u{2500}\u{2500}\n-- INSERT -- auto mode on",
             "Tool output\n\n\u{2733} Thinking\u{2026} (8s)\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} changed prompt\nmore input\n\u{2500}\u{2500}\u{2500}\n-- INSERT -- auto mode on",
             "New tool output\n\n\u{2722} Thinking\u{2026} (9s)\n\n\u{2500}\u{2500}\u{2500}\n\u{276f} prompt\n\u{2500}\u{2500}\u{2500}\n-- INSERT -- auto mode on"),
        ] {
            let mut tracker = ActivityTracker::default();
            let mut process = agent_with_layout("%1", "", "", 100, 120, 40);
            process.12 = provider;
            let now = Instant::now();
            record_pane_capture(&mut process, initial, 99);
            assert_eq!(tracker.update(&[process.clone()], &HashSet::new(), now)[0].last_action_at_ms, None);
            tracker.last_action_at_ms.insert("%1".into(), 1000);
            record_pane_capture(&mut process, repainted, 99);
            assert_eq!(tracker.update(&[process.clone()], &HashSet::new(), now)[0].last_action_at_ms, Some(1000));
            record_pane_capture(&mut process, changed, 99);
            assert!(tracker.update(&[process], &HashSet::new(), now)[0].last_action_at_ms.is_some_and(|timestamp| timestamp > 1000));
        }
    }

    #[test]
    fn ignores_ansi_only_repaints_and_trailing_whitespace() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();

        tracker.update(
            &[agent("%1", "\x1b[32mready\x1b[0m   ")],
            &no_questions,
            now,
        );
        let repainted = tracker.update(
            &[agent("%1", "\x1b[1;32mready\x1b[0m")],
            &no_questions,
            now + Duration::from_secs(2),
        );

        assert!(!repainted[0].working);
    }

    #[test]
    fn ignores_visible_input_when_scrollback_is_unchanged() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();

        tracker.update(
            &[agent_with_history("%1", "prompt", "agent output")],
            &no_questions,
            now,
        );
        let typed = tracker.update(
            &[agent_with_history(
                "%1",
                "prompt with typed text",
                "agent output",
            )],
            &no_questions,
            now + Duration::from_secs(2),
        );

        assert!(!typed[0].working);
    }

    #[test]
    fn detects_repeated_color_only_animation() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();

        tracker.update(
            &[agent_with_layout_and_visible(
                "%1",
                "same",
                "same history",
                "\x1b[31mThinking\x1b[0m",
                20,
                120,
                40,
            )],
            &no_questions,
            now,
        );
        let first_color_change = tracker.update(
            &[agent_with_layout_and_visible(
                "%1",
                "same",
                "same history",
                "\x1b[32mThinking\x1b[0m",
                20,
                120,
                40,
            )],
            &no_questions,
            now + Duration::from_secs(2),
        );
        assert!(!first_color_change[0].working);

        let second_color_change = tracker.update(
            &[agent_with_layout_and_visible(
                "%1",
                "same",
                "same history",
                "\x1b[34mThinking\x1b[0m",
                20,
                120,
                40,
            )],
            &no_questions,
            now + Duration::from_secs(4),
        );
        assert!(second_color_change[0].working);
    }

    #[test]
    fn ignores_history_reflow_when_pane_layout_changes() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let no_questions = HashSet::new();

        tracker.update(
            &[agent_with_layout("%1", "same", "old wrapping", 20, 120, 40)],
            &no_questions,
            now,
        );
        let reflowed = tracker.update(
            &[agent_with_layout("%1", "same", "new wrapping", 20, 80, 40)],
            &no_questions,
            now + Duration::from_secs(2),
        );

        assert!(!reflowed[0].working);
    }

    #[test]
    fn asking_is_independent_and_suppresses_working_for_that_pane() {
        let now = Instant::now();
        let mut tracker = ActivityTracker::default();
        let asking = HashSet::from(["%2".to_string()]);

        tracker.update(
            &[agent("%1", "before"), agent("%2", "before")],
            &HashSet::new(),
            now,
        );
        let activity = tracker.update(
            &[agent("%1", "working"), agent("%2", "asking")],
            &asking,
            now + Duration::from_secs(1),
        );

        assert_eq!(activity.len(), 2);
        assert!(activity[0].working);
        assert!(!activity[0].asking);
        assert!(!activity[1].working);
        assert!(activity[1].asking);

        let cleared = tracker.update(&[], &HashSet::new(), now);
        assert!(cleared.is_empty());
    }

    fn question_for_pane(pane_id: &str) -> ClaudeQuestion {
        ClaudeQuestion {
            pane_id: pane_id.to_string(),
            cwd: "/tmp/project".to_string(),
            tmux_session: "main".to_string(),
            window_name: "agent".to_string(),
            question_id: format!("{pane_id}:question"),
            context_lines: "Question?".to_string(),
            options: Vec::new(),
            requires_manual_answer: false,
            input_mode: "select".to_string(),
            button_row: 0,
            matched_group: None,
            matched_job: None,
        }
    }

    #[test]
    fn auto_yes_questions_stay_internal_but_are_not_exposed() {
        let questions = vec![question_for_pane("%1"), question_for_pane("%2")];
        let auto_yes = HashSet::from(["%1".to_string()]);

        let visible = filter_auto_yes_questions(&questions, &auto_yes);

        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].pane_id, "%2");
        assert_eq!(questions.len(), 2);
    }

    const CODEX_PLANNING_QUESTION: &str = r#"
Question 2/2 (1 unanswered)
Is it acceptable for recording to begin a few seconds after the first browsing action?

› 1. Yes (Recommended)
  2. No
  3. Type your own answer

tab to add notes · arrows to navigate questions
enter to submit answer · esc to interrupt
"#;

    #[test]
    fn codex_planning_yes_no_stays_manual_with_auto_yes_enabled() {
        let mut cache = std::collections::HashMap::new();
        update_question_cache(&[agent("%1", CODEX_PLANNING_QUESTION)], &mut cache);
        let question = &cache["%1"].question;
        let auto_yes = HashSet::from(["%1".to_string()]);

        assert_eq!(find_yes_option(&question.options).as_deref(), Some("1"));
        assert!(question.requires_manual_answer);
        assert!(!super::auto_yes_applies(question, &auto_yes));
        let visible = filter_auto_yes_questions(std::slice::from_ref(question), &auto_yes);
        assert_eq!(visible.len(), 1);

        let mut answered = std::collections::HashMap::new();
        super::auto_answer_questions(&visible, &auto_yes, &mut answered);
        super::try_send_auto_answer(question, &mut answered);
        assert!(answered.is_empty());
    }

    #[test]
    fn detects_single_question_and_submit_confirmation_forms() {
        for screen in [
            "Choose a recording delay\n› 1. Yes (Recommended)\n  2. No\nenter to submit answer · esc to interrupt",
            "Question 1/1\n› 1. Yes\n  2. No",
            "Submit with unanswered questions?\n› 1. Proceed\n  2. Go back\nEnter to select",
        ] {
            assert!(super::requires_manual_answer(screen), "{screen}");
            assert_eq!(parse_numbered_options(screen).len(), 2);
        }
        assert!(super::requires_manual_answer(&format!(
            "\x1b[1m{CODEX_PLANNING_QUESTION}\x1b[0m"
        )));
    }

    #[test]
    fn codex_command_approval_keeps_auto_yes_enabled() {
        let screen = "Would you like to run the following command?\n\n$ cargo test\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do differently (esc)\n\nEsc to cancel · Tab to amend";
        let mut cache = std::collections::HashMap::new();
        update_question_cache(&[agent("%1", screen)], &mut cache);
        let question = &cache["%1"].question;
        let auto_yes = HashSet::from(["%1".to_string()]);

        assert!(!question.requires_manual_answer);
        assert!(super::auto_yes_applies(question, &auto_yes));
        assert_eq!(find_yes_option(&question.options).as_deref(), Some("1"));
        assert!(filter_auto_yes_questions(std::slice::from_ref(question), &auto_yes).is_empty());
        assert!(
            !super::validate_question_screen(question, None, screen)
                .unwrap()
                .requires_manual_answer
        );
        assert!(super::validate_question_screen(question, None, CODEX_PLANNING_QUESTION).is_err());
    }

    const CODEX_MCP_PERMISSION: &str = r#"
Field 1/1
Allow the codex_tui MCP server to run tool "send_message_to_thread"?

prompt: New direct user report: resize cursor missing, active tit...
threadId: 01a17f59-5961-7c31-9e33-08bb2706bf46

› 1. Allow  Run the tool and continue
  2. Cancel  Cancel this tool call
enter to submit | esc to cancel
"#;

    #[test]
    fn live_mcp_permission_validation_ignores_terminal_bottom_padding() {
        let history = "Earlier agent output\n".repeat(35);
        let screen = format!("{history}{CODEX_MCP_PERMISSION}{}", "\n".repeat(14));
        let mut process = agent("%6", "");
        process.12 = ProcessProvider::Codex;
        record_pane_capture(&mut process, &screen, 77);
        let mut cache = std::collections::HashMap::new();
        update_question_cache(&[process], &mut cache);
        let question = &cache["%6"].question;

        let live = super::validate_question_screen(question, None, &screen).unwrap();
        assert!(!live.requires_manual_answer);
        assert_eq!(find_yes_option(&live.options).as_deref(), Some("1"));
        assert!(super::validate_question_screen(
            question,
            None,
            &screen.replace("01a17f59", "01a18a1f"),
        )
        .is_err());
    }

    #[test]
    fn printed_permission_options_above_a_live_composer_are_not_a_prompt() {
        for composer in ["›", "› 1", "› Continue", "❯ Continue"] {
            let screen = format!("{CODEX_MCP_PERMISSION}\n{composer}\nVim: Insert");
            assert!(parse_numbered_options(&screen).is_empty(), "{composer}");
            let mut cache = std::collections::HashMap::new();
            update_question_cache(&[agent("%1", &screen)], &mut cache);
            assert!(cache.is_empty());
        }
    }

    #[test]
    fn codex_mcp_permissions_keep_auto_yes_enabled() {
        for screen in [
            CODEX_MCP_PERMISSION.to_string(),
            CODEX_MCP_PERMISSION.replace("enter to submit | esc to cancel", ""),
            CODEX_MCP_PERMISSION.replace(
                "prompt: New direct user report: resize cursor missing, active tit...",
                "prompt: Architecture review: enter to submit answer, next question",
            ),
            format!("{CODEX_PLANNING_QUESTION}\n{CODEX_MCP_PERMISSION}"),
            format!("\x1b[1m{CODEX_MCP_PERMISSION}\x1b[0m"),
            CODEX_MCP_PERMISSION.replace(" MCP server", " MCP\nserver"),
        ] {
            let mut cache = std::collections::HashMap::new();
            let mut process = agent("%1", "");
            process.12 = ProcessProvider::Codex;
            record_pane_capture(&mut process, &screen, 99);
            let detected = update_question_cache(&[process], &mut cache);
            assert!(detected.contains("%1"), "{screen}");
            let question = &cache["%1"].question;
            let auto_yes = HashSet::from(["%1".to_string()]);

            assert_eq!(question.options.len(), 2, "{screen}");
            assert!(!question.requires_manual_answer, "{screen}");
            assert!(super::auto_yes_applies(question, &auto_yes), "{screen}");
            assert!(!super::auto_yes_applies(question, &HashSet::new()));
            assert_eq!(find_yes_option(&question.options).as_deref(), Some("1"));
            assert!(
                filter_auto_yes_questions(std::slice::from_ref(question), &auto_yes).is_empty()
            );
            assert!(
                !super::validate_question_screen(question, None, &screen)
                    .unwrap()
                    .requires_manual_answer,
                "{screen}"
            );
        }
    }

    #[test]
    fn previous_mcp_permission_does_not_auto_yes_a_new_planning_question() {
        for form in [
            CODEX_PLANNING_QUESTION,
            "› Question 1/1\nArchitecture choice?\n› 1. Yes\n  2. No\nenter to submit answer",
            "Implement this plan?\n› 1. Yes, implement this plan\n  2. No, stay in Plan mode\nPress enter to confirm",
        ] {
            let screen = format!("{CODEX_MCP_PERMISSION}\n{form}");
            assert!(!super::is_codex_mcp_permission(&screen));
            assert!(super::requires_manual_answer(&screen));
        }
    }

    #[test]
    fn waiting_hook_only_asks_while_a_terminal_question_exists() {
        assert_eq!(
            resolved_hook_activity(HookAgentState::Waiting, true),
            (false, true)
        );
        assert_eq!(
            resolved_hook_activity(HookAgentState::Waiting, false),
            (true, false)
        );
    }

    #[test]
    fn parses_claude_style_numbered_prompt() {
        let text = r#"
Would you like to continue?

› 1. Yes
  2. No

Enter to select · Esc to cancel
"#;

        let options = parse_numbered_options(text);
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].number, "1");
        assert_eq!(options[0].label, "Yes");
        assert_eq!(options[1].number, "2");
        assert_eq!(options[1].label, "No");
    }

    #[test]
    fn claude_bash_approval_ignores_transcript_redraw_and_command_box_reflow() {
        for heading in [
            "Bash command",
            "Bash command · Test worker    ctrl+o to expand",
            "Bash command (unsandboxed)",
            "Bash command (unsandboxed) · Test worker",
        ] {
            check_claude_bash_approval(heading);
        }
    }

    fn check_claude_bash_approval(heading: &str) {
        let initial = concat!(
            "\x1b[90m\u{23fa} Running tests · 18s\x1b[0m\n\n",
            "────────────────────────────────────\n",
            " Bash command\n",
            " Check how tests load the module\n",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌\n",
            " │ rg -n module tests | head -10\n",
            "╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌\n",
            " Rule from user settings overrides auto mode.\n\n",
            " Do you want to proceed?\n",
            " ❯ 1. Yes\n",
            "   2. No\n\n",
            " Esc to cancel · Tab to amend",
        )
        .replace("Bash command", heading);
        let redraw = initial.replace("\u{23fa} Running tests · 18s", "  Running tests · 19s");
        let resize = redraw
            .replace("──────────────────", "────────────")
            .replace("╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌", "╌╌╌╌╌╌╌╌╌╌╌╌")
            .replace("tests | head", "tests\n │ | head");
        let next_request = resize.replace("head -10", "head -20");
        let mut pane = agent("%1", &initial);
        pane.12 = ProcessProvider::Claude;
        let mut cache = std::collections::HashMap::new();
        update_question_cache(std::slice::from_ref(&pane), &mut cache);
        let first = cache["%1"].question.clone();
        assert!(!first.context_lines.contains("Running tests"), "{heading}");
        assert!(first.context_lines.contains(heading));

        for screen in [redraw, resize] {
            record_pane_capture(&mut pane, &screen, 10);
            update_question_cache(std::slice::from_ref(&pane), &mut cache);
            assert_eq!(cache["%1"].question.question_id, first.question_id);
            assert!(super::validate_question_screen(&first, Some("claude"), &screen).is_ok());
        }

        record_pane_capture(&mut pane, &next_request, 10);
        update_question_cache(&[pane], &mut cache);
        assert_ne!(cache["%1"].question.question_id, first.question_id);
        assert!(super::validate_question_screen(&first, Some("claude"), &next_request).is_err());
    }

    #[test]
    fn claude_approval_countdown_keeps_the_same_question() {
        let initial = concat!(
            "Earlier output\n",
            "───────────────────────\n",
            "Bash command\n",
            "  printf '12:34'\n",
            "\x1b[33m\u{26a0} Claude Code will automatically block this request in 1:00, ",
            "to avoid holding up an\n  unattended session\x1b[0m\n",
            "Do you want to proceed?\n",
            " \u{276f} 1. Yes\n",
            "   2. No\n",
            "Esc to cancel · Tab to amend",
        );
        let tick = initial.replace("1:00,", "0:59,");
        let new_command = tick.replace("12:34", "12:35");
        let mut pane = agent("%1", initial);
        pane.12 = ProcessProvider::Claude;
        let mut cache = std::collections::HashMap::new();
        update_question_cache(std::slice::from_ref(&pane), &mut cache);
        let first = cache["%1"].question.clone();

        record_pane_capture(&mut pane, &tick, 8);
        update_question_cache(std::slice::from_ref(&pane), &mut cache);
        assert_eq!(cache["%1"].question.question_id, first.question_id);
        assert!(super::validate_question_screen(&first, Some("claude"), &tick).is_ok());

        record_pane_capture(&mut pane, &new_command, 8);
        update_question_cache(&[pane], &mut cache);
        assert_ne!(cache["%1"].question.question_id, first.question_id);
        assert!(super::validate_question_screen(&first, Some("claude"), &new_command).is_err());
    }

    #[test]
    fn clipped_claude_approval_does_not_keep_a_question_pending() {
        let full = "Do you want to proceed?\n ❯ 1. Yes\n   2. No\nEsc to cancel";
        let clipped = "Do you want to proceed?\n ❯ 1. Yes\n ↑ 11 more lines\nEsc to cancel";
        let mut pane = agent("%1", full);
        pane.12 = ProcessProvider::Claude;
        let mut cache = std::collections::HashMap::new();
        update_question_cache(std::slice::from_ref(&pane), &mut cache);
        let question = &cache["%1"].question;
        assert_eq!(question.options.len(), 2);
        assert!(super::validate_question_screen(question, Some("claude"), full).is_ok());

        record_pane_capture(&mut pane, clipped, 1);
        let panes = [pane];
        let detected = update_question_cache(&panes, &mut cache);
        evict_stale_cache_entries(&mut cache, &detected, &panes);
        assert!(cache.is_empty());
    }

    #[test]
    fn parses_codex_command_approval_prompt() {
        let text = r#"
Would you like to run the following command?
Reason: Do you want me to verify whether Slack's careers page is backed by Greenhouse
$ curl -s https://boards-api.greenhouse.io/v1/boards/slack/jobs | sed -n '1,40p'
› 1. Yes, proceed (y)
2. Yes, and don't ask again for commands that start with 'curl -s https://boards-api.greenhouse.io/v1/boards/slack/jobs' (p)
3. No, and tell Codex what to do differently
"#;

        let options = parse_numbered_options(text);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].number, "1");
        assert_eq!(options[0].label, "Yes, proceed (y)");
        assert_eq!(options[1].number, "2");
        assert_eq!(options[2].number, "3");
    }

    #[test]
    fn long_codex_approval_with_hint_on_cursor_row_is_asking() {
        let text = format!(
            r#"Would you like to run the following command?

> 1. Yes, proceed (y)
  2. Yes, and don't ask again for commands that start with `report
{}  3. No, and tell Codex what to do differently (esc)

  Press enter to confirm or esc to cancel
"#,
            "     wrapped command argument\n".repeat(20)
        );
        let cursor_y = u16::try_from(text.lines().count() - 1).expect("cursor row");
        let mut process = agent("%258", "");
        process.12 = ProcessProvider::Codex;
        record_pane_capture(&mut process, &text, cursor_y);
        let mut cache = std::collections::HashMap::new();
        let detected = update_question_cache(&[process], &mut cache);
        assert!(detected.contains("%258"));
        assert_eq!(cache["%258"].question.options.len(), 3);
        assert_eq!(
            resolved_hook_activity(HookAgentState::Waiting, detected.contains("%258")),
            (false, true)
        );
    }

    #[test]
    fn keeps_all_options_in_a_menu_taller_than_thirty_lines() {
        let text = format!(
            r#"Earlier plan:
  1. Inspect the output
  2. Check the result
  Would you like to run the following command?

> 1. Yes, proceed (y)
  2. Yes, and don't ask again for commands that start with `report
{}  3. No, and tell Codex what to do differently (esc)

  Press enter to confirm or esc to cancel
"#,
            "     wrapped command argument\n".repeat(40)
        );
        let options = parse_numbered_options(&text);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].label, "Yes, proceed (y)");
        assert_eq!(find_yes_option(&options).as_deref(), Some("1"));
    }

    #[test]
    fn answered_question_clears_on_the_next_successful_capture() {
        let mut cache = std::collections::HashMap::new();
        update_question_cache(
            &[agent("%1", "> 1. Yes\n  2. No\nEnter to select")],
            &mut cache,
        );
        assert!(cache.contains_key("%1"));
        let processes = [agent("%1", "Running the approved command")];
        let detected = update_question_cache(&processes, &mut cache);
        evict_stale_cache_entries(&mut cache, &detected, &processes);
        assert!(cache.is_empty());
    }

    #[test]
    fn failed_capture_keeps_question_until_grace_period_expires() {
        let mut cache = std::collections::HashMap::new();
        update_question_cache(
            &[agent("%1", "> 1. Yes\n  2. No\nEnter to select")],
            &mut cache,
        );
        let processes = [agent("%1", "")];
        for _ in 0..4 {
            let detected = update_question_cache(&processes, &mut cache);
            evict_stale_cache_entries(&mut cache, &detected, &processes);
            assert!(cache.contains_key("%1"));
        }
        let detected = update_question_cache(&processes, &mut cache);
        evict_stale_cache_entries(&mut cache, &detected, &processes);
        assert!(cache.is_empty());
    }

    #[test]
    fn cursor_input_changes_do_not_count_as_agent_activity() {
        let mut process = agent("%1", "");
        let mut tracker = ActivityTracker::default();
        let now = Instant::now();
        for (tick, input) in ["", "hello", "hello again"].iter().enumerate() {
            record_pane_capture(&mut process, &format!("Agent output\n> {input}\n"), 1);
            let activity = tracker.update(
                std::slice::from_ref(&process),
                &HashSet::new(),
                now + Duration::from_secs(tick as u64),
            );
            assert!(!activity[0].working);
        }
    }

    #[test]
    fn parses_codex_plan_mode_confirmation() {
        let text = r#"
• Proposed Plan

  Replace the score with measured evidence.

  Implement this plan?

› 1. Yes, implement this plan          Switch to Default and start coding.
  2. Yes, clear context and implement  Fresh thread.
  3. No, stay in Plan mode             Continue planning with the model.

  Press enter to confirm or esc to go back
"#;

        let options = parse_numbered_options(text);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].label, "Yes, implement this plan");
        assert_eq!(options[2].label, "No, stay in Plan mode");
        assert!(super::requires_manual_answer(text));
    }

    #[test]
    fn parses_codex_plan_confirmation_without_cursor_hint() {
        let text = r#"
  Implement this plan?

› 1. Yes, implement this plan          Switch to Default and start coding.
  2. Yes, clear context and implement  Fresh thread.
  3. No, stay in Plan mode             Continue planning with the model.
"#;

        let options = parse_numbered_options(text);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].label, "Yes, implement this plan");
        assert_eq!(options[2].label, "No, stay in Plan mode");
        assert!(super::requires_manual_answer(text));
    }

    #[test]
    fn hook_capture_reuse_checks_prompt_state_identity_and_fallback_deadline() {
        use super::{HookPaneState, PaneCapture, HOOK_SCREEN_FALLBACK_INTERVAL};
        let at = Instant::now();
        let hook = HookPaneState {
            event: "stop".into(),
            session_id: "session".into(),
            state: HookAgentState::Idle,
            attention: None,
            updated_at_ms: 1,
        };
        let owner = super::completions::ProcessIdentity::for_tests("42");
        let capture = PaneCapture {
            at,
            owner: owner.clone(),
            hook: hook.clone(),
            visible: "".into(),
            cursor: 0,
            layout: (0, 80, 24),
        };
        assert!(capture.reusable(Some(&owner), Some(&hook), at));
        assert!(!capture.reusable(Some(&owner), None, at));
        assert!(!capture.reusable(None, Some(&hook), at));
        assert!(!capture.reusable(
            Some(&owner),
            Some(&hook),
            at + HOOK_SCREEN_FALLBACK_INTERVAL
        ));
        let waiting = HookPaneState {
            state: HookAgentState::Waiting,
            ..hook
        };
        assert!(!capture.reusable(Some(&owner), Some(&waiting), at));
    }

    #[test]
    fn ignores_plain_numbered_lists_without_prompt_signal() {
        let text = r#"
Plan:
1. Inspect the parser
2. Patch the filter
3. Run tests
"#;

        let options = parse_numbered_options(text);
        assert!(options.is_empty());
    }

    #[test]
    fn prefers_session_scoped_yes_over_broader_yes() {
        let options = vec![
            QuestionOption {
                number: "1".to_string(),
                label: "Yes".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "2".to_string(),
                label: "Yes, during this session".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "3".to_string(),
                label: "No".to_string(),
                selected: false,
                col: 0,
            },
        ];

        assert_eq!(find_yes_option(&options), Some("2".to_string()));
    }

    #[test]
    fn prefers_one_time_codex_approval_over_persistent_allowlist() {
        let options = vec![
            QuestionOption {
                number: "1".to_string(),
                label: "Approve once".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "2".to_string(),
                label: "Always allow commands that start with 'npm test'".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "3".to_string(),
                label: "Tell Codex what to do differently".to_string(),
                selected: false,
                col: 0,
            },
        ];

        assert_eq!(find_yes_option(&options), Some("1".to_string()));
    }

    #[test]
    fn parses_opencode_select_buttons() {
        // Simulated opencode ANSI output with "Allow once", "Allow always" (selected), "Reject"
        let ansi_text = concat!(
            "  \x1b[38;2;245;167;66m\x1b[48;2;20;20;20m\u{2503}\x1b[38;2;255;255;255m\x1b[48;2;30;30;30m",
            "   \x1b[38;2;128;128;128mAllow once\x1b[38;2;255;255;255m  ",
            "\x1b[48;2;245;167;66m \x1b[38;2;10;10;10mAllow always\x1b[38;2;255;255;255m ",
            "\x1b[48;2;30;30;30m  \x1b[38;2;128;128;128mReject\x1b[38;2;255;255;255m",
            "   ctrl+f fullscreen  \u{21C6} select  enter confirm\n",
        );

        let (options, _row) = parse_opencode_buttons(ansi_text);
        assert_eq!(options.len(), 3);
        assert_eq!(options[0].label, "Allow once");
        assert_eq!(options[1].label, "Allow always");
        assert_eq!(options[2].label, "Reject");
        // "Allow always" should be selected (has orange bg)
        assert!(options[1].selected, "Allow always should be highlighted");
        assert!(!options[0].selected, "Allow once should not be highlighted");
        assert!(!options[2].selected, "Reject should not be highlighted");
    }

    #[test]
    fn opencode_find_yes_prefers_allow_once() {
        let options = vec![
            QuestionOption {
                number: "0".to_string(),
                label: "Allow once".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "1".to_string(),
                label: "Allow always".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "2".to_string(),
                label: "Reject".to_string(),
                selected: false,
                col: 0,
            },
        ];

        // "Allow once" should win: "allow" gets 60, "once" gets 40 = 100
        // "Allow always" gets: "allow" 60, "always" -70 = -10 (filtered out)
        assert_eq!(find_yes_option(&options), Some("0".to_string()));
    }

    #[test]
    fn ignores_non_opencode_text_with_select_and_confirm() {
        // Plain text that happens to mention "select" and "confirm" shouldn't trigger detection
        let text = "Please select an item and confirm your choice.\n";
        let (options, _) = parse_opencode_buttons(text);
        assert!(options.is_empty());
    }

    #[test]
    fn rejects_destructive_options_without_affirmative_prefix() {
        let options = vec![
            QuestionOption {
                number: "1".to_string(),
                label: "Revert and pin to the PR fork (Recommended)".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "2".to_string(),
                label: "Revert and re-apply via lazy config hook".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "3".to_string(),
                label: "Just discard local changes for now".to_string(),
                selected: false,
                col: 0,
            },
            QuestionOption {
                number: "4".to_string(),
                label: "Type something.".to_string(),
                selected: false,
                col: 0,
            },
        ];

        assert_eq!(find_yes_option(&options), None);
    }
}
