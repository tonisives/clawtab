import type { SavedJobGroup } from "../util/jobGroups"
import { agentSetupAlert } from "../util/alert"
import { useSyncExternalStore } from "react"
import type { AgentActivity, DetectedProcess } from "../types/process"
import type { RemoteJob, JobStatus } from "../types/job"
import { machineSecurity, signedCommand } from "./Security"

export type Machine = {
  connection_id?: string
  id: string
  name: string
  owned: boolean
  online: boolean
  platform: string
  architecture: string
  version: string
  capabilities: string[]
  last_seen: string | null
  rental?: { id: string; state: string; traffic_paused: boolean } | null
  hosted?: { id: string; state: string; delete_at: string | null } | null
}
export type MachineMessage = Record<string, any>
export type AgentModelPreferences = {
  enabled_models: Record<string, string[]>
  disabled_models?: Record<string, string[]>
  default_provider: string
  default_model?: string | null
}
export type MachineAppearance = { icon: "clawtab" | "desktop" | "laptop" | "server" | "terminal" | "chip"; color: string }
export type PreferencesApi = (method: string, path: string, body?: Record<string, unknown>) => Promise<Record<string, any>>
export type MachineState = {
  connected: boolean
  // The roster and snapshots are from an earlier connection until the relay sends a new roster.
  reconnecting: boolean
  machines: Machine[]
  selected: string | null
  filter: string | null
  connectionId: string | null
  snapshots: Record<string, Record<string, MachineMessage>>
  controllers: Record<string, string | null>
  controlEpochs: Record<string, number>
  terminalSizes: Record<string, { cols: number; rows: number }>
  error: string | null
  agentModels: AgentModelPreferences | null
  jobGroups: Record<string, SavedJobGroup>
  machineAppearance: Record<string, MachineAppearance>
}
export let newOperationId = () =>
  globalThis.crypto?.randomUUID?.() ??
  "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
    let r = Math.floor(Math.random() * 16)
    return (c === "x" ? r : (r & 3) | 8).toString(16)
  })
export let resourceKey = (machine: string, id: string) => `${machine}::${id}`
export let splitResource = (key: string) => {
  let at = key.indexOf("::")
  return at === 36 ? { machine: key.slice(0, at), id: key.slice(at + 2) } : null
}
export let resourceLabel = (key: string) => splitResource(key)?.id ?? key
let initialState = (): MachineState => ({
  connected: false,
  reconnecting: false,
  machines: [],
  selected: null,
  filter: null,
  connectionId: null,
  snapshots: {},
  controllers: {},
  controlEpochs: {},
  terminalSizes: {},
  error: null,
  agentModels: null,
  machineAppearance: {},
  jobGroups: {},
})
let state = initialState()
let activePreferencesApi: PreferencesApi | undefined
let preferencesGeneration = 0
let preferencesRevision = 0
let listeners = new Set<() => void>()
let events = new Set<(machine: string, message: MachineMessage) => void>()
let pending = new Map<
  string,
  {
    resolve: (value: MachineMessage) => void
    reject: (error: Error) => void
    timer: ReturnType<typeof setTimeout>
    machine?: string
    secure?: boolean
    relayAck?: "control_ack" | "sent"
    secureHost?: boolean
  }
>()
let socket: WebSocket | null = null
let transferSocket: WebSocket | null = null
let transferConnection: Promise<WebSocket> | null = null
let connectionUrl: (() => Promise<string>) | null = null
let stopConnection: (() => void) | null = null
let retryConnection: ((force?: boolean) => void) | null = null
export let retryMachines = () => retryConnection?.()
export let reconnectMachines = () => retryConnection?.(true)
export let machineErrorMessage = (error: unknown, fallback = "Machine request failed") =>
  error instanceof Error ? error.message : typeof error === "string" && error ? error : fallback
let update = (patch: Partial<MachineState>) => {
  if (Object.entries(patch).every(([key, value]) => Object.is(state[key as keyof MachineState], value))) return
  state = { ...state, ...patch }
  listeners.forEach((listener) => listener())
}
export let machineState = () => state
// Hosts resend snapshots that did not change. Reply ids and names differ per request.
let snapshotContent = ({ id: _id, type: _type, ...content }: MachineMessage) => JSON.stringify(content)
let sameSnapshot = (previous: MachineMessage | undefined, next: MachineMessage) =>
  !!previous && (previous.hash && next.hash ? previous.hash === next.hash : snapshotContent(previous) === snapshotContent(next))
// Hosts send new agents, the changed fields of known ones (null when a field is gone),
// and the hash of the list the update starts from.
let changedProcesses = (current: MachineMessage, changes: MachineMessage) => {
  let known = new Map<string, MachineMessage>(current.processes.map((process: MachineMessage) => [process.pane_id, process]))
  for (let fields of changes.processes)
    known.set(fields.pane_id, Object.fromEntries(Object.entries({ ...known.get(fields.pane_id), ...fields }).filter(([, value]) => value !== null)))
  return changes.pane_ids.map((pane: string) => known.get(pane))
}
// Messages arrive whole.
let changedMessages = (current: MachineMessage, changes: MachineMessage) => {
  let known = new Map<string, MachineMessage>([...current.records, ...changes.records].map((record) => [record.id, record]))
  return changes.ids.map((id: string) => known.get(id))
}
let listUpdates: Record<string, { list: string; field: string; refresh: string; apply: typeof changedProcesses }> = {
  detected_processes_changed: { list: "detected_processes", field: "processes", refresh: "refresh_processes", apply: changedProcesses },
  messages_updated: { list: "messages_changed", field: "records", refresh: "refresh_messages", apply: changedMessages },
}
// Returns null when this app holds another list.
let applyChanges = (current: MachineMessage | undefined, changes: MachineMessage): MachineMessage | null => {
  if (!current?.hash) return null
  if (current.hash === changes.hash) return current
  if (current.hash !== changes.base) return null
  let { field, apply } = listUpdates[changes.type]
  let items = apply(current, changes)
  return items.every(Boolean) ? { ...current, [field]: items, hash: changes.hash } : null
}
// One request in 3 seconds. Ask again afterwards if more updates did not match,
// because the next message can be minutes away.
let listRefreshes = new Map<string, { again: boolean }>()
let refreshList = (machine: string, type: string) => {
  let key = `${machine}:${type}`
  let sent = listRefreshes.get(key)
  if (sent) {
    sent.again = true
    return
  }
  let refresh = { again: false }
  listRefreshes.set(key, refresh)
  socket?.send(JSON.stringify({ type, machine_id: machine }))
  setTimeout(() => {
    listRefreshes.delete(key)
    if (refresh.again && socket?.readyState === WebSocket.OPEN) refreshList(machine, type)
  }, 3000)
}
export let subscribeMachines = (listener: () => void) => {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}
// A resumed or relaunched app keeps showing its last machines while it connects.
let RECONNECT_GRACE_MS = 10_000
let reconnectGrace: ReturnType<typeof setTimeout> | null = null
let lastRoster: Machine[] = []
let reconnectWaiters = new Set<() => void>()
let endReconnectGrace = () => {
  if (reconnectGrace) clearTimeout(reconnectGrace)
  reconnectGrace = null
  let waiters = [...reconnectWaiters]
  reconnectWaiters.clear()
  waiters.forEach((resolve) => resolve())
}
let startReconnectGrace = () => {
  if (reconnectGrace) return
  reconnectGrace = setTimeout(() => {
    if (state.reconnecting) update({
      machines: state.machines.map((machine) => ({ ...machine, online: false })),
      error: state.error ?? "Connection to the machine service was lost. Retrying…",
    })
    endReconnectGrace()
  }, RECONNECT_GRACE_MS)
}
// Resolves once the roster is current, or when the machine has to be treated as offline.
export let machineReady = () => state.reconnecting && reconnectGrace
  ? new Promise<void>((resolve) => { reconnectWaiters.add(resolve) })
  : Promise.resolve()

export type MachineCache = Pick<MachineState, "machines" | "snapshots" | "jobGroups" | "machineAppearance" | "agentModels">
let cachedSnapshots = ["jobs_changed", "detected_processes", "agent_activity", "pinned_items"]
export let machineCache = (): MachineCache => ({
  machines: state.machines,
  jobGroups: state.jobGroups,
  machineAppearance: state.machineAppearance,
  agentModels: state.agentModels,
  snapshots: Object.fromEntries(Object.entries(state.snapshots).map(([id, snapshot]) => [id, Object.fromEntries(
    cachedSnapshots.flatMap((kind) => !snapshot[kind] ? [] : [[kind, kind !== "detected_processes" ? snapshot[kind] : {
      ...snapshot[kind],
      // Terminal contents stay in memory only.
      processes: (snapshot[kind].processes ?? []).map((process: MachineMessage) => ({ ...process, log_lines: "" })),
    }]]),
  )])),
})
export let hydrateMachines = (cached: MachineCache) => {
  if (!retryConnection || state.machines.length || state.connectionId || !cached.machines?.length) return
  lastRoster = cached.machines
  startReconnectGrace()
  update({
    machines: cached.machines,
    snapshots: cached.snapshots ?? {},
    jobGroups: Object.keys(state.jobGroups).length ? state.jobGroups : cached.jobGroups ?? {},
    machineAppearance: Object.keys(state.machineAppearance).length ? state.machineAppearance : cached.machineAppearance ?? {},
    agentModels: state.agentModels ?? cached.agentModels ?? null,
    reconnecting: true,
  })
}
export let useMachines = () => useSyncExternalStore(subscribeMachines, machineState, machineState)
export let selectMachine = (selected: string | null) => update({ selected })
export let applyAccountPreferences = (preferences: Record<string, any>) => {
  let agentModels = preferences.agent_models ?? null
  let machineAppearance = preferences.machine_appearance ?? {}
  let jobGroups = preferences.job_groups ?? {}
  if (JSON.stringify([agentModels, machineAppearance, jobGroups]) === JSON.stringify([state.agentModels, state.machineAppearance, state.jobGroups])) return
  update({ agentModels, machineAppearance, jobGroups })
}
export let saveAccountPreferences = async (api: PreferencesApi, preferences: Record<string, unknown>) => {
  let generation = preferencesGeneration
  let revision = ++preferencesRevision
  let result = await api("POST", "/account/preferences", preferences)
  if (generation === preferencesGeneration && revision === preferencesRevision) {
    preferencesRevision++
    applyAccountPreferences(result)
  }
  return result
}
export let saveAgentModelPreferences = (agent_models: AgentModelPreferences) => {
  if (!activePreferencesApi) return Promise.reject(new Error("Sign in to manage models"))
  return saveAccountPreferences(activePreferencesApi, { agent_models })
}
export let filterMachine = (filter: string | null) => update({ filter })
export let clearMachineError = () => update({ error: null })
export let onMachineEvent = (listener: (machine: string, message: MachineMessage) => void) => {
  events.add(listener)
  return () => {
    events.delete(listener)
  }
}
export let executionFor = (machine: string, pane: string) =>
  state.snapshots[machine]?.detected_processes?.processes?.find(
    (p: MachineMessage) => p.pane_id === pane,
  )?.execution_id

export let machineRequest = async (
  machine: string,
  message: MachineMessage,
  timeout = 30_000,
): Promise<MachineMessage> => {
  if (
    !socket ||
    socket.readyState !== WebSocket.OPEN ||
    state.reconnecting ||
    !state.machines.some((m) => m.id === machine && m.online)
  )
    return Promise.reject(new Error("Machine is offline"))
  let connection = socket
  let secure = message.request?.action === "secure" || state.machines.some((m) => m.id === machine && m.capabilities?.includes("signed_commands_v1"))
  let managedPane = typeof message.pane_id === "string" && message.pane_id.startsWith("managed:") ? message.pane_id : state.snapshots[machine]?.jobs_changed?.statuses?.[message.name]?.pane_id
  let managed = typeof managedPane === "string" && managedPane.startsWith("managed:")
  let requestId = secure ? machineSecurity().randomId() : newOperationId()
  let payload: MachineMessage = { ...message, id: requestId }
  if (managed && message.type === "take_control") { payload.cols ??= 80; payload.rows ??= 24 }
  if (managed) { payload.holder = state.connectionId; payload.control_epoch = state.controlEpochs[resourceKey(machine, managedPane)] }
  if (typeof payload.pane_id === "string")
    payload.execution_id = executionFor(machine, payload.pane_id)
  if (["run_agent", "run_job", "create_job"].includes(payload.type))
    payload.operation_id ??= newOperationId()
  let operationId = payload.operation_id
  if (secure) payload = await signedCommand(machine, payload)
  if (socket !== connection || connection.readyState !== WebSocket.OPEN)
    throw new Error("Connection changed; reopen Move or check operation status")
  return new Promise((resolve, reject) => {
    let timer = setTimeout(() => {
      pending.delete(requestId)
      if (operationId) void recoverMachineOperation(machine, operationId).then(resolve, reject)
      else reject(new Error("Machine request timed out. Check the machine connection and try again."))
    }, timeout)
    // Lease replies and fire-and-forget forwarding receipts belong to the relay.
    // A "sent" receipt confirms forwarding, not execution on the host.
    let relayAck: "control_ack" | "sent" | undefined =
      managed ? undefined : ["take_control", "renew_control", "release_control"].includes(message.type) ? "control_ack" :
      ["pty_input", "pty_resize", "unsubscribe_pty", "unsubscribe_logs", "set_auto_yes_panes", "tmux_pane_key"].includes(message.type) ? "sent" : undefined
    pending.set(requestId, { resolve, reject, timer, machine, secure, relayAck, secureHost: message.type === "host_request" && message.request?.action === "secure" })
    connection.send(
      JSON.stringify({ version: 2, machine_id: machine, request_id: requestId, message: payload }),
    )
  })
}
export const AGENT_CAPACITY_MESSAGE = "Both agent slots are in use. Stop an agent to add another."
export const AGENT_CAPACITY_DOCS = "https://clawtab.cc/articles/relay-workspace-launch"
export let launchErrorMessage = (message: string) => message.includes("Both included workspace sessions are in use")
  ? AGENT_CAPACITY_MESSAGE
  : message

export let checkAgentCapacity = async (machine: string) => {
  if (!state.machines.some((item) => item.id === machine && item.hosted)) return
  // Ask admission directly: pending launches and sign-in terminals also use slots.
  let info = await machineHostRequest(machine, { action: "info" })
  let capacity = info.hosted
  if (typeof capacity?.usage?.sessions === "number" && typeof capacity?.limits?.sessions === "number"
    && capacity.usage.sessions >= capacity.limits.sessions) throw new Error(AGENT_CAPACITY_MESSAGE)
}

// Recover the acknowledgement from the journal without launching a second agent.
export let recoverMachineOperation = async (machine: string, operationId: string): Promise<MachineMessage> => {
  for (let attempt = 0; attempt < 6; attempt++) {
    let operation = await machineHostRequest(machine, { action: "operation", operation_id: operationId }, 10_000)
    if (operation.status === "completed") return operation.result
    if (operation.status === "failed" || operation.status === "interrupted")
      throw Object.assign(new Error(launchErrorMessage(operation.error ?? operation.result?.error ?? operation.result?.message ?? operation.message ?? "Agent launch failed. Try again.")), { status: operation.result?.status ?? operation.status })
    if (attempt < 5) await new Promise((resolve) => setTimeout(resolve, 5_000))
  }
  throw new Error("Could not confirm the agent launch. Reconnect to the machine and check its agents before starting another.")
}

export let secureHostRequest = async (machine: string, request: MachineMessage) => {
  let security = machineSecurity()
  let requestId = security.randomId()
  let envelope = await security.seal(machine, { machine_id: machine, request_id: requestId, request })
  let response = await machineHostRequest(machine, { action: "secure", envelope })
  if (!response?.secure) throw new Error("Machine did not return an encrypted response; Secure Move cannot continue")
  let value = await security.open(machine, response.secure)
  if (value.request_id !== requestId) throw new Error("Encrypted response belongs to another request")
  if (value.response?.error) throw new Error(value.response.error)
  return value.response.result as MachineMessage
}
export let machineHostRequest = async (
  machine: string,
  request: MachineMessage,
  timeout = 30_000,
) => {
  if (state.reconnecting) await machineReady()
  let response = request.action?.startsWith("transfer_") && !state.machines.some((item) => item.id === machine && item.capabilities?.includes("signed_commands_v1"))
    ? await transferRequest(machine, request, timeout)
    : await machineRequest(machine, { type: "host_request", request }, timeout)
  if (response.error) throw new Error(response.error)
  return response.result as MachineMessage
}
// Requests cut off by a reconnect are sent again with the next roster.
let reportError = (error: Error) => { if (!state.reconnecting) update({ error: error.message }) }
export let machineSend = (machine: string, message: MachineMessage) => {
  void machineRequest(machine, message).catch(reportError)
}
export let sendResource = (message: MachineMessage) => {
  if (message.type === "set_auto_yes_panes" || message.type === "merge_pinned_items") {
    let field = message.type === "set_auto_yes_panes" ? "pane_ids" : "items"
    for (let machine of state.machines.filter((item) => item.owned && item.online)) {
      let values = (message[field] as string[]).flatMap((value) => {
        let colon = field === "items" ? value.indexOf(":") : -1
        let prefix = colon >= 0 ? value.slice(0, colon + 1) : ""
        let resource = splitResource(value.slice(prefix.length))
        return resource?.machine === machine.id ? [prefix + resource.id] : []
      })
      machineSend(machine.id, { ...message, [field]: values })
    }
    return
  }
  let pinPrefix =
    message.type === "set_pinned_item"
      ? String(message.key).slice(0, String(message.key).indexOf(":") + 1)
      : ""
  let identities = [
    message.pane_id,
    message.name,
    message.run_id,
    message.question_id,
    pinPrefix ? String(message.key).slice(pinPrefix.length) : undefined,
  ]
    .filter((value): value is string => typeof value === "string")
    .map(splitResource)
    .filter((value) => value !== null)
  let machine = identities[0]?.machine ?? state.selected
  if (!machine || identities.some((resource) => resource.machine !== machine)) {
    let error = "Select a machine to continue"
    if (message.id)
      queueMicrotask(() =>
        events.forEach((listener) =>
          listener(machine ?? "", { type: "error", id: message.id, success: false, error }),
        ),
      )
    return
  }
  let payload = { ...message }
  for (let field of ["pane_id", "name", "run_id", "question_id"])
    if (typeof payload[field] === "string") payload[field] = resourceLabel(payload[field])
  if (pinPrefix)
    payload.key = pinPrefix + resourceLabel(String(payload.key).slice(pinPrefix.length))
  let originalId = message.id
  // Actions wait for a short reconnect. Subscriptions are replayed separately.
  let ready = state.reconnecting && originalId && message.type !== "subscribe_pty"
  let target = machine
  void (ready ? machineReady().then(() => machineRequest(target, payload)) : machineRequest(machine, payload))
    .then((reply) => {
      events.forEach((listener) =>
        listener(machine, { ...reply, ...(originalId ? { id: originalId } : {}) }),
      )
    })
    .catch((error) => {
      reportError(error)
      if (originalId)
        events.forEach((listener) =>
          listener(machine, {
            type: "error",
            id: originalId,
            success: false,
            message: error.message,
            error: error.message,
          }),
        )
    })
}

export let connectMachines = (getUrl: () => Promise<string>, preferencesApi?: PreferencesApi) => {
  stopConnection?.()
  activePreferencesApi = preferencesApi
  connectionUrl = getUrl
  let stopped = false
  let reconnect: ReturnType<typeof setTimeout> | undefined
  let backoff = 1000
  let connecting = false
  let attempt = 0
  let lastReceived = Date.now()
  let disconnectSocket: (() => void) | null = null
  let preferencesLoading = false
  let refreshPreferences = async () => {
    if (!preferencesApi || preferencesLoading || stopped) return
    preferencesLoading = true
    let revision = preferencesRevision
    try {
      let result = await preferencesApi("GET", "/account/preferences")
      if (!stopped && revision === preferencesRevision) {
        applyAccountPreferences(result)
        for (let machine of state.machines.filter((machine) => machine.hosted && machine.owned)) {
          if (stopped) return
          // Stable identity makes simultaneous clients initialize the same group.
          if (Object.values(state.jobGroups).some((group) => group.machine_id === machine.id && (group.id === machine.id || group.work_dir.replace(/\/+$/, "") === "/home/clawtab"))) continue
          await saveAccountPreferences(preferencesApi, { job_group: {
            id: machine.id, name: "Home", machine_id: machine.id, work_dir: "/home/clawtab",
          } })
        }
      }
    } catch { /* Preserve the last confirmed account settings during reconnection. */ }
    finally { preferencesLoading = false }
  }
  let connect = async () => {
    if (stopped || connecting) return
    connecting = true
    let current = ++attempt
    try {
      let url = await getUrl()
      if (stopped || current !== attempt) return
      let ws = new WebSocket(url.replace(/\/(?:v2\/)?ws\?/, "/v2/ws?") + "&managed_sessions=1&process_updates=1&message_updates=1")
      socket = ws
      lastReceived = Date.now()
      let watchdog = setTimeout(() => {
        if (socket === ws) disconnectSocket?.()
      }, 15_000)
      ws.onopen = () => {
        if (stopped || socket !== ws) return
        update({ connected: true, error: null })
        void refreshPreferences()
      }
      ws.onmessage = async (event) => {
        if (socket !== ws) return
        lastReceived = Date.now()
        let data: MachineMessage
        try {
          data = JSON.parse(event.data)
        } catch {
          return
        }
        let expected = data.request_id ? pending.get(data.request_id) : undefined
        if (expected?.machine && expected.machine !== data.machine_id) return
        let protectedReply = data.message?.type === "secure_response"
        if (protectedReply) {
          try {
            let value = await machineSecurity().open(data.machine_id, data.message.envelope)
            if (socket !== ws || value.request_id !== data.request_id || !pending.has(data.request_id)) return
            data.message = value.response
          } catch {
            let waiter = pending.get(data.request_id)
            if (waiter) { clearTimeout(waiter.timer); pending.delete(data.request_id); waiter.reject(new Error("Encrypted response authentication failed; verify the machine identity")) }
            return
          }
        }
        if (data.type === "machines") {
          data.machines = data.machines.map((machine: Machine) => machine.hosted ? { ...machine, name: "ClawTab" } : machine)
          clearTimeout(watchdog)
          backoff = 1000
          let machines = data.machines as Machine[]
          lastRoster = machines
          let known = new Map(
            state.reconnecting ? [] : state.machines.filter((m) => m.online).map((m) => [m.id, m.connection_id]),
          )
          update({
            reconnecting: false,
            selected: machines.some((m) => m.id === state.selected) ? state.selected : null,
            filter: machines.some((m) => m.id === state.filter) ? state.filter : null,
            machines,
            connectionId: data.connection_id,
            snapshots: Object.fromEntries(
              Object.entries(state.snapshots).filter(([id]) => machines.some((m) => m.id === id)),
            ),
          })
          endReconnectGrace()
          void refreshPreferences()
          for (let machine of machines.filter(
            (m) => m.online && (!known.has(m.id) || known.get(m.id) !== m.connection_id),
          )) {
            machineSend(machine.id, { type: "list_jobs" })
            machineSend(machine.id, { type: "detect_processes" })
            if (machine.owned) machineSend(machine.id, { type: "get_settings" })
          }
          return
        }
        if (data.type === "terminal_control") {
          update({
            terminalSizes: { ...state.terminalSizes, [resourceKey(data.machine_id, data.pane_id)]: { cols: data.cols, rows: data.rows } },
            controlEpochs: { ...state.controlEpochs, [resourceKey(data.machine_id, data.pane_id)]: data.control_epoch },
            controllers: {
              ...state.controllers,
              [resourceKey(data.machine_id, data.pane_id)]: data.controller,
            },
          })
          events.forEach((listener) => listener(data.machine_id, data))
          return
        }
        let request = data.request_id ? pending.get(data.request_id) : null
        if (request) {
          pending.delete(data.request_id)
          clearTimeout(request.timer)
          if (request.secure && !(request.relayAck && data.message?.type === request.relayAck) && !protectedReply && !(request.secureHost && data.message?.type === "host_response" && data.message?.result?.secure) && data.message?.type !== "error" && data.type !== "machine_error")
            request.reject(new Error("Machine returned an unauthenticated response"))
          else if (
            data.type === "machine_error" ||
            data.message?.error ||
            data.message?.success === false ||
            data.message?.type === "error"
          )
            request.reject(
              Object.assign(new Error(launchErrorMessage(
                data.message?.error ??
                  data.message?.message ??
                  (typeof data.message === "string" ? data.message : null) ??
                  "Machine request failed",
              )), { status: data.message?.status }),
            )
          else request.resolve(data.message)
        }
        if (data.type === "machine_error") {
          update({
            error: typeof data.message === "string" ? data.message : "Machine request failed",
          })
          return
        }
        if (data.type !== "machine_event") return
        let message = data.message as MachineMessage
        let listUpdate = listUpdates[message.type]
        if (listUpdate) {
          let full = applyChanges(state.snapshots[data.machine_id]?.[listUpdate.list], message)
          if (!full) {
            refreshList(data.machine_id, listUpdate.refresh)
            return
          }
          message = full
        }
        if (
          [
            "jobs_changed",
            "jobs_list",
            "detected_processes",
            "claude_questions",
            "messages_changed",
            "agent_activity",
            "settings_response",
            "auto_yes_panes",
            "pinned_items",
          ].includes(message.type)
        ) {
          let kind = message.type === "jobs_list" ? "jobs_changed" : message.type
          if (!sameSnapshot(state.snapshots[data.machine_id]?.[kind], message)) update({
            snapshots: {
              ...state.snapshots,
              [data.machine_id]: { ...state.snapshots[data.machine_id], [kind]: message },
            },
          })
        }
        if (message.type === "status_update") {
          let snapshots = state.snapshots[data.machine_id] ?? {}
          let jobs = snapshots.jobs_changed ?? { type: "jobs_changed", jobs: [], statuses: {} }
          update({
            snapshots: {
              ...state.snapshots,
              [data.machine_id]: {
                ...snapshots,
                jobs_changed: {
                  ...jobs,
                  statuses: { ...jobs.statuses, [message.name]: message.status },
                },
              },
            },
          })
        }
        events.forEach((listener) => listener(data.machine_id, message))
      }
      let disconnect = () => {
        clearTimeout(watchdog)
        if (socket !== ws) return
        socket = null
        disconnectSocket = null
        ws.onopen = null
        ws.onmessage = null
        ws.onclose = null
        ws.onerror = null
        ws.close()
        for (let request of pending.values()) {
          clearTimeout(request.timer)
          request.reject(new Error("Connection lost; operation outcome may be pending"))
        }
        pending.clear()
        let keepRoster = !stopped && state.machines.some((m) => m.online)
        if (keepRoster) startReconnectGrace()
        update({
          connected: false,
          reconnecting: state.machines.length > 0,
          error: keepRoster ? null : "Connection to the machine service was lost. Retrying…",
          controllers: {},
          controlEpochs: {},
          terminalSizes: {},
        })
        if (!stopped) {
          reconnect = setTimeout(connect, backoff)
          backoff = Math.min(backoff * 2, 30_000)
        }
      }
      disconnectSocket = disconnect
      ws.onclose = disconnect
      ws.onerror = disconnect
    } catch (error) {
      if (stopped || current !== attempt) return
      update({ connected: false, error: machineErrorMessage(error, "Cannot connect to the machine service") })
      if (!stopped) {
        reconnect = setTimeout(connect, backoff)
        backoff = Math.min(backoff * 2, 30_000)
      }
    } finally {
      if (current === attempt) connecting = false
    }
  }
  retryConnection = (force = false) => {
    if (stopped || (connecting && !force)) return
    // A request suspended with the app may never settle. Start over instead.
    attempt++
    connecting = false
    if (socket) {
      if (!force && socket.readyState === WebSocket.OPEN) return
      disconnectSocket?.()
    }
    clearTimeout(reconnect)
    backoff = 1000
    if (force && state.reconnecting) {
      // The previous grace period may have run out while the app was suspended.
      if (reconnectGrace) clearTimeout(reconnectGrace)
      reconnectGrace = null
      startReconnectGrace()
      update({ error: null, machines: lastRoster })
    } else update({ error: null })
    void connect()
  }
  void connect()
  let refresh = setInterval(() => {
    void refreshPreferences()
    if (socket && Date.now() - lastReceived > 30_000) {
      disconnectSocket?.()
      return
    }
    if (socket?.readyState === WebSocket.OPEN) {
      try {
        socket.send(JSON.stringify({ type: "refresh_machines" }))
      } catch {
        disconnectSocket?.()
        return
      }
    }
    for (let [key, controller] of Object.entries(state.controllers)) {
      let resource = splitResource(key)
      if (resource && controller === state.connectionId)
        machineSend(resource.machine, { type: "renew_control", pane_id: resource.id })
    }
  }, 10_000)
  stopConnection = () => {
    if (stopped) return
    stopped = true
    activePreferencesApi = undefined
    preferencesGeneration++
    preferencesRevision++
    retryConnection = null
    transferSocket?.close()
    transferSocket = null
    transferConnection = null
    clearInterval(refresh)
    clearTimeout(reconnect)
    for (let request of pending.values()) {
      clearTimeout(request.timer)
      request.reject(new Error("Disconnected"))
    }
    pending.clear()
    disconnectSocket?.()
    lastRoster = []
    update(initialState())
    endReconnectGrace()
  }
  return stopConnection
}

export let scopedMessage = (machine: string, message: MachineMessage): MachineMessage => {
  let key = (id: string) => resourceKey(machine, id)
  let out = { ...message }
  for (let field of ["pane_id", "question_id", "run_id", "matched_job"])
    if (typeof out[field] === "string") out[field] = key(out[field])
  if (["status_update", "log_chunk"].includes(out.type)) out.name = key(out.name)
  if (out.jobs)
    out.jobs = out.jobs.map((job: RemoteJob) => ({
      ...job,
      machine_id: machine,
      display_name: job.name,
      name: key(job.name),
      slug: key(job.slug),
    }))
  if (out.statuses)
    out.statuses = Object.fromEntries(
      Object.entries(out.statuses).map(([id, status]) => [
        key(id),
        scopedMessage(machine, status as MachineMessage),
      ]),
    )
  if (out.processes)
    out.processes = out.processes.map((p: DetectedProcess) => ({
      ...p,
      machine_id: machine,
      pane_id: key(p.pane_id),
      matched_job: p.matched_job ? key(p.matched_job) : p.matched_job,
    }))
  for (let field of ["activity", "questions"])
    if (out[field])
      out[field] = out[field].map((item: MachineMessage) => scopedMessage(machine, item))
  if (out.type === "pinned_items")
    out.items = out.items.map((item: string) => {
      let at = item.indexOf(":")
      return item.slice(0, at + 1) + key(item.slice(at + 1))
    })
  if (out.pane_ids) out.pane_ids = out.pane_ids.map(key)
  if (out.status && typeof out.status === "object") out.status = scopedMessage(machine, out.status)
  if (out.detail) out.detail = scopedMessage(machine, out.detail)
  if (out.run) out.run = scopedMessage(machine, out.run)
  if (out.runs)
    out.runs = out.runs.map((run: MachineMessage) => ({
      ...run,
      id: key(run.id),
      job_id: key(run.job_id),
    }))
  return out
}
export let machineJobs = (exclude?: string) => {
  let jobs: RemoteJob[] = []
  let statuses: Record<string, JobStatus> = {}
  for (let machine of state.machines) {
    if (machine.id === exclude || (state.filter && machine.id !== state.filter)) continue
    let snapshot = state.snapshots[machine.id]?.jobs_changed
    if (!snapshot) continue
    let scoped = scopedMessage(machine.id, snapshot)
    jobs.push(...scoped.jobs)
    Object.assign(statuses, scoped.statuses)
  }
  return { jobs, statuses }
}
export let machineProcesses = (exclude?: string): DetectedProcess[] =>
  state.machines
    .filter((m) => m.id !== exclude && (!state.filter || m.id === state.filter))
    .flatMap((m) => {
      let snapshot = state.snapshots[m.id];
      let activity = new Map<string, AgentActivity>((snapshot?.agent_activity?.activity ?? []).map((item: AgentActivity) => [item.pane_id, item]));
      let processes: DetectedProcess[] = snapshot?.detected_processes?.processes ?? [];
      return scopedMessage(m.id, { processes: processes.map((process) => {
        let item = activity.get(process.pane_id);
        let alert = item?.alert ?? agentSetupAlert(process);
        return { ...process, _agent_alert: alert, _agent_state: alert ? "alert" : item ? (item.asking ? "asking" : item.working ? "working" : item.background ? "background" : "finished") : undefined };
      }) }).processes;
    })

let transferRequest = async (
  machine: string,
  request: MachineMessage,
  timeout: number,
): Promise<MachineMessage> => {
  if (!connectionUrl) throw new Error("Connect to the relay first")
  if (!transferSocket || transferSocket.readyState !== WebSocket.OPEN) {
    transferConnection ??= connectionUrl()
      .then(
        (url) =>
          new Promise<WebSocket>((resolve, reject) => {
            let ws = new WebSocket(url.replace(/\/(?:v2\/)?ws\?/, "/v2/ws?") + "&channel=transfer")
            let timer = setTimeout(() => {
              ws.close()
              reject(new Error("Transfer connection timed out"))
            }, 15_000)
            ws.onopen = () => {
              clearTimeout(timer)
              transferSocket = ws
              resolve(ws)
            }
            ws.onerror = () => {
              clearTimeout(timer)
              ws.close()
              reject(new Error("Transfer connection failed"))
            }
            ws.onclose = () => {
              transferSocket = null
              transferConnection = null
            }
            ws.onmessage = (event) => {
              let value: MachineMessage
              try {
                value = JSON.parse(event.data)
              } catch {
                return
              }
              let waiter = pending.get(value.request_id)
              if (!waiter) return
              clearTimeout(waiter.timer)
              pending.delete(value.request_id)
              if (value.type === "machine_error" || value.message?.error)
                waiter.reject(new Error(value.message?.error ?? value.message))
              else waiter.resolve(value.message)
            }
          }),
      )
      .finally(() => {
        transferConnection = null
      })
    await transferConnection
  }
  let requestId = newOperationId()
  return new Promise((resolve, reject) => {
    let timer = setTimeout(() => {
      pending.delete(requestId)
      reject(new Error("Transfer request timed out; retry to resume"))
    }, timeout)
    pending.set(requestId, { resolve, reject, timer })
    transferSocket?.send(
      JSON.stringify({
        version: 2,
        machine_id: machine,
        request_id: requestId,
        message: { type: "host_request", id: requestId, request },
      }),
    )
  })
}
