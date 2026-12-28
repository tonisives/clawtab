import type { ComponentRef } from "react";
import { useMobileListAppearance, mobileListStyles } from "./ListAppearance";
import { agentAlertTitle, sessionSizeAlertLabel } from "../util/alert";
import { compactAgentSelectionLabel } from "../util/agent";
import { resourceLabel, splitResource } from "../machines/client";
import { MachineMark } from "../machines/Badge";
import { useCallback, useEffect, useRef, useState } from "react";
import { Animated, View, Text, TextInput, TouchableOpacity, StyleSheet, Platform, useWindowDimensions } from "react-native";
import type { DetectedProcess } from "../types/process";
import { resolveProcessAgentState } from "../types/process";
import { PopupMenu } from "./PopupMenu";
import { usePulse } from "./StatusBadge";
import { compactProcessQuery, processDisplayTitle, shortenPath, timeAgo } from "../util/format";
import { Tooltip } from "./Tooltip";
import { colors } from "../theme/colors";
import { radius, spacing } from "../theme/spacing";
import { JobKindIcon, kindForProcess } from "./JobKindIcon";

const isWeb = Platform.OS === "web";
const AGENT_ACTIVITY_WINDOW_MS = 8_000;
type GroupedRowPosition = "single" | "first" | "middle" | "last";

function AgentTimestamp({ timestamp, compact = false }: { timestamp: number; compact?: boolean }) {
  const [, refresh] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => refresh(value => value + 1), 30_000);
    return () => clearInterval(timer);
  }, []);
  if (!Number.isFinite(timestamp) || timestamp <= 0) return compact ? <Text style={styles.timestamp} accessibilityLabel="Activity time unavailable">—</Text> : null;
  const age = Math.max(0, Math.floor((Date.now() - timestamp) / 1000));
  const label = age < 60 ? "jn" : age < 3600 ? `${Math.floor(age / 60)}m`
    : age < 86400 ? `${Math.floor(age / 3600)}h` : `${Math.floor(age / 86400)}d`;
  const color = age < 3600 ? "#a7c88d" : age < 86400 ? "#e5c07b" : "#e88b8b";
  return <Text
    style={[styles.timestamp, compact ? { color, fontFamily: "monospace" } : null]}
    accessibilityLabel={timeAgo(new Date(Math.min(timestamp, Date.now())).toISOString())}
    numberOfLines={1}
  >{compact ? label : timeAgo(new Date(Math.min(timestamp, Date.now())).toISOString())}</Text>;
}

function groupedCardStyle(position?: GroupedRowPosition) {
  if (!isWeb || !position || position === "single") return null;
  if (position === "first") return { backgroundColor: colors.groupedSurface, borderBottomLeftRadius: 0, borderBottomRightRadius: 0 };
  if (position === "last") return { backgroundColor: colors.groupedSurface, borderTopLeftRadius: 0, borderTopRightRadius: 0 };
  return { backgroundColor: colors.groupedSurface, borderRadius: 0 };
}

export function ProcessCard({
  process,
  onPress,
  selected,
  softBorder,
  onStop,
  onRename,
  onSaveName,
  onTogglePin,
  pinned,
  autoYesActive,
  startRenameSignal,
  onRenameDraftChange,
  onRenameStateChange,
  renameShortcutHint = "Cmd+R",
  onMoveToWorkspace,
  moveToWorkspaceLabel,
  agentLabel,
  groupedPosition,
}: {
  process: DetectedProcess;
  onPress?: () => void;
  inGroup?: boolean;
  selected?: boolean | string;
  softBorder?: boolean;
  onStop?: () => void;
  onRename?: () => void;
  onSaveName?: (name: string) => void;
  onTogglePin?: () => void;
  pinned?: boolean;
  autoYesActive?: boolean;
  startRenameSignal?: number;
  onRenameDraftChange?: (value: string | null) => void;
  onRenameStateChange?: (editing: boolean) => void;
  renameShortcutHint?: string;
  onMoveToWorkspace?: () => void;
  moveToWorkspaceLabel?: string;
  agentLabel?: string | null;
  groupedPosition?: GroupedRowPosition;
}) {
  let mobileAppearance = useMobileListAppearance();
  const stackedAppearance = mobileAppearance || isWeb;
  const { width, height } = useWindowDimensions();
  const compactPhoneLandscape = Platform.OS === "ios" && !Platform.isPad && width > height;
  let modelLabel = agentLabel ?? (process.model_id ? compactAgentSelectionLabel(null, process.model_id, process.agent_effort) : null);
  const displayName = processDisplayTitle(process);
  const timestamp = Math.max(process.last_user_message_at ?? 0, process._last_user_message ?? 0)
    || process._last_activity || process._last_log_change
    || (process.session_started_at ? Date.parse(process.session_started_at) : 0);
  let subtitle = compactProcessQuery(process.last_query) ?? compactProcessQuery(process.first_query);
  const transient = process._transient_state;
  const listItemSubtitle = transient
    ? (transient === "starting" ? "Starting..." : "Stopping...")
    : subtitle;

  const agentState = process._agent_state;
  const [activityClock, setActivityClock] = useState(() => Date.now());
  const recentActivity = !transient && (
    activityClock - (process._last_log_change
      ?? (process.session_started_at ? Date.parse(process.session_started_at) : 0)) < AGENT_ACTIVITY_WINDOW_MS
  );
  const effectiveAgentState = resolveProcessAgentState(agentState, recentActivity);
  const alertSize = effectiveAgentState === "alert" ? sessionSizeAlertLabel(process._agent_alert) : null;
  const agentStatusLabel = effectiveAgentState === "alert"
    ? `${agentAlertTitle(process._agent_alert)}${process._agent_alert ? `: ${process._agent_alert}` : ""}`
    : effectiveAgentState === "asking"
      ? "Question"
      : effectiveAgentState === "working"
        ? "Working"
        : effectiveAgentState === "background"
          ? "Waiting on background work"
          : "Finished";
  const agentStatusIcon = effectiveAgentState === "alert" || effectiveAgentState === "asking" ? "!" : effectiveAgentState === "working" ? "*" : effectiveAgentState === "background" ? "\u25cc" : "\u2713";
  const agentStatusStyle = effectiveAgentState === "alert"
    ? styles.statusIconAlert
    : effectiveAgentState === "asking"
      ? styles.statusIconQuestion
      : effectiveAgentState === "working" || effectiveAgentState === "background"
        ? autoYesActive ? styles.statusIconAutoYesWorking : styles.statusIconWorking
        : styles.statusIconFinished;

  const workingPulse = usePulse(effectiveAgentState === "working" && !transient);
  const [menuOpen, setMenuOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editValue, setEditValue] = useState("");
  const menuBtnRef = useRef<any>(null);
  const editInputRef = useRef<ComponentRef<typeof TextInput>>(null);
  const [menuPos, setMenuPos] = useState<{ top: number; left: number } | null>(null);

  const canRename = !!(onRename || onSaveName) && !transient;

  useEffect(() => {
    if (agentState === "alert" || agentState === "asking" || agentState === "working" || agentState === "background" || transient) return;
    setActivityClock(Date.now());
    const timer = setInterval(() => setActivityClock(Date.now()), 2_000);
    return () => clearInterval(timer);
  }, [agentState, process._last_log_change, transient]);

  const startEditing = useCallback(() => {
    if (!canRename) return;
    const initialValue = process.display_name ?? process.pane_title ?? "";
    setEditValue(initialValue);
    setEditing(true);
    setMenuOpen(false);
    onRenameStateChange?.(true);
    onRenameDraftChange?.(initialValue);
    setTimeout(() => { editInputRef.current?.focus(); }, 0);
  }, [canRename, onRenameDraftChange, onRenameStateChange, process.display_name, process.pane_title]);

  const commitEdit = useCallback(() => {
    setEditing(false);
    onRenameStateChange?.(false);
    const trimmed = editValue.trim();
    if (onSaveName) {
      onSaveName(trimmed || (process.display_name ?? ""));
    } else if (onRename) {
      onRename();
    }
    onRenameDraftChange?.(null);
  }, [editValue, onRename, onRenameDraftChange, onRenameStateChange, onSaveName, process.display_name]);

  const cancelEdit = useCallback(() => {
    setEditing(false);
    onRenameStateChange?.(false);
    onRenameDraftChange?.(null);
  }, [onRenameDraftChange, onRenameStateChange]);

  const lastStartRenameSignalRef = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (startRenameSignal === lastStartRenameSignalRef.current) return;
    lastStartRenameSignalRef.current = startRenameSignal;
    if (typeof startRenameSignal === "number" && startRenameSignal > 0) {
      startEditing();
    }
  }, [startEditing, startRenameSignal]);

  useEffect(() => {
    if (!editing || !isWeb) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      cancelEdit();
    };
    const handlePointerDown = (event: MouseEvent) => {
      const input = editInputRef.current as unknown as HTMLElement | null;
      if (input?.contains(event.target as Node)) return;
      cancelEdit();
    };
    document.addEventListener("keydown", handleKeyDown, true);
    document.addEventListener("mousedown", handlePointerDown, true);
    return () => {
      document.removeEventListener("keydown", handleKeyDown, true);
      document.removeEventListener("mousedown", handlePointerDown, true);
    };
  }, [cancelEdit, editing]);

  const statusIndicator = transient ? (
    <View style={[
      styles.statusDot,
      transient === "starting" ? styles.statusDotStarting : styles.statusDotStopping,
    ]} />
  ) : (
    <Tooltip label={agentStatusLabel}>
      <Animated.Text
        accessibilityLabel={agentStatusLabel}
        style={[styles.statusIcon, agentStatusStyle, alertSize ? styles.statusIconWithSize : null, workingPulse]}
      >
        {agentStatusIcon}{alertSize ? ` ${alertSize}` : ""}
      </Animated.Text>
    </Tooltip>
  );

  const canMoveToWorkspace = !!onMoveToWorkspace && !!moveToWorkspaceLabel && !transient;
  const showMenu = (onStop || onRename || onSaveName || onTogglePin || canMoveToWorkspace) && !transient;
  const kind = kindForProcess(process);
  let managed = resourceLabel(process.pane_id).startsWith("managed:");
  let machineId = process.machine_id ?? splitResource(process.pane_id)?.machine;
  const openMenu = useCallback((e?: any) => {
    if (!showMenu || editing) return;
    if (isWeb) {
      const node = e?.currentTarget ?? e?.target;
      if (node?.getBoundingClientRect) {
        const rect = node.getBoundingClientRect();
        setMenuPos({ top: rect.bottom + 4, left: rect.right });
      }
    } else if (e?.nativeEvent) {
      setMenuPos({
        top: e.nativeEvent.pageY ?? 44,
        left: e.nativeEvent.pageX ?? 12,
      });
    }
    setMenuOpen(true);
  }, [editing, showMenu]);

  const paneMark = (
    <View style={[styles.paneIcon, compactPhoneLandscape && styles.paneIconCompact]}>
      <View style={[styles.agentIcon, compactPhoneLandscape && styles.agentIconCompact]}>
        <JobKindIcon kind={kind} size={compactPhoneLandscape ? 16 : 32} />
        {machineId ? <View style={[styles.machineOverlay, compactPhoneLandscape && styles.machineOverlayCompact]}>
          <MachineMark machineId={machineId} />
        </View> : null}
      </View>
      {managed ? <Tooltip label="Shell session"><JobKindIcon kind="shell" size={14} bare /></Tooltip>
        : <Text style={styles.paneId} numberOfLines={1} ellipsizeMode="tail">{process.pane_label ?? resourceLabel(process.pane_id)}</Text>}
    </View>
  );
  const titleControls = (
    <View style={styles.titleControls}>
      {!editing && !stackedAppearance ? <AgentTimestamp timestamp={timestamp} /> : null}
      {showMenu && !editing && !stackedAppearance ? (
        <TouchableOpacity
          ref={menuBtnRef}
          onPress={(e: any) => {
            e.stopPropagation();
            if (menuOpen) setMenuOpen(false);
            else openMenu(e);
          }}
          style={styles.moreBtn}
          activeOpacity={0.6}
          hitSlop={{ top: 8, bottom: 8, left: 8, right: 8 }}
        >
          <Text style={styles.moreBtnText}>{"\u2026"}</Text>
        </TouchableOpacity>
      ) : null}
      {statusIndicator}
      {autoYesActive && !transient ? <View style={styles.autoYesDot} /> : null}
    </View>
  );

  return (
    <View style={[styles.processCard, mobileAppearance ? mobileListStyles.row : null, softBorder && !selected ? styles.processCardSoftBorder : null, mobileAppearance ? null : groupedCardStyle(groupedPosition), selected ? styles.processCardSelected : null]}>
      <TouchableOpacity
        style={[styles.processRow, compactPhoneLandscape && styles.processRowCompact]}
        onPress={editing ? undefined : onPress}
        onLongPress={openMenu}
        activeOpacity={0.7}
      >
        {compactPhoneLandscape ? <View style={styles.compactTopRow}>{paneMark}</View> : paneMark}
        <View style={styles.contentRow}>
          <View style={styles.processInfo}>
            <View style={styles.titleRow}>
              {editing ? (
                <TextInput
                  ref={editInputRef}
                  value={editValue}
                  onChangeText={(value) => {
                    setEditValue(value);
                    onRenameDraftChange?.(value);
                  }}
                  onSubmitEditing={commitEdit}
                  onBlur={cancelEdit}
                  onKeyPress={(e: any) => {
                    if (e?.key === "Escape") cancelEdit();
                  }}
                  style={styles.editInput}
                  placeholder={shortenPath(process.cwd)}
                  placeholderTextColor={colors.textMuted}
                  selectTextOnFocus
                />
              ) : (
                <Text style={[styles.processName, transient === "stopping" && { opacity: 0.5 }]} numberOfLines={1}>
                  {displayName}
                </Text>
              )}
              {!stackedAppearance ? titleControls : null}
            </View>
            {!editing ? (
              <View style={styles.processMeta}>
                <Text style={[styles.queryPreview, transient ? styles.transientPreview : null]} numberOfLines={1}>
                  {listItemSubtitle}
                </Text>
                {modelLabel && !stackedAppearance ? <Text style={styles.agentText} numberOfLines={1}>{modelLabel}</Text> : null}
              </View>
            ) : null}
          </View>
          {stackedAppearance ? (
            <View style={styles.metadataStack}>
              {titleControls}
              {!editing ? <AgentTimestamp timestamp={timestamp} compact /> : null}
              {!editing && isWeb && showMenu ? (
                <TouchableOpacity ref={menuBtnRef} onPress={(e: any) => { e.stopPropagation(); openMenu(e); }} style={styles.moreBtn} accessibilityRole="button" accessibilityLabel="Agent menu">
                  <Text style={styles.moreBtnText}>{"\u2026"}</Text>
                </TouchableOpacity>
              ) : !editing && modelLabel ? <Text style={styles.agentText} numberOfLines={1}>{modelLabel}</Text> : null}
            </View>
          ) : null}
        </View>
      </TouchableOpacity>
      {menuOpen && (onStop || onRename || onSaveName || onTogglePin || canMoveToWorkspace) && (
        <PopupMenu
          triggerRef={menuBtnRef}
          position={menuPos}
          nativePlacement="above"
          onClose={() => setMenuOpen(false)}
          items={[
            ...(isWeb && process.model_id ? [{ type: "item" as const, label: [process.model_id, process.agent_effort].filter(Boolean).join(" · "), disabled: true, onPress: () => {} }, { type: "separator" as const }] : []),
            ...(onTogglePin ? [{ type: "item" as const, label: pinned ? "Unpin" : "Pin", onPress: () => { onTogglePin(); setMenuOpen(false); } }] : []),
            ...(onTogglePin && (canRename || canMoveToWorkspace || onStop) ? [{ type: "separator" as const }] : []),
            ...(canRename ? [{ type: "item" as const, label: "Rename", hint: renameShortcutHint, onPress: () => { startEditing(); } }] : []),
            ...(canMoveToWorkspace ? [{ type: "item" as const, label: moveToWorkspaceLabel!, onPress: () => { onMoveToWorkspace!(); setMenuOpen(false); } }] : []),
            ...((canRename || canMoveToWorkspace) && onStop ? [{ type: "separator" as const }] : []),
            ...(onStop ? [{ type: "item" as const, label: "Stop", onPress: () => { onStop(); setMenuOpen(false); }, color: colors.danger }] : []),
          ]}
        />
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  processCard: {
    backgroundColor: colors.surface,
    borderRadius: isWeb ? 28 : radius.md,
    padding: spacing.md,
    borderWidth: 1,
    borderColor: colors.border,
    opacity: 0.7,
    position: "relative",
    overflow: "hidden",
    ...(Platform.OS !== "web"
      ? {
          borderRadius: 0,
          borderWidth: 0,
          borderBottomWidth: StyleSheet.hairlineWidth,
          borderBottomColor: colors.borderLight,
          opacity: 1,
          paddingVertical: spacing.lg,
        }
      : {}),
  },
  processCardSelected: {
    backgroundColor: colors.accentBg,
    opacity: 1,
    borderColor: colors.borderLight,
  },
  processCardSoftBorder: {
    borderColor: colors.accent + "55",
    borderWidth: 1,
  },
  processRow: { flexDirection: "row", alignItems: "center", gap: spacing.md },
  processRowCompact: { flexDirection: "column", alignItems: "stretch", gap: 4 },
  compactTopRow: { flexDirection: "row", alignItems: "center", justifyContent: "space-between", minWidth: 0 },
  processInfo: { flex: 1, gap: 2, minWidth: 0 },
  contentRow: { flex: 1, flexDirection: "row", alignItems: "center", minWidth: 0 },
  metadataStack: { alignItems: "flex-end", flexShrink: 0, gap: 4, marginLeft: spacing.sm, maxWidth: 130 },
  processName: { color: colors.text, fontSize: 16, fontWeight: "500", flex: 1 },
  titleRow: {
    flexDirection: "row",
    alignItems: "center",
    minWidth: 0,
  },
  titleControls: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    marginLeft: spacing.sm,
  },
  timestamp: { color: colors.textMuted, fontSize: 12, flexShrink: 0 },
  editInput: {
    color: colors.text,
    fontSize: 16,
    fontWeight: "500",
    padding: 0,
    margin: 0,
    borderWidth: 0,
    outlineStyle: "none" as any,
    backgroundColor: "transparent",
    minWidth: 0,
    flex: 1,
  },
  queryPreview: {
    color: colors.textSecondary,
    fontSize: 13,
    flexShrink: 1,
  },
  processMeta: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    minWidth: 0,
  },
  agentText: {
    color: colors.accent,
    fontSize: 12,
    fontFamily: "monospace",
    marginLeft: "auto",
    flexShrink: 0,
    maxWidth: 130,
  },
  paneIcon: {
    width: 40,
    alignItems: "center",
    gap: 3,
    flexShrink: 0,
  },
  paneIconCompact: { width: "auto", flexDirection: "row", alignItems: "center", gap: 6, minWidth: 0 },
  agentIcon: {
    width: 32,
    height: 32,
    position: "relative",
  },
  agentIconCompact: { width: 16, height: 16 },
  machineOverlay: {
    position: "absolute",
    top: -3,
    right: -4,
    width: 14,
    height: 14,
    borderRadius: 7,
    alignItems: "center",
    justifyContent: "center",
    backgroundColor: colors.surface,
  },
  machineOverlayCompact: { width: 10, height: 10, right: -6 },
  paneId: {
    maxWidth: 42,
    fontSize: 10,
    color: colors.textMuted,
    fontFamily: "monospace",
    fontStyle: "normal",
  },
  transientPreview: {
    fontStyle: "normal",
  },
  statusDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
    backgroundColor: colors.statusRunning,
    flexShrink: 0,
  },
  statusDotStarting: {
    backgroundColor: colors.accent,
    opacity: 0.5,
  },
  statusDotStopping: {
    backgroundColor: colors.textMuted,
    opacity: 0.5,
  },
  statusIcon: {
    minWidth: 16,
    flexShrink: 0,
    fontSize: 14,
    lineHeight: 16,
    fontWeight: "800",
    textAlign: "center",
  },
  statusIconWithSize: {
    width: "auto",
    flexShrink: 0,
    fontSize: 12,
  },
  statusIconWorking: {
    color: "#64d2ff",
  },
  statusIconAutoYesWorking: {
    color: colors.warning,
  },
  statusIconAlert: {
    color: "#ff8700",
  },
  statusIconQuestion: {
    color: colors.warning,
  },
  statusIconFinished: {
    color: colors.success,
  },
  autoYesDot: {
    width: 8,
    height: 8,
    borderRadius: 4,
    backgroundColor: colors.warning,
  },
  moreBtn: {
    width: 24,
    height: 24,
    justifyContent: "center",
    alignItems: "center",
  },
  moreBtnText: {
    color: colors.textSecondary,
    fontSize: 14,
    lineHeight: 14,
  },
});
