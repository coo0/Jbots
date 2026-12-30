// The controller port of the NSH phone app, over its native module
// (`openbitfun/mobile`, `src/apps/mobile-nsh/native`): GitHub and email sign-in
// through the account APIs every OpenBitFun device uses, the device key in the
// platform keystore, OpenBitFun Link joined as a controller node, and OBP to a
// device over a Link stream with the account-device handshake.
//
// Display-only: every fact (account, devices, routes, why a device cannot be
// reached) comes from the module; this file only adapts its JSON strings to the
// port's types. A device connection is the generic JSON wire the desktop's
// in-process backend also speaks, so the UI cannot tell the two apart.

import { locale, localeSettings, platform } from "nsh";
import { Share } from "nsh-extra";
import * as mobile from "openbitfun/mobile";
import { readAccountIdentity } from "../../../nsh-ui/src/accountIdentity";
import { errorMessageOf } from "../../../nsh-ui/src/backendConnection";
import { installBackendConnection, installWindowShell } from "../../../nsh-ui/src/bridge";
import { createIdleConnection, nasInventory, refreshNasInventory } from "../../../nsh-ui/src/controller/controllerStore";
import { createJsonWireConnection } from "../../../nsh-ui/src/jsonWireConnection";
import type { JbotsUpdateReport } from "../../../nsh-ui/src/jbots/shared/product/localUpdates";
import { installDeviceLanguages, setDesktopProductName, tr } from "../../../nsh-ui/src/i18n";
import { installProductLinks } from "../../../nsh-ui/src/productLinks";
import { createMobileShell } from "./mobileShell";
import {
  ControllerError,
  installControllerPort,
  readGitHubChallenge,
  readGitHubPoll,
  type ControllerAccount,
  type ControllerCodeChallenge,
  type ControllerConnectOptions,
  type ControllerConnection,
  type ControllerDevice,
  type ControllerErrorCode,
  type ControllerPort,
} from "../../../nsh-ui/src/controller/controllerPort";

const { Controller, ShareFile } = mobile;

const PORT_CODES: readonly ControllerErrorCode[] = [
  "invalid_email",
  "invalid_code",
  "rate_limited",
  "signed_out",
  "unreachable",
  "unsupported",
  "unavailable",
  "network",
];

/** The module rejects port calls with `<code>: <sentence>`. */
export function nativePortError(reason: unknown): ControllerError {
  const text = errorMessageOf(reason);
  const split = text.indexOf(": ");
  const prefix = split > 0 ? text.slice(0, split) : "";
  if ((PORT_CODES as readonly string[]).includes(prefix)) {
    const message = text.slice(split + 2);
    const detail = nasMode ? /\(((?:invalid_)?nas_[a-z_]+)\)$/.exec(message)?.[1] : undefined;
    return new ControllerError(prefix as ControllerErrorCode, message, null, detail ?? null);
  }
  return new ControllerError("unavailable", text);
}

async function portCall<T>(call: () => Promise<string>, read: (value: unknown) => T): Promise<T> {
  let text: string;
  try {
    text = await call();
  } catch (reason) {
    throw nativePortError(reason);
  }
  if (!nasMode) return read(text === "" ? null : JSON.parse(text));
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new ControllerError("unavailable", tr("controller.nasRequestError"));
  }
  return read(value);
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" ? (value as Record<string, unknown>) : {};
}

function text(value: unknown): string | null {
  return typeof value === "string" && value ? value : null;
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

export function readAccount(value: unknown): ControllerAccount | null {
  const item = record(value);
  const accountId = text(item.accountId);
  const deviceId = text(item.deviceId);
  if (!accountId || !deviceId) return null;
  const account: ControllerAccount = { accountId, identity: readAccountIdentity(item.identity), deviceId };
  if (nasMode) {
    account.nasOrigin = text(item.nasOrigin) ?? undefined;
    account.deviceAlias = text(item.deviceAlias) ?? undefined;
    account.deviceName = text(item.deviceName) ?? undefined;
  }
  return account;
}

function readChallenge(value: unknown): ControllerCodeChallenge {
  const item = record(value);
  return {
    challengeId: text(item.challengeId) ?? "",
    email: text(item.email) ?? "",
    codeLength: count(item.codeLength) ?? 8,
    retryAfterSeconds: count(item.retryAfterSeconds) ?? 0,
    expiresAt: count(item.expiresAt),
  };
}

// Management rows deliberately have no connection or routing fields.
function readNasInventory(value: unknown) {
  const data = record(value);
  if (!Array.isArray(data.devices) || typeof data.full !== "boolean") {
    throw new ControllerError("unavailable", tr("controller.nasRequestError"));
  }
  const devices = data.devices.map((raw: unknown) => {
    const row = record(raw);
    const deviceId = text(row.deviceId);
    if (!deviceId) throw new ControllerError("unavailable", tr("controller.nasRequestError"));
    return {
      deviceId,
      name: text(row.name) ?? deviceId,
      kind: text(row.kind),
      os: text(row.os),
      formFactor: row.formFactor === "tablet" ? "tablet" as const : row.formFactor === "phone" ? "phone" as const : null,
      online: typeof row.online === "boolean" ? row.online : null,
      remoteControlAllowed: typeof row.remoteControlAllowed === "boolean" ? row.remoteControlAllowed : null,
    };
  });
  return { full: data.full, account: signedInAccount(data.account), devices };
}

export function readDevices(value: unknown): ControllerDevice[] {
  if (!Array.isArray(value)) return [];
  const out: ControllerDevice[] = [];
  for (const raw of value) {
    const item = record(raw);
    const deviceId = text(item.deviceId);
    if (!deviceId) continue;
    const unavailable = record(item.unavailable);
    out.push({
      deviceId,
      name: text(item.name) ?? deviceId,
      kind: text(item.kind),
      os: text(item.os),
      model: text(item.model),
      clientVersion: text(item.clientVersion),
      online: item.online === true,
      ...(nasMode ? {
        runtime: item.runtime === true,
        selectable: item.selectable === true,
        remoteControlAllowed: typeof item.remoteControlAllowed === "boolean" ? item.remoteControlAllowed : undefined,
      } : {}),
      lastSeenAt: count(item.lastSeenAt),
      connectable: item.connectable === true,
      unavailable: text(unavailable.code)
        ? { code: text(unavailable.code)!, message: text(unavailable.message) ?? "" }
        : null,
      route: text(item.route),
    });
  }
  return out;
}

/** The module's entry ranking, present on modules with the fleet layer. */
interface NativeEntryRanking {
  entryCandidates(): Promise<string>;
}

interface NativeOpeningDevices {
  openingDevices(): Promise<string>;
}

export function readOpeningDevices(value: unknown): { devices: ControllerDevice[]; entryCandidates: string[] } {
  const snapshot = record(value);
  if (!Array.isArray(snapshot.devices) || !Array.isArray(snapshot.entryCandidates)) {
    throw new ControllerError("unavailable", "The native controller returned an invalid device list.");
  }
  return { devices: readDevices(snapshot.devices), entryCandidates: readEntryCandidates(snapshot) };
}

/** The module's loopback TCP tunnel for Remote Desktop streaming over OpenBitFun Link. */
interface NativeTcpTunnel {
  openTcpTunnel(targetDeviceId: string, remotePort: number, fileSessionId?: string): Promise<string>;
  closeTcpTunnel(tunnelId: number): Promise<void>;
}

export function readTcpTunnel(value: unknown): { tunnelId: number; localPort: number } {
  const item = record(value);
  const tunnelId = count(item.tunnelId);
  const localPort = count(item.localPort);
  if (tunnelId === null || localPort === null || localPort <= 0) {
    throw new ControllerError("unavailable", "The native controller returned an invalid Remote Desktop tunnel.");
  }
  return { tunnelId, localPort };
}

/** The module answers the ranked device ids, best first. */
export function readEntryCandidates(value: unknown): string[] {
  const list = Array.isArray(value) ? value : Array.isArray(record(value).entryCandidates) ? (record(value).entryCandidates as unknown[]) : [];
  return list.filter((item): item is string => typeof item === "string" && item.length > 0);
}

async function connect(deviceId: string, options?: ControllerConnectOptions): Promise<ControllerConnection> {
  let handle: number;
  if (options?.signal?.aborted) throw new ControllerError("unreachable", tr("common.cancelled"));
  try {
    // The fleet entry walker passes its vector cursor; the module sends it in the hello.
    handle = await Controller.connect(deviceId, options?.fleet ? JSON.stringify({ fleet: options.fleet }) : null);
  } catch (reason) {
    throw nativePortError(reason);
  }
  if (options?.signal?.aborted) {
    void Controller.disconnect(handle).catch(() => undefined);
    throw new ControllerError("unreachable", tr("common.cancelled"));
  }
  let closed = false;
  const wire = createJsonWireConnection(
    {
      invoke: (command, argsJson) =>
        closed ? Promise.reject(new Error(tr("controller.nasDisconnected"))) : Controller.invoke(handle, command, argsJson),
      nextEvents: afterSeq =>
        closed
          ? Promise.resolve("[]")
          : afterSeq === undefined
            ? Controller.nextEvents(handle, null)
            : Controller.nextEvents(handle, afterSeq),
      ready: () => Controller.hello(handle),
      reconnect: () => Controller.hello(handle),
    },
    { kind: "mesh", fleetCursor: options?.fleet?.cursor },
  );
  try {
    // Resolve hello before returning so `opened.fleet()` is populated for `withFleetFailover`.
    await wire.ready();
  } catch (reason) {
    closed = true;
    wire.close();
    void Controller.disconnect(handle).catch(() => undefined);
    throw nativePortError(reason);
  }
  return {
    ...wire,
    kind: wire.kind,
    deviceId,
    close() {
      if (closed) return;
      closed = true;
      wire.close();
      void Controller.disconnect(handle).catch(() => undefined);
    },
  };
}

/** The phone app's controller port. */
function signedInAccount(value: unknown): ControllerAccount {
  const account = readAccount(value);
  if (!account) throw new ControllerError("unavailable", tr("controller.nasRequestError"));
  return account;
}

const nasMode = Controller.isNasMode();
if (nasMode) {
  setDesktopProductName("JBots");
  installProductLinks("{}");
}

async function unsupportedSignIn(): Promise<never> {
  throw new ControllerError("unsupported", tr("error.unsupported"));
}

// Report restored phones and tablets even when the opening snapshot replaces listDevices.
// Management rows and failures stay separate from Link candidate selection.
function refreshInventoryAfterDiscovery<T>(result: T): T {
  if (nasMode && !nasInventory()) void refreshNasInventory();
  return result;
}

export const nativeController: ControllerPort = {
  kind: "native",
  restore: () => portCall(() => Controller.restore(), value =>
    nasMode && value !== null ? signedInAccount(value) : readAccount(value)),
  ...(nasMode ? { nasInventory: () => portCall(() => Controller.nasInventory(), readNasInventory) } : {}),
  renameNas: nasMode ? name => portCall(() => Controller.renameNas(name), signedInAccount) : undefined,
  bindNas: nasMode ? (address, password) => portCall(() => Controller.bindNas(address, password), signedInAccount) : undefined,
  recoverNasIdentity: nasMode && typeof Controller.recoverNasIdentity === "function" ? async () => {
    try {
      await Controller.recoverNasIdentity();
    } catch (reason) {
      throw nativePortError(reason);
    }
  } : undefined,
  github: !nasMode && typeof Controller.startGithub === "function" && typeof Controller.pollGithub === "function" ? {
    start: () => portCall(() => Controller.startGithub(), readGitHubChallenge),
    poll: id => portCall(() => Controller.pollGithub(id), value => readGitHubPoll(value, readAccount)),
  } : undefined,
  requestCode: nasMode ? unsupportedSignIn : (email, options) =>
    portCall(() => Controller.requestCode(email, options?.locale ?? null), readChallenge),
  verifyCode: nasMode ? unsupportedSignIn : (challenge, code) =>
    portCall(() => Controller.verifyCode(challenge.challengeId, code), signedInAccount),
  async signOut() {
    try {
      await Controller.signOut();
    } catch (reason) {
      throw nativePortError(reason);
    }
  },
  listDevices: () => portCall(() => Controller.listDevices(), readDevices).then(refreshInventoryAfterDiscovery),
  ...(typeof (Controller as { openingDevices?: unknown }).openingDevices === "function"
    ? { openingDevices: () => portCall(() => (Controller as unknown as NativeOpeningDevices).openingDevices(), readOpeningDevices)
        .then(refreshInventoryAfterDiscovery) }
    : {}),
  connect,
  // The module ranks the account's runtime hosts (`rank_entry_candidates`); an
  // older module has no ranking and the app connects to one device as before.
  ...(typeof (Controller as { entryCandidates?: unknown }).entryCandidates === "function"
    ? { entryCandidates: () => portCall(() => (Controller as unknown as NativeEntryRanking).entryCandidates(), readEntryCandidates) }
    : {}),
  ...(!nasMode && typeof (Controller as { openTcpTunnel?: unknown }).openTcpTunnel === "function"
    ? {
        remoteDesktopTunnel: {
          open: (targetDeviceId: string, remotePort: number) =>
            portCall(
              () => (Controller as unknown as NativeTcpTunnel).openTcpTunnel(targetDeviceId, remotePort),
              readTcpTunnel,
            ),
          close: async (tunnelId: number) => {
            try {
              await (Controller as unknown as NativeTcpTunnel).closeTcpTunnel(tunnelId);
            } catch {
              // Ignore teardown errors when the tunnel or controller runtime already closed.
            }
          },
        },
      }
    : {}),
};

const androidJbotsUpdates = nasMode && platform.os === "android"
  && typeof Controller.checkJBotsUpdate === "function";
const jbotsUpdates = androidJbotsUpdates ? {
  check: async (force: boolean): Promise<JbotsUpdateReport> => JSON.parse(await Controller.checkJBotsUpdate(force)),
  prepare: typeof Controller.prepareJBotsUpdate === "function"
    ? async (url: string, install: boolean): Promise<JbotsUpdateReport> => JSON.parse(await Controller.prepareJBotsUpdate(url, install))
    : undefined,
  getAutoCheck: typeof Controller.getJBotsAutoCheck === "function"
    ? () => Controller.getJBotsAutoCheck() : undefined,
  setAutoCheck: typeof Controller.setJBotsAutoCheck === "function"
    ? (enabled: boolean) => Controller.setJBotsAutoCheck(enabled) : undefined,
} : undefined;

installWindowShell(createMobileShell({
  share: Share,
  startShareFile: typeof ShareFile?.start === "function" ? (name, size) => ShareFile.start(name, size) : undefined,
  jbotsUpdates,
  appVersion: androidJbotsUpdates ? async () => {
    const info = record(JSON.parse(await Controller.getJBotsInstalledApp()));
    return text(info.versionName);
  } : undefined,
  showAlert: nasMode ? async (id, title, body, sound, vibration, foreground) => {
    const channel = sound ? (vibration ? tr("phone.alert.both") : tr("phone.alert.settings.sound"))
      : (vibration ? tr("phone.alert.settings.vibration") : tr("phone.alert.silent"));
    return Controller.showPhoneAlert(id, title, body, sound, vibration, foreground, channel);
  } : undefined,
}));
installBackendConnection(createIdleConnection());
installControllerPort(nativeController);

if (nasMode) {
  installDeviceLanguages(() => [...localeSettings().languages, locale()]);
}
