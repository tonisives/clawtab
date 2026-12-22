import { useEffect, useState } from "react";
import { Platform } from "react-native";
import { useMachines } from "@clawtab/shared";
import { useGlobalSearchParams, usePathname, useRouter } from "expo-router";
import { useMessageStore } from "../store/messages";
import { messageArrivalTracker } from "../lib/messagePresentation";
import { messagePath } from "../lib/messageRoutes";
import { isAgentPath, rememberAgentPath } from "../lib/notificationRoutes";

export function MessageArrival({ userId }: { userId: string }) {
  const records = useMessageStore(state => state.records);
  const { snapshots } = useMachines();
  const [arrivals] = useState(messageArrivalTracker);
  const pathname = usePathname();
  const params = useGlobalSearchParams();
  const router = useRouter();
  const viewingMessages = pathname.startsWith("/notifications") || params.section === "notifications";
  useEffect(() => {
    if (Platform.OS === "web" && !viewingMessages) rememberAgentPath(userId, pathname);
  }, [pathname, userId, viewingMessages]);
  useEffect(() => {
    const arrival = arrivals.observe(records, snapshots);
    if (!arrival || viewingMessages) return;
    // An open agent already shows its own prompts. Do not cover it.
    if (isAgentPath(pathname) || useMessageStore.getState().splitViewBlocksArrival) return;
    router.push(messagePath({ machine: arrival.machine_id, id: arrival.id }) as never);
  }, [records, snapshots, arrivals, viewingMessages, pathname, router]);
  return null;
}
