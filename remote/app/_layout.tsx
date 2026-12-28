import { observeWebSession } from "../src/lib/webSessionRecovery";
import { completeBrowserAuth } from "../src/lib/completeBrowserAuth";
import { useIapRecovery } from "../src/hooks/useIap";
import { trackFunnel } from "../src/lib/funnel";
import { initializeWebAnalytics } from "../src/lib/analytics";
import { MachineOnboardingProvider, hydrateMachines } from "@clawtab/shared";
import { machineOnboardingChrome, machineOnboardingContent, machineManagementContent } from "../src/components/MachineSetup";
import { useEffect, useRef, useState } from "react";
import * as SplashScreen from "expo-splash-screen";
import { preloadAppIcons } from "../src/lib/appIcons";
import { DarkTheme, Stack, ThemeProvider, useRouter } from "expo-router";
import { StatusBar } from "expo-status-bar";
import { View, Image, Platform, Pressable, StyleSheet } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useAuthStore } from "../src/store/auth";
import { useWebSocket } from "../src/hooks/useWebSocket";
import { useJobsStore } from "../src/store/jobs";
import { useNotificationStore } from "../src/store/notifications";
import { loadMachineCache } from "../src/lib/jobCache";
import { loadPendingAnswers } from "../src/lib/pendingAnswers";
import { handleColdStartAnswer, useNotifications } from "../src/hooks/useNotifications";
import { useCallScreen } from "../src/hooks/useCallScreen";
import { useAgentReturnPath } from "../src/hooks/useAgentReturnPath";
import { loadAgentFolders, resetAgentFolders } from "../src/store/agentFolders";
import { colors } from "../src/theme/colors";
import { NotificationsMenuButton } from "../src/components/NotificationsMenuButton";
import { useResponsive } from "../src/hooks/useResponsive";
import { useMobileHeaderStore } from "../src/store/mobileHeader";
import { useJobFilterStore } from "../src/store/jobFilter";
import { StartupTransition } from "../src/components/StartupTransition";
import { useDemoMode } from "../src/hooks/useDemoMode";

const completingBrowserAuth = completeBrowserAuth();
if (Platform.OS !== "web") void SplashScreen.preventAutoHideAsync();

const navTheme = {
  ...DarkTheme,
  colors: {
    ...DarkTheme.colors,
    primary: colors.accent,
    background: colors.bg,
    card: colors.bg,
    text: colors.text,
    border: colors.border,
    notification: colors.warning,
  },
};

let RootHeaderIcon = () => (
  <Image
    source={require("../assets/icon.png")}
    style={styles.headerIcon}
    accessibilityLabel="ClawTab"
  />
);

type MobileWebHeaderActionsProps = {
  isSettingsTab: boolean;
};

let MobileWebHeaderActions = ({ isSettingsTab }: MobileWebHeaderActionsProps) => {
  let router = useRouter();
  let openSearch = useJobFilterStore((state) => state.openSearch);

  let handleSearch = () => {
    if (isSettingsTab) {
      router.replace("/(tabs)");
      setTimeout(openSearch, 80);
      return;
    }
    openSearch();
  };

  let handleSectionChange = () => {
    router.replace(isSettingsTab ? "/(tabs)" : "/settings");
  };

  return (
    <View style={styles.mobileWebHeaderActions}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Search jobs"
        hitSlop={8}
        onPress={handleSearch}
        style={styles.headerActionButton}
      >
        <Ionicons name="search" size={20} color={colors.text} />
      </Pressable>
      <NotificationsMenuButton countOnly />
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={isSettingsTab ? "Jobs" : "Settings"}
        hitSlop={8}
        onPress={handleSectionChange}
        style={styles.headerActionButton}
      >
        <Ionicons
          name={isSettingsTab ? "briefcase-outline" : "settings-outline"}
          size={20}
          color={colors.text}
        />
      </Pressable>
    </View>
  );
}

function useWebDarkScrollbars() {
  useEffect(() => {
    if (Platform.OS !== "web") return;
    const style = document.createElement("style");
    style.textContent = `
      html { color-scheme: dark; background: ${colors.bg}; }
      body, #root { background: ${colors.bg}; }
      ::-webkit-scrollbar { width: 8px; height: 8px; }
      ::-webkit-scrollbar-track { background: transparent; }
      ::-webkit-scrollbar-thumb { background: rgba(255,255,255,0.15); border-radius: 4px; }
      ::-webkit-scrollbar-thumb:hover { background: rgba(255,255,255,0.25); }
    `;
    document.head.appendChild(style);
    return () => { document.head.removeChild(style); };
  }, []);
}

function WebSocketProvider({ children, userId }: { children: React.ReactNode; userId: string }) {
  useEffect(() => {
    // Reset stores to clear any stale data from a previous account
    useJobsStore.setState({ jobs: [], statuses: {}, detectedProcesses: [], agentActivity: {}, questionPaneIds: new Set(), queryDetailsHiddenPaneIds: new Set(), loaded: false, cachedLoad: false, processesLoaded: false });
    useNotificationStore.getState().reset();

    let active = true;
    void loadMachineCache(userId).then((cached) => {
      if (active && cached) hydrateMachines(cached);
    });
    void loadAgentFolders(userId);
    loadPendingAnswers();
    return () => { active = false; resetAgentFolders(); };
  }, [userId]);

  useWebSocket();
  useNotifications(userId);
  useAgentReturnPath(userId);
  useCallScreen();
  return <>{children}</>;
}

export default function RootLayout() {
  return completingBrowserAuth ? null : <AppLayout />;
}

function AppLayout() {
  const demo = useDemoMode();
  const router = useRouter();
  const [iconsReady, setIconsReady] = useState(false);
  useIapRecovery();
  useWebDarkScrollbars();
  const { isSplitView, isWide } = useResponsive();
  const mobileHeaderTab = useMobileHeaderStore((s) => s.tab);
  const loading = useAuthStore((s) => s.loading);
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated);
  const init = useAuthStore((s) => s.init);
  const userId = useAuthStore((s) => s.userId);
  const isSettingsTab = mobileHeaderTab === "settings";
  const isMobileWeb = Platform.OS === "web" && !isWide && !isSplitView;

  useEffect(() => {
    let active = true;
    preloadAppIcons().finally(() => { if (active) setIconsReady(true); });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    initializeWebAnalytics();
    void trackFunnel("app_open");
    init();
    handleColdStartAnswer();
  }, [init]);

  const previousAuth = useRef(isAuthenticated);
  useEffect(() => {
    if (previousAuth.current && !isAuthenticated) router.replace("/login");
    previousAuth.current = isAuthenticated;
  }, [isAuthenticated, router]);

  useEffect(() => {
    if (Platform.OS !== "web") return;
    return observeWebSession(window, document, () => { void init(); });
  }, [init]);

  const ready = !loading && iconsReady;

  const content = (
    <MachineOnboardingProvider chrome={machineOnboardingChrome} content={machineOnboardingContent} management={machineManagementContent}>
    <ThemeProvider value={navTheme}>
      <View style={styles.root}>
        <Stack screenOptions={{ headerShown: false, animation: "none", contentStyle: { backgroundColor: colors.bg }, orientation: "default" }}>
          <Stack.Screen
            name="(tabs)"
            options={{
              animation: "none",
              orientation: Platform.OS === "ios" && !Platform.isPad ? "default" : undefined,
              headerShown: isMobileWeb,
              title: isSplitView ? "" : isSettingsTab ? "Settings" : "ClawTab",
              headerStyle: { backgroundColor: colors.bg },
              headerTintColor: colors.text,
              headerShadowVisible: true,
              headerTitleStyle: styles.headerTitle,
              headerTitle: isMobileWeb ? () => <RootHeaderIcon /> : undefined,
              headerRight: isMobileWeb
                ? () => <MobileWebHeaderActions isSettingsTab={isSettingsTab} />
                : undefined,
            }}
          />
          <Stack.Screen name="account" options={{ title: "Account", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
          <Stack.Screen name="connect-relay" options={{ title: "Connect your relay", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
          <Stack.Screen name="workspace" options={{ title: "Relay", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
          <Stack.Protected guard={Platform.OS !== "ios" || isAuthenticated}>
            <Stack.Screen name="demo" options={{ headerShown: false }} />
            <Stack.Screen name="demo-agent" options={{ headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
            <Stack.Screen name="demo-overview" options={{ title: "Getting started", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
            <Stack.Screen name="demo-agent-details" options={{ title: "Agent details", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", presentation: "modal", animation: "slide_from_bottom" }} />
          </Stack.Protected>
          <Stack.Screen name="machines" options={{ title: "Manage machines", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
          <Stack.Screen name="add-machine" options={{ title: "Add machine", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" }} />
          <Stack.Screen name="machine-page" options={({ route }) => ({ title: (route.params as { title?: string } | undefined)?.title ?? "Machine", headerShown: true, headerTintColor: colors.text, headerStyle: { backgroundColor: colors.bg }, headerBackButtonDisplayMode: "minimal", animation: "slide_from_right" })} />
          <Stack.Screen name="job/[name]" options={{ animation: "slide_from_right" }} />
          <Stack.Screen name="process/[pane_id]" options={{ animation: "slide_from_right" }} />
          <Stack.Protected guard={isAuthenticated}>
            <Stack.Screen name="call" options={{ headerShown: false, presentation: "fullScreenModal", gestureEnabled: false, animation: "fade" }} />
          </Stack.Protected>
          <Stack.Protected guard={isAuthenticated || demo}>
            <Stack.Screen
              name="notifications"
              options={{
                animation: "slide_from_bottom",
                presentation: "modal",
                headerShown: false,
              }}
            />
          </Stack.Protected>
        </Stack>
        <StatusBar style="light" />
      </View>
    </ThemeProvider>
    </MachineOnboardingProvider>
  );

  return (
    <StartupTransition ready={ready} authenticated={isAuthenticated}>
      {ready && (isAuthenticated && userId
        ? <WebSocketProvider key={userId} userId={userId}>{content}</WebSocketProvider>
        : content)}
    </StartupTransition>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    backgroundColor: colors.bg,
  },
  headerTitle: {
    color: colors.text,
    fontSize: 17,
    fontWeight: "600",
  },
  headerIcon: {
    width: 30,
    height: 30,
    borderRadius: 7,
  },
  mobileWebHeaderActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    marginRight: 4,
  },
  headerActionButton: {
    width: 36,
    height: 36,
    alignItems: "center",
    justifyContent: "center",
    borderRadius: 18,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.border,
  },
});
