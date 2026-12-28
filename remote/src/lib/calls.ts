import { requireOptionalNativeModule } from "expo"
import { create } from "zustand"
import { registerMachinePushToken, removeMachinePushToken } from "../api/client"

export type Call = {
  id: string
  machine: string
  pane: string | null
  title: string
  agent: string
  phase: "ringing" | "connecting" | "listening" | "thinking" | "speaking" | "ended"
  answered: boolean
  muted: boolean
  captions: { who: "agent" | "you" | "sent"; text: string }[]
  error: string | null
}
/** progress is set while the speech models download, 0 to 1. */
type Setup = { enabled: boolean; token: string | null; progress: number | null }
type NativeCalls = {
  addListener(event: "onCall", listener: (event: { call: Call | null }) => void): { remove(): void }
  addListener(event: "onSetup", listener: (setup: Setup) => void): { remove(): void }
  current(): Promise<Call | null>
  setup(): Promise<Setup>
  enable(): Promise<string>
  disable(): Promise<string | null>
  say(text: string): Promise<void>
  setMuted(muted: boolean): Promise<void>
  hangUp(): Promise<void>
}

// Missing on Android, on the web and in iOS builds from before calls.
let native = requireOptionalNativeModule<NativeCalls>("ClawTabCalls")
export let callsSupported = native !== null

type CallsState = { setup: Setup; call: Call | null }
/** call stays after the end, so the screen can still show what was said. */
export let useCalls = create<CallsState>(() => ({ setup: { enabled: false, token: null, progress: null }, call: null }))

let registered: string | null = null
let applySetup = (setup: Setup) => {
  useCalls.setState({ setup })
  if (!setup.enabled || !setup.token || setup.token === registered) return
  let token = setup.token
  registered = token
  registerMachinePushToken(token, "ios_voip").catch(() => { if (registered === token) registered = null })
}
let applyCall = (call: Call | null) => {
  if (call) useCalls.setState({ call })
}

/** Follows calls while somebody is signed in. */
export let watchCalls = () => {
  if (!native) return () => {}
  let listeners = [
    native.addListener("onCall", ({ call }) => applyCall(call)),
    native.addListener("onSetup", applySetup),
  ]
  native.setup().then(applySetup).catch(() => {})
  native.current().then(applyCall).catch(() => {})
  return () => {
    registered = null
    listeners.forEach((listener) => listener.remove())
  }
}

export let enableCalls = async () => {
  if (!native) return
  let token = await native.enable()
  await registerMachinePushToken(token, "ios_voip")
  registered = token
}

/** Also called before signing out, so the phone does not ring for that account. */
export let disableCalls = async () => {
  let token = await native?.disable()
  registered = null
  if (token) await removeMachinePushToken(token, "ios_voip").catch(() => {})
}

export let sayInCall = (text: string) => native?.say(text)
export let muteCall = (muted: boolean) => native?.setMuted(muted)
export let hangUp = () => native?.hangUp()
