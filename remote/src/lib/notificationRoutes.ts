export function jobRoute(jobName: string) {
  return {
    pathname: "/job/[name]",
    params: { name: jobName },
  } as const;
}

export function processRoute(paneId: string, options?: { preserveTerminal?: boolean }) {
  return {
    pathname: "/process/[pane_id]",
    params: {
      pane_id: paneId.replace(/%/g, "_pct_"),
      ...(options?.preserveTerminal ? { source: "notifications" } : {}),
    },
  } as const;
}

export function notificationJobRoute(jobName: string) {
  return {
    pathname: "/notifications/job/[name]",
    params: { name: jobName, source: "notifications" },
  } as const;
}

export function notificationProcessRoute(paneId: string) {
  return {
    pathname: "/notifications/process/[pane_id]",
    params: {
      pane_id: paneId.replace(/%/g, "_pct_"),
      source: "notifications",
    },
  } as const;
}

// A suspended web tab can reload directly into the inbox with no router history.
export function isAgentPath(path: string) {
  return /^\/(process|job)\/[^/?#]+$/.test(path);
}

export function rememberAgentPath(userId: string, path: string) {
  const key = `clawtab_agent_return_${userId}`;
  if (isAgentPath(path)) sessionStorage.setItem(key, path);
  else sessionStorage.removeItem(key);
}

export function previousAgentPath(userId: string | null): string {
  const path = userId && sessionStorage.getItem(`clawtab_agent_return_${userId}`);
  return path && isAgentPath(path) ? path : "/(tabs)";
}
