use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

use crate::agent_session::ProcessProvider;
use crate::telegram::TelegramConfig;

/// Per-pane process metadata override (display_name, query text, etc.).
/// Defined here so that AppSettings can deserialize without the desktop-only
/// `commands` module.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DetectedProcessOverride {
    pub display_name: Option<String>,
    pub first_query: Option<String>,
    pub last_query: Option<String>,
    /// Identity of the tmux pane process when this override was saved.
    /// Pane IDs are recycled after tmux server restarts, so the ID alone is
    /// not sufficient to associate metadata with a logical pane.
    #[serde(default)]
    pub pane_pid: Option<String>,
    /// Agent session identity when available. This prevents metadata from a
    /// completed agent from leaking into a new agent started in the same pane.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Group override for process detection.
    /// `None` = no override (use normal matching logic).
    /// `Some("")` = explicitly independent (no group).
    /// `Some("group_name")` = pinned to a specific group.
    pub group_override: Option<String>,
}

impl DetectedProcessOverride {
    pub fn matches_identity(&self, pane_pid: &str, session_id: Option<&str>) -> bool {
        // Unscoped legacy entries cannot be distinguished from metadata for a
        // recycled pane ID, so require a saved pane PID before applying them.
        self.pane_pid.as_deref() == Some(pane_pid)
            && self
                .session_id
                .as_deref()
                .is_none_or(|saved_session_id| Some(saved_session_id) == session_id)
    }

    pub fn set_identity(&mut self, pane_pid: String, session_id: Option<String>) {
        self.pane_pid = Some(pane_pid);
        self.session_id = session_id;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutSettings {
    pub prefix_key: String,
    pub next_sidebar_item: String,
    pub previous_sidebar_item: String,
    pub toggle_sidebar: String,
    pub rename_active_pane: String,
    pub focus_agent_input: String,
    pub zoom_active_pane: String,
    pub split_pane_vertical: String,
    pub split_pane_horizontal: String,
    pub kill_pane: String,
    pub move_pane_left: String,
    pub move_pane_down: String,
    pub move_pane_up: String,
    pub move_pane_right: String,
    pub resize_pane_left: String,
    pub resize_pane_right: String,
    pub resize_pane_up: String,
    pub resize_pane_down: String,
    pub reveal_in_sidebar: String,
    pub toggle_auto_yes: String,
    pub enter_copy_mode: String,
    pub back_navigation: String,
    pub forward_navigation: String,
    pub open_command_palette: String,
    pub open_settings: String,
}

impl Default for ShortcutSettings {
    fn default() -> Self {
        Self {
            prefix_key: "Ctrl+2".to_string(),
            next_sidebar_item: "Alt+Tab".to_string(),
            previous_sidebar_item: "Alt+Shift+Tab".to_string(),
            toggle_sidebar: "Meta+e".to_string(),
            rename_active_pane: "Meta+r".to_string(),
            focus_agent_input: "Meta+n".to_string(),
            zoom_active_pane: "Prefix z".to_string(),
            split_pane_vertical: "Prefix v".to_string(),
            split_pane_horizontal: "Prefix s".to_string(),
            kill_pane: "Prefix q".to_string(),
            move_pane_left: "Ctrl+h".to_string(),
            move_pane_down: "Ctrl+j".to_string(),
            move_pane_up: "Ctrl+k".to_string(),
            move_pane_right: "Ctrl+l".to_string(),
            resize_pane_left: "Prefix Shift+Less".to_string(),
            resize_pane_right: "Prefix Shift+Greater".to_string(),
            resize_pane_up: "Prefix Shift+Plus".to_string(),
            resize_pane_down: "Prefix Minus".to_string(),
            reveal_in_sidebar: "Meta+Shift+e".to_string(),
            toggle_auto_yes: "Prefix y".to_string(),
            enter_copy_mode: "Prefix u".to_string(),
            back_navigation: "Meta+[".to_string(),
            forward_navigation: "Meta+]".to_string(),
            open_command_palette: "Meta+p".to_string(),
            open_settings: "Meta+,".to_string(),
        }
    }
}

impl ShortcutSettings {
    fn migrate_legacy_tab_navigation(&mut self) {
        if self.next_sidebar_item == "Tab" && self.previous_sidebar_item == "Shift+Tab" {
            self.next_sidebar_item = "Alt+Tab".to_string();
            self.previous_sidebar_item = "Alt+Shift+Tab".to_string();
        }
    }

    fn migrate_missing_fields(&mut self) {
        let defaults = ShortcutSettings::default();
        if self.reveal_in_sidebar.is_empty() {
            self.reveal_in_sidebar = defaults.reveal_in_sidebar;
        }
        if self.toggle_auto_yes.is_empty()
            || self.toggle_auto_yes == "Meta+y"
            || self.toggle_auto_yes == "Meta+Shift+y"
        {
            self.toggle_auto_yes = defaults.toggle_auto_yes;
        }
        if self.enter_copy_mode.is_empty() {
            self.enter_copy_mode = defaults.enter_copy_mode;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RelaySettings {
    pub enabled: bool,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub device_token: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TitleSummarySettings {
    pub provider: Option<ProcessProvider>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub default_tmux_session: String,
    pub default_work_dir: String,
    pub default_provider: ProcessProvider,
    /// Default model to use when a job doesn't specify one (e.g. "claude-opus-4-6")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Provider, model, and reasoning effort used for pane-title summaries.
    #[serde(default)]
    pub title_summary: TitleSummarySettings,
    /// Legacy flat title-summary settings, migrated into `title_summary` on load.
    #[serde(default, skip_serializing, rename = "title_summary_provider")]
    legacy_title_summary_provider: Option<ProcessProvider>,
    #[serde(default, skip_serializing, rename = "title_summary_model")]
    legacy_title_summary_model: Option<String>,
    #[serde(default, skip_serializing, rename = "title_summary_effort")]
    legacy_title_summary_effort: Option<String>,
    /// Per-provider list of enabled model IDs for the quick-select dropdown
    #[serde(default)]
    pub enabled_models: HashMap<String, Vec<String>>,
    /// Explicit exclusions survive discovery of newly released models.
    #[serde(default)]
    pub disabled_models: HashMap<String, Vec<String>>,
    pub claude_path: String,
    pub preferred_editor: String,
    pub preferred_terminal: String,
    pub setup_completed: bool,
    pub telegram: Option<TelegramConfig>,
    pub secrets_backend: String,
    pub preferred_browser: String,
    pub auto_update_enabled: bool,
    /// User-specified custom paths for tools, keyed by tool name
    pub tool_paths: HashMap<String, String>,
    /// Ordered list of job group names for display ordering
    pub group_order: Vec<String>,
    /// Ordered list of job slugs per group for manual in-group job ordering
    pub job_order: HashMap<String, Vec<String>>,
    /// Groups hidden from the main sidebar list
    pub hidden_groups: Vec<String>,
    /// Remote relay server settings
    pub relay: Option<RelaySettings>,
    /// Whether to hide the native title bar (uses overlay style)
    pub hide_titlebar: bool,
    /// Per-pane detected process metadata overrides.
    pub process_overrides: HashMap<String, DetectedProcessOverride>,
    /// Task labels supplied by the working agent, scoped to provider and conversation.
    pub session_task_titles: crate::task_titles::TaskTitles,
    /// Ordered pins shared by the daemon with desktop and Remote clients.
    /// Keys use `job:<slug>` or `pane:<tmux-pane-id>`.
    #[serde(default)]
    pub pinned_items: Vec<String>,
    /// tmux server/pane identity for pane pins, preventing recycled pane IDs
    /// from inheriting a pin after a tmux server restart.
    #[serde(default)]
    pub pinned_pane_identities: HashMap<String, String>,
    /// Which agents may ring the owner's phone, and the voice that answers.
    #[serde(default)]
    pub calls: crate::calls::CallSettings,
    /// User-configurable desktop keyboard shortcuts.
    pub shortcuts: ShortcutSettings,
    /// When false, suppresses local macOS notifications for Claude questions.
    /// Auto-yes panes are silenced regardless of this flag.
    #[serde(default = "default_true")]
    pub notify_questions_local: bool,
    #[serde(default)]
    pub enhanced_notifications: crate::nfn::NfnSettings,
    /// Show local job failure alerts independently of Telegram and routine job notifications.
    #[serde(default = "default_true")]
    pub notify_job_failures_local: bool,
    /// When false, suppresses pushing Claude questions to the relay so
    /// connected mobile clients don't receive notifications.
    #[serde(default = "default_true")]
    pub notify_questions_remote: bool,
    /// Notify when an interactive agent finishes a turn.
    #[serde(default = "default_true")]
    pub notify_agent_completion_local: bool,
    #[serde(default = "default_true")]
    pub notify_agent_completion_remote: bool,
    /// Session transcript size warning in MB. Zero disables the warning.
    #[serde(default = "default_session_file_warning_mb")]
    pub session_file_warning_mb: u64,
    /// Auto-release captured panes back to their original tmux windows when
    /// the ClawTab app loses focus, and re-capture when it regains focus.
    #[serde(default)]
    pub auto_release_on_blur: bool,
    #[serde(default)]
    pub managed_close_with_terminal: bool,
    #[serde(default = "default_terminal_backend")]
    pub default_terminal_backend: clawtab_protocol::TerminalBackend,
}

fn default_session_file_warning_mb() -> u64 {
    200
}

fn default_true() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        let home = dirs::home_dir()
            .map(|h| h.display().to_string())
            .unwrap_or_default();
        Self {
            default_tmux_session: "cwt".to_string(),
            default_work_dir: format!("{}/workspace/tgs/automation", home),
            default_provider: ProcessProvider::Claude,
            default_model: None,
            title_summary: TitleSummarySettings::default(),
            legacy_title_summary_provider: None,
            legacy_title_summary_model: None,
            legacy_title_summary_effort: None,
            enabled_models: HashMap::new(),
            disabled_models: HashMap::new(),
            claude_path: "claude".to_string(),
            preferred_editor: "nvim".to_string(),
            preferred_terminal: "auto".to_string(),
            setup_completed: false,
            telegram: None,
            secrets_backend: "both".to_string(),
            preferred_browser: "chrome".to_string(),
            auto_update_enabled: true,
            tool_paths: HashMap::new(),
            group_order: Vec::new(),
            job_order: HashMap::new(),
            hidden_groups: Vec::new(),
            relay: None,
            hide_titlebar: true,
            process_overrides: HashMap::new(),
            session_task_titles: Default::default(),
            pinned_items: Vec::new(),
            pinned_pane_identities: HashMap::new(),
            calls: Default::default(),
            shortcuts: ShortcutSettings::default(),
            notify_questions_local: true,
            enhanced_notifications: Default::default(),
            notify_job_failures_local: true,
            notify_questions_remote: true,
            notify_agent_completion_local: true,
            notify_agent_completion_remote: true,
            session_file_warning_mb: default_session_file_warning_mb(),
            auto_release_on_blur: false,
            managed_close_with_terminal: false,
            default_terminal_backend: default_terminal_backend(),
        }
    }
}

pub fn normalize_pinned_item_key(key: &str) -> Option<String> {
    let trimmed = key.trim();
    let (kind, value) = trimmed.split_once(':')?;
    if value.is_empty() {
        return None;
    }
    match kind {
        "job" => Some(format!("job:{value}")),
        "pane" | "process" | "shell" => Some(format!("pane:{value}")),
        _ => None,
    }
}

pub fn normalize_pinned_items(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut normalized = Vec::new();
    for item in items {
        let Some(key) = normalize_pinned_item_key(&item) else {
            continue;
        };
        if !normalized.contains(&key) {
            normalized.push(key);
        }
    }
    normalized
}

impl AppSettings {
    fn file_path() -> Option<PathBuf> {
        super::config_dir().map(|p| p.join("settings.yaml"))
    }

    pub fn load() -> Self {
        if let Some(path) = Self::file_path() {
            if let Ok(contents) = std::fs::read_to_string(&path) {
                if let Ok(mut settings) = serde_yml::from_str::<Self>(&contents) {
                    settings.migrate_legacy_title_summary();
                    settings.shortcuts.migrate_legacy_tab_navigation();
                    settings.shortcuts.migrate_missing_fields();
                    settings.load_notification_settings();
                    return settings;
                }
            }
        }
        let mut settings = Self::default();
        settings.load_notification_settings();
        settings
    }

    fn load_notification_settings(&mut self) {
        match crate::nfn::settings::load(&self.enhanced_notifications) {
            Ok(settings) => self.enhanced_notifications = settings,
            Err(error) => log::warn!("[nfn] Could not load notifications.yaml: {error}"),
        }
    }

    fn migrate_legacy_title_summary(&mut self) {
        if self.title_summary.provider.is_none() {
            self.title_summary.provider = self.legacy_title_summary_provider.take();
        }
        if self.title_summary.model.is_none() {
            self.title_summary.model = self.legacy_title_summary_model.take();
        }
        if self.title_summary.effort.is_none() {
            self.title_summary.effort = self.legacy_title_summary_effort.take();
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::file_path().ok_or("Could not determine config directory")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create config directory: {}", e))?;
        }
        let contents =
            serde_yml::to_string(self).map_err(|e| format!("Failed to serialize: {}", e))?;
        std::fs::write(&path, contents).map_err(|e| format!("Failed to write settings: {}", e))
    }
}

#[cfg(test)]
mod tests {
    use super::{normalize_pinned_items, DetectedProcessOverride};

    #[test]
    fn process_override_identity_rejects_recycled_panes_and_sessions() {
        let mut process_override = DetectedProcessOverride::default();
        assert!(!process_override.matches_identity("100", Some("session-a")));

        process_override.set_identity("100".to_string(), Some("session-a".to_string()));

        assert!(process_override.matches_identity("100", Some("session-a")));
        assert!(!process_override.matches_identity("101", Some("session-a")));
        assert!(!process_override.matches_identity("100", Some("session-b")));
        assert!(!process_override.matches_identity("100", None));
    }

    #[test]
    fn pinned_items_migrate_legacy_pane_keys_and_keep_order() {
        assert_eq!(
            normalize_pinned_items(vec![
                "process:%4".into(),
                "job:build".into(),
                "shell:%4".into(),
                "invalid".into(),
            ]),
            vec!["pane:%4", "job:build"]
        );
    }
}

fn default_terminal_backend() -> clawtab_protocol::TerminalBackend {
    if cfg!(windows) {
        clawtab_protocol::TerminalBackend::Managed
    } else {
        clawtab_protocol::TerminalBackend::Tmux
    }
}
