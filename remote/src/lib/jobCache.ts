import AsyncStorage from "@react-native-async-storage/async-storage";
import type { MachineCache } from "@clawtab/shared";

const LEGACY_KEYS = ["clawtab_cached_jobs", "clawtab_cached_statuses", "clawtab_cached_questions"];
const machinesKey = (user: string) => `clawtab_cached_machines_${user}`;
const SAVE_DELAY_MS = 2000;

let pending: { user: string; read: () => MachineCache } | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;

// Saves the last machine list and its rows, so the next launch can show them while it connects.
export function saveMachineCache(user: string, read: () => MachineCache) {
  pending = { user, read };
  timer ??= setTimeout(flushMachineCache, SAVE_DELAY_MS);
}

export function flushMachineCache() {
  const save = pending;
  cancelMachineCache();
  if (!save) return;
  AsyncStorage.setItem(machinesKey(save.user), JSON.stringify(save.read()))
    .catch((e) => console.log("[cache] failed to save machines:", e));
}

export function cancelMachineCache() {
  if (timer) clearTimeout(timer);
  timer = undefined;
  pending = null;
}

export async function loadMachineCache(user: string): Promise<MachineCache | null> {
  try {
    const raw = await AsyncStorage.getItem(machinesKey(user));
    const cached = raw ? JSON.parse(raw) : null;
    return Array.isArray(cached?.machines) ? cached : null;
  } catch (e) {
    console.log("[cache] failed to load:", e);
    return null;
  }
}

export async function clearCache(user?: string | null) {
  cancelMachineCache();
  try {
    await AsyncStorage.multiRemove([...LEGACY_KEYS, ...(user ? [machinesKey(user), ...LEGACY_KEYS.map((key) => `${key}_${user}`)] : [])]);
  } catch (e) {
    console.log("[cache] failed to clear:", e);
  }
}
