import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { AccessibilityInfo, Animated, Easing, Modal, Pressable, ScrollView, StyleSheet, Text, View, useWindowDimensions } from "react-native";
import { useNavigation } from "expo-router";
import { Ionicons } from "@expo/vector-icons";
import { colors, compactPath, SegmentedControl, type PaneOverviewMenuItem } from "@clawtab/shared";
import { DEMO_PROCESSES } from "../demo/data";
import { confirm } from "../lib/platform";
import { useJobsStore } from "../store/jobs";
import { MessageAgentSheet } from "./MessageAgentSheet";

export type NotificationChromeMessage = {
  id: string;
  title: string;
  detail: string;
  pinned: boolean;
  pane?: string | null;
  cwd?: string | null;
  model?: string | null;
  window?: string | null;
  can_ignore: boolean;
  agent_ignored: boolean;
  job?: string | null;
  job_ignored: boolean;
};

export type NotificationChromeState = {
  screen: "list" | "message" | "tasks" | "settings";
  counter: string;
  pending: number;
  canNavigate: boolean;
  reply: boolean;
  arrival?: number;
  message?: NotificationChromeMessage | null;
};

function useArrivalPulse(arrival = 0) {
  const pulse = useRef(new Animated.Value(0)).current;
  const previous = useRef(arrival);
  const [reducedMotion, setReducedMotion] = useState(true);
  useEffect(() => {
    if (previous.current === arrival) return;
    previous.current = arrival;
    let disposed = false;
    void AccessibilityInfo.isReduceMotionEnabled().then(reduceMotion => {
      if (disposed) return;
      pulse.stopAnimation(); pulse.setValue(0);
      const timing = (toValue: number) => Animated.timing(pulse, { toValue, duration: 500,
        easing: Easing.bezier(0.22, 1, 0.36, 1), useNativeDriver: true });
      Animated.sequence([timing(1), timing(0)]).start();
      // Reduce motion uses the same opacity cue without the small scale pulse.
      setReducedMotion(reduceMotion);
    });
    return () => { disposed = true; pulse.stopAnimation(); };
  }, [arrival, pulse]);
  return useMemo(() => ({ opacity: pulse.interpolate({ inputRange: [0, 1], outputRange: [1, 0.5] }),
    transform: [{ scale: reducedMotion ? 1 : pulse.interpolate({ inputRange: [0, 1], outputRange: [1, 1.06] }) }] }), [pulse, reducedMotion]);
}

export const initialNotificationChrome: NotificationChromeState = {
  screen: "list", counter: "Notifications", pending: 0, canNavigate: false, reply: false,
};

function Query({ label, value }: { label: string; value?: string | null }) {
  if (!value?.trim()) return null;
  return <View style={styles.query}>
    <Text style={styles.label}>{label}</Text>
    <Text style={styles.queryText} selectable numberOfLines={12}>{value.trim()}</Text>
  </View>;
}

export function NotificationChrome({ state, send, bottom, enabled, demo = false }: {
  state: NotificationChromeState;
  send: (action: string, id?: string) => void;
  bottom: number;
  enabled: boolean;
  demo?: boolean;
}) {
  const navigation = useNavigation();
  const { width } = useWindowDimensions();
  const [menuOpen, setMenuOpen] = useState(false);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const { counter, canNavigate, pending } = state;
  const message = state.screen === "message" ? state.message ?? null : null;
  const expanded = message !== null && expandedId === message.id;
  const pane = message?.pane;
  const live = useJobsStore(store => pane ? store.detectedProcesses.find(process => process.pane_id === pane) : undefined);
  const process = demo ? DEMO_PROCESSES.find(process => process.pane_id === pane) : live;
  const pulseStyle = useArrivalPulse(state.arrival);
  const closeMenu = useCallback(() => setMenuOpen(false), []);
  useLayoutEffect(() => {
    if (!enabled) return;
    navigation.setOptions({
      headerShown: true,
      headerLeft: () => <Pressable accessibilityRole="button" accessibilityLabel="Message menu" onPress={() => setMenuOpen(true)} hitSlop={12}>
        <Animated.View style={message ? pulseStyle : undefined}><Ionicons name="ellipsis-horizontal" size={24} color={colors.text} /></Animated.View>
      </Pressable>,
      headerTitle: () => message
        ? <Pressable accessibilityRole="button" accessibilityLabel={[message.title, message.detail].filter(Boolean).join(", ")}
            accessibilityHint="Shows the first and latest query" accessibilityState={{ expanded }} accessibilityValue={{ text: counter }}
            accessibilityActions={canNavigate ? [{ name: "previous", label: "Previous message" }, { name: "next", label: "Next message" }] : []}
            onAccessibilityAction={event => send(event.nativeEvent.actionName)}
            hitSlop={8} onPress={() => setExpandedId(expanded ? null : message.id)} style={[styles.title, { maxWidth: Math.min(480, width - 144) }]}>
            <Text numberOfLines={1} style={styles.titleText}>{message.title}</Text>
            {message.detail || message.pinned ? <View style={styles.detail}>
              {message.pinned ? <Ionicons name="pin" size={11} color={colors.textSecondary} /> : null}
              <Text numberOfLines={1} style={styles.detailText}>{message.detail}</Text>
            </View> : null}
          </Pressable>
        : <Pressable accessibilityRole="button" accessibilityLabel="Pending notifications" hitSlop={8} onPress={() => send("list")}>
            <Animated.View style={pulseStyle}><Text accessibilityLiveRegion="polite" style={styles.counter}>{counter}</Text></Animated.View>
          </Pressable>,
    });
  }, [enabled, navigation, send, counter, canNavigate, pulseStyle, message, expanded, width]);

  if (!enabled) return null;
  const item = (title: string, onPress: () => void): PaneOverviewMenuItem => ({ title, onPress: () => { closeMenu(); onPress(); } });
  const menu = [
    item(pending ? `Pending notifications (${pending})` : "Pending notifications", () => send("list")),
    item("Tasks", () => send("tasks")),
  ];
  if (message && !demo) {
    const { id } = message;
    if (message.can_ignore) menu.push(message.agent_ignored
      ? item("Stop ignoring agent", () => send("unignore_agent", id))
      : item("Ignore agent", () => confirm("Ignore agent?", "Hide notifications from this agent until you stop ignoring it in the Ignored agents list.", () => send("ignore_agent", id))));
    if (message.job) menu.push(item(message.job_ignored ? "Notify on successful runs" : "Ignore successful runs", () => send("toggle_job_success", id)));
    menu.push(item("Dismiss notification", () => send("dismiss", id)));
  }
  const details = [process?.model_id ?? message?.model, compactPath(process?.cwd ?? message?.cwd)].filter(Boolean).join(" · ");
  return <>
    {state.screen === "message" && !state.reply && !demo ? <View style={{ padding: 12, paddingBottom: Math.max(12, bottom), backgroundColor: colors.bg }}>
      <SegmentedControl label="Message actions" value={null} stretch
        options={[{ value: "open", label: "Open" }, { value: "got_it", label: "Got it" }, { value: "reply", label: "Reply" }]}
        onChange={send} style={{ alignSelf: "stretch" }} />
    </View> : null}
    {expanded ? <View style={StyleSheet.absoluteFill}>
      <Pressable accessibilityRole="button" accessibilityLabel="Collapse message details" onPress={() => setExpandedId(null)} style={StyleSheet.absoluteFill} />
      <ScrollView style={styles.panel} contentContainerStyle={styles.panelContent}>
        <Text style={styles.fullTitle} selectable>{message.title}</Text>
        <Query label="First query" value={process?.first_query} />
        {process?.last_query !== process?.first_query ? <Query label="Latest query" value={process?.last_query} /> : null}
        {details ? <Text style={styles.label} selectable>{details}</Text> : null}
      </ScrollView>
    </View> : null}
    {menuOpen && message && pane && !demo
      ? <MessageAgentSheet key={pane} paneId={pane} message={message} process={process} menu={menu} onClose={closeMenu} />
      : <Modal transparent visible={menuOpen} animationType="fade" onRequestClose={closeMenu}>
        <Pressable onPress={closeMenu} style={styles.backdrop}>
          <View accessibilityViewIsModal style={styles.menu}>
            {menu.map(row => <Pressable key={row.title} accessibilityRole="button" onPress={row.onPress} style={{ padding: 16 }}>
              <Text style={{ color: colors.text, fontSize: 16 }}>{row.title}</Text>
            </Pressable>)}
          </View>
        </Pressable>
      </Modal>}
  </>;
}

const styles = StyleSheet.create({
  title: { alignItems: "center" },
  titleText: { color: colors.text, fontSize: 15, lineHeight: 20, fontWeight: "600" },
  detail: { flexDirection: "row", alignItems: "center", gap: 4 },
  detailText: { color: colors.textSecondary, fontSize: 12, lineHeight: 16, flexShrink: 1 },
  counter: { color: colors.text, fontSize: 16, fontWeight: "600" },
  panel: { flexGrow: 0, maxHeight: "60%", backgroundColor: colors.bg, borderBottomWidth: 1, borderBottomColor: colors.border },
  panelContent: { paddingHorizontal: 16, paddingTop: 8, paddingBottom: 16, gap: 12 },
  fullTitle: { color: colors.text, fontSize: 15, lineHeight: 20, fontWeight: "600" },
  query: { gap: 4 },
  label: { color: colors.textSecondary, fontSize: 12, lineHeight: 16 },
  queryText: { color: colors.text, fontSize: 14, lineHeight: 20 },
  backdrop: { flex: 1, backgroundColor: "#00000080", justifyContent: "center", padding: 24 },
  menu: { backgroundColor: colors.surface, borderRadius: 16, padding: 8, borderWidth: 1, borderColor: colors.border },
});
