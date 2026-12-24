// The controller shell's state: sign in with email or GitHub, the account's
// devices, and the device this window drives. Every fact comes from the
// installed `ControllerPort`; this store only remembers what the shell shows.
//
// After sign-in nothing asks the user which device to use: the shell connects
// to the device this page was opened for (the web handoff), or to the one
// `pickUiSourceDevice` ranks first, and tries the next one when a connection
// fails. The device list appears only when none can be used (none online,
// every one too old) or when the user asks for it (Switch device).

import { batch, Clipboard, computed, openUrl, signal } from "nsh";
import { IdleControllerError } from "./controllerPort";
import { forgetSessionHint } from "./sessionHint";
import { installBackendConnection } from "../bridge";
import {
  EVENTS_DROPPED_EVENT,
  EVENTS_DROPPED_INSTANCE_CHANGED,
  FLEET_ENTRY_LOST,
  FLEET_PROTOCOL_VERSION,
  fleetErrorKind,
  type FleetCursor,
} from "../fleetTypes";
import { ENTRY_CHANGED_REASON, fleetEntryCandidates, withFleetFailover } from "./fleetEntry";
import { currentLocale, tr } from "../i18n";
import { ensureRemoteDisclaimer } from "../remoteDisclaimerStore";
import {
  controllerErrorCode,
  controllerPort,
  ControllerError,
  isValidGitHubAuthUrl,
  type ControllerAccount,
  type NasInventory,
  type ControllerCodeChallenge,
  type ControllerGitHubChallenge,
  type ControllerConnection,
  type ControllerDevice,
  type ControllerErrorCode,
  type ControllerUiPlacement,
  type ControllerUiUpdate,
} from "./controllerPort";

/**
 * `opening`: connecting to a device, or leaving this page for a device's own
 * UI (`controllerOpening` names the device; `null` while going back to the list).
 */
export type ControllerPhase = "starting" | "email" | "code" | "github" | "opening" | "devices" | "connected";

export interface ControllerFailure {
  code: ControllerErrorCode;
  message: string;
  retryAfterSeconds: number | null;
  /** What it is about (a UI file), when the code has one. */
  detail: string | null;
}

export const controllerPhase = signal<ControllerPhase>("starting");
export const controllerAccount = signal<ControllerAccount | null>(null);
// Inventory is never used to populate controllerTargets or fleet routes.
export const nasInventory = signal<NasInventory | null>(null);
export const nasInventoryFailed = signal(false);
let inventoryRead: Promise<void> | null = null;
export function refreshNasInventory(): Promise<void> {
  const account = controllerAccount();
  const read = controllerPort()?.nasInventory;
  if (!account || !read) return Promise.resolve();
  if (inventoryRead) return inventoryRead;
  const pending = read().then(result => {
    if (inventoryRead !== pending || controllerAccount() !== account) return;
    const self = result.account;
    if (account.deviceId !== self.deviceId || account.accountId !== self.accountId || account.nasOrigin !== self.nasOrigin) {
      throw new Error("Changed binding");
    }
    batch(() => {
      nasInventory.set(result);
      nasInventoryFailed.set(false);
      if (self.deviceName !== account.deviceName || self.deviceAlias !== account.deviceAlias) controllerAccount.set(self);
    });
  }).catch(() => {
    if (inventoryRead === pending && controllerAccount() === account) nasInventoryFailed.set(true);
  }).finally(() => { if (inventoryRead === pending) inventoryRead = null; });
  inventoryRead = pending;
  return pending;
}

export async function renameNasDevice(name: string): Promise<void> {
  const current = controllerAccount();
  const rename = controllerPort()?.renameNas;
  if (!current || !rename || nasTransitionPending()) throw new Error("Unavailable binding");
  inventoryRead = null;
  const result = await rename(name);
  if (controllerAccount() !== current || current.deviceId !== result.deviceId ||
      current.accountId !== result.accountId || current.nasOrigin !== result.nasOrigin || !result.deviceName) {
    throw new Error("Changed binding");
  }
  inventoryRead = null;
  controllerAccount.set({ ...current, deviceName: result.deviceName, deviceAlias: result.deviceAlias });
}

function setControllerAccount(account: ControllerAccount | null): void {
  inventoryRead = null;
  nasInventory.set(null);
  nasInventoryFailed.set(false);
  const previous = controllerAccount()?.accountId;
  if (previous && previous !== account?.accountId) forgetSessionHint(previous);
  controllerAccount.set(account);
}

export const controllerChallenge = signal<ControllerCodeChallenge | null>(null);
export const controllerGitHub = signal<ControllerGitHubChallenge | null>(null);
export const controllerGitHubExpired = signal(false);
export const controllerGitHubNotice = signal("");
export const controllerDevices = signal<ControllerDevice[] | null>(null);
export const controllerTargets = computed(() => controllerDevices()?.filter(row => row.selectable !== false) ?? []);
export function nasAllowsTarget(id: string): boolean {
  return !controllerPort()?.bindNas || (controllerFailure()?.detail !== "nas_directory" && controllerTargets().some(row => row.deviceId === id));
}
let directoryRead: Promise<void> | null = null;
// One refresh for the whole phone, including reconnect and notification routes.
export function syncNasDirectory(): Promise<void> {
  const port = controllerPort();
  const account = controllerAccount();
  if (!port?.bindNas || !account || controllerBusy() || controllerConnecting()) return Promise.resolve();
  if (directoryRead) return directoryRead;
  directoryRead = port.listDevices().then(rows => {
    if (controllerAccount() !== account || controllerBusy() || controllerConnecting()) return;
    const current = controllerDevice();
    const activeRow = rows.find(row => row.deviceId === current?.deviceId);
    const denied = current && activeRow?.remoteControlAllowed === false;
    if (denied) {
      stopUiUpdateWatch();
      const old = connection;
      connection = null;
      batch(() => {
        controllerPhase.set("devices");
        controllerDevice.set(null);
        controllerDevices.set(rows);
        controllerFailure.set({ code: "unavailable", message: "", detail: activeRow?.online ? "nas_control_disabled" : "nas_target", retryAfterSeconds: null });
        installBackendConnection(createIdleConnection());
      });
      old?.close();
    } else {
      controllerDevices.set(rows);
      if (controllerFailure()?.detail === "nas_directory") controllerFailure.set(null);
    }
  }).catch(() => {
    if (controllerAccount() !== account || controllerBusy() || controllerConnecting()) return;
    if (controllerPhase() === "devices") controllerDevices.set(null);
    controllerFailure.set({ code: "network", message: tr("controller.nasRequestError"), detail: "nas_directory", retryAfterSeconds: null });
  }).finally(() => { directoryRead = null; });
  return directoryRead;
}
export const controllerBusy = signal(false);
export const controllerFailure = signal<ControllerFailure | null>(null);
/** The device being connected now (its row shows progress). */
export const controllerConnecting = signal<string | null>(null);
/** The device this window drives. */
export const controllerDevice = signal<ControllerDevice | null>(null);
/** How long the last connect took (shown in the device bar). */
export const controllerConnectMs = signal<number | null>(null);
/** The device being opened while the phase is `opening` (`null`: going back to the list). */
export const controllerOpening = signal<ControllerDevice | null>(null);
/** Newer web UI bundle ready to load without forcibly interrupting the active tab. */
export const controllerUiUpdate = signal<ControllerUiUpdate | null>(null);
/** True while applying a web UI update (navigating to the new bundle). */
export const controllerUiUpdating = signal(false);

let connection: ControllerConnection | null = null;
let stopUiEventWatch: (() => void) | null = null;
let uiCheckTimer: ReturnType<typeof setTimeout> | null = null;
let uiCheckInFlight = false;
const dismissedUiBundleIds = new Set<string>();
/** The device this page was opened for, until the first device list is read. */
let launchDevice: string | null = null;
/** Pick nothing at the first device list (the user asked to see it, or a UI failed). */
let launchShowsDevices = false;
/** Why the previous page came back (a UI file failed), shown on the first list. */
let launchFailure: ControllerFailure | null = null;

function failure(error: unknown): ControllerFailure {
  return {
    code: controllerErrorCode(error),
    message: error instanceof Error ? error.message : String(error),
    retryAfterSeconds: error instanceof ControllerError ? error.retryAfterSeconds : null,
    detail: error instanceof ControllerError ? error.detail : null,
  };
}

/** Compares two dotted versions (`1.0.12` > `1.0.9`); a missing one is the oldest. */
function compareVersions(a: string | null, b: string | null): number {
  if (a === b) return 0;
  if (!a) return -1;
  if (!b) return 1;
  const left = a.split(/[.+-]/);
  const right = b.split(/[.+-]/);
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    const x = Number.parseInt(left[index] ?? "0", 10);
    const y = Number.parseInt(right[index] ?? "0", 10);
    if (Number.isNaN(x) || Number.isNaN(y)) {
      const x2 = left[index] ?? "";
      const y2 = right[index] ?? "";
      if (x2 !== y2) return x2 < y2 ? -1 : 1;
    } else if (x !== y) {
      return x - y;
    }
  }
  return 0;
}

/** Lower is closer: the Link route the port reported, unknown last. */
const ROUTE_RANK: Record<string, number> = {
  direct_lan: 0,
  direct_ipv6: 1,
  direct_ipv4: 1,
  relayed_peer: 2,
  relayed_server: 3,
};

function routeRank(device: ControllerDevice): number {
  return device.route ? (ROUTE_RANK[device.route] ?? 4) : 5;
}

/**
 * The device whose UI this page loads and drives, among those not yet tried.
 * When the backend supplies ranked `entryCandidates`, that server/native order
 * is respected verbatim (display-only); only older hosts without
 * `entryCandidates` fall back to version/route ranking. `null` when none is left.
 */
export function pickUiSourceDevice(
  devices: readonly ControllerDevice[],
  tried: ReadonlySet<string> = new Set(),
  rankedIds?: readonly string[] | null,
): ControllerDevice | null {
  const candidates = devices.filter(device => device.selectable !== false && device.connectable && !device.unavailable && !tried.has(device.deviceId));
  if (rankedIds && rankedIds.length > 0) {
    const byId = new Map(candidates.map(device => [device.deviceId, device]));
    for (const id of rankedIds) {
      const match = byId.get(id);
      if (match) return match;
    }
  }
  candidates.sort(
    (a, b) =>
      compareVersions(b.clientVersion, a.clientVersion) ||
      routeRank(a) - routeRank(b) ||
      Number(b.online) - Number(a.online),
  );
  return candidates[0] ?? null;
}

// The native vault keeps expired bindings until an explicit local sign-out.
// Keep that action reachable rather than offering a bind the vault will refuse.
function showSignInRequired(): void {
  if (controllerPort()?.bindNas && controllerAccount()) {
    controllerDevices.set(null);
    controllerPhase.set("devices");
    return;
  }
  setControllerAccount(null);
  controllerPhase.set("email");
}

async function run<T>(work: () => Promise<T>): Promise<T | undefined> {
  if (controllerBusy()) return undefined;
  controllerBusy.set(true);
  controllerFailure.set(null);
  try {
    return await work();
  } catch (error) {
    const reason = failure(error);
    controllerFailure.set(reason);
    if (reason.code === "signed_out" && controllerPhase() !== "email" && controllerPhase() !== "code") {
      showSignInRequired();
    }
    return undefined;
  } finally {
    controllerBusy.set(false);
  }
}

/** Restores a signed-in session and opens a device (or shows the email step). */
export async function startController(): Promise<void> {
  const port = controllerPort();
  if (!port) return;
  controllerPhase.set("starting");
  try {
    const launch = port.launchState ? await port.launchState() : null;
    launchDevice = launch?.deviceId ?? null;
    launchShowsDevices = launch?.showDevices === true || launch?.failure != null;
    launchFailure = launch?.failure ? failure(launch.failure) : null;
    const account = await port.restore();
    setControllerAccount(account);
    if (account) {
      await openUiSourceDevice();
    } else {
      if (launchFailure) controllerFailure.set(launchFailure);
      launchFailure = null;
      controllerPhase.set("email");
    }
  } catch (error) {
    controllerFailure.set(failure(error));
    controllerPhase.set("email");
  }
}

/**
 * Reads the account's devices and connects to the UI source: the device this
 * page was opened for, else `pickUiSourceDevice`'s choice, then the next one
 * while connections fail. Ends on the device list when none can be used.
 */
async function openUiSourceDevice(): Promise<void> {
  const port = controllerPort();
  if (!port) return;
  controllerOpening.set(null);
  controllerPhase.set("opening");
  if (port.bindNas) controllerDevices.set(null);
  const devices = await run(() => port.listDevices());
  if (!devices) {
    controllerPhase.set(controllerAccount() ? "devices" : "email");
    return;
  }
  controllerDevices.set(devices);
  if (launchShowsDevices) {
    launchShowsDevices = false;
    launchDevice = null;
    if (launchFailure) controllerFailure.set(launchFailure);
    launchFailure = null;
    controllerPhase.set("devices");
    return;
  }
  const ranked = await fleetEntryCandidates(port);
  const tried = new Set<string>();
  const first = launchDevice ? devices.find(device => device.deviceId === launchDevice && device.connectable) : undefined;
  launchDevice = null;
  let next: ControllerDevice | null = first ?? pickUiSourceDevice(devices, tried, ranked);
  let tooOld = 0;
  while (next) {
    tried.add(next.deviceId);
    const outcome = await connectControllerDevice(next, { fromList: false, rankedCandidates: ranked });
    if (outcome === "connected" || outcome === "away") return;
    const reason = controllerFailure();
    if (reason?.code === "signed_out") return;
    // This page itself must be reloaded: another device would not help.
    if (reason?.code === "page_outdated") break;
    if (reason?.code === "device_ui_unavailable") tooOld += 1;
    next = pickUiSourceDevice(devices, tried, ranked);
  }
  if (tried.size > 1 && tooOld === tried.size) {
    controllerFailure.set({
      code: "device_ui_unavailable",
      message: "Every online device is too old to open in a browser",
      retryAfterSeconds: null,
      detail: "all",
    });
  }
  controllerPhase.set(controllerAccount() ? "devices" : "email");
}

export async function requestControllerCode(email: string): Promise<void> {
  const port = controllerPort();
  if (!port || port.bindNas || !email.trim()) return;
  if (!(await ensureRemoteDisclaimer(() => requestControllerCode(email)))) return;
  const challenge = await run(() => port.requestCode(email.trim(), { locale: currentLocale() }));
  if (challenge) {
    controllerChallenge.set(challenge);
    controllerPhase.set("code");
  }
}

export async function verifyControllerCode(code: string): Promise<void> {
  const port = controllerPort();
  const challenge = controllerChallenge();
  if (!port || port.bindNas || !challenge) return;
  await completeSignIn(() => port.verifyCode(challenge, code.replace(/\s+/g, "")));
}

/** Recovery is only offered for a native, unrecoverable old identity on the sign-in screen. */
export function nasRecoveryFailure(): ControllerFailure | null {
  const port = controllerPort();
  if (!port?.bindNas || !port.recoverNasIdentity || controllerAccount() || controllerPhase() !== "email") return null;
  const reason = controllerFailure();
  switch (reason?.detail) {
    case "nas_missing_key":
    case "nas_bad_tag":
    case "nas_invalidated": return reason;
    default: return null;
  }
}

/** Confirm only the failure the user reviewed. Never retry a sign-in or revoke the old device. */
export async function recoverControllerNasIdentity(confirmed: ControllerFailure): Promise<void> {
  const port = controllerPort();
  if (!port?.recoverNasIdentity || nasTransitionPending() || !confirmed || confirmed !== nasRecoveryFailure()) return;
  // Keep the recovery screen mounted (and disabled) until native archival succeeds.
  controllerBusy.set(true);
  try {
    await port.recoverNasIdentity();
    controllerFailure.set(null);
  } catch (error) {
    controllerFailure.set(failure(error));
  } finally {
    controllerBusy.set(false);
  }
}

export async function bindControllerNas(address: string, password: string): Promise<void> {
  const bind = controllerPort()?.bindNas;
  if (!bind || nasRecoveryFailure() || !address.trim() || !password) return;
  await completeSignIn(() => bind(address.trim(), password));
}

async function completeSignIn(signIn: () => Promise<ControllerAccount>): Promise<void> {
  const account = await run(signIn);
  if (account) {
    setControllerAccount(account);
    controllerChallenge.set(null);
    await openUiSourceDevice();
  }
}

export async function openControllerGitHubPage(): Promise<void> {
  const flow = controllerGitHub();
  if (!flow) return;
  if (!isValidGitHubAuthUrl(flow.authorizationUrl)) {
    controllerFailure.set(
      new ControllerError("unavailable", "The account service returned an invalid GitHub authorization."),
    );
    return;
  }
  try {
    const result = await openUrl(flow.authorizationUrl);
    if (result && !result.opened) {
      controllerGitHubNotice.set(tr("auth.openUrlFallback"));
      return;
    }
    controllerGitHubNotice.set("");
    controllerFailure.set(null);
  } catch {
    controllerGitHubNotice.set(tr("auth.openUrlFallback"));
  }
}

export async function copyControllerGitHubUrl(): Promise<boolean> {
  const url = controllerGitHub()?.authorizationUrl;
  if (!url) return false;
  try {
    await Clipboard.writeText(url);
    controllerGitHubNotice.set(tr("signin.linkCopied"));
    return true;
  } catch {
    controllerGitHubNotice.set(tr("signin.linkCopyFailed"));
    return false;
  }
}

export async function startControllerGitHub(): Promise<void> {
  const github = controllerPort()?.github;
  if (!github || !(await ensureRemoteDisclaimer(startControllerGitHub))) return;
  controllerGitHubNotice.set("");
  const challenge = await run(() => github.start());
  if (!challenge) return;
  controllerGitHubExpired.set(false);
  controllerGitHub.set(challenge);
  controllerPhase.set("github");
  await openControllerGitHubPage();
}

export async function pollControllerGitHub(): Promise<void> {
  const github = controllerPort()?.github;
  const flow = controllerGitHub();
  if (!github || !flow || controllerGitHubExpired()) return;
  const result = await run(() => github.poll(flow.transactionId));
  if (!result || controllerGitHub() !== flow) return;
  if (result.status === "expired") {
    controllerGitHubNotice.set("");
    controllerGitHubExpired.set(true);
  }
  if (result.status === "authorized") {
    controllerGitHubNotice.set("");
    controllerGitHub.set(null);
    setControllerAccount(result.account);
    await openUiSourceDevice();
  }
}

/** Back to the email step (another address, or a code that expired). */
export function restartControllerSignIn(): void {
  if (controllerBusy()) return;
  controllerGitHub.set(null);
  controllerGitHubExpired.set(false);
  controllerGitHubNotice.set("");
  controllerChallenge.set(null);
  controllerFailure.set(null);
  controllerPhase.set("email");
}

export async function refreshControllerDevices(): Promise<void> {
  const port = controllerPort();
  if (!port) return;
  const devices = await run(() => port.listDevices());
  if (devices || port.bindNas) controllerDevices.set(devices ?? null);
}

export type ConnectOutcome = "connected" | "away" | "failed";

function stopUiUpdateWatch(): void {
  if (uiCheckTimer !== null) {
    clearTimeout(uiCheckTimer);
    uiCheckTimer = null;
  }
  stopUiEventWatch?.();
  stopUiEventWatch = null;
  controllerUiUpdate.set(null);
  controllerUiUpdating.set(false);
}

/**
 * Checks whether the active device or its fleet now advertises a newer web UI
 * bundle than this page is running (e.g. after `openbitfun update` restarted
 * the CLI daemon or a peer device rejoined on a newer build).
 */
export async function checkControllerUiUpdate(): Promise<void> {
  const port = controllerPort();
  const active = connection;
  if (!port?.checkUiUpdate || !active || active.state() !== "connected" || uiCheckInFlight) return;
  uiCheckInFlight = true;
  try {
    let update: ControllerUiUpdate | null;
    try {
      update = await port.checkUiUpdate(active);
    } catch {
      // Transient RPC or loader error: leave any current notice untouched.
      return;
    }
    if (connection !== active) return;
    if (!update) {
      controllerUiUpdate.set(null);
      return;
    }
    if (dismissedUiBundleIds.has(update.bundleId)) return;
    controllerUiUpdate.set(update);
  } finally {
    uiCheckInFlight = false;
  }
}

export function scheduleControllerUiUpdateCheck(delayMs = 800): void {
  if (uiCheckTimer !== null) clearTimeout(uiCheckTimer);
  uiCheckTimer = setTimeout(() => {
    uiCheckTimer = null;
    void checkControllerUiUpdate();
  }, delayMs);
}

export function dismissControllerUiUpdate(): void {
  const current = controllerUiUpdate();
  if (current) dismissedUiBundleIds.add(current.bundleId);
  controllerUiUpdate.set(null);
}

export async function applyControllerUiUpdate(): Promise<void> {
  const current = controllerUiUpdate();
  if (!current || controllerUiUpdating()) return;
  controllerUiUpdating.set(true);
  try {
    await current.apply();
  } catch (error) {
    controllerUiUpdating.set(false);
    const reason = failure(error);
    controllerFailure.set(reason);
    if (reason.code === "signed_out") {
      showSignInRequired();
    }
  }
}

function startUiUpdateWatch(active: ControllerConnection): void {
  stopUiUpdateWatch();
  if (!controllerPort()?.checkUiUpdate) return;
  stopUiEventWatch = active.subscribe(events => {
    if (connection !== active) return;
    for (const item of events) {
      if (item.event !== EVENTS_DROPPED_EVENT) continue;
      const reason = (item.payload as { reason?: unknown } | null)?.reason;
      if (reason === EVENTS_DROPPED_INSTANCE_CHANGED || reason === ENTRY_CHANGED_REASON) {
        scheduleControllerUiUpdateCheck();
        return;
      }
    }
  });
}

/**
 * Connects to `device` and places its UI: here, or this page leaves for the
 * device's own UI. A failure stays in `controllerFailure`; from the list
 * (`fromList`, the default) the list stays, otherwise the caller decides.
 */
export async function connectControllerDevice(
  device: ControllerDevice,
  options: { fromList?: boolean; rankedCandidates?: readonly string[] | null } = {},
): Promise<ConnectOutcome> {
  const port = controllerPort();
  if (!port || controllerConnecting()) return "failed";
  if (port.bindNas && (!controllerAccount() || controllerBusy() || !device.connectable || device.unavailable)) return "failed";
  const fromList = options.fromList !== false;
  controllerConnecting.set(device.deviceId);
  controllerFailure.set(null);
  if (!fromList) {
    controllerOpening.set(device);
    controllerPhase.set("opening");
  }
  const started = Date.now();
  let opened: ControllerConnection | null = null;
  try {
    // A fleet hello with a cursor the entry walker keeps if this device is lost.
    const cursor: FleetCursor = {};
    if (port.bindNas && fromList) {
      const account = controllerAccount();
      const rows = await port.listDevices();
      if (account !== controllerAccount()) return "failed";
      controllerDevices.set(rows);
      const fresh = controllerTargets().find(row => row.deviceId === device.deviceId);
      if (!fresh?.connectable || fresh.unavailable) {
        const denied = rows.some(row => row.deviceId === device.deviceId && row.remoteControlAllowed === false);
        controllerFailure.set({ code: "unavailable", message: "", detail: denied ? "nas_control_disabled" : "nas_target", retryAfterSeconds: null });
        return "failed";
      }
      device = fresh;
    }
    opened = await port.connect(device.deviceId, { fleet: { protocol: FLEET_PROTOCOL_VERSION, cursor } });
    const placement: ControllerUiPlacement = port.placeUi ? await port.placeUi(opened) : { kind: "here" };
    if (placement.kind === "away") {
      // This page leaves for the device's own UI, which connects again.
      opened.close();
      opened = null;
      controllerOpening.set(device);
      controllerPhase.set("opening");
      await placement.open();
      return "away";
    }
    stopUiUpdateWatch();
    connection?.close();
    connection = port.bindNas ? opened : await withFleetFailover(port, device.deviceId, opened, cursor, options.rankedCandidates);
    startUiUpdateWatch(connection);
    if (placement.checkInBackground) {
      scheduleControllerUiUpdateCheck(2500);
    }
    controllerConnectMs.set(Date.now() - started);
    const active = port.bindNas ? nasDisplayConnection(connection) : connection;
    batch(() => {
      controllerDevice.set(device);
      installBackendConnection(active);
      controllerPhase.set("connected");
    });
    return "connected";
  } catch (error) {
    opened?.close();
    const reason = failure(error);
    controllerFailure.set(reason);
    if (reason.code === "signed_out") {
      showSignInRequired();
    } else if (fromList) {
      controllerPhase.set("devices");
    }
    return "failed";
  } finally {
    controllerConnecting.set(null);
  }
}

/** Leaves the device (back to the list); the window stops driving it. */
export async function leaveControllerDevice(): Promise<void> {
  const port = controllerPort();
  stopUiUpdateWatch();
  if (port?.bindNas) controllerPhase.set("opening");
  connection?.close();
  connection = null;
  installBackendConnection(createIdleConnection());
  controllerDevice.set(null);
  if (port?.leave) {
    controllerOpening.set(null);
    controllerPhase.set("opening");
    const leaving = await port.leave().catch(() => false);
    if (leaving) return;
  }
  if (port?.bindNas) controllerDevices.set(null);
  controllerPhase.set("devices");
  await refreshControllerDevices();
}

// Do not let a second tap sign out only the UI while run() is busy or a
// phone handshake is still installing the previous account's connection.
export function nasTransitionPending(): boolean {
  return !!controllerPort()?.bindNas && (controllerBusy() || !!controllerConnecting() ||
    controllerPhase() === "starting" || controllerPhase() === "opening");
}

export async function signOutController(): Promise<void> {
  const port = controllerPort();
  if (!port || nasTransitionPending()) return;
  stopUiUpdateWatch();
  if (port?.bindNas) controllerPhase.set("opening");
  connection?.close();
  connection = null;
  installBackendConnection(createIdleConnection());
  await run(() => port.signOut());
  const reason = controllerFailure();
  if (port.bindNas && reason?.code === "network" && reason.message === "NAS remote revocation unconfirmed") {
    controllerFailure.set({ ...reason, detail: "nas_revocation", message: tr("controller.error.nasRevocationUnconfirmed") });
  }
  setControllerAccount(null);
  controllerDevices.set(null);
  controllerDevice.set(null);
  // A device's UI page goes back to the launcher, which asks for sign-in.
  if (port.leave && (await port.leave().catch(() => false))) {
    controllerOpening.set(null);
    controllerPhase.set("opening");
    return;
  }
  controllerPhase.set("email");
}

/** Keep the live entry's getters and protocol codes, not its raw transport diagnostics. */
export function nasDisplayConnection(live: ControllerConnection): ControllerConnection {
  return {
    ...live,
    get kind() { return live.kind; },
    get deviceId() { return live.deviceId; },
    get coalescesTextChunks() { return live.coalescesTextChunks; },
    error() {
      if (live.state() === "failed") return tr("controller.nasDisconnected");
      if (live.state() === "reconnecting") return tr("shell.backend.reconnecting");
      return "";
    },
    invoke(command, args, options) {
      const target = command === "fleet_call" ? (args?.request as { target?: string } | undefined)?.target : null;
      if (typeof target === "string" && target && !nasAllowsTarget(target)) return Promise.reject(new Error(tr("controller.nasTargetUnavailable")));
      return live.invoke(command, args, options).catch(reason => {
        if (fleetErrorKind(reason) === FLEET_ENTRY_LOST) {
          throw new Error(`${FLEET_ENTRY_LOST}: ${tr("controller.nasOutcomeUnknown")}`);
        }
        throw reason;
      });
    },
  };
}

/**
 * The backend connection of a controller that drives no device yet: every
 * command is refused with a sentence instead of reaching fixtures.
 */
export function createIdleConnection() {
  const refusal = () => Promise.reject(controllerPort()?.bindNas
    ? new IdleControllerError(tr("controller.pickDeviceFirst"))
    : new Error(tr("controller.pickDeviceFirst")));
  return {
    kind: "websocket" as const,
    invoke: refusal,
    subscribe: () => () => undefined,
    ready: () => new Promise<never>(() => undefined),
    state: () => "connecting" as const,
    error: () => "",
    lastSeq: () => null,
  };
}
