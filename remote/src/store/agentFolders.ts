import AsyncStorage from "@react-native-async-storage/async-storage"
import { create } from "zustand"
import type { AgentFolderChoice } from "@clawtab/shared"

const MAX_RECENT = 8
const storageKey = (user: string) => `clawtab_agent_folders_${user}`
let account: string | null = null

export const useAgentFolders = create<AgentFolderChoice>((set, get) => ({
  current: {},
  recent: {},
  onChange: (machine, path) => {
    const { current, recent } = get()
    const next = {
      current: { ...current, [machine]: path },
      recent: { ...recent, [machine]: [path, ...(recent[machine] ?? []).filter(item => item !== path)].slice(0, MAX_RECENT) },
    }
    set(next)
    if (account) void AsyncStorage.setItem(storageKey(account), JSON.stringify(next)).catch(() => {})
  },
}))

export async function loadAgentFolders(user: string) {
  account = user
  const empty = useAgentFolders.getState()
  try {
    const saved = JSON.parse(await AsyncStorage.getItem(storageKey(user)) ?? "null")
    // A folder picked while this was loading wins.
    if (saved && account === user && useAgentFolders.getState() === empty)
      useAgentFolders.setState({ current: saved.current ?? {}, recent: saved.recent ?? {} })
  } catch { /* Start with the home folder. */ }
}

export function resetAgentFolders() {
  account = null
  useAgentFolders.setState({ current: {}, recent: {} })
}
