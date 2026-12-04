import type { AgentEffort, CalendarSchedule, ProcessProvider } from "@clawtab/shared";

export type JobType = "binary" | "claude" | "job";
export type TelegramLogMode = "off" | "on_prompt" | "always";
export type NotifyTarget = "none" | "telegram" | "app";

export interface JobNotify {
  start: boolean;
  working: boolean;
  logs: boolean;
  finish: boolean;
}

export interface JobParam {
  name: string;
  value?: string | null;
}

export interface Job {
  machine_id?: string;
  display_name?: string;
  name: string;
  job_type: JobType;
  enabled: boolean;
  path: string;
  args: string[];
  cron: string;
  schedule?: CalendarSchedule | null;
  run_once?: { at: string; remove_after_start: boolean } | null;
  secret_keys: string[];
  env: Record<string, string>;
  work_dir: string | null;
  tmux_session: string | null;
  terminal_backend?: "tmux" | "managed" | null;
  aerospace_workspace: string | null;
  folder_path: string | null;
  job_id: string | null;
  telegram_chat_id: number | null;
  telegram_log_mode: TelegramLogMode;
  notify: JobNotify;
  notify_target: NotifyTarget;
  group: string;
  slug: string;
  skill_paths: string[];
  params: JobParam[];
  kill_on_end: boolean;
  auto_yes: boolean;
  agent_provider?: ProcessProvider | null;
  agent_model?: string | null;
  agent_effort?: AgentEffort | null;
  added_at?: string;
  max_history: number;
}

export interface AerospaceWorkspace {
  name: string;
}

export interface RunRecord {
  id: string;
  job_id: string;
  started_at: string;
  finished_at: string | null;
  exit_code: number | null;
  trigger: string;
  stdout: string;
  stderr: string;
}

export interface ExistingPaneInfo {
  pane_id: string;
  cwd: string;
  tmux_session: string;
  window_name: string;
  pane_title?: string | null;
  matched_group?: string | null;
}

export type SecretSource = "keychain";

export interface SecretEntry {
  key: string;
  source: SecretSource;
}

export interface TelegramConfig {
  bot_token: string;
  chat_ids: number[];
  chat_names: Record<string, string>;
  notify_on_success: boolean;
  notify_on_failure: boolean;
  agent_enabled: boolean;
}

export interface RelaySettings {
  enabled: boolean;
  server_url: string;
  device_token: string;
  device_id: string;
  device_name: string;
}

export interface DetectedProcessOverride {
  display_name?: string | null;
  first_query?: string | null;
  last_query?: string | null;
}

export interface ShortcutSettings {
  prefix_key: string;
  next_sidebar_item: string;
  previous_sidebar_item: string;
  toggle_sidebar: string;
  rename_active_pane: string;
  focus_agent_input: string;
  zoom_active_pane: string;
  split_pane_vertical: string;
  split_pane_horizontal: string;
  kill_pane: string;
  move_pane_left: string;
  move_pane_down: string;
  move_pane_up: string;
  move_pane_right: string;
  resize_pane_left: string;
  resize_pane_right: string;
  resize_pane_up: string;
  resize_pane_down: string;
  reveal_in_sidebar: string;
  toggle_auto_yes: string;
  enter_copy_mode: string;
  back_navigation: string;
  forward_navigation: string;
  open_command_palette: string;
  open_settings: string;
}

export interface AppSettings {
  default_tmux_session: string;
  default_terminal_backend?: "tmux" | "managed";
  managed_close_with_terminal?: boolean;
  default_work_dir: string;
  default_provider: ProcessProvider;
  default_model: string | null;
  title_summary: TitleSummarySettings;
  enabled_models: Record<string, string[]>;
  disabled_models?: Record<string, string[]>;
  claude_path: string;
  preferred_editor: string;
  preferred_terminal: string;
  setup_completed: boolean;
  telegram: TelegramConfig | null;
  secrets_backend: string;
  preferred_browser: string;
  auto_update_enabled: boolean;
  tool_paths: Record<string, string>;
  group_order: string[];
  job_order: Record<string, string[]>;
  hidden_groups: string[];
  relay: RelaySettings | null;
  hide_titlebar: boolean;
  process_overrides: Record<string, DetectedProcessOverride>;
  pinned_items: string[];
  pinned_pane_identities: Record<string, string>;
  shortcuts: ShortcutSettings;
  notify_questions_local: boolean;
  notify_questions_remote: boolean;
  notify_agent_completion_local: boolean;
  notify_agent_completion_remote: boolean;
  enhanced_notifications: EnhancedNotificationSettings;
  session_file_warning_mb?: number;
  auto_release_on_blur: boolean;
}

export interface EnhancedNotificationSettings {
  require_agent_identity: boolean;
  agent_definitions: Record<string, { required_fields?: string[]; identifier_field?: string; focus_command?: string }>;
  delivery: "enhanced" | "native" | "both";
  placement: "notch" | "right" | "custom" | "corner";
  move_corner: "top_left" | "top_right" | "bottom_left" | "bottom_right";
  position?: { right: number; top: number } | null;
  focus: "follow" | "independent";
  display: string;
  preview_seconds: number;
  hover_expand: boolean;
  hide_on_pane_focus: boolean;
  keyboard_hints: boolean;
  focus_shortcut: string;
  silence_shortcut: string;
  sound: boolean;
  menu_bar_icon: boolean;
  mobile_when_idle: boolean;
  idle_seconds: number;
  silence?: { preset: "15m" | "1h" | "today"; until: number } | null;
}

export type InstalledPluginSummary = {
  id: string;
  name: string;
  version: string;
  fingerprint: string;
  trusted: boolean;
  actions: string[];
  commands: string[][];
  capabilities: string[];
  error?: string | null;
}

export interface TitleSummarySettings {
  provider: ProcessProvider | null;
  model: string | null;
  effort: AgentEffort | null;
}

export interface ToolInfo {
  name: string;
  available: boolean;
  version: string | null;
  path: string | null;
  category: string;
  required: boolean;
  group: string | null;
  brew_formula: string | null;
}

export interface UsageEntry {
  label: string;
  value: string;
}

export interface ProviderUsageSnapshot {
  provider: string;
  status: "available" | "partial" | "unavailable" | string;
  summary: string;
  note: string | null;
  entries: UsageEntry[];
  week_used_percent?: number | null;
  week_reset_at?: number | null;
}

export interface UsageSnapshot {
  refreshed_at: string;
  claude: ProviderUsageSnapshot;
  codex: ProviderUsageSnapshot;
  antigravity: ProviderUsageSnapshot;
  zai: ProviderUsageSnapshot;
}

export interface DetectedProcess {
  pane_id: string;
  cwd: string;
  version: string;
  display_name?: string | null;
  pane_title?: string | null;
  provider: "claude" | "codex" | "opencode" | "antigravity" | "hermes";
  can_fork_session: boolean;
  can_send_skills: boolean;
  can_inject_secrets: boolean;
  tmux_session: string;
  window_name: string;
  matched_group: string | null;
  matched_job: string | null;
  log_lines: string;
}

export type JobStatus =
  | { state: "idle" }
  | { state: "running"; run_id: string; started_at: string; pane_id?: string; tmux_session?: string }
  | { state: "success"; last_run: string }
  | { state: "failed"; last_run: string; exit_code: number }
  | { state: "paused" };
