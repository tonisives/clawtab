import { useEffect, useMemo, useState } from "react";
import { ActivityIndicator, Modal, Pressable, StyleSheet, Text, View } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { colors } from "@clawtab/shared";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { downloadMessageFile, messageFileDocument, type MessageFile } from "../lib/messageFile";
import { MessageFileContent, saveIcon, saveLabel, saveMessageFile } from "./MessageFileContent";

export type OpenedFile = { id: string; index: number; name: string };

type Props = {
  file: OpenedFile;
  command: (command: Record<string, unknown>) => Promise<unknown>;
  onClose: () => void;
};

export function MessageFileViewer({ file, command, onClose }: Props) {
  // A provider inside a web modal measures the slide animation as an inset.
  const insets = useSafeAreaInsets();
  const [loaded, setLoaded] = useState<MessageFile | null>(null);
  const [progress, setProgress] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let cancelled = false;
    setLoaded(null); setProgress(0); setError(null);
    downloadMessageFile(command, file, setProgress, () => cancelled)
      .then(value => { if (!cancelled) setLoaded(value); })
      .catch(failure => { if (!cancelled) setError(failure instanceof Error ? failure.message : String(failure)); });
    return () => { cancelled = true; };
  }, [command, file, attempt]);
  const document = useMemo(() => loaded && messageFileDocument(loaded), [loaded]);
  const save = () => {
    if (loaded) saveMessageFile(loaded).catch(failure => setError(failure instanceof Error ? failure.message : String(failure)));
  };
  return <Modal visible animationType="slide" onRequestClose={onClose}>
    <View style={[styles.screen, { paddingTop: insets.top, paddingBottom: insets.bottom, paddingLeft: insets.left, paddingRight: insets.right }]}>
      <View style={styles.header}>
        <Pressable onPress={onClose} style={styles.button} accessibilityRole="button" accessibilityLabel="Close file">
          <Ionicons name="close" size={24} color={colors.text} />
        </Pressable>
        <Text style={styles.name} numberOfLines={1} ellipsizeMode="middle">{file.name}</Text>
        <Pressable onPress={save} disabled={!loaded} style={[styles.button, !loaded && styles.disabled]} accessibilityRole="button" accessibilityLabel={saveLabel}>
          <Ionicons name={saveIcon} size={22} color={colors.text} />
        </Pressable>
      </View>
      {error ? <View style={styles.center}>
        <Text style={styles.status}>{error}</Text>
        <Pressable onPress={() => setAttempt(value => value + 1)} style={styles.retry} accessibilityRole="button"><Text style={styles.retryText}>Try again</Text></Pressable>
      </View> : loaded ? <MessageFileContent file={loaded} document={document} onError={setError} />
        : <View style={styles.center} accessibilityLiveRegion="polite">
          <ActivityIndicator color={colors.textMuted} />
          <Text style={styles.status}>{Math.round(progress * 100)}%</Text>
        </View>}
    </View>
  </Modal>;
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: "#161616" },
  header: { flexDirection: "row", alignItems: "center", minHeight: 48, borderBottomWidth: 1, borderBottomColor: colors.border },
  button: { width: 48, height: 48, alignItems: "center", justifyContent: "center" },
  disabled: { opacity: 0.4 },
  name: { flex: 1, color: colors.text, fontSize: 16, fontWeight: "600", textAlign: "center" },
  center: { flex: 1, alignItems: "center", justifyContent: "center", gap: 12, padding: 24 },
  status: { color: colors.textMuted, fontSize: 14, textAlign: "center" },
  retry: { minHeight: 44, paddingHorizontal: 16, justifyContent: "center" },
  retryText: { color: colors.accent, fontSize: 16, fontWeight: "600" },
});
