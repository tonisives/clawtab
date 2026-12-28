import { create } from "zustand";
import type { AgentActivity, ProcessAgentState } from "@clawtab/shared";
import type { DetectedProcess, JobStatus, RemoteJob } from "../types/job";

const IDLE_STATUS: JobStatus = { state: "idle" };
const STOPPED_PANE_IGNORE_MS = 20000;
const stoppedPaneIgnoreUntil = new Map<string, number>();

type StoredAgentActivity = AgentActivity & {
  last_activity: number;
};

const agentStateFor = (activity: AgentActivity): ProcessAgentState => {
  if (activity.alert) return "alert";
  if (activity.asking) return "asking";
  if (activity.working) return "working";
  if (activity.background) return "background";
  return "finished";
};

const parsedTimestamp = (value: string | null | undefined): number => {
  const timestamp = value ? Date.parse(value) : NaN;
  return Number.isFinite(timestamp) ? timestamp : 0;
};

const semanticOutput = (value: string): string => value.replace(/\s+/g, " ").trim();

interface JobsState {
  jobs: RemoteJob[];
  statuses: Record<string, JobStatus>;
  detectedProcesses: DetectedProcess[];
  loaded: boolean;
  cachedLoad: boolean;
  processesLoaded: boolean;
  enabledModels: Record<string, string[]> | null;
  defaultProvider: string | null;
  defaultModel: string | null;
  agentActivity: Record<string, StoredAgentActivity>;
  questionPaneIds: Set<string>;
  queryDetailsHiddenPaneIds: Set<string>;

  setJobs: (jobs: RemoteJob[], statuses: Record<string, JobStatus>) => void;
  updateStatus: (name: string, status: JobStatus) => void;
  setDetectedProcesses: (processes: DetectedProcess[]) => void;
  setAgentActivity: (activity: AgentActivity[]) => void;
  setQuestionPanes: (paneIds: string[]) => void;
  markProcessActivity: (paneId: string) => void;
  upsertDetectedProcess: (process: DetectedProcess) => void;
  removeDetectedProcess: (paneId: string) => void;
  setQueryDetailsHidden: (paneId: string, hidden: boolean) => void;
  setProcessDisplayName: (paneId: string, displayName?: string) => void;
  hydrateFromCache: (jobs: RemoteJob[], statuses: Record<string, JobStatus>, processes: DetectedProcess[]) => void;
  setDesktopSettings: (enabledModels: Record<string, string[]>, defaultProvider: string, defaultModel?: string) => void;
}

export const useJobsStore = create<JobsState>((set) => ({
  jobs: [],
  statuses: {},
  detectedProcesses: [],
  loaded: false,
  cachedLoad: false,
  processesLoaded: false,
  enabledModels: null,
  defaultProvider: null,
  defaultModel: null,
  agentActivity: {},
  questionPaneIds: new Set(),
  queryDetailsHiddenPaneIds: new Set(),

  setJobs: (jobs, statuses) => set({ jobs, statuses, loaded: true, cachedLoad: false }),

  updateStatus: (name, status) =>
    set((state) => ({
      statuses: { ...state.statuses, [name]: status },
    })),

  setDetectedProcesses: (processes) => set((state) => {
    const now = Date.now();
    for (const [paneId, ignoreUntil] of stoppedPaneIgnoreUntil) {
      if (ignoreUntil <= now) stoppedPaneIgnoreUntil.delete(paneId);
    }
    const incomingProcesses = processes.filter((process) => {
      const ignoreUntil = stoppedPaneIgnoreUntil.get(process.pane_id) ?? 0;
      return ignoreUntil <= now;
    });
    const previousByPaneId = new Map(
      // Saved rows have no terminal output to compare with.
      state.detectedProcesses.filter((process) => !process._cached).map((process) => [process.pane_id, process]),
    );
    const visibleProcesses = incomingProcesses.map((process) => {
      const previous = previousByPaneId.get(process.pane_id);
      const activity = state.agentActivity[process.pane_id];
      const humanMessageChanged = previous != null && previous.last_query !== process.last_query;
      const logChanged = previous != null && previous.log_lines !== process.log_lines;
      const meaningfulOutputChanged = previous != null && (
        humanMessageChanged
        || previous.token_count !== process.token_count
        || semanticOutput(previous.log_lines) !== semanticOutput(process.log_lines)
      );
      const startedAt = parsedTimestamp(process.session_started_at);
      const lastLogChange = logChanged ? now : previous?._last_log_change ?? startedAt;
      const lastUserMessage = Math.max(
        process.last_user_message_at ?? 0,
        previous?._last_user_message ?? 0,
        process.last_user_message_at == null && humanMessageChanged ? now : 0,
        startedAt,
      );
      const lastActivity = Math.max(
        meaningfulOutputChanged ? now : 0,
        previous?._last_activity ?? 0,
        activity?.last_activity ?? 0,
        startedAt,
      );
      return {
        ...process,
        _last_log_change: lastLogChange,
        _last_user_message: lastUserMessage,
        _last_activity: lastActivity,
        _agent_alert: activity?.alert,
        _agent_state: activity?.alert ? "alert" : state.questionPaneIds.has(process.pane_id)
          ? "asking"
          : activity
            ? agentStateFor(activity)
            : undefined,
      };
    });
    const incomingIds = new Set(visibleProcesses.map((process) => process.pane_id));
    const pending = state.detectedProcesses.filter((process) => {
      if (process._transient_state !== "starting") return false;
      if (incomingIds.has(process.pane_id)) return false;
      const startedAt = process.session_started_at ? Date.parse(process.session_started_at) : NaN;
      return Number.isFinite(startedAt) && now - startedAt < 30000;
    });
    const detectedProcesses = [...visibleProcesses, ...pending];
    const activePaneIds = new Set(detectedProcesses.map((process) => process.pane_id));
    const removedPaneIds = new Set(
      [...previousByPaneId.keys()].filter((paneId) => !activePaneIds.has(paneId)),
    );
    const queryDetailsHiddenPaneIds = new Set(
      [...state.queryDetailsHiddenPaneIds].filter((paneId) => !removedPaneIds.has(paneId)),
    );
    return { detectedProcesses, queryDetailsHiddenPaneIds, processesLoaded: true };
  }),

  setAgentActivity: (activity) => set((state) => {
    const now = Date.now();
    const nextActivity: Record<string, StoredAgentActivity> = {};
    const processesByPaneId = new Map(
      state.detectedProcesses.map((process) => [process.pane_id, process]),
    );
    for (const item of activity) {
      const previous = state.agentActivity[item.pane_id];
      const changed = !previous
        || previous.working !== item.working
        || previous.asking !== item.asking
        || !previous.background !== !item.background
        || previous.alert !== item.alert;
      const process = processesByPaneId.get(item.pane_id);
      const initialActivity = item.working || item.asking || item.alert
        ? now
        : process?._last_activity ?? parsedTimestamp(process?.session_started_at);
      nextActivity[item.pane_id] = {
        ...item,
        last_activity: previous && changed
          ? now
          : previous?.last_activity ?? initialActivity,
      };
    }
    return {
      agentActivity: nextActivity,
      detectedProcesses: state.detectedProcesses.map((process) => {
        const item = nextActivity[process.pane_id];
        if (!item) {
          return {
            ...process,
            _agent_alert: undefined,
            _agent_state: state.questionPaneIds.has(process.pane_id) ? "asking" : undefined,
          };
        }
        return {
          ...process,
          _agent_alert: item.alert,
          _agent_state: item.alert ? "alert" : state.questionPaneIds.has(process.pane_id)
            ? "asking"
            : agentStateFor(item),
          _last_activity: Math.max(process._last_activity ?? 0, item.last_activity),
        };
      }),
    };
  }),

  setQuestionPanes: (paneIds) => set((state) => {
    const now = Date.now();
    const nextQuestionPaneIds = new Set(paneIds);
    return {
      questionPaneIds: nextQuestionPaneIds,
      detectedProcesses: state.detectedProcesses.map((process) => {
        const isAsking = nextQuestionPaneIds.has(process.pane_id);
        const wasAsking = state.questionPaneIds.has(process.pane_id);
        if (!isAsking && !wasAsking) return process;
        const activity = state.agentActivity[process.pane_id];
        return {
          ...process,
          _agent_state: activity?.alert ? "alert" : isAsking
            ? "asking"
            : activity
              ? agentStateFor(activity)
              : undefined,
          _last_activity: isAsking && !wasAsking
            ? now
            : process._last_activity,
        };
      }),
    };
  }),

  markProcessActivity: (paneId) => set((state) => {
    const now = Date.now();
    const currentActivity = state.agentActivity[paneId];
    const questionPaneIds = new Set(state.questionPaneIds);
    questionPaneIds.delete(paneId);
    return {
      questionPaneIds,
      agentActivity: currentActivity
        ? {
            ...state.agentActivity,
            [paneId]: {
              ...currentActivity,
              working: true,
              asking: false,
              background: false,
              alert: undefined,
              last_activity: now,
            },
          }
        : state.agentActivity,
      detectedProcesses: state.detectedProcesses.map((process) => (
        process.pane_id === paneId
          ? {
              ...process,
              _agent_state: currentActivity ? "working" : undefined,
              _agent_alert: undefined,
              _last_log_change: now,
              _last_user_message: now,
              _last_activity: now,
            }
          : process
      )),
    };
  }),

  upsertDetectedProcess: (process) =>
    set((state) => {
      stoppedPaneIgnoreUntil.delete(process.pane_id);
      return {
        detectedProcesses: state.detectedProcesses.some((item) => item.pane_id === process.pane_id)
          ? state.detectedProcesses.map((item) => item.pane_id === process.pane_id ? { ...item, ...process } : item)
          : [...state.detectedProcesses, process],
        processesLoaded: true,
      };
    }),

  removeDetectedProcess: (paneId) =>
    set((state) => {
      stoppedPaneIgnoreUntil.set(paneId, Date.now() + STOPPED_PANE_IGNORE_MS);
      return {
        detectedProcesses: state.detectedProcesses.filter((process) => process.pane_id !== paneId),
        queryDetailsHiddenPaneIds: new Set(
          [...state.queryDetailsHiddenPaneIds].filter((hiddenPaneId) => hiddenPaneId !== paneId),
        ),
        processesLoaded: true,
      };
    }),

  setQueryDetailsHidden: (paneId, hidden) =>
    set((state) => {
      const queryDetailsHiddenPaneIds = new Set(state.queryDetailsHiddenPaneIds);
      if (hidden) queryDetailsHiddenPaneIds.add(paneId);
      else queryDetailsHiddenPaneIds.delete(paneId);
      return { queryDetailsHiddenPaneIds };
    }),

  setProcessDisplayName: (paneId, displayName) =>
    set((state) => ({
      detectedProcesses: state.detectedProcesses.map((process) =>
        process.pane_id === paneId
          ? { ...process, display_name: displayName || undefined }
          : process,
      ),
    })),

  hydrateFromCache: (jobs, statuses, processes) =>
    set((state) => {
      if (state.loaded || state.processesLoaded) return state;
      return {
        jobs,
        statuses,
        detectedProcesses: processes.map((process) => {
          const startedAt = parsedTimestamp(process.session_started_at);
          return {
            ...process,
            _cached: true,
            _last_user_message: Math.max(process.last_user_message_at ?? 0, startedAt),
            _last_activity: startedAt,
          };
        }),
        cachedLoad: true,
      };
    }),

  setDesktopSettings: (enabledModels, defaultProvider, defaultModel) =>
    set({ enabledModels, defaultProvider, defaultModel: defaultModel ?? null }),
}));

export function useJob(nameOrSlug: string): RemoteJob | undefined {
  return useJobsStore((s) => s.jobs.find((j) => j.name === nameOrSlug || j.slug === nameOrSlug));
}

export function useJobStatus(nameOrSlug: string): JobStatus {
  // Statuses are keyed by slug; find the job to get its slug
  return useJobsStore((s) => {
    const job = s.jobs.find((j) => j.name === nameOrSlug || j.slug === nameOrSlug);
    return s.statuses[job?.slug ?? nameOrSlug] ?? IDLE_STATUS;
  });
}
