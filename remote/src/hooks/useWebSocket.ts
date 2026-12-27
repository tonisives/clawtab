import { useModelCatalog } from "@clawtab/shared";
import { clearMessageShellCache, deleteMessageShell } from "../lib/cacheMessageShell";
import { trackFunnel } from "../lib/funnel"
import { createAnswerTracker } from "../lib/activation"
import { trackConnectedHost } from "../lib/analytics"
import { useEffect, useCallback } from "react"
import { AppState, Platform } from "react-native"
import {
  connectMachines,
  reconnectMachines,
  machineState,
  subscribeMachines,
  onMachineEvent,
  scopedMessage,
  machineJobs,
  machineProcesses,
  sendResource,
  machineSend,
  splitResource,
  resourceKey,
  messagePending,
  resolveEnabledModels,
  hostModelCatalog,
  machineCache,
  type MachineMessage,
} from "@clawtab/shared"
import { getWsUrl, registerMachinePushToken, isInvalidRefreshError, machineApi } from "../api/client"
import { usePinsStore } from "../store/pins"
import { useAuthStore } from "../store/auth"
import { useJobsStore } from "../store/jobs"
import { useNotificationStore } from "../store/notifications"
import { useWsStore } from "../store/ws"
import { setWsSend } from "../lib/wsRuntime"
import { resolveRequest } from "../lib/useRequestMap"
import { dispatchLogChunk } from "./useLogs"
import { dispatchTransportLogChunk } from "../transport/wsTransport"
import {
  dispatchPtyOutput,
  dispatchPtyExit,
  replayActivePtySubscriptions,
  releaseActivePtySubscriptions,
} from "./usePty"
import { terminalCache } from "../lib/terminalCache"
import { cancelMachineCache, flushMachineCache, saveMachineCache } from "../lib/jobCache"
import { dispatchAgentActionProgress } from "../lib/agentActions"
import { useTerminalSettings } from "../store/terminalSettings"
import { getPushToken } from "../lib/notifications"
import type { ClientMessage } from "../types/messages"
import { loadMessageCache, resetMessages, useMessageStore } from "../store/messages"
import { flushMessageActions, loadMessageActions, resetMessageActions } from "../lib/messageActions"

let answers = createAnswerTracker(() => { void trackFunnel("agent_answer_sent") })
let sendTrackedResource = (message: ClientMessage) => {
  if (message.type === "answer_question") answers.sent(message.id)
  sendResource(message)
}
// Each part of the app state is rebuilt only when its source changed. Rebuilding all of it on
// every host message re-rendered the whole list and rewrote the saved messages.
let applied = new Map<string, unknown[]>()
let changed = (part: string, source: unknown[]) => {
  let previous = applied.get(part)
  if (previous?.length === source.length && source.every((value, index) => Object.is(value, previous[index]))) return false
  applied.set(part, source)
  return true
}
let resetAccountState = () => {
  applied.clear()
  answers = createAnswerTracker(() => { void trackFunnel("agent_answer_sent") })
  resetMessages()
  resetMessageActions()
  useNotificationStore.getState().reset()
  useJobsStore.setState(useJobsStore.getInitialState())
  useWsStore.getState().reset()
  terminalCache.clear(); clearMessageShellCache()
  setWsSend(null)
}

let synchronize = () => {
  let state = machineState()
  let selected = state.machines.find((m) => m.id === state.selected)
    ?? state.machines.find((m) => m.online && m.owned)
    ?? state.machines.find((m) => m.online)
  useWsStore.setState({
    connected: state.connected,
    desktopOnline: selected?.online ?? false,
    desktopDeviceId: selected?.id ?? null,
    desktopDeviceName: selected?.name ?? null,
  })
  let jobs = useJobsStore.getState()
  const onlineMachines = state.machines.filter(machine => machine.online && (!state.filter || machine.id === state.filter));
  const current = state.connected && !state.reconnecting && !!state.connectionId
  const jobsReady = current && onlineMachines.every(machine => state.snapshots[machine.id]?.jobs_changed);
  const processesReady = current && onlineMachines.every(machine => state.snapshots[machine.id]?.detected_processes);
  let hosts = Object.entries(state.snapshots).filter(
    ([id]) => !state.filter || state.filter === id,
  )
  let source = (...kinds: string[]) => [
    state.connectionId, state.filter, ...hosts.flatMap(([id, snapshot]) => [id, ...kinds.map((kind) => snapshot[kind])]),
  ]
  // Roster and preferences arrive before the host snapshots. Keep the saved
  // selection until its machine has actually reported its jobs and agents.
  if (state.reconnecting && !jobs.jobs.length && !jobs.detectedProcesses.length) {
    let snapshot = machineJobs()
    jobs.hydrateFromCache(snapshot.jobs, snapshot.statuses, machineProcesses())
  }
  if (jobsReady && changed("jobs", [...state.machines.map((machine) => machine.id), ...source("jobs_changed")])) {
    let snapshot = machineJobs()
    jobs.setJobs(snapshot.jobs, snapshot.statuses)
  }
  // The roster refresh every 10 seconds also drops stopped or failed launches and restores unanswered questions.
  if (processesReady && changed("processes", [state.machines, ...source("detected_processes")]))
    jobs.setDetectedProcesses(machineProcesses())
  useJobsStore.setState({ loaded: jobsReady, processesLoaded: processesReady })
  if (changed("autoYes", source("auto_yes_panes")))
    useNotificationStore
      .getState()
      .setAutoYesPanes(
        hosts.flatMap(
          ([id, snapshot]) => scopedMessage(id, snapshot.auto_yes_panes ?? { pane_ids: [] }).pane_ids,
        ),
      )
  let messageHosts = hosts.filter(([, snapshot]) => snapshot.messages_changed)
  if (hosts.length && changed("messages", source("messages_changed")))
    useMessageStore.getState().setRecords(messageHosts.flatMap(([machine, snapshot]) => (snapshot.messages_changed.records ?? []).map((record: any) => ({
      ...record, machine_id: machine, request: { ...record.request, source: {
        ...record.request.source,
        pane_id: record.request.source.pane_id ? resourceKey(machine, record.request.source.pane_id) : undefined,
        job_id: record.request.source.job_id ? resourceKey(machine, record.request.source.job_id) : undefined,
      } },
    }))))
  if (changed("questions", [state.machines, ...source("claude_questions", "messages_changed", "auto_yes_panes")])) {
    const resolved = new Set(messageHosts.flatMap(([machine, snapshot]) => (snapshot.messages_changed.records ?? [])
      .filter((record: any) => record.request.data?.question_id && !messagePending(record))
      .map((record: any) => resourceKey(machine, record.request.data.question_id))))
    let questions = hosts.flatMap(
      ([id, snapshot]) => scopedMessage(id, snapshot.claude_questions ?? { questions: [] }).questions,
    ).filter((question: MachineMessage) => !resolved.has(question.question_id))
    jobs.setQuestionPanes(questions.map((q: MachineMessage) => q.pane_id))
    useNotificationStore.getState().setQuestions(questions)
  }
  if (changed("activity", source("agent_activity")))
    jobs.setAgentActivity(
      hosts.flatMap(
        ([id, snapshot]) => scopedMessage(id, snapshot.agent_activity ?? { activity: [] }).activity,
      ),
    )
  if (changed("pins", source("pinned_items")))
    usePinsStore
      .getState()
      .applySharedSnapshot(
        hosts.flatMap(
          ([id, snapshot]) =>
            scopedMessage(id, snapshot.pinned_items ?? { type: "pinned_items", items: [] }).items,
        ),
      )
  let hostSettings = state.selected ? state.snapshots[state.selected]?.settings_response : null
  let settings = state.agentModels ?? hostSettings
  if (changed("settings", [state.agentModels, hostSettings]))
    jobs.setDesktopSettings(
      resolveEnabledModels(settings?.enabled_models ?? {}, hostModelCatalog(hostSettings), settings?.disabled_models),
      settings?.default_provider ?? "codex",
      settings?.default_model,
    )
}
export let useWebSocket = () => {
  let modelCatalog = useModelCatalog()
  let authenticated = useAuthStore((s) => s.isAuthenticated)
  let userId = useAuthStore((s) => s.userId)
  useEffect(() => {
    if (!authenticated || !modelCatalog) return
    applied.delete("settings")
    synchronize()
  }, [modelCatalog, authenticated])
  useEffect(() => {
    if (!authenticated) {
      resetAccountState()
      return
    }
    let active = true
    if (userId) {
      void loadMessageCache(userId)
      void loadMessageActions(userId).then(() => { if (active) return flushMessageActions() }).catch(() => {})
    }
    void useTerminalSettings.getState().hydrate()
    setWsSend(sendTrackedResource)
    let wasConnected = false
    let hostConnections = new Map<string, string | undefined>()
    let executions = new Map<string, string | undefined>()
    let unsubscribe = subscribeMachines(() => {
      let nextExecutions = new Map(
        machineProcesses().map((process) => [process.pane_id, process.execution_id]),
      )
      for (let [pane, execution] of executions)
        if (nextExecutions.get(pane) !== execution) { terminalCache.delete(pane); deleteMessageShell(pane); }
      executions = nextExecutions
      let live = machineState().connected && !machineState().reconnecting
      let connected = live && machineState().machines.some((m) => m.online)
      if (live && machineState().machines.some((machine) => machine.owned && machine.online)) { trackConnectedHost(); void trackFunnel("host_connected") }
      let nextHosts = new Map(
        machineState()
          .machines.filter((machine) => machine.online)
          .map((machine) => [machine.id, machine.connection_id]),
      )
      let hostReconnected = [...nextHosts].some(
        ([id, generation]) => !hostConnections.has(id) || hostConnections.get(id) !== generation,
      )
      let replay = connected && (!wasConnected || hostReconnected)
      if (replay) void flushMessageActions().catch(() => {})
      // Sending a subscription can synchronously publish a routing error. Record
      // this generation first so that notification cannot replay it recursively.
      hostConnections = nextHosts
      wasConnected = connected
      synchronize()
      if (userId && live && useJobsStore.getState().loaded && useJobsStore.getState().processesLoaded) saveMachineCache(userId, machineCache)
      if (replay) replayActivePtySubscriptions()
    })
    let unlisten = onMachineEvent((machine, raw) => {
      if (raw.id) answers.acknowledged(raw.id, raw.success === true)
      let message = scopedMessage(machine, raw)
      if (raw.id) resolveRequest(raw.id, message.type === "run_history" ? message.runs : message)
      switch (message.type) {
        case "pty_output":
          dispatchPtyOutput(message.pane_id, message.data)
          break
        case "pty_exit":
          dispatchPtyExit(message.pane_id)
          break
        case "log_chunk":
          dispatchLogChunk(message.name, message.content)
          dispatchTransportLogChunk(message.name, message.content)
          break
        case "status_update":
          useJobsStore.getState().updateStatus(message.name, message.status)
          break
        case "agent_action_progress":
          dispatchAgentActionProgress(message.run)
          break
      }
    })
    let stop = connectMachines(async () => {
      try {
        return await getWsUrl()
      } catch (error) {
        if (active && isInvalidRefreshError(error)) await useAuthStore.getState().logout()
        throw error
      }
    }, machineApi)
    void getPushToken()
      .then((token) =>
        active && token
          ? registerMachinePushToken(token, Platform.OS === "ios" ? "ios" : "android")
          : undefined,
      )
      .catch(() => {})
    let wasBackgrounded = AppState.currentState === "background"
    let appState = AppState.addEventListener("change", (next) => {
      if (next === "active") {
        // Permission dialogs only make iOS inactive. Recover the connection
        // after actual backgrounding, without resetting the list for a dialog.
        if (!wasBackgrounded) return
        let reconnect = !machineState().connected || (Platform.OS !== "web" && wasBackgrounded)
        wasBackgrounded = false
        if (reconnect) reconnectMachines()
        else replayActivePtySubscriptions("resume")
        return
      }
      if (next !== "background") return
      wasBackgrounded = true
      flushMachineCache()
      releaseActivePtySubscriptions()
      let state = machineState()
      for (let [key, controller] of Object.entries(state.controllers)) {
        let resource = splitResource(key)
        if (resource && controller === state.connectionId)
          machineSend(resource.machine, { type: "release_control", pane_id: resource.id })
      }
    })
    return () => {
      active = false
      cancelMachineCache()
      appState.remove()
      unlisten()
      unsubscribe()
      stop()
      resetAccountState()
    }
  }, [authenticated, userId])
  let send = useCallback((message: ClientMessage) => sendTrackedResource(message), [])
  return { send }
}
import "../lib/machineSecurity"
