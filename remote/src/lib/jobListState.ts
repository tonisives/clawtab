export let jobListState = ({ authenticated, authLoading, connected, hostOnline, loaded, hasRows = false, error }: {
  authenticated: boolean
  authLoading: boolean
  connected: boolean
  hostOnline: boolean
  loaded: boolean
  hasRows?: boolean
  error?: string | null
}) => {
  if (authLoading) return { demo: false, loading: "Loading your account…" }
  if (!authenticated && !connected) return { demo: true, loading: null }
  if (!connected && error === "Relay subscription required") return { demo: true, loading: null }
  // Saved or earlier rows stay on screen while the connection catches up.
  if (authenticated && hasRows) return { demo: false, loading: null }
  if (!connected) return { demo: false, loading: "Connecting to relay…" }
  if (hostOnline && !loaded) return { demo: false, loading: "Loading jobs…" }
  return { demo: false, loading: null }
}
