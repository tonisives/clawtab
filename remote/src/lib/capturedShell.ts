import { machineHostRequest, machineReady, machineRequest, machineState, splitResource } from "@clawtab/shared";
import { cacheMessageShell, getMessageShell } from "./cacheMessageShell";

// The same capture and literal input operations used by notification shells.
// Opening this view never attaches a PTY or changes the host terminal's size.
export function capturedShellCommand(paneId: string) {
  return async (command: Record<string, unknown>) => {
    if (command.op === "read") return {};
    const resource = splitResource(paneId);
    if (!resource) throw new Error("This shell's machine is missing");
    if (machineState().reconnecting) await machineReady();
    if (!machineState().machines.find(machine => machine.id === resource.machine)?.capabilities.includes("messages_v1")) {
      if (command.op === "context") {
        const process = machineState().snapshots[resource.machine]?.detected_processes?.processes?.find((process: { pane_id: string }) => process.pane_id === resource.id);
        const value = await machineRequest(resource.machine, { type: "get_detected_process_logs", pane_id: resource.id, tmux_session: process?.tmux_session ?? "", lines: 200 });
        cacheMessageShell({ log: value.logs, source: { pane_id: paneId } });
        return { log: value.logs, source: { pane_id: paneId } };
      }
      if (command.op === "shell_input") {
        // Acquire/renew the relay lease only for user input, without attaching a PTY.
        await machineRequest(resource.machine, { type: "take_control", pane_id: resource.id });
        // Older hosts expose named tmux keys. Send single characters so text such
        // as "Enter" cannot be interpreted as a named key.
        const keys: Record<string, string> = { "\r": "Enter", "\n": "Enter", "\x7f": "BSpace", "\b": "BSpace", "\t": "Tab", "\x1b[A": "Up", "\x1b[B": "Down", "\x1b[C": "Right", "\x1b[D": "Left", "\x1b": "Escape" };
        for (const key of String(command.text ?? "").match(/\x1b\[[ABCD]|[\s\S]/gu) ?? []) {
          await machineRequest(resource.machine, { type: "tmux_pane_key", pane_id: resource.id, key: keys[key] ?? (key.charCodeAt(0) < 32 ? `C-${String.fromCharCode(key.charCodeAt(0) + 64).toLowerCase()}` : key) });
        }
        return { sent: true };
      }
    }
    if (command.op === "context" || command.op === "shell_input") {
      const value = await machineHostRequest(resource.machine, { action: "message", command: {
        op: command.op === "context" ? "pane_context" : "pane_input",
        pane_id: resource.id,
        ...(command.op === "shell_input" ? { text: String(command.text ?? "") } : {}),
      } });
      if (typeof value.log === "string") cacheMessageShell({ log: value.log, source: { pane_id: paneId } });
      return value;
    }
    throw new Error("Unsupported shell operation");
  };
}

export function capturedShellSnapshot(paneId: string, visible: boolean) {
  const cached = getMessageShell(paneId);
  return {
    type: "snapshot", remote: true, native_chrome: true, shell_only: true, visible,
    pending_count: 1,
    shell_cache: cached === undefined ? {} : { [paneId]: cached },
    records: [{ id: paneId, status: "pending", created_at: 0, updated_at: 0,
      request: { title: "Shell", body: "", template: "shell", actions: [], source: { pane_id: paneId } } }],
    templates: { templates: [{ id: "shell", layout: [{ type: "logs" }] }] },
    settings: { hover_expand: false, placement: "right" },
  };
}
