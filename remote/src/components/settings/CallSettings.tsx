import { useState } from "react"
import { Switch, Text, View } from "react-native"
import { disableCalls, enableCalls, useCalls } from "../../lib/calls"
import { colors } from "../../theme/colors"
import { SettingsGroup, SettingsPage, styles } from "./SettingsPage"

export let CallSettings = () => {
  let { enabled, progress } = useCalls((state) => state.setup)
  let [busy, setBusy] = useState(false)
  let [error, setError] = useState<string | null>(null)
  let working = busy || progress !== null
  let change = async (on: boolean) => {
    setBusy(true)
    setError(null)
    try {
      await (on ? enableCalls() : disableCalls())
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : "Calls could not be turned on")
    } finally {
      setBusy(false)
    }
  }
  let detail = progress === null
    ? enabled ? "Decline a call to reply in writing instead" : "Downloads about 550 MB"
    : progress < 0.7 ? `Downloading ${Math.round(progress / 0.7 * 100)}%` : "Preparing the voice"
  return <SettingsPage>
    <View style={styles.section}>
      <Text style={styles.cacheDescription}>Pinned agents ring this phone when they need you. Allow another agent with cwt agent calls on.</Text>
      <SettingsGroup>
        <View style={styles.row}>
          <View style={styles.rowText}>
            <Text style={styles.rowTitle}>Calls from agents</Text>
            <Text style={styles.rowDetail}>{detail}</Text>
          </View>
          <Switch value={enabled || working} disabled={working} onValueChange={change} accessibilityLabel="Calls from agents" trackColor={{ false: colors.borderLight, true: colors.accent }} ios_backgroundColor={colors.borderLight} />
        </View>
      </SettingsGroup>
      {error && <Text style={[styles.usageDescription, { color: colors.danger }]}>{error}</Text>}
    </View>
  </SettingsPage>
}
