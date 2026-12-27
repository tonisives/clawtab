export let defaultAgentFolder = (
  workDir: string | undefined,
  sourceMachineId: string | null | undefined,
  targetMachineId: string | null | undefined,
) => sourceMachineId && targetMachineId && sourceMachineId !== targetMachineId ? "~" : workDir || "~";

export let resolveAgentFolder = async (
  path: string,
  request: (request: { action: string; path: string }) => Promise<{ path?: unknown }>,
) => {
  let folder = await request({ action: "list_directory", path: path.trim() || "~" });
  if (typeof folder.path !== "string" || !folder.path.startsWith("/")) {
    throw new Error("Could not resolve the folder on this machine.");
  }
  return folder.path;
};

export type AgentFolderChoice = {
  /** Folder that new agents start in, by machine. */
  current: Record<string, string>;
  /** Folders picked earlier, newest first, by machine. */
  recent: Record<string, string[]>;
  onChange: (machineId: string, path: string) => void;
};

export let folderLabel = (path: string) =>
  path.replace(/^\/(?:Users|home)\/(?!Shared(?:\/|$))[^/]+(?=\/|$)/, "~").replace(/(.)\/+$/, "$1");

/** The current folder and home, then picked folders, folders of running agents, and saved groups. */
export let agentFolderOptions = (
  current: string,
  recent: string[] = [],
  agents: { cwd?: string; last_user_message_at?: number | null }[] = [],
  groups: string[] = [],
) => {
  let running = [...agents].sort((a, b) => (b.last_user_message_at ?? 0) - (a.last_user_message_at ?? 0)).map((agent) => agent.cwd);
  let seen = new Set<string>();
  return [current, "~", ...recent, ...running, ...groups].filter((path): path is string => {
    if (!path || seen.has(folderLabel(path))) return false;
    seen.add(folderLabel(path));
    return true;
  }).slice(0, 8);
};
