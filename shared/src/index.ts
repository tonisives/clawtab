// Types
export type {
  RemoteJob,
  DesktopJob,
  JobType,
  JobStatus,
  JobSortMode,
  LatestSortMode,
  JobListMode,
  JobParam,
  JobUpdate,
  CalendarRepeat,
  CalendarRepeatUnit,
  CalendarSchedule,
  RunOnceSchedule,
  RunRecord,
  RunDetail,
  TelegramLogMode,
  JobNotify,
} from "./types/job";
export type {
  DetectedProcess,
  ProcessProvider,
  ShellPane,
  QuestionOption,
  ClaudeQuestion,
  AgentModelOption,
  AgentActivity,
  ProcessAgentState,
  AgentEffort,
  AgentEffortOption,
  AgentSelection,
} from "./types/process";
export type {
  AgentActionDescriptor,
  AgentActionParameter,
  AgentActionParameterKind,
} from "./types/agentPlugin";
export { AGENT_EFFORT_OPTIONS, CURRENT_AGENT_MODEL_OPTIONS, defaultAgentEffort, isSyntheticAgentModel } from "./types/process";
export type { PaneContent, SplitNode, SplitTreeState, SplitDirection } from "./types/splitTree";
export type { Transport } from "./transport";

// Theme
export { colors } from "./theme/colors";
export { spacing, radius } from "./theme/spacing";
export { PANE_COLORS, assignPaneColors } from "./theme/paneColors";

// Utils
export { agentAlertProcesses } from "./util/alert";
export { formatTime, formatDuration, timeAgo, shortenPath, compactPath, fitPath, compactCron, compactProcessQuery, processDisplayTitle } from "./util/format";
export { agentSelectionLabel, compactAgentSelectionLabel, compactModelLabel, compactProcessModelLabel, labelForProvider, modelPickerLabel } from "./util/agent";
export { nextCronDate, formatNextRun, describeCron, cronTooltip } from "./util/cron";
export {
  nextCalendarDate,
  describeCalendarSchedule,
  describeRunOnce,
  compactCalendarSchedule,
  calendarScheduleTooltip,
  isJobScheduled,
} from "./util/schedule";
export { groupJobs, sortGroupNames, findYesOption, isFreetextOption, typeIcon } from "./util/jobs";
export { collapseSeparators, stripSeparators, truncateLogLines } from "./util/logs";
export {
  genPaneId,
  restoreIdCounter,
  collectLeaves,
  findNode,
  replaceNode,
  removeLeaf,
  updateRatio,
  splitLeaf,
  findParentSplit,
  removeStaleLeaves,
  leafContentKey,
  leafContentEquals,
} from "./util/splitTree";
export {
  statusLabel,
  statusColor,
  statusBg,
  runStatusColor,
  runStatusLabel,
  availableActions,
} from "./util/status";
export type { AvailableAction } from "./util/status";

// Components
export { SegmentedControl } from "./components/SegmentedControl";
export { AgentAlertCards } from "./components/AgentAlertCards";
export { StatusBadge } from "./components/StatusBadge";
export { QueryLabel } from "./components/QueryLabel";
export { PaneOverviewModal } from "./components/PaneOverviewModal";
export type { PaneOverviewActions, PaneOverviewData, PaneOverviewMenuItem } from "./components/PaneOverviewModal";
export { AgentActionFormModal } from "./components/AgentActionFormModal";
export type { AgentActionFormModalProps } from "./components/AgentActionFormModal";
export { JobCard } from "./components/JobCard";
export { RunningJobCard } from "./components/RunningJobCard";
export { ProcessCard } from "./components/ProcessCard";
export { ShellCard } from "./components/ShellCard";
export { JobKindIcon, kindForJob, kindForProcess, kindForShell, type JobKind } from "./components/JobKindIcon";
export { LogViewer } from "./components/LogViewer";
export { MessageInput } from "./components/MessageInput";
export { ParamsDialog } from "./components/ParamsDialog";
export { AgentSection } from "./components/AgentSection";
export { OptionButtons } from "./components/JobDetailView/Options";
export { NotificationCard } from "./components/NotificationCard";
export { NotificationSection } from "./components/NotificationSection";
export { AutoYesBanner } from "./components/AutoYesBanner";
export type { AutoYesEntry } from "./components/AutoYesBanner";
export { JobListView } from "./components/JobListView";
export type { SidebarSelectableItem } from "./components/JobListView";
export { JobDetailView } from "./components/JobDetailView";
export { XtermLog } from "./components/XtermLog";
export type { XtermLogHandle } from "./components/XtermLog";
export { ReadOnlyXterm } from "./components/ReadOnlyXterm";
export {
  DARK_TERMINAL_THEME,
  LIGHT_TERMINAL_THEME,
  TERMINAL_FONT_FAMILY,
  TERMINAL_FONT_SIZE,
  TERMINAL_LINE_HEIGHT,
  TERMINAL_CUSTOM_GLYPHS,
  getTerminalTheme,
  subscribeTerminalThemeChange,
} from "./theme/terminal";
export type { TerminalTheme } from "./theme/terminal";
export { ShareSection } from "./components/ShareSection";
export type { ShareInfo, SharedWithMeInfo, ShareSectionProps } from "./components/ShareSection";
export { PopupMenu } from "./components/PopupMenu";
export { AgentSelector } from "./components/AgentSelector";
export { GroupAgentRow } from "./components/GroupAgentRow";
export type { AgentFolderChoice } from "./util/agentFolder";
export type { AgentSelectorProps } from "./components/AgentSelector";
export { SplitDetailArea } from "./components/SplitDetailArea";
export type { SplitDetailAreaProps } from "./components/SplitDetailArea";
export { DropZoneOverlay, computeDropZone } from "./components/DropZoneOverlay";
export type { DropZoneId } from "./components/DropZoneOverlay";

// Hooks
export { useJobsCore } from "./hooks/useJobsCore";
export { useJobActions } from "./hooks/useJobActions";
export { useJobDetail } from "./hooks/useJobDetail";
export { useLogBuffer } from "./hooks/useLogBuffer";
export { useSplitTree } from "./hooks/useSplitTree";
export type { SplitDragData, UseSplitTreeOptions } from "./hooks/useSplitTree";

export { encodeTerminalInput } from "./util/terminalInput";
export * from "./machines/client";
export * from "./machines/Terminal";
export * from "./machines/Panel";
export * from "./machines/Rentals";
export * from "./machines/HostedWorkspace";

export { buildModelOptions, hostModelCatalog, resolveEnabledModels, BARE_PROVIDER_OPTIONS, labelForProviderModel } from "./util/agentModels";
export { useModelCatalog } from "./hooks/useModelCatalog";
export { publishedModelOptions, recommendedModelIds, refreshModelCatalog } from "./util/modelCatalog";
export { useHiddenGroups } from "./hooks/useHiddenGroups";

export { matchesSavedGroup, savedGroupKey } from "./util/jobGroups";

export * from "./machines/Connect";

export * from "./machines/Onboarding";

export { ModelManager } from "./machines/Models";
export * from "./machines/Security";
export { MoveButton, MovePanel, LocalMoveHeader, configureMoveLocal, configureMoveNavigation } from "./machines/Move";
export { secureHostRequest } from "./machines/client";
export * from "./types/message"
