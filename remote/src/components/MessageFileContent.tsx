import { useCallback, useEffect } from "react";
import { Linking, Platform, Pressable, Share, StyleSheet, Text, View } from "react-native";
import WebView from "react-native-webview";
import { colors } from "@clawtab/shared";
import type { MessageFile } from "../lib/messageFile";

type Props = { file: MessageFile; document: string | null; onError: (message: string) => void };

export const saveLabel = Platform.OS === "ios" ? "Share file" : "Open in another app";
export const saveIcon = Platform.OS === "ios" ? "share-outline" as const : "open-outline" as const;

function store(file: MessageFile) {
  // Loaded on use, so a build without the native module still starts.
  const { Directory, File, Paths } = require("expo-file-system") as typeof import("expo-file-system");
  const directory = new Directory(Paths.cache, "message-files");
  // Keep only the file being viewed.
  if (directory.exists) directory.delete();
  directory.create({ intermediates: true });
  const target = new File(directory, file.name.replace(/[/\\]/g, "-"));
  target.write(file.bytes);
  return { target, preview: () => File.preview(target, { title: file.name, mimeType: file.mime }) };
}

export async function saveMessageFile(file: MessageFile) {
  const { target, preview } = store(file);
  if (Platform.OS === "ios") await Share.share({ url: target.uri });
  else await preview();
}

/** PDFs open in the system viewer. Everything else is a page, kept apart from the message view and its commands. */
export function MessageFileContent({ file, document, onError }: Props) {
  const preview = useCallback(() => {
    Promise.resolve().then(() => store(file).preview())
      .catch(failure => onError(failure instanceof Error ? failure.message : String(failure)));
  }, [file, onError]);
  useEffect(() => { if (document === null) preview(); }, [document, preview]);
  if (document === null) return <View style={styles.center}>
    <Pressable onPress={preview} style={styles.open} accessibilityRole="button"><Text style={styles.openText}>Open file</Text></Pressable>
  </View>;
  return <WebView<object> source={{ html: document }} style={styles.page} originWhitelist={["*"]} incognito
    allowsInlineMediaPlayback mediaPlaybackRequiresUserAction setSupportMultipleWindows={false} allowFileAccess={false}
    onShouldStartLoadWithRequest={request => {
      if (request.isTopFrame === false || /^(about|data|blob):/i.test(request.url)) return true;
      if (/^(https?:\/\/|mailto:)/i.test(request.url)) void Linking.openURL(request.url);
      return false;
    }} />;
}

const styles = StyleSheet.create({
  page: { flex: 1, backgroundColor: "#161616" },
  center: { flex: 1, alignItems: "center", justifyContent: "center" },
  open: { minHeight: 44, paddingHorizontal: 16, justifyContent: "center" },
  openText: { color: colors.accent, fontSize: 16, fontWeight: "600" },
});
