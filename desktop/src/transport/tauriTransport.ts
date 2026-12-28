import { withMachines } from "../machines/transport";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Transport } from "@clawtab/shared";
import type { RemoteJob, JobStatus, RunRecord, RunDetail } from "@clawtab/shared";
import type { AgentActivity, AgentEffort, DetectedProcess, ProcessAgentState, ProcessProvider, ShellPane } from "@clawtab/shared";

function createLocalTauriTransport(): Transport {
  return {
    async listJobs() {
      const jobs = await invoke<RemoteJob[]>("get_jobs");
      const statuses = await invoke<Record<string, JobStatus>>("get_job_statuses");
      return { jobs, statuses };
    },

    async getStatuses() {
      return invoke<Record<string, JobStatus>>("get_job_statuses");
    },

    async getCachedJobs() {
      return invoke<{ jobs: RemoteJob[]; statuses: Record<string, JobStatus> } | null>("get_cached_jobs_snapshot");
    },

    async cacheJobs(jobs, statuses) {
      await invoke("save_cached_jobs_snapshot", { jobs, statuses });
    },

    async runJob(name: string, params?: Record<string, string>) {
      return await invoke<{ pane_id: string; tmux_session: string } | null>("run_job_now", { name, params });
    },

    async stopJob(name: string) {
      await invoke("stop_job", { name });
    },

    async pauseJob(name: string) {
      await invoke("pause_job", { name });
    },

    async resumeJob(name: string) {
      await invoke("resume_job", { name });
    },

    async toggleJob(name: string) {
      await invoke("toggle_job", { name });
    },

    async deleteJob(name: string) {
      await invoke("delete_job", { name });
    },

    async getRunHistory(name: string) {
      return invoke<RunRecord[]>("get_job_runs", { jobId: name });
    },

    async getRunDetail(runId: string) {
      // Desktop runs have stdout/stderr inline in RunRecord
      // But we can still try to fetch from the run detail if available
      try {
        return await invoke<RunDetail>("get_run_detail", { runId });
      } catch {
        return null;
      }
    },

    async tailRunLog(runId: string, offset: number) {
      return invoke<{ content: string; offset: number }>("tail_run_log", { runId, offset });
    },

    async detectProcesses() {
      const [processes, activity] = await Promise.all([
        invoke<DetectedProcess[]>("detect_processes"),
        invoke<AgentActivity[]>("get_agent_activity").catch(() => []),
      ]);
      const byPane = new Map(activity.map((item) => [item.pane_id, item]));
      return processes.map((process) => {
        const item = byPane.get(process.pane_id);
        return { ...process, _agent_alert: item?.alert, _agent_state: item ? (item.alert ? "alert" : item.asking ? "asking" : item.working ? "working" : item.background ? "background" : "finished") as ProcessAgentState : undefined };
      });
    },

    async sendInput(name: string, text: string, freetext?: string) {
      await invoke("send_job_input", { name, text, freetext: freetext ?? null });
    },

    subscribeLogs(name: string, onChunk: (content: string) => void) {
      let active = true;
      let lastContent = "";

      const poll = async () => {
        try {
          const result = await invoke<string>("get_running_job_logs", { name });
          if (active && result !== lastContent) {
            lastContent = result;
            // Send full snapshot as replacement (prefix with \x00 to signal replace)
            onChunk("\x00" + result);
          }
        } catch {
          // Job may have stopped
        }
      };

      poll();
      const interval = setInterval(poll, 3000);

      // Also listen for tauri events for faster updates
      const unlistenPromise = listen<{ name: string; content: string }>("log-chunk", (event) => {
        if (active && event.payload.name === name) {
          // Trigger an immediate poll to get the full consistent state
          poll();
        }
      });

      return () => {
        active = false;
        clearInterval(interval);
        unlistenPromise.then((fn) => fn());
      };
    },

    async runAgent(prompt: string, workDir?: string, provider?: ProcessProvider, model?: string, effort?: AgentEffort) {
      return await invoke<{ pane_id: string; tmux_session: string } | null>("run_agent", { prompt, workDir, provider, model, effort });
    },

    async listAgentProviders() {
      return await invoke<ProcessProvider[]>("detect_agent_providers");
    },

    async focusJobWindow(name: string) {
      await invoke("focus_job_window", { name });
    },

    async saveJob(job: RemoteJob) {
      await invoke("save_job", { job });
    },

    async restartJob(name: string, params?: Record<string, string>) {
      await invoke("restart_job", { name, params });
    },

    async sigintJob(name: string) {
      await invoke("sigint_job", { name });
    },

    async getExistingPaneInfo(paneId: string) {
      const info = await invoke<{ pane_id: string; cwd: string; tmux_session: string; window_name: string; pane_title?: string | null; matched_group?: string | null } | null>("get_existing_pane_info", { paneId });
      if (!info) return null;
      const shell: ShellPane = {
        pane_id: info.pane_id,
        cwd: info.cwd,
        tmux_session: info.tmux_session,
        window_name: info.window_name,
        pane_title: info.pane_title ?? null,
        matched_group: info.matched_group ?? null,
      };
      return shell;
    },
  };
}

export let createTauriTransport = () => withMachines(createLocalTauriTransport());
