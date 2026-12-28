import { trackRemoteEvent } from "../lib/analytics";
import * as storage from "../lib/storage";

const KEYS = {
  accessToken: "clawtab_access_token",
  refreshToken: "clawtab_refresh_token",
  serverUrl: "clawtab_server_url",
  userId: "clawtab_user_id",
};

const DEFAULT_SERVER = "https://relay.clawtab.cc";
const DEFAULT_BACKEND = "https://backend.clawtab.cc";
const DEFAULT_TRIGGERS = "https://triggers.clawtab.cc";

export interface AuthResponse {
  user_id: string;
  access_token: string;
  refresh_token: string;
}

export interface DeviceInfo {
  id: string;
  name: string;
  last_seen: string | null;
  created_at: string;
  is_online: boolean;
}

export async function getServerUrl(): Promise<string> {
  return (await storage.getItem(KEYS.serverUrl)) || DEFAULT_SERVER;
}

export function normalizeRelayUrl(value: string) {
  const url = new URL(value.trim());
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
    throw new Error("Enter an HTTP or HTTPS relay URL without credentials, a query, or a fragment.");
  }
  return url.toString().replace(/\/+$/, "");
}

export async function setServerUrl(value: string) {
  const serverUrl = normalizeRelayUrl(value);
  await storage.setItem(KEYS.serverUrl, serverUrl);
  return serverUrl;
}

async function request<T>(
  path: string,
  options: RequestInit = {},
  useAuth = false,
  expectedUserId?: string,
): Promise<T> {
  const serverUrl = await getServerUrl();
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    ...(options.headers as Record<string, string>),
  };

  let originalToken: string | null = null;
  if (useAuth) {
    originalToken = await storage.getItem(KEYS.accessToken);
    if (originalToken) {
      headers["Authorization"] = `Bearer ${originalToken}`;
    }
  }

  if (expectedUserId && await storage.getItem(KEYS.userId) !== expectedUserId) throw new Error("Account changed");
  let resp = await fetch(`${serverUrl}${path}`, {
    ...options,
    headers,
  });

  // Auto-refresh on 401 for authenticated requests
  if (resp.status === 401 && useAuth) {
    if (expectedUserId && await storage.getItem(KEYS.userId) !== expectedUserId) throw new Error("Account changed");
    // Check if another request already refreshed the token
    const currentToken = await storage.getItem(KEYS.accessToken);
    if (currentToken && currentToken !== originalToken) {
      // Token was already refreshed by a concurrent request, just retry
      headers["Authorization"] = `Bearer ${currentToken}`;
    } else {
      await refreshToken();
      const newToken = await storage.getItem(KEYS.accessToken);
      if (newToken) {
        headers["Authorization"] = `Bearer ${newToken}`;
      }
    }
    if (expectedUserId && await storage.getItem(KEYS.userId) !== expectedUserId) throw new Error("Account changed");
    resp = await fetch(`${serverUrl}${path}`, { ...options, headers });
  }

  if (!resp.ok) {
    const text = await resp.text().catch(() => "");
    let message = `HTTP ${resp.status}`;
    if (text) {
      try {
        const json = JSON.parse(text);
        message = json.error || json.message || text;
      } catch {
        message = text;
      }
    }
    throw Object.assign(new Error(message), { status: resp.status });
  }

  return resp.json();
}

async function backendRequest<T>(
  path: string,
  options: RequestInit = {},
): Promise<T> {
  const serverUrl = await getServerUrl();
  const backendUrl = serverUrl === DEFAULT_SERVER ? DEFAULT_BACKEND : serverUrl;
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    ...(options.headers as Record<string, string>),
  };

  const originalToken = await storage.getItem(KEYS.accessToken);
  if (originalToken) {
    headers["Authorization"] = `Bearer ${originalToken}`;
  }

  let resp = await fetch(`${backendUrl}${path}`, {
    ...options,
    headers,
  });

  if (resp.status === 401) {
    const currentToken = await storage.getItem(KEYS.accessToken);
    if (currentToken && currentToken !== originalToken) {
      headers["Authorization"] = `Bearer ${currentToken}`;
    } else {
      await refreshToken();
      const newToken = await storage.getItem(KEYS.accessToken);
      if (newToken) {
        headers["Authorization"] = `Bearer ${newToken}`;
      }
    }
    resp = await fetch(`${backendUrl}${path}`, { ...options, headers });
  }

  if (!resp.ok) {
    const text = await resp.text().catch(() => "");
    let message = `HTTP ${resp.status}`;
    if (text) {
      try {
        const json = JSON.parse(text);
        message = json.error || json.message || text;
      } catch {
        message = text;
      }
    }
    throw Object.assign(new Error(message), { status: resp.status });
  }

  return resp.json();
}

// Deduplicate concurrent refresh calls to prevent refresh token reuse,
// which triggers stolen-token detection and revokes all tokens.
let refreshInFlight: Promise<AuthResponse> | null = null;
const sessionExpiredListeners = new Set<(userId: string | null) => void>();
export function onSessionExpired(listener: (userId: string | null) => void) {
  sessionExpiredListeners.add(listener);
  return () => { sessionExpiredListeners.delete(listener); };
}

export async function refreshToken(): Promise<AuthResponse> {
  if (refreshInFlight) return refreshInFlight;

  refreshInFlight = (async () => {
    const originalAccessToken = await storage.getItem(KEYS.accessToken);
    const originalUserId = await storage.getItem(KEYS.userId);
    const run = async () => {
      const stored = await getStoredTokens();
      if (stored.userId !== originalUserId) throw new Error("Account changed during refresh");
      // Another tab may have rotated the credentials while this tab waited.
      if (stored.accessToken && stored.accessToken !== originalAccessToken && stored.refreshToken && stored.userId) {
        return { user_id: stored.userId, access_token: stored.accessToken, refresh_token: stored.refreshToken };
      }
      const token = stored.refreshToken;
      const userId = stored.userId;
      try {
        if (!token) throw Object.assign(new Error("No refresh token"), { status: 401 });
        const controller = new AbortController();
        const timeout = setTimeout(() => controller.abort(), 15_000);
        let resp: AuthResponse;
        try {
          resp = await request<AuthResponse>("/auth/refresh", {
            method: "POST",
            body: JSON.stringify({ refresh_token: token }),
            signal: controller.signal,
          });
        } finally {
          clearTimeout(timeout);
        }
        if (await storage.getItem(KEYS.refreshToken) !== token || await storage.getItem(KEYS.userId) !== userId || (userId && resp.user_id !== userId)) {
          throw new Error("Account changed during refresh");
        }
        await storage.setItem(KEYS.refreshToken, resp.refresh_token);
        await storage.setItem(KEYS.accessToken, resp.access_token);
        return resp;
      } catch (error) {
        if (isInvalidRefreshError(error) && await storage.getItem(KEYS.refreshToken) === token && await storage.getItem(KEYS.userId) === userId) {
          await clearTokens();
          for (const listener of sessionExpiredListeners) listener(userId);
        }
        throw error;
      }
    };
    // Serialize rotating refresh credentials across browser tabs as well as requests.
    return typeof navigator !== "undefined" && navigator.locks
      ? navigator.locks.request("clawtab-session-refresh", run) : run();
  })().finally(() => {
    refreshInFlight = null;
  });

  return refreshInFlight;
}

export async function getDevices(): Promise<DeviceInfo[]> {
  return request<DeviceInfo[]>("/devices", { method: "GET" }, true);
}

export async function removeDevice(deviceId: string): Promise<void> {
  await request(`/devices/${deviceId}`, { method: "DELETE" }, true);
}

export async function getStoredTokens() {
  const [accessToken, refreshTokenVal, serverUrl, userId] = await Promise.all([
    storage.getItem(KEYS.accessToken),
    storage.getItem(KEYS.refreshToken),
    storage.getItem(KEYS.serverUrl),
    storage.getItem(KEYS.userId),
  ]);
  return { accessToken, refreshToken: refreshTokenVal, serverUrl, userId };
}

export async function clearTokens() {
  await Promise.all([
    storage.deleteItem(KEYS.accessToken),
    storage.deleteItem(KEYS.refreshToken),
    storage.deleteItem(KEYS.userId),
  ]);
}

export async function getWsUrl(): Promise<string> {
  // WebSocket handshakes hide HTTP rejection details on native platforms.
  // Check the same entitlement over HTTP so the UI can explain a denied relay.
  let controller = new AbortController();
  let timeout = setTimeout(() => controller.abort(), 15_000);
  try {
    let access = await getSubscriptionStatus(controller.signal);
    if (!access.subscribed) throw new Error("Relay subscription required");
  } catch (error) {
    if (controller.signal.aborted) throw new Error("Relay connection timed out");
    throw error;
  } finally {
    clearTimeout(timeout);
  }
  // Ensure token is fresh before connecting
  let token = await storage.getItem(KEYS.accessToken);
  if (token && isTokenExpiringSoon(token)) {
    try {
      let refreshed = await refreshToken();
      token = refreshed.access_token;
    } catch (error) {
      // Let reconnect backoff recover network failures without using an expired token.
      throw error;
    }
  }
  const serverUrl = await getServerUrl();
  const wsUrl = serverUrl.replace(/^http/, "ws");
  return `${wsUrl}/ws?token=${token}`;
}

export const isTokenExpiringSoon = (token: string): boolean => {
  try {
    const payload = JSON.parse(atob(token.split(".")[1].replace(/-/g, "+").replace(/_/g, "/")));
    // refresh if less than 2 minutes remaining
    return typeof payload.exp !== "number" || payload.exp * 1000 - Date.now() < 120_000;
  } catch {
    // Malformed tokens are unusable and should go through refresh recovery.
    return true;
  }
};

export async function storeTokens(accessToken: string, refreshToken: string, userId: string) {
  await storage.setItem(KEYS.accessToken, accessToken);
  await storage.setItem(KEYS.refreshToken, refreshToken);
  await storage.setItem(KEYS.userId, userId);
}

export async function googleAuth(idToken: string): Promise<AuthResponse> {
  const resp = await request<AuthResponse>("/auth/google", {
    method: "POST",
    body: JSON.stringify({ id_token: idToken }),
  });

  await storage.setItem(KEYS.accessToken, resp.access_token);
  await storage.setItem(KEYS.refreshToken, resp.refresh_token);
  await storage.setItem(KEYS.userId, resp.user_id);

  return resp;
}

export async function passwordLogin(email: string, password: string): Promise<AuthResponse> {
  const resp = await request<AuthResponse>("/auth/login", {
    method: "POST",
    body: JSON.stringify({ email: email.trim(), password }),
  });
  await storeTokens(resp.access_token, resp.refresh_token, resp.user_id);
  return resp;
}

export async function appleAuth(
  idToken: string,
  displayName?: string,
  email?: string,
): Promise<AuthResponse> {
  const resp = await request<AuthResponse>("/auth/apple", {
    method: "POST",
    body: JSON.stringify({ id_token: idToken, display_name: displayName, email }),
  });

  await storage.setItem(KEYS.accessToken, resp.access_token);
  await storage.setItem(KEYS.refreshToken, resp.refresh_token);
  await storage.setItem(KEYS.userId, resp.user_id);

  return resp;
}

export type VerifyReceiptRequest = { signed_transaction: string };

export async function verifyIapReceipt(req: VerifyReceiptRequest, userId: string): Promise<{ subscribed: boolean }> {
  let controller = new AbortController();
  let timer = setTimeout(() => controller.abort(), 45_000);
  try {
    return await request<{ subscribed: boolean }>("/iap/verify-receipt", {
      method: "POST", body: JSON.stringify(req), signal: controller.signal,
    }, true, userId);
  } finally { clearTimeout(timer); }
}

export interface SubscriptionStatus {
  hosted_workspace_eligible?: boolean;
  relay_included: boolean;
  subscribed: boolean;
  status: string | null;
  current_period_end: string | null;
  provider: string | null;
  providers?: string[];
}

export async function getSubscriptionStatus(signal?: AbortSignal, userId?: string): Promise<SubscriptionStatus> {
  let controller = new AbortController();
  let abort = () => controller.abort();
  if (signal?.aborted) abort();
  signal?.addEventListener("abort", abort);
  let timer = signal ? undefined : setTimeout(abort, 15_000);
  try {
    return await request<SubscriptionStatus>("/subscription/status", { method: "GET", signal: controller.signal }, true, userId);
  } finally { clearTimeout(timer); signal?.removeEventListener("abort", abort); }
}

export async function createCheckout(): Promise<{ url: string }> {
  return backendRequest<{ url: string }>("/subscription/checkout?platform=web", { method: "POST" });
}

export async function createPortal(): Promise<{ url: string }> {
  return backendRequest<{ url: string }>("/subscription/portal", { method: "POST" });
}

export async function getPaymentLink(): Promise<{ url: string }> {
  const serverUrl = await getServerUrl();
  const backendUrl = serverUrl === DEFAULT_SERVER ? DEFAULT_BACKEND : serverUrl;
  const resp = await fetch(`${backendUrl}/subscription/payment-link`);
  if (!resp.ok) throw new Error("Failed to get payment link");
  return resp.json();
}

export interface ShareInfo {
  id: string;
  email: string;
  display_name: string | null;
  allowed_groups: string[] | null;
  created_at: string;
}

export interface SharedWithMeInfo {
  id: string;
  owner_email: string;
  owner_display_name: string | null;
  allowed_groups: string[] | null;
  created_at: string;
}

export interface SharesResponse {
  shared_by_me: ShareInfo[];
  shared_with_me: SharedWithMeInfo[];
}

export async function getShares(): Promise<SharesResponse> {
  return request<SharesResponse>("/shares", { method: "GET" }, true);
}

export async function addShare(email: string, allowedGroups?: string[]): Promise<ShareInfo> {
  return request<ShareInfo>(
    "/shares",
    { method: "POST", body: JSON.stringify({ email, allowed_groups: allowedGroups ?? null }) },
    true,
  );
}

export async function updateShare(shareId: string, allowedGroups: string[] | null): Promise<void> {
  await request(`/shares/${shareId}`, {
    method: "PATCH",
    body: JSON.stringify({ allowed_groups: allowedGroups }),
  }, true);
}

export async function deleteAccount(): Promise<void> {
  await request("/account", { method: "DELETE" }, true);
}

export async function removeShare(shareId: string): Promise<void> {
  await request(`/shares/${shareId}`, { method: "DELETE" }, true);
}

async function triggersRequest<T>(
  path: string,
  options: RequestInit = {},
): Promise<T> {
  const serverUrl = await getServerUrl();
  const triggersUrl = serverUrl === DEFAULT_SERVER ? DEFAULT_TRIGGERS : serverUrl.replace(/relay/, "triggers");
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    ...(options.headers as Record<string, string>),
  };

  const originalToken = await storage.getItem(KEYS.accessToken);
  if (originalToken) {
    headers["Authorization"] = `Bearer ${originalToken}`;
  }

  let resp = await fetch(`${triggersUrl}${path}`, { ...options, headers });

  if (resp.status === 401) {
    const currentToken = await storage.getItem(KEYS.accessToken);
    if (currentToken && currentToken !== originalToken) {
      headers["Authorization"] = `Bearer ${currentToken}`;
    } else {
      await refreshToken();
      const newToken = await storage.getItem(KEYS.accessToken);
      if (newToken) {
        headers["Authorization"] = `Bearer ${newToken}`;
      }
    }
    resp = await fetch(`${triggersUrl}${path}`, { ...options, headers });
  }

  if (!resp.ok) {
    const text = await resp.text().catch(() => "");
    let message = `HTTP ${resp.status}`;
    if (text) {
      try {
        const json = JSON.parse(text);
        message = json.error || json.message || text;
      } catch {
        message = text;
      }
    }
    throw Object.assign(new Error(message), { status: resp.status });
  }

  return resp.json();
}

export interface ApiToken {
  id: string;
  name: string;
  prefix: string;
  created_at: string;
  last_used_at: string | null;
  expires_at: string | null;
  revoked_at: string | null;
}

export interface CreatedApiToken extends ApiToken {
  secret: string;
}

export async function listApiTokens(): Promise<ApiToken[]> {
  return triggersRequest<ApiToken[]>("/api/tokens", { method: "GET" });
}

export async function createApiToken(name: string, expiresInDays?: number): Promise<CreatedApiToken> {
  return triggersRequest<CreatedApiToken>("/api/tokens", {
    method: "POST",
    body: JSON.stringify({ name, expires_in_days: expiresInDays ?? null }),
  });
}

export async function revokeApiToken(id: string): Promise<void> {
  await triggersRequest(`/api/tokens/${id}`, { method: "DELETE" });
}

export async function revealApiTokenSecret(id: string): Promise<string> {
  const resp = await triggersRequest<{ secret: string }>(`/api/tokens/${id}/secret`, { method: "GET" });
  return resp.secret;
}

export async function getTriggersBaseUrl(): Promise<string> {
  const serverUrl = await getServerUrl();
  return serverUrl === DEFAULT_SERVER ? DEFAULT_TRIGGERS : serverUrl.replace(/relay/, "triggers");
}

export async function postAnswer(
  questionId: string,
  paneId: string,
  answer: string,
): Promise<{ sent: boolean }> {
  return request<{ sent: boolean }>(
    "/api/answer",
    {
      method: "POST",
      body: JSON.stringify({
        question_id: questionId,
        pane_id: paneId,
        answer,
      }),
    },
    true,
  );
}

/** Only a rejected refresh credential should end the local login session. */
export let isInvalidRefreshError = (error: unknown): boolean =>
  error instanceof Error && "status" in error && (error.status === 400 || error.status === 401);

export let approveMachinePairing = async (code: string) => {
  let result = await request<{ ok: boolean }>("/machines/pairing/approve", { method: "POST", body: JSON.stringify({ code }) }, true);
  if (result.ok) trackRemoteEvent("remote_pairing_complete");
  return result;
};
export let registerMachinePushToken = (push_token: string, platform: string) => request<{ ok: boolean }>("/machines/push-token", { method: "POST", body: JSON.stringify({ push_token, platform }) }, true);

export let removeMachinePushToken = (push_token: string, platform: string) => request<{ ok: boolean }>("/machines/push-token", { method: "DELETE", body: JSON.stringify({ push_token, platform }) }, true);

export let machineApi = (method: string, path: string, body?: Record<string, unknown>) => request<Record<string, any>>(path, { method, ...(body ? { body: JSON.stringify(body) } : {}) }, true);
export let rentalApi = <T,>(method: string, path: string, body?: Record<string, unknown>) =>
  backendRequest<T>(path, { method, ...(body ? { body: JSON.stringify(body) } : {}) });
