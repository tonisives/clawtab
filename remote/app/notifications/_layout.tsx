import { useCallback, useMemo, useState } from "react";
import { Platform, Pressable, StyleSheet, View } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { Stack, useNavigation, useRouter } from "expo-router";

import { previousAgentPath } from "../../src/lib/notificationRoutes";
import { SheetHeight } from "../../src/lib/sheetHeight";
import { useAuthStore } from "../../src/store/auth";
import { colors } from "../../src/theme/colors";

export default function NotificationsLayout() {
  const router = useRouter();
  const navigation = useNavigation();
  const [height, setHeight] = useState<number>();
  // Close the whole inbox, including pages opened inside it, and return to the screen below.
  const close = useCallback(() => {
    if (navigation.canGoBack()) navigation.goBack();
    else router.dismissTo((Platform.OS === "web" ? previousAgentPath(useAuthStore.getState().userId) : "/(tabs)") as never);
  }, [navigation, router]);
  const listHeaderOptions = useMemo(() => ({
    title: "Notifications",
    headerStyle: { backgroundColor: colors.bg },
    headerTintColor: colors.text,
    headerTitleStyle: { fontWeight: "600" as const },
    headerShadowVisible: true,
    headerLeft: () => null,
    ...(Platform.OS === "ios" ? {
      unstable_headerRightItems: () => [{
        type: "button" as const, label: "Close notifications",
        icon: { type: "sfSymbol" as const, name: "xmark" as const },
        onPress: close,
      }],
    } : { headerRight: () => (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Close notifications"
        hitSlop={12}
        onPress={close}
        style={styles.closeButton}
      >
        <Ionicons name="close" size={22} color={colors.text} />
      </Pressable>
    ) }),
  }), [close]);

  return (
    <SheetHeight.Provider value={height}>
      <View style={styles.sheet} onLayout={event => setHeight(event.nativeEvent.layout.height)}>
        <Stack
          screenOptions={{
            animation: "none",
            contentStyle: styles.content,
          }}
        >
          <Stack.Screen name="index" options={listHeaderOptions} />
          <Stack.Screen name="message/[id]" options={{ ...listHeaderOptions, title: "Message" }} />
          <Stack.Screen name="job/[name]" options={{ gestureEnabled: true, fullScreenGestureEnabled: true }} />
          <Stack.Screen name="process/[pane_id]" options={{ gestureEnabled: true, fullScreenGestureEnabled: true }} />
        </Stack>
      </View>
    </SheetHeight.Provider>
  );
}

const styles = StyleSheet.create({
  sheet: { flex: 1, minHeight: 0 },
  content: {
    backgroundColor: colors.bg,
  },
  closeButton: {
    width: 36,
    height: 36,
    alignItems: "center",
    justifyContent: "center",
  },
});
