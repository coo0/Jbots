// Focused UI contract tests for RustDesk Remote Desktop menu placement, store lifecycle,
// toolbar controls, mobile virtual mouse/keyboard, clipboard relay, lock state, and error mapping.

import { describe, expect, open, test } from "nsh/test";
import { sendKeyboardChord } from "../src/ui/RemoteDesktopKeyboard";
import { layout } from "../src/theme";
import type { BackendConnection } from "../src/backendConnection";
import { backendConnection, checkLocalDesktopSetup, installBackendConnection, invokePermissionGuide } from "../src/bridge";
import { controllerPort, installControllerPort, type ControllerPort } from "../src/controller/controllerPort";
import { installProductLinks } from "../src/productLinks";
import { deviceMenuItems } from "../src/deviceActions";
import { tr } from "../src/i18n";
import type { DeviceTreeNode } from "../src/deviceTree";
import {
  canOpenRemoteDesktop,
  closeRemoteDesktop,
  formatRemoteDesktopError,
  installRemoteDesktopClipboardAdapter,
  installRemoteDesktopWebViewBridge,
  loadRemoteDesktopUnlockStatus,
  lockAndDisconnect,
  openRemoteDesktop,
  openRemoteDesktopKeyboard,
  receiveRemoteDesktopViewerEvent,
  remoteDesktopActiveDisplay,
  remoteDesktopAvailableCodecs,
  remoteDesktopBitrateKbps,
  remoteDesktopCanTransferFiles,
  remoteDesktopClipboardSync,
  remoteDesktopCodec,
  remoteDesktopDisplays,
  remoteDesktopError,
  remoteDesktopFps,
  remoteDesktopHostScreenLocked,
  remoteDesktopNativeSession,
  remoteDesktopNativeTouch,
  remoteDesktopNativeWindowAvailable,
  remoteDesktopOpen,
  remoteDesktopPhase,
  remoteDesktopPreferredCodec,
  remoteDesktopReconnecting,
  remoteDesktopResolution,
  remoteDesktopRouteTier,
  remoteDesktopSessionId,
  remoteDesktopShowStats,
  remoteDesktopTouchMode,
  remoteDesktopUnlockStatus,
  remoteDesktopKeyboardDockAvailable,
  remoteDesktopViewerUrl,
  saveRemoteDesktopUnlock,
  sendRemoteDesktopShortcut,
  setRemoteDesktopBitrateKbps,
  setRemoteDesktopCodec,
  setRemoteDesktopFps,
  setRemoteDesktopResolution,
  setRemoteDesktopTouchMode,
  switchRemoteDesktopDisplay,
  toggleRemoteDesktopClipboardSync,
  toggleRemoteDesktopFiles,
  toggleRemoteDesktopStats,
  type ViewerCommand,
} from "../src/remoteDesktopStore";
import {
  installRemoteDesktopWindowDriver,
  REMOTE_DESKTOP_WINDOW_ID,
  remoteDesktopWindowFocused,
  startRemoteDesktopWindow,
} from "../src/remoteDesktopWindow";
import { canPasteFiles, copyWorkspacePath, pasteFromClipboard, workspaceFileClipboard } from "../src/fileStore";
import { activeWorkspaceId, deviceContext, selectWorkspace, workspaces } from "../src/state";
import { fleetNavigator } from "../src/fleetStore";

function mockNode(overrides: Partial<DeviceTreeNode> = {}): DeviceTreeNode {
  return {
    deviceId: "dev-remote-1",
    name: "Studio Mac",
    kind: "desktop",
    state: "online",
    isClient: false,
    rollup: null,
    expandedHint: true,
    workspaces: [],
    ...overrides,
  };
}

function mobileTestPort(): ControllerPort {
  return {
    kind: "native",
    remoteDesktopTunnel: {
      open: async () => ({ tunnelId: 88, localPort: 54322 }),
      close: async () => undefined,
    },
    restore: async () => null,
    requestCode: async () => ({ challengeId: "", email: "", codeLength: 8, retryAfterSeconds: 0, expiresAt: null }),
    verifyCode: async () => ({ accountId: "a", identity: null, deviceId: "phone-1" }),
    signOut: async () => undefined,
    listDevices: async () => [],
    connect: async () => {
      throw new Error("unused");
    },
  };
}

describe("Remote Desktop UI integration (RustDesk)", () => {
  test("places Remote desktop immediately below SSH connections in the sidebar device menu", () => {
    installControllerPort(null);
    installBackendConnection({ ...backendConnection(), kind: "native" });
    const items = deviceMenuItems(mockNode());
    const sshIdx = items.findIndex(item => item.id === "device-ssh-dev-remote-1");
    const rdIdx = items.findIndex(item => item.id === "device-remote-desktop-dev-remote-1");
    expect(sshIdx).toBeGreaterThanOrEqual(0);
    expect(rdIdx).toBe(sshIdx + 1);
    expect(items[rdIdx]?.disabled).toBe(false);
    expect(items.some(item => item.id === "device-view-desktop-dev-remote-1")).toBe(false);

    const localItems = deviceMenuItems(mockNode({ deviceId: "dev-local", isClient: true }));
    const localRd = localItems.find(item => item.id === "device-remote-desktop-dev-local");
    expect(localRd?.disabled).toBe(true);
    expect(localItems.some(item => item.id === "device-view-desktop-dev-local")).toBe(false);
  });

  test("independent builds keep SSH but never offer RustDesk, even with a controller tunnel", () => {
    const previous = controllerPort();
    installControllerPort(mobileTestPort());
    try {
      installProductLinks(JSON.stringify({ account: true, remote: true }));
      const items = deviceMenuItems(mockNode());
      expect(items.some(item => item.id === "device-ssh-dev-remote-1")).toBe(true);
      expect(items.some(item => item.id === "device-remote-desktop-dev-remote-1")).toBe(false);
      expect(canOpenRemoteDesktop()).toBe(false);
    } finally {
      installProductLinks();
      installControllerPort(previous);
    }
  });

  test("opens and closes a local loopback RustDesk viewer bridge on native desktop", async () => {
    const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
    const viewerUrl = "http://127.0.0.1:49999/#v2." + "a".repeat(64);
    const fakeConn: BackendConnection = {
      kind: "native",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        calls.push({ command, args: args ?? {} });
        if (command === "remote_desktop_local_viewer_open") {
          expect(args?.request).toMatchObject({ config: { transportMode: "rustdesk_link" } });
          return {
            viewerId: "rdv-1",
            sessionId: "rd-1",
            viewerUrl,
            transportMode: "rustdesk_link",
            routeTier: "direct_lan",
            codec: "hevc",
            chroma444: false,
            supportsFileTransfer: true,
            supportsLockAndDisconnect: true,
            displays: [
              {
                id: "0",
                name: "Display 1",
                width: 3024,
                height: 1964,
                scaleFactor: 2,
                refreshHz: 120,
                isPrimary: true,
                isVirtual: false,
                originX: 0,
                originY: 0,
              },
            ],
          } as T;
        }
        return { closed: true } as T;
      },
      subscribe() {
        return () => undefined;
      },
    };
    installControllerPort(null);
    installBackendConnection(fakeConn);

    await openRemoteDesktop("dev-remote-1", "Studio Mac");
    expect(remoteDesktopOpen()).toBe(true);
    expect(remoteDesktopPhase()).toBe("connecting");
    expect(remoteDesktopViewerUrl()).toBe(viewerUrl);
    receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "49999", type: "frame", width: 1920, height: 1080, codec: "hevc" }));
    expect(remoteDesktopPhase()).toBe("connected");
    expect(remoteDesktopRouteTier()).toBe("direct_lan");
    expect(remoteDesktopCodec()).toBe("hevc");
    expect(remoteDesktopCanTransferFiles()).toBe(true);
    expect(remoteDesktopDisplays().length).toBe(1);

    await closeRemoteDesktop();
    expect(remoteDesktopOpen()).toBe(false);
    expect(calls.some(c => c.command === "remote_desktop_local_viewer_open")).toBe(true);
    expect(calls.some(c => c.command === "remote_desktop_local_viewer_close")).toBe(true);
  });

  test("maps host refusal, RustDesk sidecar, and permission codes to clear localized messages", () => {
    for (const code of [
      "remote_control_disabled",
      "rustdesk_not_installed",
      "rustdesk_spawn_failed",
      "rustdesk_viewer_spawn_failed",
      "rustdesk_protocol_mismatch",
      "rustdesk_udp_unavailable",
      "unsupported_protocol",
      "macos_screen_recording_permission_required",
      "screen_recording_required",
      "input_permission_required",
      "display_unavailable",
      "no_first_frame",
      "decoder_unavailable",
    ]) {
      expect(formatRemoteDesktopError(new Error(code))).not.toContain(code);
    }
  });

  test("opens an independent native desktop window instead of an in-window overlay and renders clean states", async () => {
    let openedId = "";
    let openedTitle = "";
    let focusCount = 0;
    let closeCount = 0;
    let triggerClosePress: (() => void) | undefined;

    const prevDriver = installRemoteDesktopWindowDriver({
      open(_render, options, events) {
        openedId = options.id ?? "";
        openedTitle = options.title ?? "";
        triggerClosePress = events.onClosePress;
        return {
          focus() {
            focusCount += 1;
          },
          show() {},
          close() {
            closeCount += 1;
            events.onClose?.();
          },
          setTitle(next) {
            openedTitle = next;
          },
          titleBarLeft: () => 78,
          titleBarRight: () => 0,
          isFullscreen: () => false,
          toggleFullscreen() {},
        };
      },
    });

    const stopWindow = startRemoteDesktopWindow({ force: true });
    try {
      expect(remoteDesktopNativeWindowAvailable()).toBe(true);

      await openRemoteDesktop("dev-remote-1", "LP-PC");
      expect(openedId).toBe(REMOTE_DESKTOP_WINDOW_ID);
      expect(openedTitle).toContain("LP-PC");
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "49999", type: "frame", width: 1920, height: 1080, codec: "hevc" }));
      expect(remoteDesktopPhase()).toBe("connected");

      // Re-clicking the same device focuses the existing standalone window instead of reopening.
      await openRemoteDesktop("dev-remote-1", "LP-PC");
      expect(focusCount).toBe(1);

      // Pressing the native window close button cleanly disconnects the session.
      triggerClosePress?.();
      expect(closeCount).toBe(1);
      expect(remoteDesktopOpen()).toBe(false);
    } finally {
      stopWindow();
      installRemoteDesktopWindowDriver(prevDriver);
    }
  });

  test("offers an explicit view-only retry for denied input on phones and standalone windows", async () => {
    for (const platform of ["android", "ios", "macos"] as const) {
      const desktop = platform === "macos";
      const width = desktop ? 960 : 320;
      const app = await open(desktop ? "./fixtures/remoteDesktopWindowApp.tsx" : "./fixtures/remoteDesktopMobileApp.tsx", {
        width, height: 638, platform,
        host: { params: { controlError: desktop ? "input_unavailable" : "input_permission_required" } },
      });
      await app.waitFor("id:remote-desktop-retry-view-only");
      expect(app.layout("remote-desktop-webview")).toBeNull();
      expect(app.texts().some(s => s.includes("input_permission") || s.includes("input_unavailable"))).toBe(false);
      const button = app.layout("id:remote-desktop-retry-view-only")!;
      expect(button.x).toBeGreaterThanOrEqual(0);
      expect(button.x + button.width).toBeLessThanOrEqual(width);
      await app.press("id:remote-desktop-retry-view-only");
      await app.waitFor("remote-desktop-webview");
      expect(app.layout("id:remote-desktop-view-only")).not.toBeNull();
      expect(app.layout("id:remote-desktop-retry-view-only")).toBeNull();
    }
    for (const controlError of ["remote_control_disabled", "screen_recording_required"]) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width: 320, height: 680, platform: "android", host: { params: { controlError } },
      });
      await app.waitFor("remote-desktop-state-error");
      expect(app.layout("id:remote-desktop-retry-view-only")).toBeNull();
    }
  });

  test("renders full-bleed standalone Remote Desktop layout without overlapping states or host banner", async () => {
    const app = await open("./fixtures/remoteDesktopWindowApp.tsx", {
      width: 1280,
      height: 800,
      platform: "macos",
    });
    await app.waitFor("remote-desktop-webview");

    const toolbar = app.layout("id:remote-desktop-toolbar");
    const webview = app.layout("remote-desktop-webview");
    expect(toolbar).not.toBeNull();
    expect(toolbar?.width).toBe(1280);
    expect(toolbar?.height).toBe(layout.topBarHeight);

    expect(webview).not.toBeNull();
    expect(webview?.width).toBe(1280);
    expect(webview?.height).toBe(800 - layout.topBarHeight);

    expect(app.layout("id:remote-desktop-overlay")).toBeNull();
    expect(app.layout("remote-desktop-host-banner")).toBeNull();
    expect(app.layout("remote-desktop-state-connecting")).toBeNull();
    expect(app.layout("remote-desktop-state-error")).toBeNull();
    expect(app.layout("id:remote-desktop-files")).not.toBeNull();
    expect(app.layout("id:remote-desktop-display-menu")).not.toBeNull();
    expect(app.layout("id:remote-desktop-controls-menu")).not.toBeNull();
  });

  test("waits for a real frame, ignores stale views, and dispatches RustDesk quality/codec/files/shortcut commands live", async () => {
    const messages: ViewerCommand[] = [];
    const calls: string[] = [];
    const url = "http://127.0.0.1:56789/#v2." + "b".repeat(64);
    const send = (type: string, fields = {}) =>
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "56789", type, ...fields }));
    const conn: BackendConnection = {
      kind: "native", state: () => "connected", error: () => "", lastSeq: () => 0,
      async ready() { return { version: "2.0.0", platform: "macos", dataDir: "/tmp" }; },
      async invoke<T>(name: string, args?: Record<string, unknown>): Promise<T> {
        calls.push(name);
        if (name === "remote_desktop_local_viewer_open") {
          expect(args?.request).toMatchObject({ config: { transportMode: "rustdesk_link" } });
          return {
            viewerId: "rdv-live", sessionId: "rd-live", viewerUrl: url, transportMode: "rustdesk_link",
            routeTier: "direct_lan", codec: "hevc", supportsFileTransfer: true,
          } as T;
        }
        return { closed: true } as T;
      },
      subscribe: () => () => undefined,
    };
    installControllerPort(null);
    installBackendConnection(conn);
    installRemoteDesktopWebViewBridge({ sendViewerCommand: m => messages.push(m) });
    try {
      await openRemoteDesktop("dev-remote-1", "Test host");
      expect(remoteDesktopViewerUrl()).toBe(url);
      expect(remoteDesktopPhase()).toBe("connecting");
      send("ready", { platform: "windows", codecs: ["hevc", "h264", "vp9", "vp8", "av1", "jpeg"] });
      expect(remoteDesktopAvailableCodecs()).toEqual(["hevc", "h264", "vp9", "vp8", "av1", "jpeg"]);
      // Reject events from a different loopback port or zero-sized frames.
      send("frame", { port: "50000", width: 640, height: 480 });
      send("frame", { width: 0, height: 0 });
      expect(remoteDesktopPhase()).toBe("connecting");

      send("layout", { active: 2, displays: [
        { id: 2, width: 1080, height: 1920, x: -1080, y: 0, scale: 1, primary: false },
        { id: 0, width: 1920, height: 1080, x: 0, y: 0, scale: 1, primary: true },
      ] });
      expect(remoteDesktopActiveDisplay()).toBe("2");
      expect(remoteDesktopDisplays()[0]?.originX).toBe(-1080);

      send("frame", { width: 1280, height: 720, codec: "vp9" });
      expect(remoteDesktopPhase()).toBe("connected");
      expect(remoteDesktopCodec()).toBe("vp9");

      expect(remoteDesktopResolution()).toBe("auto");
      expect(remoteDesktopFps()).toBe(0);
      expect(remoteDesktopBitrateKbps()).toBe(0);
      // Initial sync leaves RustDesk's native adaptive quality untouched when on defaults.
      expect(messages.some(m => m.type === "quality")).toBe(false);

      messages.length = 0;
      setRemoteDesktopResolution("1440p");
      setRemoteDesktopFps(60);
      setRemoteDesktopBitrateKbps(15000);
      setRemoteDesktopCodec("av1");
      toggleRemoteDesktopStats();
      await toggleRemoteDesktopClipboardSync();
      toggleRemoteDesktopFiles();
      sendRemoteDesktopShortcut("ctrl_alt_del");
      switchRemoteDesktopDisplay("0");

      expect(remoteDesktopPreferredCodec()).toBe("av1");
      expect(remoteDesktopCodec()).toBe("av1");
      expect(messages).toContainEqual({ type: "quality", maxWidth: 2560, maxHeight: 1440, targetFps: 0, bitrateKbps: 0 });
      expect(messages).toContainEqual({ type: "quality", maxWidth: 2560, maxHeight: 1440, targetFps: 60, bitrateKbps: 15000 });
      expect(messages).toContainEqual({ type: "codec", codec: "av1" });
      expect(messages).toContainEqual({ type: "stats", enabled: true });
      expect(messages).toContainEqual({ type: "clipboard", enabled: false });
      expect(messages).toContainEqual({ type: "files" });
      expect(messages).toContainEqual({ type: "shortcut", action: "ctrl_alt_del" });
      expect(messages).toContainEqual({ type: "display", id: 0 });
      expect(remoteDesktopViewerUrl()).toBe(url);

      // Missing active display enters select_display until user picks an available monitor.
      const remaining = [{ id: 0, width: 1920, height: 1080, x: 0, y: 0, scale: 1, primary: true }];
      send("layout", { active: 2, displays: remaining });
      expect(remoteDesktopPhase()).toBe("select_display");
      send("layout", { active: 0, displays: remaining });
      expect(remoteDesktopPhase()).toBe("connecting");
      send("frame", { width: 1280, height: 720, codec: "h264" });
      expect(remoteDesktopPhase()).toBe("connected");

      send("reconnecting");
      expect(remoteDesktopReconnecting()).toBe(true);
      expect(remoteDesktopPhase()).toBe("connecting");
      send("frame", { width: 1280, height: 720, codec: "h264" });
      expect(remoteDesktopPhase()).toBe("connected");
      expect(remoteDesktopReconnecting()).toBe(false);

      send("error", { code: "no_first_frame" });
      expect(remoteDesktopPhase()).toBe("error");
      expect(remoteDesktopSessionId()).toBeNull();
      expect(remoteDesktopViewerUrl()).toBeNull();
      expect(calls.filter(name => name === "remote_desktop_local_viewer_close").length).toBe(1);
    } finally {
      setRemoteDesktopResolution("auto");
      setRemoteDesktopFps(0);
      setRemoteDesktopBitrateKbps(0);
      setRemoteDesktopCodec("auto");
      if (remoteDesktopShowStats()) toggleRemoteDesktopStats();
      if (!remoteDesktopClipboardSync()) await toggleRemoteDesktopClipboardSync();
      installRemoteDesktopWebViewBridge(null);
      await closeRemoteDesktop();
    }
  });

  test("streams over host-side RustDesk Web Viewer + Link TCP tunnel on mobile controllers and relays clipboard", async () => {
    const backendCalls: Array<{ command: string; args: Record<string, unknown> }> = [];
    const openedTunnels: Array<{ deviceId: string; port: number }> = [];
    const closedTunnels: number[] = [];
    const viewerCommands: ViewerCommand[] = [];
    let mobileClip = "initial-phone-clip";

    const fakeConn: BackendConnection = {
      kind: "mesh",
      deviceId: "0123456789abcdef0123456789abcdef",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        backendCalls.push({ command, args: args ?? {} });
        if (command === "remote_desktop_open") {
          return {
            sessionId: "rd-mobile-1",
            transportMode: "rustdesk_link",
            hostViewerPort: 48011,
            hostViewerPath: "/#v2." + "e".repeat(64),
            routeTier: "direct_wan",
            codec: "hevc",
            chroma444: false,
            displays: [],
            capabilities: {
              supportsRustdeskLink: true,
              supportsHostViewer: true,
              supportsFileTransfer: true,
              screenLocked: false,
              codecs: ["hevc", "h264", "vp9", "vp8", "av1", "jpeg"],
            },
          } as T;
        }
        if (command === "remote_desktop_control") {
          return { ok: true } as T;
        }
        return { closed: true } as T;
      },
      subscribe() {
        return () => undefined;
      },
    };

    const mobilePort: ControllerPort = {
      ...mobileTestPort(),
      remoteDesktopTunnel: {
        async open(targetDeviceId, remotePort) {
          openedTunnels.push({ deviceId: targetDeviceId, port: remotePort });
          return { tunnelId: 77, localPort: 54321 };
        },
        async close(tunnelId) {
          closedTunnels.push(tunnelId);
        },
      },
    };

    installRemoteDesktopClipboardAdapter({
      readText: async () => mobileClip,
      writeText: async text => {
        mobileClip = text;
      },
    });
    let dockProbes = 0;
    installRemoteDesktopWebViewBridge({
      sendViewerCommand: c => viewerCommands.push(c),
      prepareKeyboardDock: () => { dockProbes++; },
    });
    installBackendConnection(fakeConn);
    installControllerPort(mobilePort);
    try {
      await openRemoteDesktop("0123456789abcdef0123456789abcdef", "Studio Mac");
      expect(openedTunnels).toEqual([{ deviceId: "0123456789abcdef0123456789abcdef", port: 48011 }]);
      expect(remoteDesktopViewerUrl()).toBe(`http://127.0.0.1:54321/#v2.${"e".repeat(64)}`);
      const openCall = backendCalls.find(c => c.command === "remote_desktop_open");
      expect(openCall?.args.request).toMatchObject({ hostViewer: true, config: { transportMode: "rustdesk_link" } });

      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "frame", width: 1920, height: 1080, codec: "hevc" }));
      expect(remoteDesktopPhase()).toBe("connected");
      expect(remoteDesktopHostScreenLocked()).toBe(false);
      // A module can add the viewer's key strip after the initial page load.
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54320", type: "ready" }));
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "ready", viewOnly: true }));
      expect(dockProbes).toBe(0);
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "ready", viewOnly: false }));
      expect(dockProbes).toBe(1);
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "keyboardLauncher", visible: true }));
      expect(dockProbes).toBe(2);
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54320", type: "keyboardDock" }));
      expect(remoteDesktopKeyboardDockAvailable()).toBe(false);
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "keyboardDock" }));
      expect(remoteDesktopKeyboardDockAvailable()).toBe(true);
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "keyboardLauncher", visible: true }));
      expect(dockProbes).toBe(2);

      // Host -> Mobile clipboard relay writes directly to mobile pasteboard.
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54321", type: "clipboard", text: "from-remote-host-中文" }));
      await new Promise(resolve => setTimeout(resolve, 10));
      expect(mobileClip).toBe("from-remote-host-中文");

      setRemoteDesktopTouchMode("mouseRelative");
      openRemoteDesktopKeyboard();
      toggleRemoteDesktopFiles();
      expect(remoteDesktopTouchMode()).toBe("mouseRelative");
      expect(viewerCommands).toContainEqual({ type: "touch", mode: "mouseRelative" });
      expect(viewerCommands).toContainEqual({ type: "keyboard" });
      expect(viewerCommands).toContainEqual({ type: "files" });
      await closeRemoteDesktop();
      expect(closedTunnels).toEqual([77]);
      expect(remoteDesktopKeyboardDockAvailable()).toBe(false);
      expect(backendCalls.some(c => c.command === "remote_desktop_close")).toBe(true);
      setRemoteDesktopTouchMode("pointAndDrag");
    } finally {
      installControllerPort(null);
      installRemoteDesktopClipboardAdapter(null);
      installRemoteDesktopWebViewBridge(null);
    }
  });

  test("phone routes open, control and close to the selected Mac even when the fleet entry changes", async () => {
    const previous = backendConnection();
    const calls: string[] = [];
    const tunnels: string[] = [];
    const entry = (deviceId: string, fleet = true): BackendConnection => ({
      kind: "mesh", deviceId, state: () => "connected", error: () => "", lastSeq: () => 0,
      fleet: () => fleet ? { protocol: 1, cursorState: {}, deviceId } : null,
      ready: async () => ({ version: "2.0.0", platform: "linux", dataDir: null }),
      subscribe: () => () => undefined,
      async invoke(command, args) {
        const routed = command === "fleet_call" ? args?.request as { command: string; target: string } : null;
        const action = routed?.command ?? command;
        if (!action.startsWith("remote_desktop_")) return {};
        calls.push([deviceId, routed?.target ?? "direct", action].join("/"));
        if (action !== "remote_desktop_open") return { ok: true };
        return {
          sessionId: "rd-mac", transportMode: "rustdesk_link", hostViewerPort: 48011,
          hostViewerPath: "/#v2." + "c".repeat(64), displays: [],
          capabilities: { supportsLockAndDisconnect: true },
        };
      },
    });
    installControllerPort({
      ...mobileTestPort(),
      remoteDesktopTunnel: {
        async open(id) { tunnels.push(id); return { tunnelId: 1, localPort: 54322 }; },
        async close() {},
      },
    });
    try {
      installBackendConnection(entry("other"));
      const action = deviceMenuItems(mockNode({ deviceId: "mac" })).find(i => i.id === "device-remote-desktop-mac");
      await action?.onSelect?.();
      expect(calls).toEqual(["other/mac/remote_desktop_open"]);
      expect(tunnels).toEqual(["mac"]);
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54322", type: "frame", width: 1920, height: 1080 }));
      installBackendConnection(entry("replacement"));
      await lockAndDisconnect("rd-mac");
      expect(calls).toContain("replacement/mac/remote_desktop_control");
      expect(calls).toContain("replacement/mac/remote_desktop_close");

      // A stale menu cannot dispatch a direct command to the replacement peer.
      installBackendConnection(entry("replacement", false));
      const before = calls.length;
      await action?.onSelect?.();
      expect(remoteDesktopPhase()).toBe("error");
      expect(calls.length).toBe(before);
      expect(tunnels).toEqual(["mac"]);
    } finally {
      await closeRemoteDesktop();
      installControllerPort(null);
      installBackendConnection(previous);
    }
  });

  test("browser and tunnel-free controllers cannot open or retry either desktop action", async () => {
    const previous = backendConnection();
    const calls: string[] = [];
    const local: BackendConnection = {
      kind: "native", state: () => "connected", error: () => "", lastSeq: () => 0,
      ready: async () => ({ version: "2.0.0", platform: "linux", dataDir: null }),
      subscribe: () => () => undefined,
      async invoke(command) { calls.push(command); return {}; },
    };
    installBackendConnection(local);
    installControllerPort(null);
    const stale = deviceMenuItems(mockNode()).filter(item => item.id.includes("-desktop-"));
    expect(stale.length).toBe(1);
    const noTunnel = { ...mobileTestPort(), remoteDesktopTunnel: undefined };
    try {
      for (const [kind, port] of [
        ["websocket", { ...noTunnel, kind: "web" }],
        ["websocket", null],
        ["mesh", null],
        ["native", noTunnel],
      ] as const) {
        installControllerPort(port);
        installBackendConnection({ ...local, kind });
        for (const isClient of [false, true]) {
          const items = deviceMenuItems(mockNode({ isClient }));
          const remote = items.find(item => item.id === "device-remote-desktop-dev-remote-1");
          expect(remote?.disabled).toBe(true);
          expect(remote?.hint).toBe(tr("remoteDesktop.error.desktopControllerRequired"));
          expect(remote?.onSelect).toBeUndefined();
          expect(items.some(item => item.id === "device-view-desktop-dev-remote-1")).toBe(false);
        }
        for (const item of stale) await item.onSelect?.();
        expect(remoteDesktopOpen()).toBe(false);
        expect(remoteDesktopViewerUrl()).toBeNull();
      }
      expect(calls).toEqual([]);
    } finally {
      installControllerPort(null);
      installBackendConnection(previous);
    }
  });

  test("manages local desktop control settings, password checks, and access errors", async () => {
    let enabled = false;
    const fakeConn: BackendConnection = {
      kind: "native",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        if (command === "remote_desktop_unlock_status") {
          return {
            enabled,
            supported: true,
            helperReady: true,
            setupReason: null,
            username: "tester",
            platform: "macos",
            screenLocked: false,
          } as T;
        }
        if (command === "remote_desktop_set_unlock") {
          const req = (args?.request ?? {}) as { enabled?: boolean; password?: string | null };
          enabled = Boolean(req.enabled && req.password);
          return {
            enabled,
            supported: true,
            helperReady: true,
            setupReason: null,
            username: "tester",
            platform: "macos",
            screenLocked: false,
          } as T;
        }
        return {} as T;
      },
      subscribe() {
        return () => undefined;
      },
    };
    installControllerPort(null);
    installBackendConnection(fakeConn);

    await loadRemoteDesktopUnlockStatus();
    expect(remoteDesktopUnlockStatus()?.enabled).toBe(false);

    const saved = await saveRemoteDesktopUnlock({ enabled: true, password: "local-secret-password" });
    expect(saved.enabled).toBe(true);
    expect(JSON.stringify(saved)).not.toContain("local-secret-password");

    const cleared = await saveRemoteDesktopUnlock({ enabled: false });
    expect(cleared.enabled).toBe(false);

    for (const code of [
      "unlock_status_unavailable",
      "unlock_password_required",
      "unlock_invalid_password",
      "unlock_windows_setup_required",
      "unlock_linux_loginctl_required",
      "unlock_invalid_username",
      "unlock_not_confirmed",
      "unlock_auth_failed",
      "unlock_disabled",
    ]) {
      expect(formatRemoteDesktopError(new Error(code))).not.toContain(code);
    }
    const messages = [
      "remote_desktop_access_disabled", "remote_desktop_locked_view_only",
      "remote_desktop_lock_screen_unreachable", "remote_desktop_screen_in_use",
    ].map(code => formatRemoteDesktopError(new Error(code)));
    expect(new Set(messages).size).toBe(4);
    expect(messages.join()).not.toContain("_");
    expect(formatRemoteDesktopError("unlock_disabled")).toBe(tr("remoteDesktop.error.accessDisabled"));
    const installErr = formatRemoteDesktopError(
      new Error("unlock_windows_install_failed: StartServiceW failed (code 5)"),
    );
    expect(installErr).toContain("StartServiceW failed");
    expect(installErr).not.toContain("unlock_windows_install_failed");
  });

  test("keeps login secrets on the exact native connection that returned a valid status", async () => {
    let calls = 0;
    let rejectPassword = false;
    const local: BackendConnection = {
      kind: "native", state: () => "connected", error: () => "", lastSeq: () => 0,
      subscribe: () => () => undefined,
      ready: async () => ({ version: "2.0.0", platform: "macos", dataDir: "/tmp" }),
      async invoke(command, args) {
        if (command === "remote_desktop_unlock_status") {
          calls++;
          return { enabled: false };
        }
        if (command === "remote_desktop_set_unlock") {
          calls++;
          if (rejectPassword) throw new Error("unlock_invalid_password: " + JSON.stringify(args));
          throw new Error("request failed " + JSON.stringify(args));
        }
        return {};
      },
    };
    const saveError = () => saveRemoteDesktopUnlock({ enabled: true, password: "unlock_test_secret" })
      .then(() => "unexpected success", error => error.message as string);
    installControllerPort(null);
    installBackendConnection(local);
    await loadRemoteDesktopUnlockStatus();
    expect(await saveError()).toBe("unlock_auth_failed");
    rejectPassword = true;
    expect(await saveError()).toBe("unlock_invalid_password");
    expect(calls).toBe(3);

    installBackendConnection({ ...local });
    expect(await saveError()).toBe("unlock_status_unavailable");
    for (const kind of ["websocket", "mesh"] as const) {
      const remote = { ...local, kind };
      installBackendConnection(remote);
      expect(await checkLocalDesktopSetup(remote).catch(e => e.message)).toBe("permission_request_unsupported");
      expect(await invokePermissionGuide(remote, { scope: "remote_desktop", openSettings: true }).catch(e => e.message))
        .toBe("permission_guide_unsupported");
      await loadRemoteDesktopUnlockStatus();
      expect(remoteDesktopUnlockStatus()).toBeNull();
      expect(await saveError()).toBe("unlock_unsupported_platform");
    }
    installBackendConnection(local);
    installControllerPort(mobileTestPort());
    try {
      expect(await checkLocalDesktopSetup(local).catch(e => e.message)).toBe("permission_request_unsupported");
      await loadRemoteDesktopUnlockStatus();
      expect(await saveError()).toBe("unlock_unsupported_platform");
      expect(calls).toBe(3);
    } finally {
      installControllerPort(null);
    }
  });

  test("rejects invalid viewer modes and unversioned paths before opening a mobile tunnel", async () => {
    const invalidResponses = [
      { transportMode: "unknown", hostViewerPath: "/#v2." + "a".repeat(64) },
      { transportMode: "rustdesk_link", hostViewerPath: "/#" + "a".repeat(64) },
    ];
    let attempt = 0;
    const closes: string[] = [];
    let tunnels = 0;
    installControllerPort({
      ...mobileTestPort(),
      remoteDesktopTunnel: {
        async open() { tunnels++; return { tunnelId: 1, localPort: 52001 }; },
        async close() {},
      },
    });
    installBackendConnection({
      kind: "mesh", state: () => "connected", error: () => "", lastSeq: () => 0,
      deviceId: "dev-remote-1",
      ready: async () => ({ version: "2.0.0", platform: "linux", dataDir: "/tmp" }),
      subscribe: () => () => undefined,
      async invoke(command) {
        if (command === "remote_desktop_open") {
          return {
            sessionId: "invalid-viewer", hostViewerPort: 48001, ...invalidResponses[attempt++],
          };
        }
        if (command === "remote_desktop_close") closes.push(command);
        return {};
      },
    });
    try {
      for (let i = 0; i < invalidResponses.length; i++) {
        await openRemoteDesktop("dev-remote-1", "Test host");
        expect(remoteDesktopPhase()).toBe("error");
        expect(remoteDesktopError()).toBe(tr("remoteDesktop.error.invalidSession"));
        expect(remoteDesktopViewerUrl()).toBeNull();
        expect(closes.length).toBe(i + 1);
        expect(tunnels).toBe(0);
      }
    } finally {
      await closeRemoteDesktop();
      installControllerPort(null);
    }
  });

  test("renders full-viewport mobile Remote Desktop overlay with keyboard and files on phone screens", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      width: 390,
      height: 844,
      platform: "ios",
    });
    await app.waitFor("remote-desktop-webview");

    const toolbar = app.layout("id:remote-desktop-toolbar");
    const webview = app.layout("remote-desktop-webview");
    expect(toolbar).not.toBeNull();
    expect(toolbar!.width).toBe(390);
    expect(webview).not.toBeNull();
    expect(webview!.width).toBe(390);
    expect(webview!.height).toBeGreaterThan(700);
    for (const width of [390, 320]) {
      await app.setViewport(width, 844);
      let right = 0;
      for (const key of ["keyboard-button", "files", "display-menu", "controls-menu", "disconnect"]) {
        const control = app.layout("id:remote-desktop-" + key);
        expect(control).not.toBeNull();
        expect(control!.x).toBeGreaterThanOrEqual(right);
        expect(control!.width).toBeGreaterThan(0);
        right = control!.x + control!.width;
        expect(right).toBeLessThanOrEqual(width);
      }
    }
  });

  test("sends complete modifier chords with browser key codes and releases in reverse order", () => {
    const commands: ViewerCommand[] = [];
    sendKeyboardChord(c => commands.push(c), ["MetaLeft", "ShiftLeft"], "KeyZ");
    expect(commands.map(c => c.type === "hardwareKey" && [c.code, c.down, c.metaKey, c.shiftKey])).toEqual([
      ["MetaLeft", true, true, false], ["ShiftLeft", true, true, true],
      ["KeyZ", true, true, true], ["KeyZ", false, true, true],
      ["ShiftLeft", false, true, false], ["MetaLeft", false, false, false],
    ]);
    expect(commands[2]).toMatchObject({ key: "Z" });
  });

  test("switches between the phone IME and computer keyboard without covering the picture", async () => {
    for (const platform of ["ios", "android"] as const) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width: 390, height: 844, platform, host: { params: { dock: true, launcher: true, touchHost: "macos", relayed: true } },
      });
      await app.waitFor("id:remote-desktop-keyboard-button");
      await app.press("id:remote-desktop-keyboard-button");
      await app.setKeyboardHeight(336);
      const dock = app.layout("id:rd-keyboard-dock")!;
      expect(dock.y + dock.height).toBeLessThanOrEqual(844 - 336);
      expect(app.layout("id:rd-keyboard-grid")).toBeNull();
      expect(app.layout("id:remote-desktop-toolbar")).toBeNull();
      await app.press("id:rd-tab-computer");
      await app.setKeyboardHeight(0);
      for (const [width, height] of [[320, 640], [844, 390], [640, 320]]) {
        await app.setViewport(width, height);
        const video = app.layout("remote-desktop-webview")!;
        const panel = app.layout("id:rd-keyboard-dock")!;
        const viewport = app.layout("id:rd-visible-viewport")!;
        expect(viewport.height).toBeGreaterThan(72);
        expect(viewport.y + viewport.height).toBeLessThanOrEqual(panel.y + 1);
        expect(video.height).toBeGreaterThan(viewport.height);
        expect(video.y).toBeLessThan(viewport.y);
        expect(panel.y + panel.height).toBeLessThanOrEqual(height + 1);
        expect(app.layout("id:rd-keycap-Enter")!.width).toBeGreaterThan(35);
        expect(app.layout("id:rd-keycap-KeyQ")!.width).toBeGreaterThan(22);
      }
      const held = () => String(app.accessibility("id:rd-keycap-MetaLeft")?.pressed);
      await app.press("id:rd-keycap-MetaLeft");
      expect(held()).toBe("true");
      await app.press("id:rd-keycap-KeyA");
      expect(held()).toBe("false");
      await app.press("id:rd-keycap-combo");
      await app.press("id:rd-keycap-MetaLeft");
      await app.press("id:rd-keycap-KeyC");
      expect(held()).toBe("true");
      await app.press("id:rd-keyboard-page");
      await app.press("id:rd-keycap-F12");
      await app.press("id:rd-keycap-ArrowLeft");
      await app.drag("id:rd-keyboard-grid", { x: 110 });
      expect(app.layout("id:rd-keycap-KeyA")).not.toBeNull();
      await app.press("id:rd-tab-ime");
      await app.setKeyboardHeight(174);
      expect(app.layout("id:rd-keyboard-grid")).toBeNull();
      await app.setKeyboardHeight(0);
      if (platform === "ios") await app.wait(400);
      expect(app.layout("id:rd-keyboard-dock")).toBeNull();
      const rail = app.layout("id:remote-desktop-toolbar")!;
      expect(rail.x).toBeGreaterThanOrEqual(app.layout("remote-desktop-webview")!.width - 1);
      await app.press("id:remote-desktop-keyboard-button");
      await app.press("id:rd-tab-computer");
      expect(held()).toBe("false");
      await app.press("id:rd-keyboard-close");
      expect(app.layout("id:rd-keyboard-dock")).toBeNull();
      await app.press("id:remote-desktop-keyboard-button");
      await app.setLifecycle("background");
      expect(app.layout("id:rd-keyboard-dock")).toBeNull();
    }
  });

  test("iOS keeps the IME open across the temporary zero keyboard frame on rotation", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      width: 390, height: 844, platform: "ios", host: { params: { dock: true, touchHost: "macos" } },
    });
    await app.waitFor("id:remote-desktop-keyboard-button");
    await app.press("id:remote-desktop-keyboard-button");
    await app.setKeyboardHeight(332);
    for (const [width, height, keyboard] of [[844, 390, 176], [390, 844, 332]]) {
      await app.setKeyboardHeight(0);
      await app.setViewport(width, height);
      await app.setKeyboardHeight(keyboard);
      await app.wait(400);
      const input = app.layout("id:rd-ime-input")!;
      expect(input.width).toBeLessThanOrEqual(1);
      expect(input.height).toBeLessThanOrEqual(1);
      const dock = app.layout("id:rd-keyboard-dock")!;
      const handle = app.layout("id:rd-keyboard-handle")!;
      expect(dock.height).toBeLessThanOrEqual(handle.height + 1);
      expect(handle.width).toBeGreaterThan(width * 0.9);
      expect(dock.y + dock.height).toBeLessThanOrEqual(height - keyboard);
    }
  });

  test("iOS keeps desktop scale and pans the selected row clear of either keyboard", async () => {
    for (const [width, height, keyboard] of [[844, 390, 176], [390, 844, 332]]) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width, height, platform: "ios",
        host: { params: { dock: true, touchHost: "macos", anchor: 0.86 } },
      });
      await app.waitFor("id:remote-desktop-keyboard-button");
      const original = app.layout("remote-desktop-webview")!;
      await app.press("id:remote-desktop-keyboard-button");
      await app.setKeyboardHeight(keyboard);
      await app.waitFor("id:rd-ime-input");
      const check = () => {
        const frame = app.layout("remote-desktop-webview")!;
        const viewport = app.layout("id:rd-visible-viewport")!;
        expect(frame.width).toBe(original.width);
        expect(Math.abs(frame.height - original.height)).toBeLessThanOrEqual(1);
        expect(frame.y).toBeLessThan(original.y);
        expect(frame.y + frame.height * 0.86).toBeGreaterThanOrEqual(viewport.y);
        expect(frame.y + frame.height * 0.86).toBeLessThan(app.layout("id:rd-keyboard-dock")!.y);
      };
      check();
      await app.compose("id:rd-ime-input", "ni");
      await app.compose("id:rd-ime-input", "");
      await app.type("id:rd-ime-input", "你好aa");
      await app.wait(50);
      expect(app.value("id:rd-ime-input")).toBe("\u200b");
      await app.press("id:rd-tab-computer");
      await app.setKeyboardHeight(0);
      check();
      const before = app.layout("remote-desktop-webview")!.y;
      await app.drag("id:rd-keyboard-handle", { y: 60 });
      expect(app.layout("remote-desktop-webview")!.y).toBeGreaterThan(before);
      await app.press("id:rd-keyboard-close");
      expect(app.layout("remote-desktop-webview")).toEqual(original);
    }
  });

  test("provides desktop shortcuts on the landscape rail without overlapping the picture", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      width: 844, height: 390, platform: "ios", safeArea: { top: 0, left: 47, right: 47, bottom: 21 },
      host: { params: { dock: true, touchHost: "macos", canLock: true } },
    });
    await app.waitFor("id:rd-all-windows");
    const picture = app.layout("remote-desktop-webview")!;
    let top = 0;
    for (const id of ["remote-desktop-keyboard-button", "rd-show-desktop", "rd-all-windows",
      "remote-desktop-display-menu", "remote-desktop-controls-menu", "remote-desktop-disconnect"]) {
      const box = app.layout("id:" + id)!;
      expect(box.x).toBeGreaterThanOrEqual(picture.x + picture.width - 1);
      expect(box.x + box.width).toBeLessThanOrEqual(844 - 47);
      expect(box.y).toBeGreaterThanOrEqual(top);
      top = box.y + box.height;
    }
    expect(top).toBeLessThanOrEqual(390);
    await app.press("id:remote-desktop-keyboard-button");
    await app.press("id:rd-tab-computer");
    expect(app.layout("id:rd-keycap-KeyQ")!.x).toBeGreaterThanOrEqual(47);
    expect(app.layout("id:rd-keycap-Enter")!.y + app.layout("id:rd-keycap-Enter")!.height).toBeLessThan(390 - 21);
  });

  test("suspends phone clipboard reads while inactive and resumes in the foreground", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      platform: "android", width: 360, height: 800, host: { params: { watchClipboard: true } }, clock: {},
    });
    await app.waitFor("text:Primed");
    for (const state of ["inactive", "background"] as const) {
      await app.setLifecycle(state);
      await app.wait(1500);
      expect(app.texts()).toContain("Primed");
    }
    await app.setLifecycle("active");
    await app.wait(1500);
    expect(app.texts()).toContain("Resumed polling");
  });

  test("keeps the relay notice inside the phone viewport above the stream", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      width: 320, height: 700, platform: "android", host: { params: { relayed: true } },
    });
    await app.waitFor("id:remote-desktop-relay-notice");
    for (const width of [320, 240, 700]) {
      await app.setViewport(width, width === 700 ? 320 : 700);
      const notice = app.layout("id:remote-desktop-relay-notice")!;
      const video = app.layout("remote-desktop-webview")!;
      expect(notice.x).toBeGreaterThan(0);
      expect(notice.x + notice.width).toBeLessThan(width);
      expect(notice.y + notice.height).toBeLessThanOrEqual(video.y);
    }
  });

  test("requires a supported control session and explicit confirmation to lock the host", async () => {
    for (const lockBusy of [true, false]) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width: 390, height: 844, platform: "android", host: { params: { canLock: true, lockBusy } },
      });
      await app.waitFor("id:remote-desktop-controls-menu");
      const show = async () => {
        await app.press("id:remote-desktop-controls-menu");
        await app.waitFor("id:rd-lock-and-disconnect");
        await app.press("id:rd-lock-and-disconnect");
        await app.waitFor("id:rd-lock-confirm");
      };
      await show();
      await app.press("id:rd-lock-cancel");
      await app.waitFor("text:Lock requests 0");
      await show();
      await app.press("id:rd-lock-confirm");
      await app.waitFor("text:Lock requests 1");
      await app.waitUntil(() => app.layout("id:rd-lock-confirm") === null);
      if (!lockBusy) await app.waitUntil(() => app.layout("remote-desktop-webview") === null);
      expect(Boolean(app.layout("remote-desktop-webview"))).toBe(lockBusy);
    }
    for (const config of [{ canLock: true, viewOnly: true }, { canLock: false, viewOnly: false }]) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width: 390, height: 844, platform: "android", host: { params: config },
      });
      await app.waitFor("id:remote-desktop-controls-menu");
      await app.press("id:remote-desktop-controls-menu");
      await app.waitFor("id:rd-view-only");
      expect(app.layout("id:rd-lock-and-disconnect")).toBeNull();
    }
  });

  test("enables tablet gestures only for a Windows host with native touch control", async () => {
    for (const [params, enabled] of [
      [{ touchHost: "windows", nativeTouch: true }, true],
      [{ touchHost: "windows", nativeTouch: true, viewOnly: true }, false],
      [{ touchHost: "windows" }, false],
      [{ touchHost: "linux", nativeTouch: true }, false],
    ] as const) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width: 390, height: 844, platform: "android", host: { params },
      });
      await app.waitFor("id:remote-desktop-controls-menu");
      await app.press("id:remote-desktop-controls-menu");
      await app.waitFor("id:rd-view-only");
      expect(Boolean(app.layout("id:rd-touch-tablet"))).toBe(enabled);
      if (enabled) {
        await app.press("id:rd-touch-tablet");
        await app.waitUntil(() => app.layout("id:rd-touch-tablet") === null);
      }
    }
  });

  test("keeps one keyboard entry and hides control actions on a locked view-only desktop", async () => {
    for (const viewOnly of [false, true]) {
      const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
        width: 390, height: 844, platform: "android",
        host: { params: { launcher: true, viewOnly, dock: viewOnly } },
      });
      await app.waitFor("id:remote-desktop-controls-menu");
      expect(app.layout("id:remote-desktop-keyboard-button")).toBeNull();
      expect(app.layout("id:remote-desktop-unlock-button")).toBeNull();
      expect(Boolean(app.layout("id:remote-desktop-files"))).toBe(!viewOnly);
      expect(app.layout("id:remote-desktop-disconnect")).not.toBeNull();
      expect(Boolean(app.layout("id:remote-desktop-view-only"))).toBe(viewOnly);
    }
  });

  test("shows the access mode and route on narrow phones without exposing remote input in view-only mode", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      width: 320, height: 700, platform: "android", host: { params: { viewOnly: true, relayed: true } },
    });
    await app.waitFor("id:remote-desktop-view-only");
    const badge = app.layout("id:remote-desktop-view-only")!;
    expect(badge.width).toBeGreaterThan(0);
    expect(badge.x + badge.width).toBeLessThanOrEqual(app.layout("id:remote-desktop-display-menu")!.x);
    await app.press("id:remote-desktop-controls-menu");
    await app.waitFor("id:rd-view-only");
    expect(app.texts().some(s => /Server Relay · View only|服务器中转 · 仅查看画面|伺服器中轉 · 僅檢視畫面/i.test(s))).toBe(true);
    expect(app.layout("id:rd-reconnect")).not.toBeNull();
    expect(app.layout("id:rd-show-stats")).not.toBeNull();
    for (const id of ["rd-clipboard-sync", "rd-files-drawer", "rd-key-paste"]) expect(app.layout("id:" + id)).toBeNull();
  });

  test("keeps Android landscape video at full scale while the viewer pans clear of the keyboard", async () => {
    const app = await open("./fixtures/remoteDesktopMobileApp.tsx", {
      width: 770,
      height: 412,
      platform: "android",
    });
    await app.waitFor("remote-desktop-webview");
    const initial = app.layout("remote-desktop-webview")!;
    await app.setKeyboardHeight(237);
    const raised = app.layout("remote-desktop-webview")!;
    expect(raised.height).toBe(initial.height);
    expect(raised.width).toBe(initial.width);
    await app.setKeyboardHeight(0);
    expect(app.layout("remote-desktop-webview")!.height).toBe(initial.height);
  });

  test("turns remote desktop on with the password once, then walks through the missing permissions", async () => {
    const app = await open("./fixtures/remoteUnlockSettingsApp.tsx", { width: 960, height: 900, platform: "macos" });
    await app.waitFor("remote-control-allowed");
    await app.waitFor("remote-unlock-allowed");
    const allowControl = app.layout("text:Allow other devices to control this device")!;
    const allowDesktop = app.layout("text:Allow remote desktop control")!;
    expect(allowDesktop.y).toBeGreaterThan(allowControl.y);
    expect(Math.abs(allowDesktop.x - allowControl.x)).toBeLessThanOrEqual(1);
    // Permissions matter only once this device may be controlled.
    expect(app.layout("id:remote-permissions-grant")).toBeNull();

    await app.press("remote-unlock-allowed");
    await app.waitFor("remote-unlock-password-modal");
    await app.waitFor("text:The password only confirms that it is you. It is not saved or uploaded.");
    await app.type("remote-unlock-password-input", "wrong");
    await app.press("remote-unlock-submit");
    await app.waitFor("text:" + tr("remoteDesktop.error.unlockInvalidPassword"));
    expect(app.layout("id:permission-guide")).toBeNull();
    await app.type("remote-unlock-password-input", "my-password");
    await app.press("remote-unlock-submit");

    await app.waitFor("id:permission-guide");
    expect(app.layout("remote-unlock-password-modal")).toBeNull();
    await app.waitFor("text:System Settings is open at Accessibility");
    await app.waitFor("text:System permissions are missing: Accessibility, Screen recording. Your other devices need them to control this one.");
    await app.press("id:permission-guide-drag");
    // The next list opens as soon as the first permission is there.
    await app.waitFor("text:System Settings is open at Screen recording");
    await app.waitFor("text:System permissions are missing: Screen recording. Your other devices need them to control this one.");
    await app.press("id:permission-guide-drag");
    await app.waitFor("text:Remote desktop control is on.");
    await app.waitUntil(() => app.layout("id:permission-guide") === null);
    expect(app.layout("id:remote-permissions-grant")).toBeNull();
  });

  test("offers the missing permissions again after the guide was closed, and closes it with the switch", async () => {
    const app = await open("./fixtures/remoteUnlockSettingsApp.tsx", { width: 960, height: 900, platform: "macos" });
    await app.waitFor("remote-unlock-allowed");
    await app.press("remote-unlock-allowed");
    await app.waitFor("remote-unlock-password-modal");
    await app.type("remote-unlock-password-input", "my-password");
    await app.press("remote-unlock-submit");
    await app.waitFor("id:permission-guide");
    await app.press("permission-guide-close");
    await app.waitUntil(() => app.layout("id:permission-guide") === null);
    await app.press("id:remote-permissions-grant");
    await app.waitFor("id:permission-guide");
    await app.press("remote-unlock-allowed");
    await app.waitUntil(() => app.layout("id:permission-guide") === null);
    expect(app.layout("id:remote-permissions-grant")).toBeNull();
  });

  test("says that Linux asks at each connection and retries an unreadable status", async () => {
    const app = await open("./fixtures/remoteUnlockSettingsApp.tsx", { width: 960, height: 760, platform: "linux" });
    await app.waitFor("text:Unable to check remote desktop control on this device. Refresh to try again.");
    expect(app.layout("remote-unlock-allowed")).toBeNull();
    await app.press("id:remote-unlock-refresh");
    await app.waitFor("remote-unlock-allowed");
    await app.waitFor("text:" + tr("devices.screenAccessPortal"));
    expect(app.layout("id:remote-unlock-install-service")).toBeNull();
    expect(app.layout("id:remote-permissions-grant")).toBeNull();
  });

  test("sets up and updates the Windows service and never asks for a password", async () => {
    const app = await open("./fixtures/remoteUnlockSettingsApp.tsx", { width: 960, height: 760, platform: "windows" });
    await app.waitFor("text:Set up service");
    await app.press("id:remote-unlock-install-service");
    await app.waitFor("text:Update service");
    await app.press("id:remote-unlock-install-service");
    await app.waitUntil(() => app.layout("id:remote-unlock-install-service") === null);
    await app.press("remote-unlock-allowed");
    await app.waitFor("text:Remote desktop control is off.");
    await app.press("remote-unlock-allowed");
    await app.waitFor("text:Remote desktop control is on.");
    expect(app.layout("remote-unlock-password-modal")).toBeNull();
  });

  test("awaits prior close teardown before reopening so host Link ports never collide", async () => {
    const timeline: string[] = [];
    const closeGate: { release: (() => void) | null } = { release: null };
    const fakeConn: BackendConnection = {
      kind: "native",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string): Promise<T> {
        timeline.push(`start:${command}`);
        if (command === "remote_desktop_local_viewer_open") {
          timeline.push(`end:${command}`);
          return {
            viewerId: "rdv-seq",
            sessionId: "rd-seq",
            viewerUrl: "http://127.0.0.1:49999/#v2." + "f".repeat(64),
            transportMode: "rustdesk_link",
            routeTier: "direct_lan",
            codec: "hevc",
            chroma444: false,
            displays: [],
          } as T;
        }
        if (command === "remote_desktop_local_viewer_close") {
          await new Promise<void>(resolve => {
            closeGate.release = resolve;
          });
          timeline.push(`end:${command}`);
          return { closed: true } as T;
        }
        return {} as T;
      },
      subscribe() {
        return () => undefined;
      },
    };
    installControllerPort(null);
    installBackendConnection(fakeConn);

    await openRemoteDesktop("dev-remote-1", "HP-PC");
    const closePromise = closeRemoteDesktop();
    const reopenPromise = openRemoteDesktop("dev-remote-1", "HP-PC");
    await Promise.resolve();
    expect(timeline.filter(e => e === "start:remote_desktop_local_viewer_open").length).toBe(1);

    closeGate.release?.();
    await closePromise;
    await reopenPromise;
    expect(timeline).toEqual([
      "start:remote_desktop_local_viewer_open",
      "end:remote_desktop_local_viewer_open",
      "start:remote_desktop_local_viewer_close",
      "end:remote_desktop_local_viewer_close",
      "start:remote_desktop_local_viewer_open",
      "end:remote_desktop_local_viewer_open",
    ]);

    const finalClose = closeRemoteDesktop();
    closeGate.release?.();
    await finalClose;
  });

  test("tracks remoteDesktopWindowFocused on focusChange and clears on close", async () => {
    let fireFocus: ((focused: boolean) => void) | undefined;
    let fireClose: (() => void) | undefined;
    const prevConn = backendConnection();
    installControllerPort(null);
    installBackendConnection({
      kind: "native",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string): Promise<T> {
        if (command === "remote_desktop_local_viewer_open") {
          return {
            viewerId: "rdv-focus",
            sessionId: "rd-focus",
            viewerUrl: "http://127.0.0.1:49997/#v2." + "c".repeat(64),
            transportMode: "rustdesk_link",
            routeTier: "direct_lan",
            codec: "hevc",
            chroma444: false,
            displays: [],
          } as T;
        }
        return { closed: true } as T;
      },
      subscribe() {
        return () => undefined;
      },
    });
    const prevDriver = installRemoteDesktopWindowDriver({
      open(_render, _options, events) {
        fireFocus = events.onFocusChange;
        fireClose = events.onClose;
        return {
          focus() {},
          show() {},
          close() {
            fireClose?.();
          },
          setTitle() {},
          titleBarLeft: () => 0,
          titleBarRight: () => 0,
          isFullscreen: () => false,
          toggleFullscreen() {},
        };
      },
    });
    const stop = startRemoteDesktopWindow({ force: true });
    try {
      expect(remoteDesktopWindowFocused()).toBe(false);
      await openRemoteDesktop("dev-remote-1", "HP-PC");
      fireFocus?.(true);
      expect(remoteDesktopWindowFocused()).toBe(true);
      fireFocus?.(false);
      expect(remoteDesktopWindowFocused()).toBe(false);
      fireFocus?.(true);
      expect(remoteDesktopWindowFocused()).toBe(true);
      fireClose?.();
      expect(remoteDesktopWindowFocused()).toBe(false);
    } finally {
      await closeRemoteDesktop();
      stop();
      installRemoteDesktopWindowDriver(prevDriver);
      installBackendConnection(prevConn);
    }
  });

  test("launches native RustDesk desktop window without opening an NSH WebView window and clears on viewer-closed", async () => {
    const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
    const sink: {
      emit: ((events: Array<{ seq: number; origin?: string; event: string; payload: unknown }>) => void) | null;
    } = { emit: null };
    let openSeqNum = 0;
    let webViewWindowOpens = 0;
    const prevConn = backendConnection();

    installControllerPort(null);
    installBackendConnection({
      kind: "native",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        calls.push({ command, args: args ?? {} });
        if (command === "remote_desktop_local_viewer_open") {
          openSeqNum += 1;
          return {
            viewerId: `rdv-native-${openSeqNum}`,
            sessionId: `rd-native-${openSeqNum}`,
            viewerUrl: "",
            nativeWindow: true,
            transportMode: "rustdesk_link",
            routeTier: "direct_lan",
            codec: "hevc",
            chroma444: false,
            displays: [],
          } as T;
        }
        return { closed: true } as T;
      },
      subscribe(handler) {
        sink.emit = handler as typeof sink.emit;
        return () => {
          sink.emit = null;
        };
      },
    });
    const prevDriver = installRemoteDesktopWindowDriver({
      open() {
        webViewWindowOpens += 1;
        return {
          focus() {},
          show() {},
          close() {},
          setTitle() {},
          titleBarLeft: () => 0,
          titleBarRight: () => 0,
          isFullscreen: () => false,
          toggleFullscreen() {},
        };
      },
    });
    const stop = startRemoteDesktopWindow({ force: true });
    try {
      await openRemoteDesktop("dev-remote-1", "HP-PC");
      expect(webViewWindowOpens).toBe(0);
      expect(remoteDesktopOpen()).toBe(false);
      expect(remoteDesktopViewerUrl()).toBeNull();
      const openReq = (calls.find(c => c.command === "remote_desktop_local_viewer_open")?.args?.request ?? {}) as {
        theme?: string;
        locale?: string;
        windowTitle?: string;
      };
      expect(["dark", "light"]).toContain(openReq.theme);
      expect(typeof openReq.locale === "string" && openReq.locale.length > 0).toBe(true);
      expect(openReq.windowTitle).toContain("HP-PC");
      expect(remoteDesktopNativeSession()).toEqual({
        viewerId: "rdv-native-1",
        sessionId: "rd-native-1",
        deviceId: "dev-remote-1",
        deviceName: "HP-PC",
      });

      // Closing the native RustDesk OS window notifies OpenBitFun via remote-desktop://viewer-closed.
      sink.emit?.([
        {
          seq: 1,
          event: "remote-desktop://viewer-closed",
          payload: { viewerId: "rdv-native-1", sessionId: "rd-native-1" },
        },
      ]);
      expect(remoteDesktopNativeSession()).toBeNull();

      // Reopening and explicitly closing invokes remote_desktop_local_viewer_close.
      await openRemoteDesktop("dev-remote-1", "HP-PC");
      expect(webViewWindowOpens).toBe(0);
      expect(remoteDesktopNativeSession()?.viewerId).toBe("rdv-native-2");
      await closeRemoteDesktop();
      expect(remoteDesktopNativeSession()).toBeNull();
      expect(calls.some(c => c.command === "remote_desktop_local_viewer_close")).toBe(true);
    } finally {
      await closeRemoteDesktop();
      stop();
      installRemoteDesktopWindowDriver(prevDriver);
      installBackendConnection(prevConn);
    }
  });

  test("copies a file or folder in Device A file manager and pastes directly into Device B over Fleet", async () => {
    const calls: Array<{ command: string; args: Record<string, unknown> | undefined }> = [];
    const fakeConn: BackendConnection = {
      kind: "websocket",
      state: () => "connected",
      error: () => "",
      lastSeq: () => 0,
      fleet: () => ({
        protocol: 1,
        cursorState: {},
        deviceId: "entry-0",
      }),
      async ready() {
        return { version: "2.0.0", platform: "macos", dataDir: "/tmp" };
      },
      async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
        calls.push({ command, args });
        if (command === "fleet_call") {
          const inner = args?.request as { command?: string; target?: string; args?: { request?: Record<string, unknown> } };
          if (inner?.command === "paste_files") {
            return { successCount: 1, failedFiles: [], directoryCount: 1 } as T;
          }
          if (inner?.command === "explorer_get_children") {
            return [] as T;
          }
        }
        return { successCount: 1, failedFiles: [], directoryCount: 0 } as T;
      },
      subscribe() {
        return () => undefined;
      },
    };

    const prevNavigator = fleetNavigator();
    const prevWorkspaces = workspaces();
    const prevDevice = deviceContext();
    const prevWorkspaceId = activeWorkspaceId();
    installBackendConnection(fakeConn);
    workspaceFileClipboard.set(null);

    try {
      const noActions = {
        newSession: { allowed: true },
        openWorkspace: { allowed: true },
        createWorkspace: { allowed: true },
        terminal: { allowed: true },
        rename: { allowed: true },
        remove: { allowed: false },
      };
      fleetNavigator.set({
        revision: 1,
        full: true,
        removedDeviceIds: [],
        devices: [
          {
            deviceId: "device-a",
            name: "Mac Studio",
            state: "online",
            isClientDevice: false,
            hostKind: "desktop",
            asOfMs: Date.now(),
            fleetProtocol: 1,
            actions: noActions,
            sessionsTruncated: false,
            workspaces: [
              {
                workspaceId: "ws-a",
                deviceId: "device-a",
                name: "ProjA",
                rootPath: "/Users/bob/ProjA",
                kind: "normal",
                isHostCurrent: true,
                sessionTotal: 0,
                hasMore: false,
                sessions: [],
              },
            ],
            hostCapabilities: ["workspace_clipboard_paste_v1"],
            version: "2.0.0",
          },
          {
            deviceId: "device-b",
            name: "HP-PC",
            state: "online",
            isClientDevice: false,
            hostKind: "desktop",
            asOfMs: Date.now(),
            fleetProtocol: 1,
            actions: noActions,
            sessionsTruncated: false,
            workspaces: [
              {
                workspaceId: "ws-b",
                deviceId: "device-b",
                name: "ProjB",
                rootPath: "C:\\Users\\bob\\ProjB",
                kind: "normal",
                isHostCurrent: true,
                sessionTotal: 0,
                hasMore: false,
                sessions: [],
              },
            ],
            hostCapabilities: ["workspace_clipboard_paste_v1"],
            version: "2.0.0",
          },
        ],
        totals: { running: 0, waiting: 0, unread: 0 },
      });
      workspaces.set([
        { id: "ws-a", name: "ProjA", rootPath: "/Users/bob/ProjA", workspaceKind: "normal", deviceId: "device-a" },
        { id: "ws-b", name: "ProjB", rootPath: "C:\\Users\\bob\\ProjB", workspaceKind: "normal", deviceId: "device-b" },
      ]);

      await selectWorkspace("ws-a", { deviceId: "device-a", loadSessions: false });
      expect(canPasteFiles()).toBe(false);
      copyWorkspacePath("/Users/bob/ProjA/docs");
      expect(canPasteFiles()).toBe(true);
      expect(workspaceFileClipboard()?.sourceDeviceId).toBe("device-a");
      expect(workspaceFileClipboard()?.sourceWorkspaceId).toBe("ws-a");
      expect(workspaceFileClipboard()?.paths).toEqual(["/Users/bob/ProjA/docs"]);

      await selectWorkspace("ws-b", { deviceId: "device-b", loadSessions: false });
      expect(canPasteFiles()).toBe(true);

      await pasteFromClipboard("C:\\Users\\bob\\ProjB");
      const pasteCall = calls.find(c => {
        if (c.command !== "fleet_call") return false;
        const req = c.args?.request as { command?: string } | undefined;
        return req?.command === "paste_files";
      });
      expect(pasteCall).toBeDefined();
      const fleetReq = pasteCall!.args!.request as {
        target: string;
        command: string;
        args: { request: Record<string, unknown> };
      };
      expect(fleetReq.target).toBe("device-b");
      expect(fleetReq.args.request.workspaceId).toBe("ws-b");
      expect(fleetReq.args.request.targetDirectory).toBe("C:\\Users\\bob\\ProjB");
      expect(fleetReq.args.request.sourcePaths).toEqual(["/Users/bob/ProjA/docs"]);
      expect(fleetReq.args.request.sourceDeviceId).toBe("device-a");
      expect(fleetReq.args.request.sourceWorkspaceId).toBe("ws-a");
    } finally {
      workspaceFileClipboard.set(null);
      fleetNavigator.set(prevNavigator);
      workspaces.set(prevWorkspaces);
      if (prevWorkspaceId) {
        await selectWorkspace(prevWorkspaceId, { deviceId: prevDevice, loadSessions: false });
      }
    }
  });
});
