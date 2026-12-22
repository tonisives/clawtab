import { useMemo } from "react";
import type { ClaudeQuestion, Transport } from "@clawtab/shared";
import { capturedShellCommand } from "../lib/capturedShell";
import { messageAction } from "../lib/messageActions";
import { alertError } from "../lib/platform";
import { questionMessage, useMessageStore } from "../store/messages";
import { useNotificationStore } from "../store/notifications";

const sending = new Set<string>();

// Agent screens show captured output and never take terminal control, which the
// relay requires for the general input commands.
export function choiceSender(question: ClaudeQuestion | undefined, provider?: string) {
  if (!question) return null;
  const { pane_id, question_id } = question;
  // Claude accepts the digit itself. A following Enter can submit its next prompt.
  const digitOnly = provider === "claude" && question.input_mode !== "select" && question.input_mode !== "command"
    && question.options.every(option => /^\d$/.test(option.number));
  const answer = async (text: string) => {
    const shell = capturedShellCommand(pane_id);
    const type = async (input: string) => {
      const result = await shell({ op: "shell_input", text: input });
      if (!result.sent) throw new Error("The machine did not confirm the answer.");
    };
    if (digitOnly) return type(text);
    // The machine knows how each agent takes an answer, including menus that need a click.
    const record = questionMessage(useMessageStore.getState().records, question);
    const action = record?.request.actions.find(item => item.id === `option-${text}`);
    if (record && action) return messageAction({ machine: record.machine_id, id: record.id, op: "respond", action_id: action.id });
    if (question.input_mode === "select") throw new Error("Open the message for this question to answer it.");
    await type(text);
    await type("\r");
  };
  return async (text: string) => {
    const current = useNotificationStore.getState().questions.find(q => q.pane_id === pane_id);
    if (sending.has(pane_id) || current?.question_id !== question_id
      || !current.options.some(option => option.number === text)) return;
    sending.add(pane_id);
    try {
      await answer(text);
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
    const sendChoice = choiceSender(question, provider);
    if (!sendChoice) return transport;
    return {
      ...transport,
      sendInput: (name, text, freetext) => !freetext && question?.options.some(option => option.number === text)
        ? sendChoice(text)
        : transport.sendInput(name, text, freetext),
    };
  }, [transport, question, provider]);
}
