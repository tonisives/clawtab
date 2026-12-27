import { AddMachineButton } from "../machines/Onboarding";
import { useCallback, useRef, useState } from "react";
import { ActivityIndicator, Platform, StyleSheet, Text, View } from "react-native";
import { spacing } from "../theme/spacing";
import type { AgentEffort, AgentModelOption, ProcessProvider } from "../types/process";
import { useMachines, selectMachine, machineHostRequest, machineRequest, checkAgentCapacity, AGENT_CAPACITY_MESSAGE, AGENT_CAPACITY_DOCS, type MachineMessage } from "../machines/client";
import { agentFolderOptions, defaultAgentFolder, resolveAgentFolder, type AgentFolderChoice } from "../util/agentFolder";
import { buildModelOptions, hostModelCatalog } from "../util/agentModels";
import { useModelCatalog } from "../hooks/useModelCatalog";
import { MachineTargetPicker } from "../machines/TargetPicker";
import { colors } from "../theme/colors";
import { AgentSelector } from "./AgentSelector";
import { AgentFolderChips, AgentFolderForm } from "./AgentFolderPicker";
import { AgentLaunchAlert } from "./AgentLaunchAlert";
import { ModelManager } from "../machines/Models";

export function GroupAgentRow({
  onRunAgent,
  modelOptions = [],
  provider,
  model,
  effort,
  workDir,
  localMachineId,
  targetMachineId,
  sourceMachineId,
  localHostRequest,
  folderChoice,
  mode = "plus",
}: {
  onRunAgent: (prompt: string, provider?: ProcessProvider, model?: string | null, effort?: AgentEffort | null, workDir?: string, requestedFolder?: string) => void | Promise<void>;
  provider?: ProcessProvider | null;
  model?: string | null;
  effort?: AgentEffort | null;
  modelOptions?: AgentModelOption[];
  workDir?: string;
  localMachineId?: string | null;
  targetMachineId?: string;
  sourceMachineId?: string;
  localHostRequest?: (request: MachineMessage) => Promise<MachineMessage>;
  /** Lets the menu pick the folder and keeps it for later launches. */
  folderChoice?: AgentFolderChoice;
  mode?: "plus" | "start";
}) {
  const sendingRef = useRef(false);
  useModelCatalog();
  let machines = useMachines();
  let [busy, setBusy] = useState(false);
  let [checking, setChecking] = useState(false);
  let [error, setError] = useState<string | null>(null);
  let hasLocal = localMachineId !== undefined;
  let target = targetMachineId ?? machines.selected ?? localMachineId ?? (hasLocal ? null : machines.machines.find((machine) => machine.online && machine.owned)?.id);
  let isLocal = hasLocal && (target == null || target === localMachineId);
  let machine = machines.machines.find((machine) => machine.id === target);
  let folder = (target && folderChoice?.current[target]) || defaultAgentFolder(workDir, sourceMachineId ?? localMachineId, target);
  let hostRequest = isLocal ? localHostRequest : target ? (request: MachineMessage) => machineHostRequest(target, request) : undefined;
  let folderOptions = target && folderChoice ? agentFolderOptions(
    folder,
    folderChoice.recent[target],
    machines.snapshots[target]?.detected_processes?.processes,
    Object.values(machines.jobGroups ?? {}).filter((group) => group.machine_id === target).map((group) => group.work_dir),
  ) : [];
  let saveFolder = async (path: string) => {
    if (!target || !folderChoice) return;
    if (!hostRequest) throw new Error("Could not check the folder on this machine.");
    let home = path.trim() === "~";
    let resolved = await resolveAgentFolder(path, hostRequest);
    folderChoice.onChange(target, home ? "~" : resolved);
  };
  let settings = target ? machines.snapshots[target]?.settings_response : undefined;
  let detected = hasLocal ? settings?.detected_models : hostModelCatalog(settings);
  let settingsOptions = settings
    ? buildModelOptions(["claude", "codex", "opencode", "antigravity", "hermes"], settings.enabled_models ?? {}, detected, settings.disabled_models)
    : [];
  let options = machines.agentModels
    ? buildModelOptions(["claude", "codex", "opencode", "antigravity", "hermes"], machines.agentModels.enabled_models, detected, machines.agentModels.disabled_models)
    : !hasLocal && settings ? settingsOptions : modelOptions.length ? modelOptions : settingsOptions;
  let refreshModels = async () => {
    setChecking(true);
    try {
      if (!isLocal && target) await checkAgentCapacity(target);
    } catch (error) {
      setError(error instanceof Error ? error.message : "Could not check agent capacity");
      return false;
    } finally {
      setChecking(false);
    }
    if (!hasLocal && target && machine?.owned && machine.online) {
      void machineRequest(target, { type: "get_settings" }).catch(() => {});
    }
  };
  let chooseTarget = (id: string | null) => {
    selectMachine(id);
    setError(null);
  };

  const launch = useCallback(async (nextProvider: ProcessProvider, modelId: string | null, nextEffort: AgentEffort | null) => {
    if (sendingRef.current) return;
    if (!isLocal && (!machine?.online || !machine.owned)) {
      setError("Choose an online machine.");
      return;
    }
    sendingRef.current = true;
    setBusy(true);
    setError(null);
    selectMachine(target ?? null);
    try {
      if (!hostRequest) throw new Error("Could not check the folder on this machine.");
      if (!isLocal && target) await checkAgentCapacity(target);
      let resolvedFolder = await resolveAgentFolder(folder, hostRequest);
      selectMachine(target ?? null);
      await onRunAgent("", nextProvider, modelId, nextEffort, resolvedFolder, folder);
    } catch (error) {
      setError(error instanceof Error ? error.message : "Could not start agent");
    } finally {
      sendingRef.current = false;
      setBusy(false);
    }
  }, [onRunAgent, target, isLocal, machine?.online, machine?.owned, localHostRequest, folder]);

  return (
    <View
      style={[styles.row, mode === "start" && styles.startRow]}
      {...(Platform.OS === "web" && workDir ? { dataSet: { agentWorkdir: workDir } } : {})}
    >
      <AgentSelector
        mode={mode}
        label={mode === "start" ? "+ Add agent" : undefined}
        fullWidth={mode === "start"}
        disabled={busy || checking}
        provider={provider}
        model={model}
        effort={effort}
        modelOptions={options}
        modelEditor={!hasLocal ? <ModelManager machineId={target ?? undefined} compact /> : undefined}
        onOpen={refreshModels}
        machinePicker={<View>
          {targetMachineId
          ? <View><Text style={styles.status}>{machine?.name ?? (isLocal ? "This desktop" : "Group machine")}{!isLocal && !machine?.online ? " · Offline" : ""}</Text><AddMachineButton /></View>
          : <MachineTargetPicker target={target ?? null} localMachineId={localMachineId} onSelect={chooseTarget} />}
        </View>}
        folder={target && folderChoice ? {
          picker: (edit) => <AgentFolderChips key={target} folder={folder} options={folderOptions} onSelect={(path) => folderChoice.onChange(target, path)} onOther={edit} />,
          editor: (done) => <AgentFolderForm folder={folder} options={folderOptions} onSave={saveFolder} onDone={done} />,
        } : undefined}
        includeShell
        onChange={(selection) => launch(selection.provider, selection.modelId, selection.effort)}
        nativeBottomInset={88}
      />
      {(busy || checking) && <View style={styles.launchStatus} accessibilityLiveRegion="polite">
        <ActivityIndicator size="small" color={colors.accent} />
        <Text style={styles.loadingText}>{checking ? "Checking availability…" : "Starting agent…"}</Text>
      </View>}
      {error && <AgentLaunchAlert message={error} docsUrl={error === AGENT_CAPACITY_MESSAGE ? AGENT_CAPACITY_DOCS : undefined} onClose={() => setError(null)} />}
    </View>
  );
}

const styles = StyleSheet.create({
  status: { color: colors.textSecondary, marginLeft: spacing.sm },
  row: {
    flexDirection: "row",
    paddingHorizontal: Platform.OS === "web" ? spacing.xs : spacing.md,
    paddingVertical: Platform.OS === "web" ? 2 : spacing.sm,
  },
  startRow: { width: "100%", flexDirection: "column", paddingHorizontal: 0, paddingVertical: 0, gap: spacing.sm },
  launchStatus: { flexDirection: "row", alignItems: "center", gap: spacing.sm, paddingHorizontal: spacing.sm },
  loadingText: { color: colors.textSecondary, fontSize: 13 },
});
