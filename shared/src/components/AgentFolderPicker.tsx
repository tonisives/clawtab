import { useState } from "react";
import { Platform, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from "react-native";
import { colors } from "../theme/colors";
import { spacing } from "../theme/spacing";
import { folderLabel } from "../util/agentFolder";

export function AgentFolderChips({ folder, options, onSelect, onOther }: {
  folder: string;
  options: string[];
  onSelect: (path: string) => void;
  onOther: () => void;
}) {
  // Keep the order while the menu is open, so a tapped folder does not jump.
  let [shown] = useState(options);
  let current = folderLabel(folder);
  return (
    <View style={styles.footer}>
      <View style={styles.headingRow}>
        <Text style={styles.heading}>Folder</Text>
        <Pressable accessibilityRole="button" accessibilityLabel="Choose another folder" onPress={onOther} hitSlop={12}>
          <Text style={styles.selectedText}>Other…</Text>
        </Pressable>
      </View>
      <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.row} keyboardShouldPersistTaps="handled">
        {shown.map((path) => {
          let selected = folderLabel(path) === current;
          return (
            <Pressable key={path} accessibilityRole="radio" accessibilityLabel={`Start in ${folderLabel(path)}`} accessibilityState={{ selected }} onPress={() => onSelect(path)} style={[styles.chip, selected && styles.selected]}>
              <Text numberOfLines={1} ellipsizeMode="head" style={[styles.text, selected && styles.selectedText]}>{folderLabel(path)}</Text>
            </Pressable>
          );
        })}
      </ScrollView>
    </View>
  );
}

export function AgentFolderForm({ folder, options, onSave, onDone }: {
  folder: string;
  options: string[];
  onSave: (path: string) => Promise<void>;
  onDone: () => void;
}) {
  let [path, setPath] = useState(folder);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState<string | null>(null);
  let save = async (value: string) => {
    if (busy || !value.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await onSave(value);
      onDone();
    } catch (error) {
      setError(error instanceof Error ? error.message : "Could not open this folder.");
      setBusy(false);
    }
  };
  return (
    <View style={styles.form}>
      <View style={styles.inputRow}>
        <TextInput accessibilityLabel="Agent folder" value={path} onChangeText={setPath} onSubmitEditing={() => void save(path)} editable={!busy} autoFocus selectTextOnFocus autoCapitalize="none" autoCorrect={false} returnKeyType="done" placeholder="~/project" placeholderTextColor={colors.textSecondary} style={styles.input} />
        <Pressable accessibilityRole="button" disabled={busy || !path.trim()} onPress={() => void save(path)} style={[styles.chip, styles.selected]}>
          <Text style={styles.selectedText}>{busy ? "Checking…" : "Use"}</Text>
        </Pressable>
      </View>
      {error && <Text accessibilityRole="alert" style={styles.error}>{error}</Text>}
      <Text style={styles.heading}>Recent</Text>
      {options.map((option) => (
        <Pressable key={option} accessibilityRole="button" disabled={busy} onPress={() => void save(option)} style={styles.recent}>
          <Text numberOfLines={1} ellipsizeMode="head" style={styles.recentText}>{folderLabel(option)}</Text>
        </Pressable>
      ))}
    </View>
  );
}

const styles = StyleSheet.create({
  footer: { paddingHorizontal: 10, paddingBottom: 10, gap: 8 },
  heading: { color: colors.textSecondary, fontSize: 11, fontWeight: "600" },
  headingRow: { flexDirection: "row", justifyContent: "space-between", alignItems: "center", paddingRight: 4 },
  row: { gap: 6, alignItems: "center" },
  chip: { minHeight: 36, maxWidth: 220, paddingHorizontal: 12, justifyContent: "center", borderWidth: 1, borderColor: colors.border, borderRadius: Platform.OS === "ios" ? 18 : 8 },
  selected: { borderColor: colors.accent, backgroundColor: colors.groupedSurface },
  text: { color: colors.text, fontSize: 12 },
  selectedText: { color: colors.accent, fontSize: 12, fontWeight: "600" },
  form: { padding: spacing.md, gap: spacing.md },
  inputRow: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  input: { flex: 1, minHeight: 44, color: colors.text, borderWidth: 1, borderColor: colors.border, borderRadius: 12, paddingHorizontal: spacing.md, fontSize: 16 },
  error: { color: colors.danger, fontSize: 12 },
  recent: { minHeight: 44, justifyContent: "center", borderBottomWidth: 1, borderBottomColor: colors.border },
  recentText: { color: colors.text, fontSize: 15 },
});
