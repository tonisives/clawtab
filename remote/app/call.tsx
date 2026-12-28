import { useRef, useState, type ComponentRef } from "react"
import { KeyboardAvoidingView, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from "react-native"
import { Ionicons } from "@expo/vector-icons"
import { Redirect, useRouter } from "expo-router"
import { useSafeAreaInsets } from "react-native-safe-area-context"
import { resourceKey } from "@clawtab/shared"
import { ShellSurface } from "../src/components/ShellSurface"
import { hangUp, muteCall, sayInCall, useCalls, type Call } from "../src/lib/calls"
import { processRoute } from "../src/lib/notificationRoutes"
import { colors } from "../src/theme/colors"

let status: Record<Call["phase"], string> = {
  ringing: "Ringing",
  connecting: "Connecting",
  listening: "Listening",
  thinking: "Thinking",
  speaking: "Speaking",
  ended: "Call ended",
}

let CallScreen = () => {
  let call = useCalls((state) => state.call)
  let router = useRouter()
  let insets = useSafeAreaInsets()
  let captions = useRef<ComponentRef<typeof ScrollView>>(null)
  let [text, setText] = useState("")
  if (!call) return <Redirect href="/" />
  let ended = call.phase === "ended"
  let pane = call.pane ? resourceKey(call.machine, call.pane) : null
  let close = () => router.canGoBack() ? router.back() : router.replace("/")
  let send = () => {
    if (!text.trim()) return
    sayInCall(text)
    setText("")
  }
  return <KeyboardAvoidingView behavior="padding" style={[styles.root, { paddingTop: insets.top + 8 }]}>
    <View style={styles.header}>
      <Text style={styles.title} numberOfLines={2}>{call.title}</Text>
      <Text style={styles.detail} numberOfLines={1}>{call.agent} · {call.muted && !ended ? "Muted" : status[call.phase]}</Text>
    </View>
    <View style={styles.terminal}>{pane && <ShellSurface paneId={pane} />}</View>
    <ScrollView ref={captions} style={styles.captions} contentContainerStyle={styles.captionList} onContentSizeChange={() => captions.current?.scrollToEnd()}>
      {call.captions.map((caption, index) => <Text key={index} style={[styles.caption, caption.who !== "agent" && styles.mine]}>
        {caption.who === "sent" ? `Sent to the agent: ${caption.text}` : caption.text}
      </Text>)}
      {call.error && <Text style={[styles.caption, styles.error]}>{call.error}</Text>}
    </ScrollView>
    {!ended && <TextInput
      value={text}
      onChangeText={setText}
      onSubmitEditing={send}
      placeholder="Type instead"
      placeholderTextColor={colors.textMuted}
      returnKeyType="send"
      submitBehavior="submit"
      style={styles.input}
    />}
    <View style={[styles.actions, { paddingBottom: insets.bottom + 12 }]}>
      {ended ? <>
        <Action icon="close" label="Close" onPress={close} />
        {pane && <Action icon="terminal-outline" label="Open agent" onPress={() => router.replace(processRoute(pane))} />}
      </> : <>
        <Action icon={call.muted ? "mic-off" : "mic"} label={call.muted ? "Unmute" : "Mute"} active={call.muted} onPress={() => muteCall(!call.muted)} />
        <Action icon="call" label="Hang up" danger onPress={hangUp} />
      </>}
    </View>
  </KeyboardAvoidingView>
}
export default CallScreen

type ActionProps = { icon: keyof typeof Ionicons.glyphMap; label: string; onPress: () => void; danger?: boolean; active?: boolean }
let Action = ({ icon, label, onPress, danger, active }: ActionProps) => <Pressable
  accessibilityRole="button"
  accessibilityLabel={label}
  onPress={onPress}
  style={({ pressed }) => [styles.action, active && styles.active, danger && styles.danger, pressed && styles.pressed]}
>
  <Ionicons name={icon} size={26} color={active ? colors.bg : "#fff"} style={danger && styles.hangUp} />
</Pressable>

let styles = StyleSheet.create({
  root: { flex: 1, backgroundColor: colors.bg },
  header: { paddingHorizontal: 20, paddingBottom: 12, gap: 4 },
  title: { color: colors.text, fontSize: 20, fontWeight: "600" },
  detail: { color: colors.textSecondary, fontSize: 14 },
  terminal: { flex: 1, minHeight: 0 },
  captions: { flexGrow: 0, maxHeight: "32%" },
  captionList: { paddingHorizontal: 20, paddingVertical: 14, gap: 8 },
  caption: { color: colors.text, fontSize: 17, lineHeight: 23 },
  mine: { color: colors.textSecondary },
  error: { color: colors.danger },
  input: { marginHorizontal: 16, minHeight: 44, borderRadius: 22, paddingHorizontal: 16, fontSize: 16, color: colors.text, backgroundColor: colors.surface },
  actions: { flexDirection: "row", justifyContent: "center", gap: 40, paddingTop: 16 },
  action: { width: 64, height: 64, borderRadius: 32, alignItems: "center", justifyContent: "center", backgroundColor: colors.groupedSurface },
  active: { backgroundColor: "#fff" },
  danger: { backgroundColor: colors.danger },
  hangUp: { transform: [{ rotate: "135deg" }] },
  pressed: { opacity: 0.65 },
})
