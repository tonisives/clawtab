import { WorkspaceBreadcrumbs } from "../../../src/components/WorkspaceBreadcrumbs";
import { useModelCatalog } from "@clawtab/shared";
import { useOpenRelay } from "../../../src/hooks/useOpenRelay"
import type { ComponentRef } from "react";
import { DemoAgentPane, type DemoSelection } from "../../../src/components/DemoAgentPane"
import { DemoOverview } from "../../../src/components/DemoOverview"
import { ConnectionLoadingView } from "../../../src/components/ConnectionLoadingView"
import { jobListState } from "../../../src/lib/jobListState"
import { useAuthStore } from "../../../src/store/auth"
import { DemoJobList } from "../../../src/components/DemoJobList"
import { machineOnboardingChrome, machineOnboardingContent, machineManagementContent } from "../../../src/components/MachineSetup";
import { useMachines, useHiddenGroups, reconnectMachines, machineHostRequest, machineRequest, machineState, scopedMessage, matchesSavedGroup, savedGroupKey, newOperationId, saveAccountPreferences } from "@clawtab/shared";
import { machineApi } from "../../../src/api/client";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react"
import { useMessageStore } from "../../../src/store/messages"
import {
  View,
  Text,
  StyleSheet,
  Platform,
  Animated,
  Modal,
  Pressable,
  TextInput,
  KeyboardAvoidingView,
  Image,
  Linking,
  useWindowDimensions,
} from "react-native"
import { ReservedRegionsProvider, useReservedRegions, useReservedRegionsReady } from "react-native-reserved-regions"
import { workspaceLayout } from "../../../src/lib/workspaceLayout"
import { useLocalSearchParams, useRouter } from "expo-router"
import { useIsFocused } from "expo-router/react-navigation"
import type { NavigationState } from "@react-navigation/native"
import { useWebBackStack } from "../../../src/hooks/useWebBackStack"
import type { NotificationDetailTarget } from "../../../src/components/notificationTypes"
import { Ionicons } from "@expo/vector-icons"
import { GlassView, isGlassEffectAPIAvailable } from "expo-glass-effect"
import { useSafeAreaInsets } from "react-native-safe-area-context"
import { DndContext, DragOverlay } from "@dnd-kit/core"
import AsyncStorage from "@react-native-async-storage/async-storage"
import { useJobsStore } from "../../../src/store/jobs"
import { useWsStore } from "../../../src/store/ws"
import { useJobFilterStore } from "../../../src/store/jobFilter"
import { usePinsStore } from "../../../src/store/pins"
import SettingsScreen from "../(settings)/settings"
import { JobDetailPane } from "../../../src/components/JobDetailPane"
import { ProcessDetailPane } from "../../../src/components/ProcessDetailPane"
import {
  type SidebarSection as LiquidSidebarSection,
} from "../../../src/components/LiquidSectionSwitcher"
import {
  IpadBottomBar,
  type IpadBarSection,
  type IpadNavigationItem,
} from "../../../src/components/IpadBottomBar"
import { NotificationsPanel } from "../../../src/components/NotificationsPanel"
import {
  JobListView,
  GroupAgentRow,
  SplitDetailArea,
  DropZoneOverlay,
  JobCard,
  RunningJobCard,
  ProcessCard,
  useSplitTree,
} from "@clawtab/shared"
import type { PaneContent, SplitDragData } from "@clawtab/shared"
import {
  DraggableJobCard,
  DraggableProcessCard,
  type DragData,
} from "../../../src/components/DraggableCards"
import { getWsSend, nextId } from "../../../src/lib/wsRuntime"
import { registerRequest } from "../../../src/lib/useRequestMap"
import { useResponsive } from "../../../src/hooks/useResponsive"
import { useLandscapeShellStore } from "../../../src/store/landscapeShell"
import { NotificationsMenuButton } from "../../../src/components/NotificationsMenuButton"
import { colors } from "@clawtab/shared"
import { spacing } from "@clawtab/shared"
import type { AgentEffort, RemoteJob, JobListMode, JobSortMode, JobStatus, AgentModelOption, LatestSortMode } from "@clawtab/shared"
import type { DetectedProcess, ProcessProvider } from "@clawtab/shared"
import { buildModelOptions } from "../../../src/lib/agentModels"

type GroupTabView = Record<string, "tabs" | "jobs">
type GroupLatestSortMode = Record<string, LatestSortMode>
type SidebarSection = LiquidSidebarSection | "notifications"

type SplitNavigationEntry = {
  section: SidebarSection
  selectedJob: string | null
  selectedProcess: string | null
  content: PaneContent | null
  demoSelection: DemoSelection | null
  settingsState: NavigationState | undefined
  notificationDetail: NotificationDetailTarget | null
}

function settingsPath(state: NavigationState | undefined): unknown {
  if (!state) return [["home", undefined, null]]
  return state.routes.slice(0, state.index + 1).map((route) => [route.name, route.params, route.state ? settingsPath(route.state as NavigationState) : null])
}

const COLLAPSED_GROUPS_STORAGE_KEY = "remote_collapsed_groups"
const GROUP_TAB_VIEW_STORAGE_KEY = "remote_group_tab_view"
const LIST_MODE_STORAGE_KEY = "remote_job_list_mode"

function isProcessProvider(value: string | undefined): value is ProcessProvider {
  return (
    value === "claude" ||
    value === "codex" ||
    value === "opencode" ||
    value === "antigravity" || value === "hermes" ||
    value === "shell"
  )
}

// Capture URL params before expo-router rewrites them on init
const _initParams = Platform.OS === "web" ? new URLSearchParams(window.location.search) : null

/** Read initial selection: URL param (works for pasted URLs) or sessionStorage (survives refresh) */
function readSelection(key: "job" | "process"): string | null {
  if (Platform.OS !== "web") return null
  return _initParams?.get(key) ?? sessionStorage.getItem(`sel_${key}`)
}

/** Persist selection to sessionStorage and sync URL ?params */
function setSelection(key: "job" | "process", value: string | null) {
  if (Platform.OS !== "web") return
  const other = key === "job" ? "process" : "job"
  if (value) sessionStorage.setItem(`sel_${key}`, value)
  else sessionStorage.removeItem(`sel_${key}`)
  sessionStorage.removeItem(`sel_${other}`)
  syncUrlParams()
}

function syncUrlParams() {
  const job = sessionStorage.getItem("sel_job")
  const process = sessionStorage.getItem("sel_process")
  const url = new URL(window.location.href)
  if (job) url.searchParams.set("job", job)
  else url.searchParams.delete("job")
  if (process) url.searchParams.set("process", process)
  else url.searchParams.delete("process")
  window.history.replaceState(window.history.state, "", url.toString())
}

function persistSelection(job: string | null, process: string | null) {
  if (Platform.OS !== "web") return
  if (job) sessionStorage.setItem("sel_job", job)
  else sessionStorage.removeItem("sel_job")
  if (process) sessionStorage.setItem("sel_process", process)
  else sessionStorage.removeItem("sel_process")
}

function jobRoute(job: RemoteJob) {
  return {
    pathname: "/job/[name]",
    params: {
      name: job.slug,
    },
  } as const
}

function jobIdRoute(jobId: string) {
  return {
    pathname: "/job/[name]",
    params: { name: jobId },
  } as const
}

function processRoute(paneId: string) {
  return {
    pathname: "/process/[pane_id]",
    params: { pane_id: paneId.replace(/%/g, "_pct_") },
  } as const
}

function focusedPaneContent(tree: import("@clawtab/shared").SplitNode | null, leafId: string | null): PaneContent | null {
  if (!tree) return null
  if (tree.type === "leaf") return !leafId || tree.id === leafId ? tree.content : null
  return focusedPaneContent(tree.first, leafId) ?? focusedPaneContent(tree.second, leafId)
}

function parseStringSet(raw: string | null): Set<string> {
  if (!raw) return new Set()
  try {
    const parsed = JSON.parse(raw)
    if (!Array.isArray(parsed)) return new Set()
    return new Set(parsed.filter((group): group is string => typeof group === "string"))
  } catch {
    return new Set()
  }
}

function readWebStringSet(key: string): Set<string> {
  if (Platform.OS !== "web" || typeof localStorage === "undefined") return new Set()
  return parseStringSet(localStorage.getItem(key))
}

function saveStringSet(key: string, value: Set<string>) {
  const serialized = JSON.stringify([...value].sort())
  if (Platform.OS === "web" && typeof localStorage !== "undefined") {
    localStorage.setItem(key, serialized)
    return
  }
  AsyncStorage.setItem(key, serialized).catch(() => {})
}

function readGroupTabView(): GroupTabView {
  if (Platform.OS !== "web" || typeof localStorage === "undefined") return {}
  const raw = localStorage.getItem(GROUP_TAB_VIEW_STORAGE_KEY)
  if (!raw) return {}
  try {
    const parsed = JSON.parse(raw)
    if (!parsed || typeof parsed !== "object") return {}
    const next: GroupTabView = {}
    for (const [group, view] of Object.entries(parsed)) {
      if (view === "tabs" || view === "jobs") next[group] = view
    }
    return next
  } catch {
    return {}
  }
}

function saveGroupTabView(value: GroupTabView) {
  if (Platform.OS !== "web" || typeof localStorage === "undefined") return
  localStorage.setItem(GROUP_TAB_VIEW_STORAGE_KEY, JSON.stringify(value))
}

function readListMode(): JobListMode {
  if (Platform.OS !== "web" || typeof localStorage === "undefined") return "tabs"
  const value = localStorage.getItem(LIST_MODE_STORAGE_KEY)
  return value === "tabs" || value === "latest" || value === "jobs" ? value : "tabs"
}

function saveListMode(value: JobListMode) {
  if (Platform.OS === "web" && typeof localStorage !== "undefined") {
    localStorage.setItem(LIST_MODE_STORAGE_KEY, value)
    return
  }
  AsyncStorage.setItem(LIST_MODE_STORAGE_KEY, value).catch(() => {})
}

export default function JobsScreen() {
  const provider = useRef<ComponentRef<typeof View>>(null)
  const [bounds, setBounds] = useState({ x: 0, y: 0, width: 0, height: 0 })
  const windowSize = useWindowDimensions()
  const insets = useSafeAreaInsets()
  const measure = useCallback(() => {
    provider.current?.measureInWindow((x, y, width, height) => {
      setBounds((previous) => previous.x === x && previous.y === y && previous.width === width && previous.height === height ? previous : { x, y, width, height })
    })
  }, [])
  useEffect(() => {
    const frame = requestAnimationFrame(measure)
    return () => cancelAnimationFrame(frame)
  }, [measure, windowSize.width, windowSize.height, insets.left, insets.right, insets.bottom])
  return <ReservedRegionsProvider ref={provider} style={{ flex: 1 }} onLayout={measure}>
    <JobsWorkspace bounds={bounds} />
  </ReservedRegionsProvider>
}

function JobsWorkspace({ bounds }: { bounds: { x: number; y: number; width: number; height: number } }) {
  useModelCatalog();
  const realJobs = useJobsStore((s) => s.jobs)
  const realStatuses = useJobsStore((s) => s.statuses)
  const detectedProcesses = useJobsStore((s) => s.detectedProcesses)
  const loaded = useJobsStore((s) => s.loaded)
  const enabledModels = useJobsStore((s) => s.enabledModels)
  const defaultProvider = useJobsStore((s) => s.defaultProvider)
  const defaultModel = useJobsStore((s) => s.defaultModel)
  const authenticated = useAuthStore((s) => s.isAuthenticated)
  const authLoading = useAuthStore((s) => s.loading)
  const connected = useWsStore((s) => s.connected)
  const desktopOnline = useWsStore((s) => s.desktopOnline)
  let machines = useMachines()
  let machineOnline = machines.machines.some((machine) => machine.online)
  let canRunAgents = machines.machines.some((machine) => machine.online && machine.owned)
  let hostOnline = desktopOnline || machineOnline
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(() =>
    readWebStringSet(COLLAPSED_GROUPS_STORAGE_KEY),
  )
  let { hiddenGroups, hideGroup, unhideGroup } = useHiddenGroups(machineApi)
  const [sortMode, setSortMode] = useState<JobSortMode>("name")
  const [groupLatestSortMode, setGroupLatestSortMode] = useState<GroupLatestSortMode>({})
  const [listMode, setListMode] = useState<JobListMode>(() => readListMode())
  const [groupTabView, setGroupTabView] = useState<GroupTabView>(() => readGroupTabView())
  let [demoSelection, setDemoSelection] = useState<DemoSelection | null>(null)
  const [selectedJob, setSelectedJob] = useState<string | null>(() => readSelection("job"))
  const [selectedProcess, setSelectedProcess] = useState<string | null>(() =>
    readSelection("process"),
  )
  const [settingsState, setSettingsState] = useState<NavigationState>()
  const [settingsRestore, setSettingsRestore] = useState<{ state: NavigationState | undefined }>()
  const [notificationDetail, setNotificationDetail] = useState<NotificationDetailTarget | null>(null)
  const [settingsMounted, setSettingsMounted] = useState(false)
  const [sidebarSection, setSidebarSection] = useState<SidebarSection>("jobs")
  const [stoppingJobSlugs, setStoppingJobSlugs] = useState<Set<string>>(() => new Set())
  const { width, isIosPad, isIosPadPortrait, isIosPhone, isIosPhoneLandscape, isSplitView: responsiveSplit, isWide } = useResponsive()
  const windowSize = useWindowDimensions()
  const regions = useReservedRegions()
  const regionsReady = useReservedRegionsReady()
  const insets = useSafeAreaInsets()
  // Native bars may already have inset this provider. Add only the remaining
  // overlap with the window safe area, and keep fold coordinates local.
  const phoneInsets = {
    left: Math.max(0, insets.left - bounds.x),
    right: Math.max(0, bounds.x + (bounds.width || width) - windowSize.width + insets.right),
    bottom: Math.max(0, bounds.y + (bounds.height || windowSize.height) - windowSize.height + insets.bottom),
  }
  const phoneLayout = workspaceLayout(
    (bounds.width || width) - phoneInsets.left - phoneInsets.right,
    (bounds.height || windowSize.height) - (isIosPhoneLandscape ? 0 : phoneInsets.bottom),
    windowSize.fontScale,
    regions.filter((region) => region.kind === "division").map(({ frame }) => ({ ...frame, x: frame.x - phoneInsets.left, y: frame.y })),
  )
  const isSplitView = isIosPhone ? phoneLayout.split : responsiveSplit
  const router = useRouter()
  const screenFocused = useIsFocused()
  const { section } = useLocalSearchParams<{ section?: string }>()

  useEffect(() => {
    if (Platform.OS !== "web" || !isSplitView || section !== "notifications") return
    setSidebarSection("notifications")
    router.setParams({ section: undefined })
  }, [isSplitView, router, section])
  const setFocusedShell = useLandscapeShellStore((s) => s.setFocusedShell)
  const showSidebar = useLandscapeShellStore((s) => s.showSidebar)
  const pendingSidebarShell = useLandscapeShellStore((s) => s.pendingSidebarShell)
  const clearPendingSidebarShell = useLandscapeShellStore((s) => s.clearPendingSidebarShell)
  const searchQuery = useJobFilterStore((s) => s.query)
  const openSearch = useJobFilterStore((s) => s.openSearch)
  const setSearchQuery = useJobFilterStore((s) => s.setQuery)
  const searchOpen = useJobFilterStore((s) => s.searchOpen)
  const closeSearch = useJobFilterStore((s) => s.closeSearch)
  const clearSearch = useJobFilterStore((s) => s.clear)
  const searchInputRef = useRef<ComponentRef<typeof TextInput>>(null)
  const searchAnimation = useRef(new Animated.Value(0)).current
  const pinnedItems = usePinsStore((s) => s.pinnedItems)
  const sharedPinsActive = usePinsStore((s) => s.sharedActive)
  const hydratePins = usePinsStore((s) => s.hydrate)
  const togglePin = usePinsStore((s) => s.togglePin)
  const glassAvailable =
    Platform.OS === "ios" &&
    (() => {
      try {
        return isGlassEffectAPIAvailable()
      } catch {
        return false
      }
    })()
  const isMobileWeb = Platform.OS === "web" && !isSplitView

  const jobs = realJobs
  const statuses = realStatuses
  const visibleDetectedProcesses = detectedProcesses

  useEffect(() => {
    setStoppingJobSlugs((prev) => {
      const next = new Set([...prev].filter((slug) => statuses[slug]?.state === "running"))
      return next.size === prev.size ? prev : next
    })
  }, [statuses])

  const resolvedModels = enabledModels ?? {}
  const agentModelOptions: AgentModelOption[] = buildModelOptions(
    ["claude", "codex", "opencode", "antigravity", "hermes"],
    resolvedModels,
  )
  const defaultAgentProvider: ProcessProvider | undefined = isProcessProvider(defaultProvider ?? undefined)
    ? defaultProvider as ProcessProvider
    : undefined

  const toggleGroup = useCallback((group: string) => {
    setCollapsedGroups((prev) => {
      const next = new Set(prev)
      if (next.has(group)) next.delete(group)
      else next.add(group)
      saveStringSet(COLLAPSED_GROUPS_STORAGE_KEY, next)
      return next
    })
  }, [])

  useEffect(() => {
    if (Platform.OS === "web") return
    let cancelled = false
    AsyncStorage.multiGet([COLLAPSED_GROUPS_STORAGE_KEY, LIST_MODE_STORAGE_KEY])
      .then((entries) => {
        if (cancelled) return
        const values = new Map(entries)
        setCollapsedGroups(parseStringSet(values.get(COLLAPSED_GROUPS_STORAGE_KEY) ?? null))
        const storedListMode = values.get(LIST_MODE_STORAGE_KEY)
        if (storedListMode === "tabs" || storedListMode === "latest" || storedListMode === "jobs") {
          setListMode(storedListMode)
        }
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [])

  useEffect(() => {
    hydratePins()
  }, [hydratePins])

  const handleRefresh = useCallback(() => {
    const send = getWsSend()
    if (send) {
      send({ type: "list_jobs", id: nextId() })
    }
  }, [])

  const handleStopJob = useCallback((slug: string) => {
    const send = getWsSend()
    if (!send) return
    const id = nextId()
    setStoppingJobSlugs((prev) => new Set(prev).add(slug))
    send({ type: "stop_job", id, name: slug })
    registerRequest<{ success: boolean; error?: string }>(id).then((ack) => {
      if (ack.success !== false) return
      setStoppingJobSlugs((prev) => {
        const next = new Set(prev)
        next.delete(slug)
        return next
      })
      console.error(`Failed to stop job ${slug}:`, ack.error)
    })
  }, [])

  const handleStopProcess = useCallback((paneId: string) => {
    const send = getWsSend()
    if (!send) return
    const process = useJobsStore.getState().detectedProcesses.find((item) => item.pane_id === paneId)
    if (process) {
      useJobsStore.getState().upsertDetectedProcess({ ...process, _transient_state: "stopping" })
    }
    const id = nextId()
    send({ type: "stop_detected_process", id, pane_id: paneId })
    const timeout = new Promise<null>((resolve) => setTimeout(() => resolve(null), 5000))
    Promise.race([
      registerRequest<{ success?: boolean; error?: string }>(id),
      timeout,
    ]).then((ack) => {
      if (ack?.success === false) {
        const current = useJobsStore.getState().detectedProcesses.find((item) => item.pane_id === paneId)
        if (current) {
          const { _transient_state: _transientState, ...rest } = current
          useJobsStore.getState().upsertDetectedProcess(rest)
        }
        console.error(`Failed to stop process ${paneId}:`, ack.error)
        return
      }
      useJobsStore.getState().removeDetectedProcess(paneId)
    })
  }, [])

  const handleSaveProcessName = useCallback((process: DetectedProcess, name: string) => {
    const send = getWsSend()
    if (!send) return
    const displayName = name.trim()
    useJobsStore.getState().setProcessDisplayName(process.pane_id, displayName || undefined)
    send({
      type: "set_pane_display_name",
      id: nextId(),
      pane_id: process.pane_id,
      display_name: displayName || undefined,
    })
  }, [])

  const handleGroupTabViewChange = useCallback((group: string, view: "tabs" | "jobs") => {
    setListMode(view)
    saveListMode(view)
    setGroupTabView((prev) => {
      const next = { ...prev, [group]: view }
      saveGroupTabView(next)
      return next
    })
  }, [])

  const handleSetAllGroupTabView = useCallback((groups: string[], view: "tabs" | "jobs") => {
    setListMode(view)
    saveListMode(view)
    setGroupTabView((prev) => {
      const next = { ...prev }
      for (const group of groups) next[group] = view
      saveGroupTabView(next)
      return next
    })
  }, [])

  const handleListModeChange = useCallback((mode: JobListMode) => {
    setListMode(mode)
    saveListMode(mode)
  }, [])

  const handleGroupLatestSortChange = useCallback((group: string, mode: LatestSortMode) => {
    setGroupLatestSortMode((previous) => ({ ...previous, [group]: mode }))
  }, [])

  const handleSelectJob = useCallback(
    (job: RemoteJob) => {
      if (isSplitView) {
        setSidebarSection("jobs")
        setSelectedJob(job.slug)
        setSelectedProcess(null)
        setSelection("job", job.slug)
      } else {
        setSelectedJob(job.slug)
        setSelectedProcess(null)
        showSidebar({ kind: "job", slug: job.slug })
        router.push(jobRoute(job))
      }
    },
    [router, isIosPhone, isSplitView, showSidebar],
  )

  const handleSelectProcess = useCallback(
    (process: DetectedProcess) => {
      if (isSplitView) {
        setSidebarSection("jobs")
        setSelectedProcess(process.pane_id)
        setSelectedJob(null)
        setSelection("process", process.pane_id)
      } else {
        setSelectedProcess(process.pane_id)
        setSelectedJob(null)
        showSidebar({ kind: "process", paneId: process.pane_id })
        router.push(processRoute(process.pane_id))
      }
    },
    [router, isIosPhone, isSplitView, showSidebar],
  )

  // Restore URL ?params after expo-router finishes its initial URL rewrite
  useEffect(() => {
    if (Platform.OS !== "web") return
    if (!selectedJob && !selectedProcess) return
    persistSelection(selectedJob, selectedProcess)
    // Delay to run after expo-router's init replaceState
    const t = setTimeout(syncUrlParams, 0)
    return () => clearTimeout(t)
  }, []) // eslint-disable-line react-hooks/exhaustive-deps

  // Compute current single-pane content for the split tree hook
  const currentContent: PaneContent | null = useMemo(() => {
    if (selectedJob) return { kind: "job", slug: selectedJob }
    if (selectedProcess) return { kind: "process", paneId: selectedProcess }
    return null
  }, [selectedJob, selectedProcess])

  const split = useSplitTree({
    storageKey: "remote_split_tree",
    minPaneSize: 200,
    onCollapse: useCallback((content: PaneContent) => {
      if (content.kind === "job") {
        setSelectedJob(content.slug)
        setSelectedProcess(null)
        setSelection("job", content.slug)
      } else if (content.kind === "process") {
        setSelectedProcess(content.paneId)
        setSelectedJob(null)
        setSelection("process", content.paneId)
      }
    }, []),
    onReplaceSingle: useCallback(
      (data: SplitDragData) => {
        if (data.kind === "job") {
          const job = jobs.find((j) => j.slug === data.slug)
          if (job) handleSelectJob(job)
        } else if (data.kind === "process") {
          const proc = visibleDetectedProcesses.find((p) => p.pane_id === data.paneId)
          if (proc) handleSelectProcess(proc)
        }
      },
      [jobs, visibleDetectedProcesses, handleSelectJob, handleSelectProcess],
    ),
    currentContent,
  })
  useEffect(() => {
    if (!isIosPhone || sidebarSection !== "jobs") return
    if (pendingSidebarShell) {
      if (pendingSidebarShell.kind === "job") {
        setSelectedJob(pendingSidebarShell.slug)
        setSelectedProcess(null)
      } else {
        setSelectedProcess(pendingSidebarShell.paneId)
        setSelectedJob(null)
      }
      clearPendingSidebarShell()
      return
    }
    const content = focusedPaneContent(split.tree, split.focusedLeafId) ?? currentContent
    if (content?.kind === "job") setFocusedShell({ kind: "job", slug: content.slug })
    else if (content?.kind === "process" || content?.kind === "terminal") setFocusedShell({ kind: "process", paneId: content.paneId })
  }, [isIosPhone, sidebarSection, split.tree, split.focusedLeafId, currentContent, pendingSidebarShell, clearPendingSidebarShell, setFocusedShell])
  const initialUrlSelectionPendingRef = useRef(
    Platform.OS === "web" && !!(_initParams?.get("job") || _initParams?.get("process")),
  )

  useEffect(() => {
    if (!initialUrlSelectionPendingRef.current) return
    if (!currentContent || !split.tree) return
    if (split.handleSelectInTree(currentContent)) {
      initialUrlSelectionPendingRef.current = false
    }
  }, [currentContent, split.tree, split.handleSelectInTree])

  // Wrap select handlers to check tree first
  const handleSelectJobWithTree = useCallback(
    (job: RemoteJob) => {
      if (!isSplitView) {
        handleSelectJob(job)
        return
      }
      const content: PaneContent = { kind: "job", slug: job.slug }
      if (split.tree && split.handleSelectInTree(content)) {
        setSidebarSection("jobs")
        return
      }
      handleSelectJob(job)
    },
    [isSplitView, split.tree, split.handleSelectInTree, handleSelectJob],
  )

  const handleSelectProcessWithTree = useCallback(
    (process: DetectedProcess) => {
      if (!isSplitView) {
        handleSelectProcess(process)
        return
      }
      const content: PaneContent = { kind: "process", paneId: process.pane_id }
      if (split.tree && split.handleSelectInTree(content)) {
        setSidebarSection("jobs")
        return
      }
      handleSelectProcess(process)
    },
    [isSplitView, split.tree, split.handleSelectInTree, handleSelectProcess],
  )

  const handleRunAgent = useCallback(
    async (prompt: string, workDir?: string, provider?: ProcessProvider, model?: string | null, effort?: AgentEffort | null) => {
      let target = machineState().selected
      if (!target) throw new Error("Choose a target machine")
      let ack = scopedMessage(target, await machineRequest(target, {
        type: "run_agent", prompt, work_dir: workDir, provider, model, effort,
      }))
      if (ack.success === false || ack.error) throw new Error(ack.error ?? ack.message ?? "Could not start agent")
      if (ack.pane_id && ack.tmux_session) {
        const existing = useJobsStore.getState().detectedProcesses
        const existingProcess = existing.find((process) => process.pane_id === ack.pane_id)
        const pendingProcess: DetectedProcess = {
          ...existingProcess,
          pane_id: ack.pane_id,
          machine_id: target,
          cwd: ack.work_dir ?? workDir ?? existingProcess?.cwd ?? "",
          version: existingProcess?.version ?? "",
          provider:
            provider ??
            (isProcessProvider(ack.provider)
              ? ack.provider
              : (existingProcess?.provider ?? "claude")),
          can_fork_session: existingProcess?.can_fork_session ?? false,
          can_send_skills: existingProcess?.can_send_skills ?? false,
          can_inject_secrets: existingProcess?.can_inject_secrets ?? false,
          tmux_session: ack.tmux_session,
          window_name: existingProcess?.window_name ?? "",
          matched_group: existingProcess?.matched_group ?? null,
          matched_job: ack.job_id ?? existingProcess?.matched_job ?? null,
          log_lines: existingProcess?.log_lines ?? "",
          first_query: (prompt || existingProcess?.first_query) ?? null,
          last_query: existingProcess?.last_query ?? null,
          session_started_at: existingProcess?.session_started_at ?? new Date().toISOString(),
          token_count: existingProcess?.token_count ?? null,
          model_id: model ?? existingProcess?.model_id,
          agent_effort: effort ?? existingProcess?.agent_effort,
          _transient_state: "starting",
        }
        useJobsStore.getState().upsertDetectedProcess(pendingProcess)
        if (isSplitView) {
          setSidebarSection("jobs")
          handleSelectProcessWithTree(pendingProcess)
        } else {
          router.push(processRoute(ack.pane_id))
        }
      } else if (ack.job_id) {
        if (isSplitView) {
          setSidebarSection("jobs")
          setSelectedJob(ack.job_id)
        } else {
          router.push(jobIdRoute(ack.job_id))
        }
      }
    },
    [handleSelectProcessWithTree, isSplitView, router],
  )

  useEffect(() => {
    if (!searchOpen) {
      searchAnimation.setValue(0)
      return
    }
    searchAnimation.setValue(0)
    const animation = Animated.parallel([
      Animated.timing(searchAnimation, {
        toValue: 1,
        duration: isIosPad ? 220 : 160,
        useNativeDriver: true,
      }),
    ])
    animation.start()
    const timer = setTimeout(() => searchInputRef.current?.focus(), 120)
    return () => {
      animation.stop()
      clearTimeout(timer)
    }
  }, [isIosPad, searchAnimation, searchOpen])

  const runAgentHandler = canRunAgents ? handleRunAgent : undefined

  const checkedHomeMachines = useRef(new Set<string>())
  useEffect(() => {
    if (!loaded) return
    let cancelled = false
    const groupExistingHomeAgents = async () => {
      for (const machine of machines.machines) {
        if (cancelled || !machine.online || !machine.owned || checkedHomeMachines.current.has(machine.id)) continue
        const ungrouped = detectedProcesses.filter((process) => process.machine_id === machine.id
          && process.cwd
          && !Object.values(machineState().jobGroups).some((group) => matchesSavedGroup(group, process.cwd, machine.id)))
        if (!ungrouped.length) continue
        try {
          const folder = await machineHostRequest(machine.id, { action: "list_directory", path: "~" })
          if (cancelled) return
          if (typeof folder.path !== "string" || !folder.path.startsWith("/")) continue
          checkedHomeMachines.current.add(machine.id)
          if (!ungrouped.some((process) => process.cwd.replace(/\/+$/, "") === folder.path.replace(/\/+$/, ""))) continue
          if (Object.values(machineState().jobGroups).some((group) => matchesSavedGroup(group, folder.path, machine.id))) continue
          await saveAccountPreferences(machineApi, {
            job_group: { id: newOperationId(), name: "Home", machine_id: machine.id, work_dir: folder.path },
          })
        } catch {
          // Keep the agent list available while an offline machine reconnects.
        }
      }
    }
    void groupExistingHomeAgents()
    return () => { cancelled = true }
  }, [loaded, machines.machines, detectedProcesses])

  const handleStartAgent = useCallback(async (
    prompt: string, provider?: ProcessProvider, model?: string | null, effort?: AgentEffort | null,
    workDir?: string, requestedFolder?: string,
  ) => {
    const target = machineState().selected
    if (!target || !workDir) throw new Error("Choose a folder on a machine")
    const existingGroup = Object.values(machineState().jobGroups).find((group) => matchesSavedGroup(group, workDir, target))
    if (existingGroup) {
      if (hiddenGroups.has(savedGroupKey(existingGroup))) await unhideGroup(savedGroupKey(existingGroup))
    } else {
      const isHome = requestedFolder?.trim() === "~"
      const name = isHome ? "Home" : workDir.split("/").filter(Boolean).pop() ?? workDir
      await saveAccountPreferences(machineApi, {
        job_group: { id: newOperationId(), name, machine_id: target, work_dir: workDir },
      })
    }
    await handleRunAgent(prompt, workDir, provider, model, effort)
  }, [handleRunAgent, hiddenGroups, unhideGroup])

  const handleOpenSidebarSettings = useCallback(() => {
    if (isSplitView) setSidebarSection("settings")
    else if (isIosPad) router.push("/settings")
  }, [isIosPad, isSplitView, router])

  const handleOpenSidebarNotifications = useCallback(() => {
    if (isSplitView) setSidebarSection("notifications")
    else if (isIosPad) router.push("/notifications")
  }, [isIosPad, isSplitView, router])

  const handleOpenSidebarJobs = useCallback(() => {
    if (isSplitView) setSidebarSection("jobs")
    else if (isIosPad) router.replace("/(tabs)")
  }, [isIosPad, isSplitView, router])

  const handleIpadNavigation = useCallback(
    (item: IpadNavigationItem) => {
      if (item === "jobs") handleOpenSidebarJobs()
      else if (item === "settings") handleOpenSidebarSettings()
      else if (item === "notifications") handleOpenSidebarNotifications()
      else openSearch()
    },
    [handleOpenSidebarJobs, handleOpenSidebarNotifications, handleOpenSidebarSettings, openSearch],
  )

  const renderDraggableJobCard = useCallback(
    (props: {
      job: RemoteJob
      status: JobStatus
      onPress?: () => void
      selected?: boolean | string
      softBorder?: boolean
      onStop?: () => void
      onSaveName?: (name: string) => void
      onTogglePin?: () => void
      pinned?: boolean
      autoYesActive?: boolean
      stopping?: boolean
      defaultAgentProvider?: ProcessProvider
      defaultAgentModel?: string | null
      groupedPosition?: "single" | "first" | "middle" | "last"
    }) => <DraggableJobCard {...props} />,
    [],
  )

  const renderDraggableProcessCard = useCallback(
    (props: {
      process: DetectedProcess
      onPress?: () => void
      inGroup?: boolean
      selected?: boolean | string
      softBorder?: boolean
      onStop?: () => void
      onTogglePin?: () => void
      pinned?: boolean
      autoYesActive?: boolean
      groupedPosition?: "single" | "first" | "middle" | "last"
    }) => <DraggableProcessCard {...props} />,
    [],
  )

  const processesLoaded = useJobsStore((s) => s.processesLoaded)

  // Clear stale selections when processes disappear
  useEffect(() => {
    if (!processesLoaded) return
    if (selectedProcess && !visibleDetectedProcesses.find((p) => p.pane_id === selectedProcess)) {
      setSelectedProcess(null)
      setSelection("process", null)
    }
    split.cleanStaleLeaves((content) => {
      if (content.kind === "process") {
        return !visibleDetectedProcesses.find((p) => p.pane_id === content.paneId)
      }
      return false
    })
  }, [visibleDetectedProcesses, selectedProcess, processesLoaded, split.cleanStaleLeaves])

  let viewState = jobListState({ authenticated, authLoading, connected: connected || machines.connected, hostOnline, loaded, hasRows: jobs.length > 0 || visibleDetectedProcesses.length > 0, error: machines.error })
  let demoMode = viewState.demo
  let needsWorkspace = machines.connected && !!machines.connectionId && machines.machines.length === 0 && !hostOnline
  const webSplit = Platform.OS === "web" && isSplitView
  const activeContent = focusedPaneContent(split.tree, split.focusedLeafId) ?? currentContent
  // Split panes change without an Expo route change.
  const blockArrival = isSplitView && screenFocused && (sidebarSection === "notifications"
    || (sidebarSection === "jobs" && !!activeContent && activeContent.kind !== "agent"))
  useLayoutEffect(() => {
    if (!blockArrival) return
    useMessageStore.setState({ splitViewBlocksArrival: true })
    return () => useMessageStore.setState({ splitViewBlocksArrival: false })
  }, [blockArrival])
  const navigationEntry: SplitNavigationEntry = {
    section: sidebarSection, selectedJob, selectedProcess, content: activeContent,
    demoSelection, settingsState, notificationDetail,
  }
  const navigationKey = JSON.stringify(sidebarSection === "settings"
    ? ["settings", settingsPath(settingsState)]
    : sidebarSection === "notifications"
      ? ["notifications", notificationDetail]
      : ["jobs", demoMode ? demoSelection : activeContent])
  const navigationHistory = useWebBackStack({
    enabled: webSplit && screenFocused && !viewState.loading && (demoMode || (loaded && processesLoaded)),
    navigationKey,
    value: navigationEntry,
    onRestore: (entry) => {
      setSidebarSection(entry.section)
      setSelectedJob(entry.selectedJob)
      setSelectedProcess(entry.selectedProcess)
      persistSelection(entry.selectedJob, entry.selectedProcess)
      setDemoSelection(entry.demoSelection)
      setNotificationDetail(entry.notificationDetail)
      setSettingsState(entry.settingsState)
      setSettingsRestore({ state: entry.settingsState })
      if (entry.section === "settings") setSettingsMounted(true)
      if (entry.content) {
        if (!split.handleSelectInTree(entry.content) && split.tree) split.openContent(entry.content)
      }
    },
  })
  useEffect(() => {
    if (sidebarSection === "settings") setSettingsMounted(true)
  }, [sidebarSection])
  let openRelay = useOpenRelay("push")
  let connectRelay = () => authenticated ? openRelay() : router.push({ pathname: "/login", params: { return_to: "workspace" } })
  let connectionLoading = viewState.loading ? <ConnectionLoadingView label={viewState.loading} error={machines.error} onAccount={() => authenticated ? router.push("/account") : router.push({ pathname: "/login", params: { return_to: "account" } })} /> : null

  const bannerContent = (
    <>
      {authenticated && !demoMode && !connected && !!machines.error && (
        <Pressable accessibilityRole="button" onPress={reconnectMachines} style={[styles.banner, styles.bannerWarn]}>
          <Text style={styles.bannerText}>Can't reach the relay. Tap to retry.</Text>
        </Pressable>
      )}
      {connected && !hostOnline && realJobs.length > 0 && (
        <View style={[styles.banner, styles.bannerWarn]}>
          <Text style={styles.bannerText}>No machines connected</Text>
        </View>
      )}
    </>
  )

  const jobList = (
    <View style={styles.container}>


      {connectionLoading ?? (demoMode ? <DemoJobList onConnect={connectRelay} /> : needsWorkspace ? <DemoOverview onConnect={connectRelay} showSamples={false} /> : <JobListView
        machineOnboarding={machineOnboardingContent}
        machineManagement={machineManagementContent}
        machineChrome={machineOnboardingChrome}
        jobs={jobs}
        statuses={statuses}
        detectedProcesses={visibleDetectedProcesses}
        collapsedGroups={collapsedGroups}
        onToggleGroup={toggleGroup}
        hiddenGroups={hiddenGroups}
        onHideGroup={hideGroup}
        onUnhideGroup={unhideGroup}
        interactiveHiddenGroups
        onRefresh={handleRefresh}
        sortMode={sortMode}
        onSortChange={setSortMode}
        listMode={listMode}
        onListModeChange={handleListModeChange}
        onSelectJob={handleSelectJob}
        onSelectProcess={handleSelectProcess}
        pinnedItems={pinnedItems}
        onTogglePin={togglePin}
        onStopJob={handleStopJob}
        onStopProcess={handleStopProcess}
        onSaveProcessName={sharedPinsActive ? handleSaveProcessName : undefined}
        stoppingSlugs={stoppingJobSlugs}
        onRunAgent={runAgentHandler}
        groupPreferencesApi={machineApi}
        agentModelOptions={agentModelOptions}
        defaultAgentProvider={defaultAgentProvider}
        defaultAgentModel={defaultModel}
        groupTabView={groupTabView}
        onGroupTabViewChange={handleGroupTabViewChange}
        onSetAllGroupTabView={handleSetAllGroupTabView}
        headerContent={bannerContent}
        afterToolbarContent={runAgentHandler ? (
          <View style={styles.webStartAgentRow}>
            <GroupAgentRow
              mode="start"
              workDir="~"
              modelOptions={agentModelOptions}
              onRunAgent={(prompt, provider, model, effort, workDir, requestedFolder) =>
                handleStartAgent(prompt, provider, model, effort, workDir, requestedFolder)
              }
            />
          </View>
        ) : null}
        showEmpty={loaded}
        emptyMessage={"Add a group or machine below to start your first agent."}
        searchQuery={searchQuery}
        onSearchQueryChange={setSearchQuery}
        hideSearchBar={!isSplitView}
      />)}
    </View>
  )

  const mobileJobList = (
    connectionLoading ?? (demoMode ? <DemoJobList onConnect={connectRelay} /> : needsWorkspace ? <DemoOverview onConnect={connectRelay} showSamples={false} /> : <JobListView
      machineOnboarding={machineOnboardingContent}
      machineManagement={machineManagementContent}
      machineChrome={machineOnboardingChrome}
      jobs={jobs}
      statuses={statuses}
      detectedProcesses={visibleDetectedProcesses}
      collapsedGroups={collapsedGroups}
      onToggleGroup={toggleGroup}
      hiddenGroups={hiddenGroups}
      onHideGroup={hideGroup}
      onUnhideGroup={unhideGroup}
      interactiveHiddenGroups
      onRefresh={handleRefresh}
      sortMode={sortMode}
      groupLatestSortMode={groupLatestSortMode}
      onGroupLatestSortChange={handleGroupLatestSortChange}
      listMode={listMode}
      onListModeChange={handleListModeChange}
      onSelectJob={handleSelectJob}
      onSelectProcess={handleSelectProcess}
      pinnedItems={pinnedItems}
      onTogglePin={togglePin}
      onStopJob={handleStopJob}
      onStopProcess={handleStopProcess}
      onSaveProcessName={sharedPinsActive ? handleSaveProcessName : undefined}
      stoppingSlugs={stoppingJobSlugs}
      onRunAgent={runAgentHandler}
      groupPreferencesApi={machineApi}
      agentModelOptions={agentModelOptions}
      defaultAgentProvider={defaultAgentProvider}
      defaultAgentModel={defaultModel}
      groupTabView={groupTabView}
      onGroupTabViewChange={handleGroupTabViewChange}
      onSetAllGroupTabView={handleSetAllGroupTabView}
      headerContent={
        <>
          {isIosPadPortrait ? <Text style={styles.portraitPageTitle}>ClawTab</Text> : null}

          {bannerContent}
        </>
      }
      afterToolbarContent={runAgentHandler ? (
        <View style={styles.startAgentRow}>
          <GroupAgentRow
            mode="start"
            workDir="~"
            modelOptions={agentModelOptions}
            onRunAgent={(prompt, provider, model, effort, workDir, requestedFolder) =>
              handleStartAgent(prompt, provider, model, effort, workDir, requestedFolder)
            }
          />
        </View>
      ) : null}
      showEmpty={loaded}
      emptyMessage={"Add a group or machine below to start your first agent."}
      searchQuery={searchQuery}
      onSearchQueryChange={setSearchQuery}
      compactMobileToolbar
      hideSearchBar
      contentContainerStyle={[
        styles.mobileListContent,
        isIosPadPortrait && { paddingBottom: insets.bottom + 96 },
      ]}
      contentInsetAdjustmentBehavior={Platform.OS === "web" ? "never" : "automatic"}
      scrollEventThrottle={16}
      renderAsScrollRoot
    />
  ))

  // Resizable list pane (web only)
  const [listWidth, setListWidth] = useState(() => {
    if (Platform.OS === "web" && typeof localStorage !== "undefined") {
      const v = localStorage.getItem("list_pane_width")
      if (v) return Math.max(260, Math.min(600, parseInt(v, 10)))
    }
    return 380
  })
  const handleRef = useRef<ComponentRef<typeof View>>(null)

  useEffect(() => {
    if (Platform.OS !== "web" || !handleRef.current || !isSplitView) return
    const el = handleRef.current as unknown as HTMLElement
    const onMouseDown = (e: MouseEvent) => {
      e.preventDefault()
      const startX = e.pageX
      const startW = listWidth
      const onMouseMove = (ev: MouseEvent) => {
        const w = Math.max(260, Math.min(600, startW + (ev.pageX - startX)))
        setListWidth(w)
        localStorage.setItem("list_pane_width", String(w))
      }
      const onMouseUp = () => {
        document.removeEventListener("mousemove", onMouseMove)
        document.removeEventListener("mouseup", onMouseUp)
        document.body.style.cursor = ""
        document.body.style.userSelect = ""
      }
      document.addEventListener("mousemove", onMouseMove)
      document.addEventListener("mouseup", onMouseUp)
      document.body.style.cursor = "col-resize"
      document.body.style.userSelect = "none"
    }
    el.addEventListener("mousedown", onMouseDown)
    return () => el.removeEventListener("mousedown", onMouseDown)
  }, [isSplitView, listWidth])

  // Render leaf content
  const renderLeaf = useCallback(
    (content: PaneContent, leafId: string) => {
      if (content.kind === "job") {
        return (
          <JobDetailPane
            key={`leaf-${leafId}-${content.slug}`}
            jobName={content.slug}

            onClose={() => split.handleClosePane(leafId)}
          />
        )
      }
      if (content.kind === "process") {
        return (
          <ProcessDetailPane
            key={`leaf-${leafId}-${content.paneId}`}
            paneId={content.paneId}
            onClose={() => split.handleClosePane(leafId)}
          />
        )
      }
      return null
    },
    [split.handleClosePane, visibleDetectedProcesses],
  )

  const mobileWebSearch = isMobileWeb && searchOpen ? (
    <View style={styles.mobileWebSearchBar}>
      <Ionicons name="search" size={18} color={colors.textMuted} />
      <TextInput
        ref={searchInputRef}
        style={styles.mobileWebSearchInput}
        value={searchQuery}
        onChangeText={setSearchQuery}
        placeholder="Filter jobs..."
        placeholderTextColor={colors.textMuted}
        returnKeyType="search"
        autoCapitalize="none"
        autoCorrect={false}
      />
      {searchQuery.length > 0 ? (
        <Pressable
          onPress={clearSearch}
          style={styles.searchClearButton}
          hitSlop={{ top: 8, bottom: 8, left: 8, right: 8 }}
          accessibilityRole="button"
          accessibilityLabel="Clear search"
        >
          <Ionicons name="close-circle" size={18} color={colors.textMuted} />
        </Pressable>
      ) : null}
      <Pressable
        onPress={closeSearch}
        style={styles.mobileWebSearchClose}
        hitSlop={{ top: 8, bottom: 8, left: 8, right: 8 }}
        accessibilityRole="button"
        accessibilityLabel="Close search"
      >
        <Ionicons name="close" size={20} color={colors.text} />
      </Pressable>
    </View>
  ) : null

  const searchModal = !isMobileWeb ? (
    <Modal
      visible={searchOpen}
      transparent
      animationType={isIosPad ? "none" : "fade"}
      onRequestClose={closeSearch}
    >
      <KeyboardAvoidingView
        style={styles.searchKeyboardRoot}
        behavior={Platform.OS === "ios" ? "padding" : "height"}
        keyboardVerticalOffset={0}
      >
        <Pressable style={styles.searchBackdrop} onPress={closeSearch}>
          <Animated.View
            style={[
              styles.searchPanelWrap,
              isIosPad && { marginBottom: insets.bottom + 82 },
              isIosPad && isSplitView && { width: Math.max(240, listWidth - 24), alignSelf: "flex-start" },
              isIosPad && {
                opacity: searchAnimation,
                transform: [
                  {
                    translateY: searchAnimation.interpolate({
                      inputRange: [0, 1],
                      outputRange: [30, 0],
                    }),
                  },
                ],
              },
            ]}
          >
            <Pressable style={styles.searchPanelTouch} onPress={(event) => event.stopPropagation()}>
              <GlassView
                glassEffectStyle={glassAvailable ? "regular" : "none"}
                isInteractive={glassAvailable}
                colorScheme="dark"
                style={styles.searchPanel}
              >
                <GlassView
                  glassEffectStyle={glassAvailable ? "clear" : "none"}
                  isInteractive={glassAvailable}
                  colorScheme="dark"
                  style={styles.searchField}
                >
                  <Ionicons name="search" size={18} color={colors.textMuted} />
                  <TextInput
                    ref={searchInputRef}
                    style={styles.searchInput}
                    value={searchQuery}
                    onChangeText={setSearchQuery}
                    placeholder="Filter jobs..."
                    placeholderTextColor={colors.textMuted}
                    returnKeyType="done"
                    autoCapitalize="none"
                    autoCorrect={false}
                    onSubmitEditing={closeSearch}
                  />
                  {searchQuery.length > 0 ? (
                    <Pressable
                      onPress={clearSearch}
                      style={styles.searchClearButton}
                      hitSlop={{ top: 8, bottom: 8, left: 8, right: 8 }}
                    >
                      <Ionicons name="close-circle" size={18} color={colors.textMuted} />
                    </Pressable>
                  ) : null}
                </GlassView>
              </GlassView>
            </Pressable>
          </Animated.View>
        </Pressable>
      </KeyboardAvoidingView>
    </Modal>
  ) : null

  if (!isSplitView) {
    if (Platform.OS !== "web" && !isIosPadPortrait) {
      return (
        <>
          {mobileJobList}
          {searchModal}

        </>
      )
    }

    return (
      <View style={styles.screenRoot}>
        {mobileWebSearch}
        {mobileJobList}
        {searchModal}

      </View>
    )
  }

  // Non-tree primary content (when no split tree)
  const primaryContent = connectionLoading ?? (demoMode ? (demoSelection ? <DemoAgentPane key={`${demoSelection.kind}:${demoSelection.id}`} {...demoSelection} onShowOverview={() => setDemoSelection(null)} /> : <DemoOverview onConnect={connectRelay} />) : needsWorkspace ? <DemoOverview onConnect={connectRelay} showSamples={false} /> : selectedJob ? (
    <JobDetailPane
      key={selectedJob}
      jobName={selectedJob}
      embedded={isIosPhone}

      onClose={() => {
        setSelectedJob(null)
        setFocusedShell(null)
        setSelection("job", null)
      }}
    />
  ) : selectedProcess ? (
    <ProcessDetailPane
      key={selectedProcess}
      paneId={selectedProcess}
      embedded={isIosPhone}
      onClose={() => {
        setSelectedProcess(null)
        setFocusedShell(null)
        setSelection("process", null)
      }}
    />
  ) : (
    <View style={styles.emptyDetail}>
      <Text style={styles.emptyDetailText}>Select a job to view details</Text>
    </View>
  ))

  // Drag overlay
  const dragOverlayContent = (() => {
    const data = split.dragOverlayData as DragData | null
    if (!data) return null
    return (
      <View style={{ opacity: 0.8, width: 300 }} pointerEvents="none">
        {data.kind === "job" ? (
          (() => {
            const s = statuses[data.slug] ?? { state: "idle" as const }
            return s.state === "running" ? (
              <RunningJobCard job={data.job} status={s} defaultAgentProvider={defaultAgentProvider} defaultAgentModel={defaultModel} />
            ) : (
              <JobCard job={data.job} status={s} defaultAgentProvider={defaultAgentProvider} defaultAgentModel={defaultModel} />
            )
          })()
        ) : (
          <ProcessCard process={data.process} />
        )}
      </View>
    )
  })()

  const dropOverlay = split.isDragging ? (
    <DropZoneOverlay
      tree={split.effectiveTreeForOverlay}
      containerW={split.detailSize.w}
      containerH={split.detailSize.h}
      activeZone={split.dragActiveZone}
    />
  ) : null

  const ipadActiveSection: IpadBarSection =
    sidebarSection === "settings"
      ? "settings"
      : sidebarSection === "notifications"
        ? "notifications"
        : "jobs"

  const sidebarHeader = (
    <View
      style={[
        styles.sidebarHeader,
        { paddingTop: Platform.OS === "web" ? 12 : isIosPhone ? 8 : insets.top + 8 },
      ]}
    >
      {(!isIosPhone || isIosPhoneLandscape) && <View style={styles.sidebarTitleRow}>
        <Pressable
          onPress={() => Linking.openURL("https://clawtab.cc")}
          style={styles.listPaneBrand}
          accessibilityRole="link"
          accessibilityLabel="Open ClawTab website"
        >
          <Image source={require("../../../assets/icon.png")} style={styles.listPaneBrandIcon} />
          <Text style={styles.listPaneBrandText}>ClawTab</Text>
        </Pressable>
        {Platform.OS === "web" && !isIosPad ? <View style={styles.sidebarIconButtons}>
          <Pressable style={styles.sidebarIconButton} onPress={handleOpenSidebarJobs} accessibilityRole="button" accessibilityLabel="Show jobs" accessibilityState={{ selected: sidebarSection === "jobs" }}>
            <Ionicons name="briefcase-outline" size={20} color={sidebarSection === "jobs" ? colors.accent : colors.textSecondary} />
          </Pressable>
          <Pressable style={styles.sidebarIconButton} onPress={openSearch} accessibilityRole="button" accessibilityLabel="Search jobs">
            <Ionicons name="search" size={20} color={searchQuery ? colors.accent : colors.textSecondary} />
          </Pressable>
          <Pressable style={styles.sidebarIconButton} onPress={handleOpenSidebarSettings} accessibilityRole="button" accessibilityLabel="Settings" accessibilityState={{ selected: sidebarSection === "settings" }}>
            <Ionicons name="settings-outline" size={20} color={sidebarSection === "settings" ? colors.accent : colors.textSecondary} />
          </Pressable>
          <NotificationsMenuButton variant="compact" onOpen={handleOpenSidebarNotifications} active={sidebarSection === "notifications"} />
        </View> : isIosPhoneLandscape ? <View style={styles.sidebarIconButtons}>
          <Pressable style={styles.sidebarIconButton} onPress={openSearch} accessibilityRole="button" accessibilityLabel="Search jobs">
            <Ionicons name="search" size={20} color={colors.textSecondary} />
          </Pressable>
          <Pressable style={styles.sidebarIconButton} onPress={() => router.push("/settings")} accessibilityRole="button" accessibilityLabel="Settings">
            <Ionicons name="settings-outline" size={20} color={colors.textSecondary} />
          </Pressable>
          <NotificationsMenuButton countOnly />
        </View> : !isIosPad ? <NotificationsMenuButton variant={isWide ? "compact" : "fluid"} /> : null}
      </View>}

      {Platform.OS !== "web" && !isIosPad && !isIosPhoneLandscape && (
        <>
          <View style={styles.sidebarSearchField}>
            <Ionicons name="search" size={17} color={colors.textMuted} />
            <TextInput
              style={styles.sidebarSearchInput}
              value={searchQuery}
              onChangeText={setSearchQuery}
              placeholder="Search jobs"
              placeholderTextColor={colors.textMuted}
              returnKeyType="search"
              autoCapitalize="none"
              autoCorrect={false}
            />
            {searchQuery.length > 0 ? (
              <Pressable
                onPress={clearSearch}
                style={styles.sidebarSearchClearButton}
                hitSlop={{ top: 8, bottom: 8, left: 8, right: 8 }}
                accessibilityRole="button"
                accessibilityLabel="Clear search"
              >
                <Ionicons name="close-circle" size={18} color={colors.textMuted} />
              </Pressable>
            ) : null}
          </View>
        </>
      )}
    </View>
  )

  const splitListWidth = isIosPhone ? phoneLayout.listWidth : listWidth
  const compactPhone = isIosPhone && !isSplitView
  const phoneDetailVisible = !!(demoSelection || selectedJob || selectedProcess || sidebarSection !== "jobs")
  const closePhoneDetail = () => {
    setDemoSelection(null)
    setSelectedJob(null)
    setSelectedProcess(null)
    setFocusedShell(null)
    setSidebarSection("jobs")
  }

  const splitContent = (
    <View style={styles.splitContainer}>
      <View style={[styles.listPane, { width: splitListWidth }, compactPhone && { width: "100%", display: phoneDetailVisible ? "none" : "flex" }]}>
        {!isIosPad && !isIosPhone ? sidebarHeader : null}
        <View style={styles.listPaneScrollArea}>
          {connectionLoading ?? (demoMode ? <DemoJobList embedded onConnect={connectRelay} onShowOverview={() => setDemoSelection(null)} selectedSlug={demoSelection?.id} onSelectJob={(job) => setDemoSelection({ id: job.slug, kind: "job" })} onSelectProcess={(process) => setDemoSelection({ id: process.pane_id, kind: "process" })} /> : <JobListView
            machineOnboarding={machineOnboardingContent}
            machineManagement={machineManagementContent}
            machineChrome={machineOnboardingChrome}
            jobs={jobs}
            statuses={statuses}
            detectedProcesses={visibleDetectedProcesses}
            collapsedGroups={collapsedGroups}
            onToggleGroup={toggleGroup}
            hiddenGroups={hiddenGroups}
            onHideGroup={hideGroup}
            onUnhideGroup={unhideGroup}
            interactiveHiddenGroups
            onRefresh={handleRefresh}
            sortMode={sortMode}
            groupLatestSortMode={groupLatestSortMode}
            onGroupLatestSortChange={handleGroupLatestSortChange}
            compactMobileToolbar={Platform.OS === "web"}
            onSortChange={setSortMode}
            listMode={listMode}
            onListModeChange={handleListModeChange}
            onSelectJob={handleSelectJobWithTree}
            onSelectProcess={handleSelectProcessWithTree}
            pinnedItems={pinnedItems}
            onTogglePin={togglePin}
            onStopJob={handleStopJob}
            onStopProcess={handleStopProcess}
            onSaveProcessName={sharedPinsActive ? handleSaveProcessName : undefined}
            stoppingSlugs={stoppingJobSlugs}
            selectedItems={split.selectedItems}
            focusedItemKey={split.focusedItemKey}
            onRunAgent={runAgentHandler}
            groupPreferencesApi={machineApi}
            agentModelOptions={agentModelOptions}
            defaultAgentProvider={defaultAgentProvider}
            defaultAgentModel={defaultModel}
            groupTabView={groupTabView}
            onGroupTabViewChange={handleGroupTabViewChange}
            onSetAllGroupTabView={handleSetAllGroupTabView}
            afterToolbarContent={runAgentHandler ? (
              <View style={Platform.OS === "web" ? styles.webStartAgentRow : styles.startAgentRow}>
                <GroupAgentRow
                  mode="start"
                  workDir="~"
                  modelOptions={agentModelOptions}
                  onRunAgent={(prompt, provider, model, effort, workDir, requestedFolder) =>
                    handleStartAgent(prompt, provider, model, effort, workDir, requestedFolder)
                  }
                />
              </View>
            ) : null}
            headerContent={
              <>
                {isIosPhone ? sidebarHeader : null}
                {isIosPad ? (
                  <View style={[styles.scrollableSidebarTitle, { marginTop: insets.top }]}>
                    <Pressable
                      onPress={() => Linking.openURL("https://clawtab.cc")}
                      style={styles.listPaneBrand}
                      accessibilityRole="link"
                      accessibilityLabel="Open ClawTab website"
                    >
                      <Text style={styles.ipadSidebarBrandText}>ClawTab</Text>
                    </Pressable>
                  </View>
                ) : null}

                {bannerContent}
              </>
            }
            showEmpty={loaded}
            emptyMessage={
              "Add a group or machine below to start your first agent."
            }
            searchQuery={searchQuery}
            onSearchQueryChange={setSearchQuery}
            hideSearchBar
            contentContainerStyle={isIosPad ? { paddingBottom: insets.bottom + 96 } : isIosPhone ? { paddingHorizontal: 0 } : undefined}
            edgeToEdge={isIosPhone}
            scrollEnabled={Platform.OS !== "web" || !split.isDragging}
            scrollEventThrottle={16}
            renderJobCard={renderDraggableJobCard}
            renderProcessCard={renderDraggableProcessCard}
          />)}
        </View>
        {isIosPad && (
          <View style={[styles.ipadBottomBarWrap, { paddingBottom: insets.bottom + 8 }]}>
            <IpadBottomBar activeSection={ipadActiveSection} onSelect={handleIpadNavigation} />
          </View>
        )}
      </View>
      <View ref={handleRef} style={[styles.resizeHandle, isIosPhone && { width: phoneLayout.gutterWidth }, compactPhone && { display: "none" }]} />
      <View ref={split.detailPaneRef as unknown as React.Ref<ComponentRef<typeof View>>} style={[styles.detailPane, compactPhone && !phoneDetailVisible && { display: "none" }]}>
        {compactPhone && phoneDetailVisible ? (
          <View style={styles.navigationToolbar}>
            <Pressable onPress={closePhoneDetail} style={styles.navigationBack} accessibilityRole="button" accessibilityLabel="Back to jobs">
              <Ionicons name="chevron-back" size={20} color={colors.text} /><Text style={styles.navigationBackText}>Jobs</Text>
            </Pressable>
          </View>
        ) : null}
        {webSplit && (
          <WorkspaceBreadcrumbs
            title={sidebarSection === "settings" ? "Settings" : sidebarSection === "notifications" ? notificationDetail ? "Agent details" : "Notifications" : activeContent || demoSelection ? "Agent details" : "Overview"}
            notifications={sidebarSection === "notifications" && !!notificationDetail}
            onMain={handleOpenSidebarJobs}
            onNotifications={() => setNotificationDetail(null)}
          />
        )}
        {webSplit && settingsMounted && (
          <View style={[styles.sectionPane, sidebarSection !== "settings" && styles.hiddenSection]}>
            <SettingsScreen inModal active={sidebarSection === "settings"} historyBack={navigationHistory.goBack} restoreState={settingsRestore} onNavigationStateChange={setSettingsState} />
          </View>
        )}
        {sidebarSection === "settings" ? (
          webSplit ? null : <SettingsScreen inModal />
        ) : sidebarSection === "notifications" ? (
          <NotificationsPanel mode="screen" detailTarget={notificationDetail} onDetailTargetChange={setNotificationDetail} onBack={webSplit && navigationHistory.canGoBack ? navigationHistory.goBack : undefined} />
        ) : (
          <SplitDetailArea
            tree={isIosPhone || demoMode || connectionLoading ? null : split.tree}
            renderLeaf={renderLeaf}
            onRatioChange={split.handleSplitRatioChange}
            onFocusLeaf={(leafId) => {
              split.setFocusedLeafId(leafId)
              const content = focusedPaneContent(split.tree, leafId)
              if (content?.kind === "job") setFocusedShell({ kind: "job", slug: content.slug })
              else if (content?.kind === "process" || content?.kind === "terminal") setFocusedShell({ kind: "process", paneId: content.paneId })
            }}
            focusedLeafId={split.focusedLeafId}
            paneColors={split.paneColors}
            emptyContent={primaryContent}
            overlay={dropOverlay}
          />
        )}
      </View>
    </View>
  )

  if (Platform.OS !== "web") {
    return (
      <View style={[styles.screenRoot, isIosPhone && {
        opacity: regionsReady && bounds.width > 0 ? 1 : 0,
        paddingLeft: phoneInsets.left + phoneLayout.clearance.left,
        paddingRight: phoneInsets.right + phoneLayout.clearance.right,
        paddingTop: phoneLayout.clearance.top,
        paddingBottom: (isIosPhoneLandscape ? 0 : phoneInsets.bottom) + phoneLayout.clearance.bottom,
      }]}>
        {splitContent}
        {searchModal}

      </View>
    )
  }

  return (
    <View style={styles.screenRoot}>
      <DndContext
        sensors={split.sensors}
        onDragStart={split.handleDragStart}
        onDragMove={split.handleDragMove}
        onDragEnd={split.handleDragEnd}
        onDragCancel={split.handleDragCancel}
      >
        {splitContent}
        <DragOverlay dropAnimation={null}>{dragOverlayContent}</DragOverlay>
      </DndContext>
      {searchModal}

    </View>
  )
}

const styles = StyleSheet.create({
  sectionPane: { flex: 1, minHeight: 0 },
  hiddenSection: { display: "none" },
  navigationToolbar: { height: 40, borderBottomWidth: 1, borderBottomColor: colors.border, justifyContent: "center" },
  navigationBack: { alignSelf: "flex-start", flexDirection: "row", alignItems: "center", gap: 4, paddingHorizontal: spacing.md, height: 40 },
  navigationBackText: { color: colors.text, fontSize: 13, fontWeight: "600" },
  sidebarIconButtons: { flexDirection: "row", alignItems: "center", gap: 4 },
  sidebarIconButton: { width: 32, height: 36, alignItems: "center", justifyContent: "center" },
  screenRoot: { flex: 1, backgroundColor: colors.bg },
  container: { flex: 1, backgroundColor: colors.bg },
  mobileListContent: {
    padding: 0,
    paddingTop: 0,
    paddingBottom: spacing.lg,
  },
  webStartAgentRow: { marginHorizontal: spacing.xs, marginTop: spacing.lg, marginBottom: spacing.sm },
  startAgentRow: {
    marginHorizontal: spacing.xxl,
    marginTop: spacing.xl,
    marginBottom: spacing.xl,
  },
  portraitPageTitle: {
    color: colors.text,
    fontSize: 34,
    fontWeight: "700",
    letterSpacing: 0.2,
    paddingHorizontal: spacing.lg,
    paddingTop: spacing.xl,
    paddingBottom: spacing.md,
  },
  splitContainer: {
    flex: 1,
    flexDirection: "row",
    backgroundColor: colors.bg,
    overflow: "hidden",
  },
  listPane: {
    flexDirection: "column",
    borderRightWidth: 1,
    borderRightColor: colors.border,
    backgroundColor: colors.bg,
    overflow: "hidden",
  },
  sidebarHeader: {
    gap: 10,
    paddingHorizontal: 12,
    paddingBottom: 10,
    backgroundColor: colors.bg,
    borderBottomWidth: StyleSheet.hairlineWidth,
    borderBottomColor: colors.border,
    zIndex: 20,
  },
  sidebarTitleRow: {
    minHeight: 38,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
  },
  ipadBottomBarWrap: {
    position: "absolute",
    left: 0,
    right: 0,
    bottom: 0,
    zIndex: 30,
    paddingTop: 8,
    paddingHorizontal: 10,
  },
  scrollableSidebarTitle: {
    minHeight: 38,
    justifyContent: "center",
    marginBottom: 10,
  },
  sidebarSearchField: {
    height: 40,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 11,
    borderRadius: 12,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.border,
  },
  sidebarSearchInput: {
    flex: 1,
    color: colors.text,
    fontSize: 15,
    paddingVertical: 0,
  },
  sidebarSearchClearButton: {
    padding: 2,
  },
  listPaneScrollArea: {
    flex: 1,
    minHeight: 0,
    ...(Platform.OS === "web" ? { overflow: "hidden" as const } : {}),
  },
  listPaneBrand: {
    minWidth: 0,
    flex: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  listPaneBrandIcon: {
    width: 26,
    height: 26,
    borderRadius: 6,
  },
  listPaneBrandText: {
    color: colors.text,
    fontSize: 16,
    fontWeight: "700",
    flexShrink: 1,
  },
  ipadSidebarBrandText: {
    color: colors.text,
    fontSize: 28,
    fontWeight: "700",
    letterSpacing: 0.2,
    flexShrink: 1,
  },
  resizeHandle: {
    width: 5,
    backgroundColor: "transparent",
    marginLeft: -3,
    marginRight: -2,
    zIndex: 10,
    ...(Platform.OS === "web" ? { cursor: "col-resize" as any } : {}),
  },
  detailPane: {
    flex: 1,
    backgroundColor: colors.bg,
    overflow: "hidden",
  },
  emptyDetail: {
    flex: 1,
    justifyContent: "center",
    alignItems: "center",
  },
  emptyDetailText: {
    color: colors.textMuted,
    fontSize: 15,
  },
  loadingContainer: {
    justifyContent: "center",
    alignItems: "center",
    gap: spacing.md,
    paddingVertical: 60,
  },
  banner: {
    backgroundColor: colors.surface,
    padding: spacing.sm,
    alignItems: "center",
    borderBottomWidth: 1,
    borderBottomColor: colors.border,
  },
  bannerWarn: { backgroundColor: "#332800" },
  bannerText: { color: colors.textSecondary, fontSize: 12 },
  searchKeyboardRoot: {
    flex: 1,
  },
  searchBackdrop: {
    flex: 1,
    justifyContent: "flex-end",
    backgroundColor: "rgba(0,0,0,0.18)",
  },
  searchPanelWrap: {
    marginHorizontal: 12,
    marginBottom: 10,
  },
  searchPanelTouch: {
    borderRadius: 28,
  },
  searchPanel: {
    borderRadius: 28,
    backgroundColor: "rgba(24, 24, 24, 0.72)",
    borderWidth: 1,
    borderColor: "rgba(255, 255, 255, 0.18)",
    padding: 8,
    shadowColor: "#000000",
    shadowOpacity: 0.32,
    shadowRadius: 22,
    shadowOffset: { width: 0, height: 12 },
    elevation: 16,
  },
  searchField: {
    height: 44,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 12,
    borderRadius: 999,
    backgroundColor: "rgba(10, 10, 10, 0.62)",
    borderWidth: 1,
    borderColor: "rgba(255, 255, 255, 0.08)",
  },
  searchInput: {
    flex: 1,
    color: colors.text,
    fontSize: 16,
    paddingVertical: 0,
  },
  searchClearButton: {
    padding: 2,
  },
  mobileWebSearchBar: {
    minHeight: 52,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: spacing.md,
    backgroundColor: colors.bg,
    borderBottomWidth: 1,
    borderBottomColor: colors.border,
    zIndex: 20,
  },
  mobileWebSearchInput: {
    flex: 1,
    height: 38,
    color: colors.text,
    fontSize: 16,
    paddingHorizontal: 12,
    paddingVertical: 0,
    borderRadius: 10,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.border,
  },
  mobileWebSearchClose: {
    width: 32,
    height: 32,
    alignItems: "center",
    justifyContent: "center",
  },
  toast: {
    position: "absolute",
    left: 24,
    right: 24,
    bottom: 24,
    alignItems: "center",
    zIndex: 1000,
    elevation: 1000,
  },
  toastText: {
    maxWidth: 520,
    paddingHorizontal: spacing.md,
    paddingVertical: spacing.sm,
    borderRadius: 8,
    overflow: "hidden",
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.border,
    color: colors.text,
    fontSize: 13,
    fontWeight: "600" as const,
    textAlign: "center" as const,
  },
})
