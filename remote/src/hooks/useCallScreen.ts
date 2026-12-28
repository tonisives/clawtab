import { useEffect } from "react"
import { usePathname, useRouter } from "expo-router"
import { useCalls, watchCalls } from "../lib/calls"

/** Opens the call when it is answered, also when that is what started the app. */
export let useCallScreen = () => {
  let router = useRouter()
  let path = usePathname()
  let active = useCalls(({ call }) => !!call?.answered && call.phase !== "ended")
  let id = useCalls(({ call }) => call?.id)
  useEffect(watchCalls, [])
  useEffect(() => {
    if (active && path !== "/call") router.push("/call")
    // Only an answered call opens the screen. Leaving it is up to the owner.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, id])
}
