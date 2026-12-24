import { effect, signal, untracked } from "nsh";
import { loadPersistedSessionMetadata } from "../../../api";
import { backendConnection, connectionState, entryDeviceId, fleetActive } from "../../../bridge";
import { nasAllowsTarget, syncNasDirectory, controllerAccount, controllerConnecting, controllerPhase } from "../../../controller/controllerStore";
import { deviceTree, isRuntimeFleetDevice } from "../../../deviceTree";
import { fleetDeviceById, fleetNavigator, fleetWorkspaceByKey, refreshFleetNavigator } from "../../../fleetStore";
import { tr } from "../../../i18n";
import { navigateScene, revealedDevice, selectSession } from "../../../state";
import { pushToast } from "../../../ui/overlays";

interface PhoneAlertTarget {
  deviceId: string;
  workspaceId?: string;
  sessionId?: string;
}

interface PendingAlert {
  target: PhoneAlertTarget;
  account: ReturnType<typeof controllerAccount>;
  timer: ReturnType<typeof setTimeout>;
}

const ROUTE_TIMEOUT_MS = 45_000;
const pending = signal<PendingAlert | null>(null);
let stopRoutes: (() => void) | undefined;

function finish(alert: PendingAlert, message?: string): void {
  if (pending() !== alert) return;
  clearTimeout(alert.timer);
  pending.set(null);
  if (message) pushToast(message, "error");
}

function openFailed(target: PhoneAlertTarget): string {
  return tr("phone.openFailed", { url: tr(target.sessionId ? "nav.sessions" : "nav.devices") });
}

function validId(value: unknown): value is string {
  // The existing navigation stores use slash-delimited composite keys.
  return typeof value === "string" && value.length > 0 && value === value.trim() && !value.includes("/");
}

/** Accepts only a target the Android adapter recovered from an app-owned, verified notification. */
export function openPhoneAlert(target: PhoneAlertTarget): void {
  const previous = pending();
  if (previous) finish(previous);
  if (!validId(target.deviceId) || (target.workspaceId !== undefined && !validId(target.workspaceId)) ||
      (target.sessionId !== undefined && !validId(target.sessionId))) {
    pushToast(openFailed(target), "error");
    return;
  }
  const alert: PendingAlert = {
    target: { deviceId: target.deviceId, workspaceId: target.workspaceId, sessionId: target.sessionId },
    account: controllerAccount(),
    timer: setTimeout(() => finish(alert, openFailed(alert.target)), ROUTE_TIMEOUT_MS),
  };
  pending.set(alert);
}

function onlineDevice(deviceId: string) {
  const device = fleetDeviceById(deviceId);
  return device?.state === "online" && isRuntimeFleetDevice(device) ? device : null;
}

async function routeAlert(alert: PendingAlert, current: () => boolean): Promise<void> {
  const { target } = alert;
  const { deviceId, sessionId } = target;
  // A held navigator can belong to the previous entry. Join the normal store
  // refresh, and require a new snapshot before using it to admit the target.
  await syncNasDirectory();
  if (!current()) return;
  if (!nasAllowsTarget(deviceId)) return finish(alert, tr("controller.nasTargetUnavailable"));
  const held = fleetNavigator();
  await refreshFleetNavigator({ full: true, join: true });
  if (!current()) return;
  if (!fleetNavigator() || fleetNavigator() === held) return finish(alert, openFailed(target));
  if (!onlineDevice(deviceId)) return finish(alert, tr("error.fleetDeviceOffline"));

  if (!sessionId) {
    // Same route and reveal signal as showDevice(), but reveal only after the
    // settings exit guard admits navigation.
    navigateScene("all-sessions", () => {
      if (!current()) return;
      if (!onlineDevice(deviceId)) return finish(alert, tr("error.fleetDeviceOffline"));
      revealedDevice.set(deviceId);
      finish(alert);
    });
    return;
  }

  let workspaceId = target.workspaceId;
  if (!workspaceId) {
    const matches = deviceTree().find(device => device.deviceId === deviceId)?.workspaces
      .filter(workspace => workspace.sessions.some(session => session.sessionId === sessionId));
    // Do not guess the current workspace when the session is absent or ambiguous.
    if (matches?.length !== 1) return finish(alert, openFailed(target));
    workspaceId = matches[0]!.workspaceId;
  }
  const key = { deviceId, workspaceId };
  const workspace = fleetWorkspaceByKey(key);
  if (!workspace) return finish(alert, openFailed(target));
  if (workspace.directoryUnavailable) return finish(alert, tr("workspace.directoryUnavailable"));

  // The preview is not proof of existence (and only contains recent sessions).
  // An explicit owner route also prevents a fallback to the entry or active device.
  const session = await loadPersistedSessionMetadata(sessionId, workspaceId, { target: deviceId, requireFleet: true });
  if (!current()) return;
  if (session?.sessionId !== sessionId ||
      (session.workspaceId && session.workspaceId !== workspaceId) ||
      (session.deviceId && session.deviceId !== deviceId)) return finish(alert, openFailed(target));

  navigateScene("sessions", () => {
    if (!current()) return;
    if (!onlineDevice(deviceId)) return finish(alert, tr("error.fleetDeviceOffline"));
    const latest = fleetWorkspaceByKey(key);
    if (!latest) return finish(alert, openFailed(target));
    if (latest.directoryUnavailable) return finish(alert, tr("workspace.directoryUnavailable"));
    selectSession(sessionId, deviceId, key.workspaceId);
    finish(alert);
  });
}

/** Mount once at the Android JBots app root, outside the connected-only studio. */
export function startPhoneAlertRoutes(): () => void {
  if (stopRoutes) return stopRoutes;
  const stopped = signal(false);
  stopRoutes = () => {
    if (stopped()) return;
    stopped.set(true);
    stopRoutes = undefined;
    const alert = pending();
    if (alert) finish(alert);
  };

  effect(() => {
    if (stopped()) return;
    const alert = pending();
    if (!alert) return;
    const phase = controllerPhase();
    const account = controllerAccount();
    const connecting = controllerConnecting();
    const state = connectionState();
    const fleet = fleetActive();
    const connection = backendConnection();
    const entry = entryDeviceId();
    if (account && alert.account === null) alert.account = account;

    let cancelled = false;
    untracked(() => {
      if ((alert.account !== null && account !== alert.account) ||
          phase === "email" || phase === "code" || phase === "github") {
        return finish(alert, tr("controller.error.signedOut"));
      }
      if (phase === "starting" || phase === "opening" || connecting || state === "reconnecting" || state === "connecting") return;
      if (phase !== "connected" || state !== "connected") return finish(alert, tr("error.fleetDeviceOffline"));
      if (!account || !fleet) return finish(alert, tr("error.fleetUnavailable"));

      const current = () => !cancelled && pending() === alert && !stopped() &&
        controllerPhase() === "connected" && controllerAccount() === account &&
        backendConnection() === connection && entryDeviceId() === entry && connectionState() === "connected" && fleetActive();
      void routeAlert(alert, current).catch(() => {
        if (current()) finish(alert, openFailed(alert.target));
      });
    });
    return () => { cancelled = true; };
  });
  return stopRoutes;
}
