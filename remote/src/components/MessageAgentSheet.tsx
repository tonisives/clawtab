import { useCallback, useEffect, useState } from "react";
import { PaneOverviewModal, type DetectedProcess, type PaneOverviewMenuItem } from "@clawtab/shared";
import { useAgentActions } from "../hooks/useAgentActions";
import { toggleAutoYes } from "../lib/autoYes";
import { stopSession } from "../lib/stopSession";
import { useJobsStore } from "../store/jobs";
import { useNotificationStore } from "../store/notifications";
import { usePinsStore } from "../store/pins";
import type { NotificationChromeMessage } from "./NotificationChrome";

export function MessageAgentSheet({ paneId, message, process, menu, onClose }: {
  paneId: string;
  message: NotificationChromeMessage;
  process?: DetectedProcess;
  menu: PaneOverviewMenuItem[];
  onClose: () => void;
}) {
  const agentActions = useAgentActions(paneId, true);
  const autoYesActive = useNotificationStore(state => state.autoYesPaneIds.has(paneId));
  const pinKey = `pane:${paneId}`;
  const isPinned = usePinsStore(state => state.pinnedItems.includes(pinKey));
  const hydratePins = usePinsStore(state => state.hydrate);
  const [stopping, setStopping] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  useEffect(() => { hydratePins(); }, [hydratePins]);
  const stop = useCallback(async () => {
    setStopping(true); setStopError(null);
    try {
      await stopSession(paneId);
      useJobsStore.getState().removeDetectedProcess(paneId);
      onClose();
    } catch (error) { setStopError(error instanceof Error ? error.message : "Please try again."); }
    finally { setStopping(false); }
  }, [paneId, onClose]);

  return <PaneOverviewModal visible onClose={onClose} paneId={paneId}
    alert={process?._agent_alert}
    model={process?.model_id ?? message.model}
    effort={process?.agent_effort}
    startedAt={process?.session_started_at}
    cwd={process?.cwd ?? message.cwd}
    tmuxSession={process?.tmux_session}
    windowName={process?.window_name ?? message.window}
    firstQuery={process?.first_query}
    lastQuery={process?.last_query}
    actions={{
      ...agentActions,
      menu,
      autoYesActive,
      onToggleAutoYes: () => toggleAutoYes(paneId, message.title),
      isPinned,
      onTogglePin: () => usePinsStore.getState().togglePin(pinKey),
      onStop: process ? stop : undefined,
      stopping,
      stopError,
    }} />;
}
