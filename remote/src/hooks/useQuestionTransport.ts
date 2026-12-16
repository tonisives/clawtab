import { useMemo } from "react";
import { Platform } from "react-native";
import type { ClaudeQuestion, Transport } from "@clawtab/shared";
import { capturedShellCommand } from "../lib/capturedShell";
import { alertError } from "../lib/platform";
import { useNotificationStore } from "../store/notifications";

const sending = new Set<string>();

// Claude accepts the digit itself. The general input commands require terminal
// control and append Enter, which can submit the next prompt.
export function claudeChoiceSender(question: ClaudeQuestion | undefined, provider?: string) {
  if (Platform.OS !== "web" || !question || provider !== "claude"
    || question.input_mode === "select" || question.input_mode === "command"
    || !question.options.every(option => /^\d$/.test(option.number))) return null;

  const { pane_id, question_id } = question;
  return async (text: string) => {
    const current = useNotificationStore.getState().questions.find(q => q.pane_id === pane_id);
    if (sending.has(pane_id) || current?.question_id !== question_id
      || !current.options.some(option => option.number === text)) return;
    sending.add(pane_id);
    try {
      const result = await capturedShellCommand(pane_id)({ op: "shell_input", text });
      if (!result.sent) throw new Error("The machine did not confirm the answer.");
      useNotificationStore.getState().answerQuestion(question_id);
    } catch (error) {
      alertError("Could not send answer", error instanceof Error ? error.message : "Please try again.");
    } finally {
      sending.delete(pane_id);
    }
  };
}

export function useQuestionTransport(transport: Transport, question: ClaudeQuestion | undefined, provider?: string): Transport {
  return useMemo(() => {
    const sendChoice = claudeChoiceSender(question, provider);
    if (!sendChoice) return transport;
    return {
      ...transport,
      sendInput: (name, text, freetext) => !freetext && question?.options.some(option => option.number === text)
        ? sendChoice(text)
        : transport.sendInput(name, text, freetext),
    };
  }, [transport, question, provider]);
}
