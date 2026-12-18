import { useEffect, useRef } from "react";
import { Platform } from "react-native";
import * as Notifications from "expo-notifications";
import { useNavigationContainerRef, useRouter } from "expo-router";

import { useNotificationStore } from "../store/notifications";
import { getWsSend, nextId } from "../lib/wsRuntime";
import { enqueueAnswer } from "../lib/pendingAnswers";
import { postAnswer, refreshToken } from "../api/client";
import { messageAction } from "../lib/messageActions";
import { messageNotificationRoute } from "../lib/messageNotificationRoute";

const answeredResponses = new Set<string>();
const navigatedResponses = new Set<string>();

type Tap = {
  path: string;
  screen: "message/[id]" | "process/[pane_id]" | "job/[name]";
  params: Record<string, string>;
  userId?: string;
};

// The cold-start read, the mounted hook and the native listener can all see the same tap.
const pendingTaps = new Map<string, Tap>();
let receiver: { userId: string; deliver: () => void } | undefined;

function queueTap(key: string, tap: Tap) {
  if (!pendingTaps.has(key)) pendingTaps.set(key, { ...tap, userId: receiver?.userId });
  receiver?.deliver();
}

function responseKey(response: Notifications.NotificationResponse): string {
  return `${response.notification.request.identifier}_${response.actionIdentifier}`;
}

async function sendAnswer(questionId: string, paneId: string, actionId: string) {
  console.log("[notif] answering: " + questionId + " " + actionId);
  const msg = {
    type: "answer_question" as const,
    id: nextId(),
    question_id: questionId,
    pane_id: paneId,
    answer: actionId,
  };

  const send = getWsSend();
  if (send) {
    console.log("[notif] sending via WS");
    send(msg);
    return;
  }

  try {
    await refreshToken().catch(() => {});
    const res = await postAnswer(questionId, paneId, actionId);
    console.log("[notif] HTTP answer sent, desktop: " + res.sent);
    return;
  } catch (err) {
    console.log("[notif] HTTP answer failed: " + err);
  }

  console.log("[notif] queuing answer to AsyncStorage");
  await enqueueAnswer(msg);
}

async function handleNotificationResponse(
  response: Notifications.NotificationResponse,
  answerQuestion: (id: string) => void,
) {
  const key = responseKey(response);
  const isTap = response.actionIdentifier === Notifications.DEFAULT_ACTION_IDENTIFIER;
  if (isTap && navigatedResponses.has(key)) return;
  if (!isTap && answeredResponses.has(key)) return;

  // For remote notifications, Expo puts content.data = userInfo["body"] which
  // we don't use. The full APNs userInfo is at trigger.payload instead.
  const trigger = response.notification.request.trigger as { payload?: Record<string, unknown> } | null;
  const contentData = response.notification.request.content.data;
  const source = contentData?.clawtab ? contentData : trigger?.payload;

  const clawtab = (source as { clawtab?: {
    event?: string;
    message_id?: string;
    machine_id?: string;
    actions?: { id: string; label: string }[];
    question_id?: string;
    pane_id?: string;
    matched_job?: string;
    options?: { number: string; label: string }[];
    job_id?: string;
    run_id?: string;
  } } | undefined)?.clawtab;

  if (!clawtab) return;
  if (clawtab.message_id && clawtab.machine_id) {
    if (isTap) {
      const path = messageNotificationRoute(response);
      if (path) {
        queueTap(key, {
          path, screen: "message/[id]", params: { id: clawtab.message_id, machine: clawtab.machine_id },
        });
      }
    } else if (clawtab.event === "message") {
      const action = response.actionIdentifier;
      const text = response.userText;
      const actionId = action === "TEXT_INPUT" ? "reply" : clawtab.actions?.[Number(action) - 1]?.id;
      if (actionId) {
        try {
          await messageAction({ machine: clawtab.machine_id, id: clawtab.message_id, op: "respond", action_id: actionId, ...(text ? { text } : {}) });
          answeredResponses.add(key);
          await Notifications.dismissNotificationAsync(response.notification.request.identifier);
        } catch (error) { console.log("[messages] reply queued or awaiting connection", String(error)); }
      }
    }
    return;
  }

  const agentAlert = clawtab.event === "agent_alert";
  if (clawtab.job_id && !clawtab.question_id && !agentAlert) {
    const name = clawtab.job_id;
    const run = clawtab.run_id;
    if (isTap) {
      queueTap(key, {
        path: `/job/${name}${run ? `?run_id=${run}` : ""}`,
        screen: "job/[name]", params: run ? { name, run_id: run } : { name },
      });
    }
    return;
  }

  if (!clawtab.pane_id) return;
  if (!agentAlert && clawtab.question_id && !answeredResponses.has(key)) {
    const notifContent = response.notification.request.content;
    useNotificationStore.getState().injectFromNotification({
      pane_id: clawtab.pane_id,
      cwd: "",
      tmux_session: "",
      window_name: "",
      question_id: clawtab.question_id,
      context_lines: typeof notifContent.body === "string" ? notifContent.body : "",
      options: clawtab.options ?? [],
      matched_job: clawtab.matched_job ?? null,
      matched_group: null,
    });

    answeredResponses.add(key);
  }

  if (!isTap) {
    // NativeAnswerHandler sends the answer. JS only updates local state.
    if (!agentAlert && clawtab.question_id) {
      answerQuestion(clawtab.question_id);
      Notifications.dismissNotificationAsync(response.notification.request.identifier).catch(() => {});
    }
    return;
  }

  if (clawtab.matched_job && !agentAlert) {
    const name = clawtab.matched_job;
    queueTap(key, {
      path: `/job/${name}?source=notifications`,
      screen: "job/[name]", params: { name, source: "notifications" },
    });
  } else {
    const pane_id = clawtab.pane_id.replace(/%/g, "_pct_");
    queueTap(key, {
      path: `/process/${pane_id}?source=notifications`,
      screen: "process/[pane_id]", params: { pane_id, source: "notifications" },
    });
  }
}

// Answers can run before the authenticated navigator mounts. Body taps wait for it.
export function handleColdStartAnswer() {
  if (Platform.OS === "web") return;
  Notifications.getLastNotificationResponseAsync().then((response) => {
    if (response) handleNotificationResponse(response, useNotificationStore.getState().answerQuestion);
  });
}

export function useNotifications(userId: string) {
  const router = useRouter();
  const navigation = useNavigationContainerRef();
  const answerQuestion = useNotificationStore((s) => s.answerQuestion);
  const inFlight = useRef<{ key: string; stack: string } | null>(null);

  useEffect(() => {
    if (Platform.OS === "web") return;

    function deliver() {
      if (!pendingTaps.size) return;
      // Expo's container mounts before the app stack and its initial index redirect.
      const root = navigation.isReady() ? navigation.getRootState() : undefined;
      const stack = root?.routes[root.index]?.state;
      const current = stack?.routes[stack.index ?? 0];
      if (!stack?.key || stack.stale || !current || current.name === "index") {
        inFlight.current = null;
        return;
      }

      for (const [key, tap] of pendingTaps) {
        if (tap.userId !== userId) continue;
        const message = tap.screen === "message/[id]";
        const destination = message ? "notifications" : tap.screen;
        const insideInbox = message && current.name === "notifications";
        if (!stack.routeNames?.includes(destination) ||
            (insideInbox && !current.state?.routeNames?.includes(tap.screen))) {
          inFlight.current = null;
          return;
        }

        // push() queues an intent. Only the focused screen and its parameters confirm delivery.
        const screen = insideInbox ? current.state?.routes[current.state.index ?? 0] : current;
        const params = screen?.params as Record<string, unknown> | undefined;
        if (current.name === destination && screen?.name === tap.screen &&
            Object.entries(tap.params).every(([name, value]) => params?.[name] === value)) {
          pendingTaps.delete(key);
          navigatedResponses.add(key);
          inFlight.current = null;
          continue;
        }
        if (inFlight.current?.key === key && inFlight.current.stack === stack.key) return;
        inFlight.current = { key, stack: stack.key };
        try {
          router.push(tap.path);
        } catch {
          inFlight.current = null;
          console.warn("[notif] Could not open the notification. Keeping the tap pending.");
        }
        return;
      }
    }

    // Bind pre-mount taps to this account, including those waiting behind another tap.
    for (const tap of pendingTaps.values()) tap.userId ??= userId;
    receiver = { userId, deliver };
    const unsubscribe = navigation.addListener("state", deliver);
    const listener = Notifications.addNotificationResponseReceivedListener((response) => {
      handleNotificationResponse(response, answerQuestion);
    });
    deliver();
    let active = true;
    Notifications.getLastNotificationResponseAsync().then((response) => {
      if (active && response) handleNotificationResponse(response, answerQuestion);
    });

    return () => {
      active = false;
      if (receiver?.deliver === deliver) receiver = undefined;
      unsubscribe();
      listener.remove();
    };
  }, [answerQuestion, navigation, router, userId]);
}
