// Display state for RustDesk Remote Desktop over OpenBitFun Link.
//
// Desktop controllers launch the native RustDesk client over KCP through a
// Link UDP tunnel. Phones and desktops without the native client connect to
// the host's RustDesk Web Viewer through a Link TCP tunnel. The backend owns
// session authority, permissions, and lock state.

import { cleanup, Clipboard, computed, effect, lifecycle, platform, signal, untracked } from "nsh";
import {
  backendConnection, entryDeviceId, fleetActive, invokeCommand, invokeIncomingDesktop,
  invokeLocalUnlock, invokeLocalViewer, listenEvent, localDesktopSettingsAvailable, type InvokeCommandOptions,
} from "./bridge";
import { controllerPort, type ControllerTcpTunnel } from "./controller/controllerPort";
import { controllerAccount } from "./controller/controllerStore";
import { EVENTS_DROPPED_EVENT, type FleetEventsDropped } from "./fleetTypes";
import { currentLocale, localizeHostError, tr } from "./i18n";
import { hasProductPolicy } from "./productLinks";
import { resolvedScheme } from "./theme";
import { pushToast } from "./ui/overlays";

export type RemoteDesktopCodec = "h264" | "hevc" | "vp9" | "vp8" | "av1" | "jpeg";
export type RemoteDesktopCodecChoice = "auto" | RemoteDesktopCodec;
export type RemoteDesktopTransportMode = "rustdesk_link";
export type RemoteDesktopRouteTier =
  | "direct_lan"
  | "direct_wan"
  | "relayed_peer"
  | "relayed_server"
  | "unknown";

export type RemoteDesktopResolution = "auto" | "720p" | "1080p" | "1440p" | "4k";
export type RemoteDesktopFps = 0 | 15 | 30 | 60 | 120;
export type RemoteDesktopBitrateKbps = 0 | 2000 | 4000 | 8000 | 15000 | 30000;
export type RemoteDesktopTouchMode = "pointAndDrag" | "mouseRelative" | "tablet";
export type RemoteDesktopShortcutId =
  | "ctrl_alt_del"
  | "win"
  | "task_manager"
  | "alt_tab"
  | "print_screen"
  | "desktop"
  | "run"
  | "copy"
  | "paste"
  | "select_all"
  | "undo"
  | "escape"
  | "tab"
  | "delete";

export interface RemoteDesktopDisplayInfo {
  id: string;
  name: string;
  width: number;
  height: number;
  scaleFactor: number;
  refreshHz: number;
  isPrimary: boolean;
  isVirtual: boolean;
  originX: number;
  originY: number;
}

export interface RemoteDesktopStats {
  fps: number;
  bitrateKbps: number;
  rttMs: number;
  packetLossPct: number;
  codec: RemoteDesktopCodec;
  chroma444: boolean;
  width: number;
  height: number;
  routeTier: RemoteDesktopRouteTier;
  transportMode: RemoteDesktopTransportMode;
  hardwareEncoder?: boolean | null;
  encodeMs: number;
  decodeMs: number;
  framesEncoded: number;
  framesPresented?: number;
  framesDropped?: number;
  targetKbps?: number;
  framesSkippedIdle: number;
  secureDesktopActive: boolean;
  audioEnabled: boolean;
  privacyScreenActive: boolean;
}

export interface RemoteDesktopHostSessionInfo {
  sessionId: string;
  controllerName: string;
  controllerDeviceId?: string | null;
  viewOnly: boolean;
  startedAtMs: number;
  displayName: string;
  transportMode: RemoteDesktopTransportMode;
  routeTier: RemoteDesktopRouteTier;
  privacyScreenActive: boolean;
}

export interface RemoteDesktopUnlockStatus {
  enabled: boolean;
  supported: boolean;
  helperReady: boolean;
  /** The installed Windows service still works, but is older than this app. */
  updateAvailable: boolean;
  setupReason: string | null;
  username: string;
  platform: string;
  screenLocked: boolean;
}

interface HostCapabilities {
  supportsHostViewer?: boolean;
  supportsRustdeskLink?: boolean;
  supportsFileTransfer?: boolean;
  supportsLockAndDisconnect?: boolean;
  screenLocked?: boolean;
  codecs?: RemoteDesktopCodec[];
}

interface RemoteOpenResponse {
  sessionId: string;
  transportMode: RemoteDesktopTransportMode;
  hostViewerPort?: number | null;
  hostViewerPath?: string | null;
  routeTier: RemoteDesktopRouteTier;
  codec: RemoteDesktopCodec;
  chroma444: boolean;
  activeDisplay?: RemoteDesktopDisplayInfo | null;
  displays?: RemoteDesktopDisplayInfo[];
  capabilities?: HostCapabilities | null;
}

interface LocalViewerOpenResponse {
  viewerId: string;
  sessionId: string;
  viewerUrl: string;
  nativeWindow?: boolean;
  transportMode: RemoteDesktopTransportMode;
  routeTier: RemoteDesktopRouteTier;
  codec: RemoteDesktopCodec;
  chroma444: boolean;
  activeDisplay?: RemoteDesktopDisplayInfo | null;
  displays?: RemoteDesktopDisplayInfo[];
  /** The host was at its lock screen when the session opened. */
  screenLocked?: boolean;
  supportsFileTransfer?: boolean;
  supportsLockAndDisconnect?: boolean;
}

interface ControlResponse {
  ok: boolean;
  activeDisplay?: RemoteDesktopDisplayInfo | null;
  displays?: RemoteDesktopDisplayInfo[] | null;
  stats?: RemoteDesktopStats | null;
  notice?: string | null;
}

export interface RemoteDesktopWebViewBridge {
  sendViewerCommand(command: ViewerCommand): void;
  prepareKeyboardDock?(): void;
}

export type ViewerCommand =
  | { type: "touch"; mode: RemoteDesktopTouchMode }
  | { type: "keyboard"; visible?: boolean }
  | { type: "keyboardText"; text: string }
  | { type: "keyboardInset"; bottom: number }
  | {
      type: "hardwareKey";
      down: boolean;
      key: string;
      code: string;
      repeat: boolean;
      ctrlKey: boolean;
      shiftKey: boolean;
      altKey: boolean;
      metaKey: boolean;
    }
  | { type: "release" | "resetZoom" | "close" | "state" | "files" }
  | { type: "audio" | "stats" | "clipboard"; enabled: boolean }
  | { type: "clipboardSet"; text?: string; imagePngBase64?: string }
  | { type: "codec"; codec: RemoteDesktopCodecChoice }
  | { type: "shortcut"; action: RemoteDesktopShortcutId }
  | { type: "display"; id: number }
  | { type: "quality"; maxWidth: number; maxHeight: number; targetFps: number; bitrateKbps: number };

export const remoteDesktopOpen = signal(false);
export const remoteDesktopEverOpened = signal(false);
export const remoteDesktopTarget = signal<{ deviceId: string; deviceName: string; requireFleet: boolean } | null>(null);
export const remoteDesktopPhase = signal<"idle" | "connecting" | "select_display" | "connected" | "error">("idle");
export const remoteDesktopError = signal<string | null>(null);
export const remoteDesktopInputUnavailable = signal(false);
export const remoteDesktopViewerUrl = signal<string | null>(null);
export const remoteDesktopSessionId = signal<string | null>(null);
export const remoteDesktopViewerId = signal<string | null>(null);
export const remoteDesktopNativeSession = signal<{
  viewerId: string;
  sessionId: string;
  deviceId: string;
  deviceName: string;
} | null>(null);
export const remoteDesktopDisplays = signal<RemoteDesktopDisplayInfo[]>([]);
export const remoteDesktopActiveDisplay = signal<string | null>(null);
export const remoteDesktopViewOnly = signal(false);
export const remoteDesktopViewerKeyboardVisible = signal(false);
export const remoteDesktopKeyboardDockAvailable = signal(false);
export const remoteDesktopKeyboardAnchor = signal(0.5);
export const remoteDesktopAudio = signal(true);
export const remoteDesktopReconnecting = signal(false);
export const remoteDesktopPlatform = signal("");
export const remoteDesktopRouteTier = signal<RemoteDesktopRouteTier>("unknown");
export const remoteDesktopCodec = signal<RemoteDesktopCodec>("hevc");
export const remoteDesktopPreferredCodec = signal<RemoteDesktopCodecChoice>("auto");
export const remoteDesktopAvailableCodecs = signal<RemoteDesktopCodec[]>(["hevc", "h264", "vp9", "vp8", "av1", "jpeg"]);
export const remoteDesktopStats = signal<RemoteDesktopStats | null>(null);
export const remoteDesktopHostScreenLocked = signal(false);
export const remoteDesktopLocking = signal(false);
const lockSupported = signal(false);
const filesSupported = signal(false);
export const remoteDesktopCanLock = computed(
  () =>
    lockSupported() &&
    remoteDesktopPhase() === "connected" &&
    !remoteDesktopReconnecting() &&
    !remoteDesktopViewOnly() &&
    !remoteDesktopHostScreenLocked(),
);
export const remoteDesktopCanTransferFiles = computed(
  () => filesSupported() && remoteDesktopPhase() === "connected" && !remoteDesktopViewOnly(),
);

// Optional toolbar overrides ("auto" / 0 defers to RustDesk's native adaptive VideoQoS defaults).
export const remoteDesktopResolution = signal<RemoteDesktopResolution>("auto");
export const remoteDesktopFps = signal<RemoteDesktopFps>(0);
export const remoteDesktopBitrateKbps = signal<RemoteDesktopBitrateKbps>(0);
export const remoteDesktopClipboardSync = signal(true);
export const remoteDesktopTouchMode = signal<RemoteDesktopTouchMode>("pointAndDrag");
export const remoteDesktopNativeTouch = signal(false);
export const remoteDesktopShowStats = signal(false);

// Local-only host setting ("Allow remote desktop control") in Settings -> Account -> Devices.
export const remoteDesktopUnlockStatus = signal<RemoteDesktopUnlockStatus | null>(null);
export const remoteDesktopUnlockLoaded = signal(false);
export const remoteDesktopUnlockSaving = signal(false);

export interface RemoteDesktopWindowHost {
  open(title: string): void;
  close(): void;
  focus(): void;
  setTitle(title: string): void;
}

const remoteDesktopWindowHost = signal<RemoteDesktopWindowHost | null>(null);
export const remoteDesktopNativeWindowAvailable = computed(() => remoteDesktopWindowHost() !== null);

export interface RemoteDesktopClipboardAdapter {
  readText(): Promise<string>;
  writeText(text: string): Promise<void>;
}

const defaultClipboardAdapter: RemoteDesktopClipboardAdapter = {
  readText: async () => (await Clipboard.readText()) ?? "",
  writeText: async (text: string) => {
    await Clipboard.writeText(text);
  },
};

let clipboardAdapter: RemoteDesktopClipboardAdapter = defaultClipboardAdapter;
let activeWebViewBridge: RemoteDesktopWebViewBridge | null = null;
let viewerConnection: ReturnType<typeof backendConnection> | null = null;
let statsTimer: ReturnType<typeof setInterval> | null = null;
let mobileClipboardTimer: ReturnType<typeof setInterval> | null = null;
let lastMobileClipText = "";
let firstFrameTimer: ReturnType<typeof setTimeout> | null = null;
let indicatorInitialized = false;
let openSeq = 0;
let activeMobileTunnel: { id: number; owner: ControllerTcpTunnel } | null = null;
let nativeViewerCloseUnsub: (() => void) | null = null;
let desktopOpeningDeviceId: string | null = null;
let pendingClosePromise: Promise<void> | null = null;
let unlockSource: ReturnType<typeof backendConnection> | null = null;
let unlockRead = 0;

export function installRemoteDesktopClipboardAdapter(adapter: RemoteDesktopClipboardAdapter | null): void {
  clipboardAdapter = adapter ?? defaultClipboardAdapter;
}

export function installRemoteDesktopWindowHost(host: RemoteDesktopWindowHost | null): void {
  remoteDesktopWindowHost.set(host);
}

export function installRemoteDesktopWebViewBridge(bridge: RemoteDesktopWebViewBridge | null): void {
  activeWebViewBridge = bridge;
  if (bridge && remoteDesktopPhase() === "connected") {
    syncToolbarToViewer();
  }
}

export const remoteDesktopHostSessions = signal<RemoteDesktopHostSessionInfo[]>([]);

// The command and the Link tunnel must reach the same device, even after entry failover.
function desktopRoute(deviceId: string, requireFleet: boolean): InvokeCommandOptions {
  return { target: deviceId, requireFleet, requireTarget: true };
}

function resolutionDimensions(res: RemoteDesktopResolution): [number, number] {
  switch (res) {
    case "auto":
      return [0, 0];
    case "720p":
      return [1280, 720];
    case "1080p":
      return [1920, 1080];
    case "1440p":
      return [2560, 1440];
    case "4k":
      return [3840, 2160];
  }
}

function qualityCommand(): ViewerCommand {
  const [maxWidth, maxHeight] = resolutionDimensions(remoteDesktopResolution());
  return {
    type: "quality",
    maxWidth,
    maxHeight,
    targetFps: remoteDesktopFps(),
    bitrateKbps: remoteDesktopBitrateKbps(),
  };
}

function syncToolbarToViewer(): void {
  const post = activeWebViewBridge?.sendViewerCommand;
  if (!post) return;
  post({ type: "touch", mode: remoteDesktopTouchMode() });
  post({ type: "stats", enabled: remoteDesktopShowStats() });
  post({ type: "audio", enabled: remoteDesktopAudio() });
  post({ type: "clipboard", enabled: remoteDesktopClipboardSync() && !remoteDesktopViewOnly() });
  if (remoteDesktopResolution() !== "auto" || remoteDesktopFps() !== 0 || remoteDesktopBitrateKbps() !== 0) {
    post(qualityCommand());
  }
  const pref = remoteDesktopPreferredCodec();
  if (pref !== "auto") {
    post({ type: "codec", codec: pref });
  }
}

function stopStatsPolling(): void {
  if (statsTimer !== null) {
    clearInterval(statsTimer);
    statsTimer = null;
  }
  if (firstFrameTimer !== null) {
    clearTimeout(firstFrameTimer);
    firstFrameTimer = null;
  }
}

function startStatsPolling(deviceId: string, sessionId: string): void {
  stopStatsPolling();
  const poll = async () => {
    const target = remoteDesktopTarget();
    if (!remoteDesktopOpen() || remoteDesktopSessionId() !== sessionId || !target) return;
    try {
      const res = await invokeCommand<ControlResponse>(
        "remote_desktop_control",
        { sessionId, control: { action: "get_stats" } },
        desktopRoute(deviceId, target.requireFleet),
      );
      if (remoteDesktopSessionId() !== sessionId) return;
      if (res?.stats) {
        remoteDesktopStats.set(res.stats);
        remoteDesktopRouteTier.set(res.stats.routeTier);
        remoteDesktopCodec.set(res.stats.codec);
        remoteDesktopHostScreenLocked.set(Boolean(res.stats.secureDesktopActive));
      }
    } catch {
      // Transient polling errors do not tear down an active stream.
    }
  };
  statsTimer = setInterval(() => void poll(), 2000);
}

// Mobile WebView clipboard relay: desktop controllers use native RustDesk OS-to-OS clipboard
// directly inside `openbitfun-rd`, whereas mobile phones relay text through the
// host Web Viewer's `clipboard` / `clipboardSet` WebSocket messages.
function stopMobileClipboardRelay(): void {
  if (mobileClipboardTimer !== null) {
    clearInterval(mobileClipboardTimer);
    mobileClipboardTimer = null;
  }
  lastMobileClipText = "";
}

function startMobileClipboardRelay(): void {
  stopMobileClipboardRelay();
  if (!activeMobileTunnel || remoteDesktopViewOnly()) return;
  const poll = async () => {
    if (
      !remoteDesktopOpen() ||
      remoteDesktopPhase() !== "connected" ||
      !remoteDesktopClipboardSync() ||
      remoteDesktopViewOnly() ||
      lifecycle() !== "active"
    ) {
      return;
    }
    try {
      const text = await clipboardAdapter.readText();
      if (text && text !== lastMobileClipText) {
        lastMobileClipText = text;
        activeWebViewBridge?.sendViewerCommand({ type: "clipboardSet", text });
      }
    } catch {
      // Ignore mobile pasteboard access errors when backgrounded.
    }
  };
  void clipboardAdapter.readText().then((t) => { lastMobileClipText = t || ""; }).catch(() => undefined);
  mobileClipboardTimer = setInterval(() => void poll(), 1200);
}

export function setRemoteDesktopResolution(resolution: RemoteDesktopResolution): void {
  remoteDesktopResolution.set(resolution);
  activeWebViewBridge?.sendViewerCommand(qualityCommand());
}

export function setRemoteDesktopFps(fps: RemoteDesktopFps): void {
  remoteDesktopFps.set(fps);
  activeWebViewBridge?.sendViewerCommand(qualityCommand());
}

export function setRemoteDesktopBitrateKbps(bitrateKbps: RemoteDesktopBitrateKbps): void {
  remoteDesktopBitrateKbps.set(bitrateKbps);
  activeWebViewBridge?.sendViewerCommand(qualityCommand());
}

export function setRemoteDesktopCodec(codec: RemoteDesktopCodecChoice): void {
  remoteDesktopPreferredCodec.set(codec);
  if (codec !== "auto") remoteDesktopCodec.set(codec);
  activeWebViewBridge?.sendViewerCommand({ type: "codec", codec });
}

export async function toggleRemoteDesktopClipboardSync(): Promise<void> {
  if (remoteDesktopViewOnly()) return;
  const next = !remoteDesktopClipboardSync();
  remoteDesktopClipboardSync.set(next);
  activeWebViewBridge?.sendViewerCommand({ type: "clipboard", enabled: next });
}

export function toggleRemoteDesktopFiles(): void {
  if (!remoteDesktopCanTransferFiles()) return;
  activeWebViewBridge?.sendViewerCommand({ type: "files" });
}

export function setRemoteDesktopTouchMode(mode: RemoteDesktopTouchMode): void {
  if (mode === "tablet" && !remoteDesktopNativeTouch()) mode = "pointAndDrag";
  remoteDesktopTouchMode.set(mode);
  activeWebViewBridge?.sendViewerCommand({ type: "touch", mode });
}

export function openRemoteDesktopKeyboard(): void {
  activeWebViewBridge?.sendViewerCommand({ type: "keyboard" });
}

export function toggleRemoteDesktopStats(): void {
  const next = !remoteDesktopShowStats();
  remoteDesktopShowStats.set(next);
  activeWebViewBridge?.sendViewerCommand({ type: "stats", enabled: next });
}

export function sendRemoteDesktopShortcut(shortcut: RemoteDesktopShortcutId): void {
  activeWebViewBridge?.sendViewerCommand({ type: "shortcut", action: shortcut });
}

export async function lockAndDisconnect(sessionId: string): Promise<void> {
  const target = remoteDesktopTarget();
  if (!sessionId || !target || !remoteDesktopCanLock() || remoteDesktopLocking()) return;
  remoteDesktopLocking.set(true);
  try {
    await invokeCommand<ControlResponse>(
      "remote_desktop_control",
      { sessionId, control: { action: "lock_and_disconnect" } },
      desktopRoute(target.deviceId, target.requireFleet),
    );
    if (remoteDesktopSessionId() === sessionId) {
      await closeRemoteDesktop();
    }
  } catch (error) {
    pushToast(formatRemoteDesktopError(error), "error");
  } finally {
    remoteDesktopLocking.set(false);
  }
}

function normalizeUnlockStatus(value: RemoteDesktopUnlockStatus): RemoteDesktopUnlockStatus {
  if (typeof value?.enabled !== "boolean") throw new Error("unlock_status_unavailable");
  return {
    enabled: value.enabled,
    supported: value.supported !== false,
    helperReady: value.helperReady === true,
    updateAvailable: value.updateAvailable === true,
    setupReason: typeof value.setupReason === "string" ? value.setupReason : null,
    username: typeof value.username === "string" ? value.username : "",
    platform: typeof value.platform === "string" ? value.platform : platform.os,
    screenLocked: value.screenLocked === true,
  };
}

/** A failed or out-of-order read cannot leave an old account's toggle active. */
export async function loadRemoteDesktopUnlockStatus(): Promise<void> {
  const connection = backendConnection();
  if (remoteDesktopUnlockSaving() && connection === unlockSource) return;
  const read = ++unlockRead;
  unlockSource = null;
  remoteDesktopUnlockStatus.set(null);
  remoteDesktopUnlockLoaded.set(false);
  if (!localDesktopSettingsAvailable()) return;
  try {
    const status = normalizeUnlockStatus(await invokeLocalUnlock<RemoteDesktopUnlockStatus>(connection));
    if (read !== unlockRead || !localDesktopSettingsAvailable() || connection !== backendConnection()) return;
    unlockSource = connection;
    remoteDesktopUnlockStatus.set(status);
  } catch {
    // A loaded null status offers a passive retry instead of a password field.
  } finally {
    if (read === unlockRead) remoteDesktopUnlockLoaded.set(true);
  }
}

/** Switches local-only "Allow remote desktop control". The password is only checked; nothing keeps it. */
export async function saveRemoteDesktopUnlock(input: {
  enabled: boolean;
  password?: string | null;
  username?: string | null;
}): Promise<RemoteDesktopUnlockStatus> {
  const connection = backendConnection();
  if (!localDesktopSettingsAvailable() || (input.enabled && remoteDesktopUnlockStatus()?.supported === false)) {
    throw new Error("unlock_unsupported_platform");
  }
  if (connection !== unlockSource || remoteDesktopUnlockSaving()) throw new Error("unlock_status_unavailable");
  const read = unlockRead;
  remoteDesktopUnlockSaving.set(true);
  try {
    const next = normalizeUnlockStatus(
      await invokeLocalUnlock<RemoteDesktopUnlockStatus>(connection, {
        enabled: input.enabled,
        password: input.password ?? null,
        username: input.username ?? null,
      }),
    );
    if (read !== unlockRead || !localDesktopSettingsAvailable() || connection !== backendConnection()) {
      throw new Error("unlock_status_unavailable");
    }
    remoteDesktopUnlockStatus.set(next);
    return next;
  } catch (error) {
    // Never render a transport's echoed request in a password dialog or toast.
    if (!input.password) throw error;
    const message = error instanceof Error ? error.message : String(error);
    const code = message.match(/^(unlock_[a-z_]+)(?::|$)/)?.[1];
    throw new Error(code && !input.password.includes(code) ? code : "unlock_auth_failed");
  } finally {
    remoteDesktopUnlockSaving.set(false);
  }
}

function inputUnavailable(error: unknown): boolean {
  const raw = error instanceof Error ? error.message : String(error ?? "");
  return /\b(input_permission_required|input_unavailable)\b/.test(raw);
}

/** Human-readable error mapping for explicit host refusal, sidecar, unlock, and permission codes. */
export function formatRemoteDesktopError(error: unknown): string {
  const raw = error instanceof Error ? error.message : String(error ?? "");
  if (raw.includes("remote_desktop_locked_view_only")) return tr("remoteDesktop.error.lockedViewOnly");
  if (raw.includes("remote_desktop_lock_screen_unreachable")) return tr("remoteDesktop.error.lockScreenUnreachable");
  if (raw.includes("remote_desktop_screen_in_use")) return tr("remoteDesktop.error.screenInUse");
  if (raw.includes("remote_desktop_busy")) return tr("remoteDesktop.error.sessionsBusy");
  if (raw.includes("screen_share_consent")) return tr("devices.screenAccessPortal");
  if (
    /\b(rustdesk_spawn_failed|rustdesk_viewer_spawn_failed|rustdesk_viewer_exited_before_ready|rustdesk_start_timeout|rustdesk_viewer_start_timeout|rustdesk_exited_before_ready|rustdesk_probe_failed|rustdesk_probe_timeout)\b/.test(
      raw,
    )
  ) {
    return tr("remoteDesktop.error.streamStart");
  }
  if (/\b(rustdesk_not_installed|rustdesk_protocol_mismatch|rustdesk_udp_unavailable)\b/.test(raw)) {
    return tr("remoteDesktop.error.streamMissing");
  }
  if (/permission_(request|guide)_unsupported/.test(raw)) return tr("devices.screenAccessUnavailable");
  if (raw.includes("screen_recording_required") || raw.includes("macos_screen_recording_permission_required")) {
    return tr("remoteDesktop.error.screenRecordingPermission");
  }
  if (inputUnavailable(raw) || raw.includes("macos_accessibility_permission_required")) {
    return tr("remoteDesktop.error.inputPermission");
  }
  if (raw.includes("display_unavailable")) return tr("remoteDesktop.displayLost");
  if (raw.includes("no_first_frame") || raw.includes("decoder_unavailable")) {
    return tr("remoteDesktop.error.noPicture");
  }
  if (raw.includes("unsupported_protocol")) return tr("remoteDesktop.error.invalidSession");
  if (raw.includes("viewer_disconnected") || raw.includes("link_unavailable") || raw.includes("viewer_load_failed")) {
    return tr("remoteDesktop.error.connection");
  }
  if (raw.includes("unlock_status_unavailable")) return tr("devices.remoteUnlockStatusUnavailable");
  if (raw.includes("unlock_not_confirmed") || raw.includes("lock_session_changed") || raw.includes("desktop_account_changed")) {
    return tr("remoteDesktop.error.sessionUnavailable");
  }
  if (raw.includes("lock_session_busy")) return tr("remoteDesktop.error.lockBusy");
  if (/\b(lock_unsupported|lock_failed|lock_not_confirmed)\b/.test(raw)) return tr("remoteDesktop.error.lockFailed");
  if (raw.includes("unlock_invalid_username")) return tr("remoteDesktop.error.unlockWrongAccount");
  if (raw.includes("remote_control_disabled")) return tr("remoteDesktop.error.controlDisabled");
  if (raw.includes("unsupported_controller")) {
    return tr("remoteDesktop.error.desktopControllerRequired");
  }
  if (raw.includes("unlock_password_required")) return tr("remoteDesktop.error.unlockPasswordRequired");
  if (raw.includes("unlock_invalid_password")) return tr("remoteDesktop.error.unlockInvalidPassword");
  if (raw.includes("unlock_windows_install_failed")) {
    const idx = raw.indexOf("unlock_windows_install_failed:");
    const detail = idx >= 0 ? raw.slice(idx + "unlock_windows_install_failed:".length).trim() : "";
    return detail
      ? tr("remoteDesktop.error.unlockWindowsInstallFailed", { detail })
      : tr("remoteDesktop.error.unlockWindowsSetup");
  }
  if (raw.includes("unlock_windows_setup_required")) return tr("remoteDesktop.error.unlockWindowsSetup");
  if (raw.includes("unlock_linux_loginctl_required")) return tr("remoteDesktop.error.unlockLinuxLoginctl");
  if (raw.includes("unlock_auth_failed")) return tr("remoteDesktop.error.unlockAuthFailed");
  if (raw.includes("remote_desktop_access_disabled") || raw.includes("unlock_disabled")) {
    return tr("remoteDesktop.error.accessDisabled");
  }
  if (raw.includes("unlock_unsupported_platform")) return tr("remoteDesktop.error.unlockUnsupported");
  if (raw.includes("linux_headless_no_display")) return tr("remoteDesktop.error.headlessNoDisplay");
  return localizeHostError(error);
}

function defaultSessionConfig() {
  const [maxWidth, maxHeight] = resolutionDimensions(remoteDesktopResolution());
  const pref = remoteDesktopPreferredCodec();
  return {
    displayId: null,
    maxWidth,
    maxHeight,
    targetFps: remoteDesktopFps(),
    bitrateKbps: remoteDesktopBitrateKbps(),
    codec: (pref === "auto" ? "hevc" : pref) as RemoteDesktopCodec,
    chroma444: false,
    enableAudio: remoteDesktopAudio(),
    enableClipboard: !remoteDesktopViewOnly() && remoteDesktopClipboardSync(),
    viewOnly: remoteDesktopViewOnly(),
    privacyScreen: false,
    virtualDisplay: false,
    transportMode: "rustdesk_link" as RemoteDesktopTransportMode,
    swapCmdCtrl: false,
  };
}

function waitForPicture(sessionId: string, reconnecting: boolean): void {
  if (firstFrameTimer !== null) clearTimeout(firstFrameTimer);
  remoteDesktopReconnecting.set(reconnecting);
  remoteDesktopPhase.set("connecting");
  firstFrameTimer = setTimeout(() => {
    if (remoteDesktopSessionId() === sessionId && remoteDesktopPhase() === "connecting") {
      failRemoteDesktopViewer(reconnecting ? "viewer_disconnected" : "no_first_frame");
    }
  }, reconnecting ? 30000 : 50000);
}

function mountViewer(deviceId: string, sessionId: string, url: string): void {
  if (!/^http:\/\/127\.0\.0\.1:\d{1,5}\/#v2\.[\da-fA-F]{64}$/.test(url)) {
    throw new Error("unsupported_protocol");
  }
  startStatsPolling(deviceId, sessionId);
  waitForPicture(sessionId, false);
  remoteDesktopViewerUrl.set(url);
}

function stopNativeViewerListener(): void {
  if (nativeViewerCloseUnsub) {
    nativeViewerCloseUnsub();
    nativeViewerCloseUnsub = null;
  }
}

export function failRemoteDesktopViewer(error: unknown): void {
  if (!remoteDesktopOpen() || remoteDesktopPhase() === "error") return;
  remoteDesktopInputUnavailable.set(inputUnavailable(error));
  void closeRemoteDesktop({ keepWindow: true, error: formatRemoteDesktopError(error) });
}

export function releaseRemoteDesktopInput(): void {
  activeWebViewBridge?.sendViewerCommand({ type: "release" });
}

export function toggleRemoteDesktopAudio(): void {
  const next = !remoteDesktopAudio();
  remoteDesktopAudio.set(next);
  activeWebViewBridge?.sendViewerCommand({ type: "audio", enabled: next });
}

export function switchRemoteDesktopDisplay(id: string): void {
  if (!remoteDesktopDisplays().some((d) => d.id === id)) return;
  activeWebViewBridge?.sendViewerCommand({ type: "display", id: Number(id) });
}

export function switchRemoteDesktopAccess(): void {
  const target = remoteDesktopTarget();
  if (target) {
    void openRemoteDesktop(target.deviceId, target.deviceName, {
      forceReconnect: true,
      viewOnly: !remoteDesktopViewOnly(),
    });
  }
}

export function receiveRemoteDesktopViewerEvent(data: string): void {
  const session = remoteDesktopSessionId();
  if (!session || data.length > 65536) return;
  let event: {
    port: string;
    type: string;
    y?: number;
    code?: string;
    codec?: RemoteDesktopCodec;
    codecs?: RemoteDesktopCodec[];
    platform?: string;
    width?: number;
    height?: number;
    active?: number;
    visible?: boolean;
    missing?: boolean;
    nativeTouch?: boolean;
    viewOnly?: boolean;
    text?: string;
    displays?: { id: number; width: number; height: number; x: number; y: number; primary: boolean; scale: number }[];
  };
  try {
    event = JSON.parse(data);
  } catch {
    return;
  }
  if (
    !event ||
    !/^\d+$/.test(event.port) ||
    !remoteDesktopViewerUrl()?.startsWith("http://127.0.0.1:" + event.port + "/")
  ) {
    return;
  }
  // RustDesk creates the mobile controls in a module, sometimes after WebView
  // load. Probe only the current tunnel once its own controls report readiness.
  if (activeMobileTunnel && !remoteDesktopViewOnly() && !remoteDesktopKeyboardDockAvailable() &&
      ((event.type === "ready" && event.viewOnly !== true) || (event.type === "keyboardLauncher" && event.visible === true))) {
    activeWebViewBridge?.prepareKeyboardDock?.();
  }
  switch (event.type) {
    case "keyboardAnchor":
      if (activeMobileTunnel && !remoteDesktopViewOnly() && typeof event.y === "number" && event.y >= 0 && event.y <= 1) {
        remoteDesktopKeyboardAnchor.set(event.y);
      }
      break;
    case "keyboardDock":
      if (activeMobileTunnel && !remoteDesktopViewOnly()) remoteDesktopKeyboardDockAvailable.set(true);
      break;
    case "keyboardLauncher":
      if (typeof event.visible === "boolean") {
        remoteDesktopViewerKeyboardVisible.set(event.visible && !remoteDesktopViewOnly());
      }
      break;
    case "ready": {
      remoteDesktopPlatform.set(event.platform ?? "");
      if (Array.isArray(event.codecs) && event.codecs.length > 0) {
        remoteDesktopAvailableCodecs.set(event.codecs);
      }
      remoteDesktopNativeTouch.set(
        event.platform === "windows" &&
          event.nativeTouch === true &&
          event.viewOnly === false &&
          !remoteDesktopViewOnly(),
      );
      if (!remoteDesktopNativeTouch() && remoteDesktopTouchMode() === "tablet") {
        remoteDesktopTouchMode.set("pointAndDrag");
      }
      syncToolbarToViewer();
      break;
    }
    case "layout":
      if (
        !Number.isInteger(event.active) ||
        !Array.isArray(event.displays) ||
        !event.displays.every((d) => d && Number.isInteger(d.id) && Number.isInteger(d.width) && Number.isInteger(d.height))
      ) {
        return;
      }
      remoteDesktopDisplays.set(
        event.displays.map((d) => ({
          id: String(d.id),
          name: `${d.width} × ${d.height}`,
          width: d.width,
          height: d.height,
          originX: d.x,
          originY: d.y,
          isPrimary: d.primary,
          scaleFactor: d.scale,
          refreshHz: 0,
          isVirtual: false,
        })),
      );
      remoteDesktopActiveDisplay.set(String(event.active));
      if (event.missing === true || !event.displays.some((d) => d.id === event.active)) {
        if (firstFrameTimer !== null) clearTimeout(firstFrameTimer);
        firstFrameTimer = null;
        remoteDesktopReconnecting.set(false);
        remoteDesktopPhase.set("select_display");
      } else if (remoteDesktopPhase() === "select_display") {
        waitForPicture(session, false);
      }
      break;
    case "frame": {
      if (remoteDesktopPhase() === "select_display" || !(Number(event.width) > 0 && Number(event.height) > 0)) return;
      if (firstFrameTimer !== null) clearTimeout(firstFrameTimer);
      firstFrameTimer = null;
      remoteDesktopReconnecting.set(false);
      remoteDesktopPhase.set("connected");
      if (event.codec && ["h264", "hevc", "vp9", "vp8", "av1", "jpeg"].includes(event.codec)) {
        remoteDesktopCodec.set(event.codec);
      }
      if (activeMobileTunnel && mobileClipboardTimer === null && !remoteDesktopViewOnly()) {
        startMobileClipboardRelay();
      }
      break;
    }
    case "clipboard": {
      // Host -> Mobile clipboard update relayed over RustDesk Web Viewer WS.
      if (
        activeMobileTunnel &&
        remoteDesktopClipboardSync() &&
        !remoteDesktopViewOnly() &&
        typeof event.text === "string" &&
        event.text !== lastMobileClipText
      ) {
        lastMobileClipText = event.text;
        void clipboardAdapter.writeText(event.text).catch(() => undefined);
      }
      break;
    }
    case "reconnecting":
      if (!remoteDesktopReconnecting()) {
        stopMobileClipboardRelay();
        waitForPicture(session, true);
      }
      break;
    case "notice":
      if (event.code === "audio_unavailable" || event.code === "opus_failed") {
        remoteDesktopAudio.set(false);
        pushToast(tr("remoteDesktop.error.audio"), "info");
      }
      if (event.code === "decoder_fallback") pushToast(tr("remoteDesktop.decoderFallback"), "info");
      break;
    case "error":
      failRemoteDesktopViewer(event.code && /^[a-z_]{1,48}$/.test(event.code) ? event.code : "viewer_disconnected");
      break;
  }
}

function formatWindowTitle(deviceName: string): string {
  const clean = deviceName.trim();
  return clean ? `${clean} · ${tr("device.remoteDesktop")}` : tr("device.remoteDesktop");
}

/** Independent builds do not distribute or authorize the RustDesk sidecar. */
export function remoteDesktopUiAvailable(): boolean {
  return !hasProductPolicy() && !controllerPort()?.bindNas;
}

export function canOpenRemoteDesktop(): boolean {
  return remoteDesktopUiAvailable() && (localDesktopSettingsAvailable() || Boolean(controllerPort()?.remoteDesktopTunnel));
}

export function remoteDesktopDeviceId(deviceId: string): string {
  if (!controllerPort() || deviceId !== "local") return deviceId;
  return (fleetActive() ? entryDeviceId() : backendConnection().deviceId) || "";
}

/** Opens a live RustDesk Remote Desktop session to `deviceId`. */
export async function openRemoteDesktop(
  deviceId: string,
  deviceName: string,
  options?: { forceReconnect?: boolean; viewOnly?: boolean },
): Promise<void> {
  if (!deviceId) return;
  if (!canOpenRemoteDesktop()) {
    pushToast(tr("remoteDesktop.error.desktopControllerRequired"), "info");
    return;
  }
  const port = controllerPort();
  const connection = backendConnection();
  deviceId = remoteDesktopDeviceId(deviceId);
  const currentTarget = remoteDesktopTarget();
  const requireFleet =
    fleetActive() || (remoteDesktopOpen() && currentTarget?.deviceId === deviceId && currentTarget.requireFleet);
  const phase = remoteDesktopPhase();
  if (
    !options?.forceReconnect &&
    (!options?.viewOnly || remoteDesktopViewOnly()) &&
    remoteDesktopOpen() &&
    currentTarget?.deviceId === deviceId &&
    (phase === "connecting" || phase === "select_display" || phase === "connected")
  ) {
    remoteDesktopWindowHost()?.focus();
    return;
  }
  if (!port && !options?.forceReconnect && desktopOpeningDeviceId === deviceId) {
    return;
  }
  const viewOnly =
    options?.viewOnly ??
    (Boolean(options?.forceReconnect) && currentTarget?.deviceId === deviceId && remoteDesktopViewOnly());
  const keepExistingWindow = Boolean(port) || remoteDesktopOpen();
  if (remoteDesktopOpen() || remoteDesktopNativeSession()) {
    void closeRemoteDesktop({ keepWindow: keepExistingWindow });
  }
  const seq = ++openSeq;
  remoteDesktopViewOnly.set(viewOnly);
  remoteDesktopViewerKeyboardVisible.set(false);
  remoteDesktopKeyboardDockAvailable.set(false);
  remoteDesktopKeyboardAnchor.set(0.5);
  remoteDesktopPlatform.set("");
  remoteDesktopReconnecting.set(false);
  remoteDesktopActiveDisplay.set(null);
  remoteDesktopDisplays.set([]);
  remoteDesktopEverOpened.set(true);
  remoteDesktopTarget.set({ deviceId, deviceName, requireFleet });
  remoteDesktopError.set(null);
  remoteDesktopInputUnavailable.set(false);
  remoteDesktopViewerUrl.set(null);
  remoteDesktopStats.set(null);
  remoteDesktopRouteTier.set("unknown");
  remoteDesktopHostScreenLocked.set(false);
  lockSupported.set(false);
  filesSupported.set(false);

  if (port) {
    remoteDesktopOpen.set(true);
    remoteDesktopPhase.set("connecting");
  } else {
    desktopOpeningDeviceId = deviceId;
    if (keepExistingWindow) {
      remoteDesktopOpen.set(true);
      remoteDesktopPhase.set("connecting");
      remoteDesktopWindowHost()?.open(formatWindowTitle(deviceName));
    } else {
      remoteDesktopOpen.set(false);
      remoteDesktopPhase.set("idle");
    }
  }

  if (pendingClosePromise) {
    await pendingClosePromise.catch(() => undefined);
    if (seq !== openSeq) {
      if (!port && desktopOpeningDeviceId === deviceId) desktopOpeningDeviceId = null;
      return;
    }
  }

  try {
    if (port !== controllerPort()) throw new Error("unreachable");
    if (port) {
      // Mobile native controller path: open host-side RustDesk Web Viewer over Link TCP tunnel.
      if (!port.remoteDesktopTunnel) throw new Error("unsupported_controller");
      if (!deviceId || deviceId === "local") throw new Error("unreachable");
      const route = desktopRoute(deviceId, requireFleet);
      const isCurrent = () => seq === openSeq && port === controllerPort();
      const mobileName =
        platform.name === "harmonyos"
          ? "HarmonyOS"
          : platform.os === "ios"
            ? "iOS"
            : platform.os === "android"
              ? "Android"
              : "Mobile";
      const opened = await invokeCommand<RemoteOpenResponse>(
        "remote_desktop_open",
        {
          controllerName: mobileName,
          controllerDeviceId: controllerAccount()?.deviceId ?? null,
          hostViewer: true,
          config: defaultSessionConfig(),
        },
        { ...route, isCurrent },
      );

      if (!isCurrent()) {
        if (opened.sessionId) {
          void invokeCommand("remote_desktop_close", { sessionId: opened.sessionId, reason: "cancelled" }, route).catch(
            () => undefined,
          );
        }
        if (seq === openSeq) throw new Error("unreachable");
        return;
      }
      if (
        opened.transportMode !== "rustdesk_link" ||
        !opened.sessionId ||
        !opened.hostViewerPort ||
        !opened.hostViewerPath ||
        !/^\/#v2\.[\da-fA-F]{64}$/.test(opened.hostViewerPath)
      ) {
        void invokeCommand(
          "remote_desktop_close",
          { sessionId: opened.sessionId, reason: "host_viewer_unavailable" },
          route,
        ).catch(() => undefined);
        throw new Error("unsupported_protocol");
      }

      const tunnel = await port.remoteDesktopTunnel.open(deviceId, opened.hostViewerPort).catch((error) => {
        void invokeCommand("remote_desktop_close", { sessionId: opened.sessionId, reason: "tunnel_failed" }, route).catch(
          () => undefined,
        );
        throw error;
      });
      if (!isCurrent()) {
        void port.remoteDesktopTunnel.close(tunnel.tunnelId);
        void invokeCommand("remote_desktop_close", { sessionId: opened.sessionId, reason: "cancelled" }, route).catch(
          () => undefined,
        );
        if (seq === openSeq) throw new Error("unreachable");
        return;
      }

      activeMobileTunnel = { id: tunnel.tunnelId, owner: port.remoteDesktopTunnel };
      remoteDesktopViewerId.set(null);
      remoteDesktopSessionId.set(opened.sessionId);
      remoteDesktopRouteTier.set(opened.routeTier);
      remoteDesktopCodec.set(opened.codec);
      if (opened.capabilities?.codecs?.length) remoteDesktopAvailableCodecs.set(opened.capabilities.codecs);
      remoteDesktopDisplays.set(opened.displays ?? []);
      lockSupported.set(opened.capabilities?.supportsLockAndDisconnect === true);
      filesSupported.set(!viewOnly && opened.capabilities?.supportsFileTransfer === true);
      remoteDesktopHostScreenLocked.set(Boolean(opened.capabilities?.screenLocked));
      mountViewer(deviceId, opened.sessionId, `http://127.0.0.1:${tunnel.localPort}${opened.hostViewerPath}`);

      if (opened.capabilities?.screenLocked) {
        pushToast(tr("remoteDesktop.lockedHint"), "info");
      }
      return;
    }

    // Native Desktop controller path: backend spawns either the native `openbitfun-rd` Flutter
    // desktop window directly (`nativeWindow: true`) or the host Web Viewer over Link TCP.
    const res = await invokeLocalViewer<LocalViewerOpenResponse>(connection, "remote_desktop_local_viewer_open", {
      targetDeviceId: deviceId,
      targetDeviceName: deviceName,
      config: defaultSessionConfig(),
      theme: resolvedScheme(),
      locale: currentLocale(),
      windowTitle: formatWindowTitle(deviceName),
    });
    if (desktopOpeningDeviceId === deviceId) desktopOpeningDeviceId = null;
    if (seq !== openSeq || connection !== backendConnection() || port !== controllerPort()) {
      void invokeLocalViewer(connection, "remote_desktop_local_viewer_close", { viewerId: res.viewerId }).catch(
        () => undefined,
      );
      if (seq === openSeq) throw new Error("viewer_disconnected");
      return;
    }
    viewerConnection = connection;
    remoteDesktopViewerId.set(res.viewerId);
    remoteDesktopSessionId.set(res.sessionId);
    remoteDesktopRouteTier.set(res.routeTier);
    remoteDesktopCodec.set(res.codec);
    remoteDesktopDisplays.set(res.displays ?? []);
    remoteDesktopHostScreenLocked.set(Boolean(res.screenLocked));
    lockSupported.set(res.supportsLockAndDisconnect === true);
    filesSupported.set(!viewOnly && res.supportsFileTransfer === true);

    if (res.nativeWindow === true) {
      // Native RustDesk Flutter OS window owns its own UI, cursor, keyboard, audio,
      // clipboard, and FileManager — do not mount an NSH WebView window.
      remoteDesktopOpen.set(false);
      remoteDesktopPhase.set("idle");
      remoteDesktopViewerUrl.set(null);
      remoteDesktopWindowHost()?.close();
      remoteDesktopNativeSession.set({
        viewerId: res.viewerId,
        sessionId: res.sessionId,
        deviceId,
        deviceName,
      });
      stopNativeViewerListener();
      nativeViewerCloseUnsub = listenEvent<{ viewerId?: string; sessionId?: string }>(
        "remote-desktop://viewer-closed",
        (payload, meta) => {
          if (meta.origin && meta.origin !== entryDeviceId()) return;
          if (payload?.viewerId !== res.viewerId) return;
          stopNativeViewerListener();
          if (remoteDesktopNativeSession()?.viewerId === res.viewerId) {
            remoteDesktopNativeSession.set(null);
          }
          if (remoteDesktopViewerId() === res.viewerId) {
            viewerConnection = null;
            remoteDesktopViewerId.set(null);
            remoteDesktopSessionId.set(null);
          }
        },
      );
      if (res.screenLocked) {
        pushToast(tr("remoteDesktop.lockedHint"), "info");
      }
      return;
    }

    remoteDesktopOpen.set(true);
    remoteDesktopWindowHost()?.open(formatWindowTitle(deviceName));
    mountViewer(deviceId, res.sessionId, res.viewerUrl);

    if (res.screenLocked) {
      pushToast(tr("remoteDesktop.lockedHint"), "info");
    }
  } catch (error) {
    if (!port && desktopOpeningDeviceId === deviceId) desktopOpeningDeviceId = null;
    if (seq !== openSeq) return;
    if (!port && !remoteDesktopOpen()) {
      if (inputUnavailable(error) && !viewOnly) {
        remoteDesktopOpen.set(true);
        remoteDesktopWindowHost()?.open(formatWindowTitle(deviceName));
        failRemoteDesktopViewer(error);
      } else {
        remoteDesktopPhase.set("idle");
        remoteDesktopError.set(formatRemoteDesktopError(error));
        pushToast(formatRemoteDesktopError(error), "error");
      }
      return;
    }
    failRemoteDesktopViewer(error);
  }
}

export async function closeRemoteDesktop(options?: { keepWindow?: boolean; error?: string }): Promise<void> {
  openSeq++;
  desktopOpeningDeviceId = null;
  const connection = viewerConnection;
  viewerConnection = null;
  stopStatsPolling();
  stopMobileClipboardRelay();
  stopNativeViewerListener();
  const viewerId = remoteDesktopViewerId();
  const sessionId = remoteDesktopSessionId();
  const target = remoteDesktopTarget();
  const tunnel = activeMobileTunnel;
  activeMobileTunnel = null;

  activeWebViewBridge?.sendViewerCommand({ type: "close" });
  remoteDesktopReconnecting.set(false);
  remoteDesktopOpen.set(Boolean(options?.error));
  remoteDesktopPhase.set(options?.error ? "error" : "idle");
  remoteDesktopError.set(options?.error ?? null);
  if (!options?.error) remoteDesktopInputUnavailable.set(false);
  remoteDesktopViewerUrl.set(null);
  remoteDesktopViewerKeyboardVisible.set(false);
  remoteDesktopKeyboardDockAvailable.set(false);
  remoteDesktopKeyboardAnchor.set(0.5);
  remoteDesktopViewerId.set(null);
  remoteDesktopNativeSession.set(null);
  remoteDesktopSessionId.set(null);
  remoteDesktopLocking.set(false);
  lockSupported.set(false);
  filesSupported.set(false);
  remoteDesktopNativeTouch.set(false);
  if (remoteDesktopTouchMode() === "tablet") remoteDesktopTouchMode.set("pointAndDrag");
  remoteDesktopStats.set(null);
  remoteDesktopHostScreenLocked.set(false);

  if (!options?.keepWindow) {
    remoteDesktopWindowHost()?.close();
  }

  const tasks: Array<Promise<unknown>> = [];
  if (tunnel) {
    tasks.push(tunnel.owner.close(tunnel.id).catch(() => undefined));
  }
  if (viewerId && connection) {
    tasks.push(invokeLocalViewer(connection, "remote_desktop_local_viewer_close", { viewerId }).catch(() => undefined));
  } else if (sessionId && target?.deviceId) {
    tasks.push(
      invokeCommand(
        "remote_desktop_close",
        { sessionId, reason: "viewer_closed" },
        desktopRoute(target.deviceId, target.requireFleet),
      ).catch(() => undefined),
    );
  }
  if (tasks.length > 0) {
    const teardown = Promise.all(tasks).then(() => undefined);
    pendingClosePromise = teardown;
    await teardown;
    if (pendingClosePromise === teardown) {
      pendingClosePromise = null;
    }
  }
}

type HostConnection = ReturnType<typeof backendConnection>;
interface IncomingStatus {
  activeSessions: RemoteDesktopHostSessionInfo[];
}
let indicatorRevision = 0;

function currentHost(connection: HostConnection): boolean {
  return localDesktopSettingsAvailable() && connection === backendConnection();
}

async function refreshIncoming(connection: HostConnection): Promise<void> {
  const revision = ++indicatorRevision;
  const status = await invokeIncomingDesktop<IncomingStatus>(connection);
  if (revision !== indicatorRevision || !currentHost(connection)) return;
  if (Array.isArray(status?.activeSessions)) remoteDesktopHostSessions.set(status.activeSessions);
}

export async function disconnectIncomingHostSession(sessionId: string): Promise<void> {
  const connection = backendConnection();
  const revision = indicatorRevision;
  const listed = () => remoteDesktopHostSessions().some((item) => item.sessionId === sessionId);
  if (!listed() || !currentHost(connection)) return;
  try {
    const result = await invokeIncomingDesktop<{ closed: boolean }>(connection, {
      sessionId,
      reason: "disconnected_by_host",
    });
    if (!currentHost(connection) || !listed()) return;
    if (result?.closed === true && revision === indicatorRevision) {
      indicatorRevision++;
      remoteDesktopHostSessions.update((list) => list.filter((s) => s.sessionId !== sessionId));
      return;
    }
  } catch {
    if (!currentHost(connection) || !listed()) return;
  }
  await refreshIncoming(connection).catch(() => undefined);
  if (currentHost(connection) && listed()) {
    pushToast(tr("remoteDesktop.error.disconnectUnconfirmed"), "error");
  }
}

export function initRemoteDesktopHostIndicator(): void {
  if (indicatorInitialized || controllerPort() || !remoteDesktopUiAvailable()) return;
  indicatorInitialized = true;
  let owner: HostConnection | null = null;
  let lastSeq: number | null = null;
  const local = (origin?: string) => owner && currentHost(owner) && (!origin || origin === entryDeviceId());
  const refresh = () => {
    if (owner) void refreshIncoming(owner).catch(() => undefined);
  };
  const unsub = listenEvent<IncomingStatus>("remote-desktop://host-indicator", (payload, meta) => {
    if (!local(meta.origin) || !Array.isArray(payload?.activeSessions)) return;
    if (meta.seq !== null && lastSeq !== null && meta.seq <= lastSeq) return;
    if (meta.seq !== null) lastSeq = meta.seq;
    indicatorRevision++;
    remoteDesktopHostSessions.set(payload.activeSessions);
  });
  const gaps = listenEvent<FleetEventsDropped>(EVENTS_DROPPED_EVENT, (gap, meta) => {
    if (!local(gap?.origin) || !local(meta.origin)) return;
    lastSeq = meta.seq;
    refresh();
  });
  effect(() => {
    const connection = localDesktopSettingsAvailable() ? backendConnection() : null;
    const connected = connection?.state() === "connected";
    untracked(() => {
      indicatorRevision++;
      if (owner !== connection) {
        owner = connection;
        lastSeq = null;
        remoteDesktopHostSessions.set([]);
      }
      if (connected) refresh();
    });
  });
  cleanup(() => {
    unsub();
    gaps();
    owner = null;
    indicatorRevision++;
    indicatorInitialized = false;
    remoteDesktopHostSessions.set([]);
  });
}
