import { batch, effect, signal, untracked } from "nsh";
import { connectionState, fleetActive } from "../../../bridge";
import { browserAvailability, htmlPreview, htmlPreviewNotice } from "../../../browserStore";
import { fleetDeviceById } from "../../../fleetStore";
import { tr } from "../../../i18n";
import { closeSplitPane } from "../../../splitSessionStore";
import {
  activeScene,
  activeSessionDevice,
  activeSessionKey,
  activeWorkspaceId,
  auxFileRequest,
  auxOwnerPane,
  auxPaneBlocksSessionSplit,
  auxPaneMaximized,
  auxPaneOpen,
  deviceContext,
  isAuxPaneTabVisible,
  openInAuxPane,
  secondarySessionKey,
  splitPaneOpen,
  toggleAuxPane,
  toggleTerminalPanel,
  workspaceDirectoryUnavailable,
} from "../../../state";
import { deviceException } from "../../../ui/fleet";
import { AUX_TABS } from "../../../ui/auxTabs";

const inPrimarySession = () => activeScene() === "sessions" && Boolean(activeSessionKey());
const toolbarOpenedAux = signal(false);

function primaryUnavailable(): string | undefined {
  if (!inPrimarySession()) return tr("sessions.noSessionSelected");
  if (connectionState() !== "connected") return tr("error.fleetDeviceOffline");
  const deviceId = activeSessionDevice();
  if (fleetActive()) {
    const device = fleetDeviceById(deviceId);
    if (deviceId !== deviceContext() || !device) return tr("error.fleetDeviceOffline");
    const unavailable = deviceException(device.state);
    if (unavailable === "offline") return tr("error.fleetDeviceOffline");
    if (unavailable === "update_required") return tr("device.updateNeeded");
  }
  const workspaceId = activeWorkspaceId();
  if (!workspaceId) return tr("git.noWorkspaceTitle");
  if (workspaceDirectoryUnavailable(workspaceId, deviceId)) return tr("workspace.directoryUnavailable");
}

export const toolbarTools = AUX_TABS.map(({ id, labelKey, icon }) => {
  const active = () => inPrimarySession() && isAuxPaneTabVisible(id, 0);
  const disabled = () => active() ? undefined : primaryUnavailable() ?? (
    id === "browser" && browserAvailability() === "noWebView" && !htmlPreview() && !htmlPreviewNotice()
      ? tr("browser.noWebView") : undefined
  );
  return {
    id,
    label: () => tr(labelKey),
    icon,
    active,
    disabled,
    run: () => {
      if (disabled()) return;
      batch(() => {
        if (!active()) {
          if (auxOwnerPane() === 1) auxFileRequest.set(null);
          toolbarOpenedAux.set(true);
        }
        if (id === "terminal") toggleTerminalPanel(0);
        else if (active()) toggleAuxPane();
        else openInAuxPane(id, undefined, 0);
      });
    },
  };
});

// A modal inspector can cover the split without closing its session or changing
// the pane focus. Dismissing it exposes the same live split, not a saved target.
const inspectorCoversSplit = () => auxPaneOpen() && (auxPaneMaximized() || auxPaneBlocksSessionSplit());

export function bindToolbarSplitRestoration(): void {
  let covered: { primary: string | null; workspace: string | null; secondary: string | null } | undefined;
  effect(() => {
    if (!toolbarOpenedAux() || auxOwnerPane() === 1) {
      // A repinned inspector belongs to the secondary session, not the toolbar's primary context.
      covered = undefined;
      toolbarOpenedAux.set(false);
      return;
    }
    const open = auxPaneOpen();
    const split = splitPaneOpen();
    const primary = activeSessionKey();
    const workspace = activeWorkspaceId();
    const secondary = secondarySessionKey();
    if (covered && split && covered.secondary === secondary &&
        (covered.primary !== primary || covered.workspace !== workspace)) {
      // Use the ordinary close path so the old pane saves its draft and scroll.
      untracked(() => closeSplitPane());
      covered = undefined;
    } else {
      covered = split && inspectorCoversSplit() ? { primary, workspace, secondary } : undefined;
    }
    if (!open) toolbarOpenedAux.set(false);
  });
}
