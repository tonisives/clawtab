import { useEffect } from "react";
import { Platform } from "react-native";
import { useGlobalSearchParams, usePathname } from "expo-router";
import { rememberAgentPath } from "../lib/notificationRoutes";

/** Remembers the open agent on web, so closing the inbox after a page reload returns to it. */
export function useAgentReturnPath(userId: string) {
  const pathname = usePathname();
  const params = useGlobalSearchParams();
  const viewingMessages = pathname.startsWith("/notifications") || params.section === "notifications";
  useEffect(() => {
    if (Platform.OS === "web" && !viewingMessages) rememberAgentPath(userId, pathname);
  }, [pathname, userId, viewingMessages]);
}
