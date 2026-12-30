// Headless harness verifying mobile Remote Desktop full-viewport overlay on phone screens
// (shared across iOS, Android, and HarmonyOS).
import { host, lifecycle, mount, signal, Text, View } from "nsh";
import type { BackendConnection } from "../../src/backendConnection";
import { installBackendConnection } from "../../src/bridge";
import { installControllerPort, type ControllerPort } from "../../src/controller/controllerPort";
import { installRemoteDesktopClipboardAdapter, openRemoteDesktop, receiveRemoteDesktopViewerEvent } from "../../src/remoteDesktopStore";
import { compactLayout, layout } from "../../src/theme";
import { RemoteDesktopOverlay } from "../../src/ui/RemoteDesktopOverlay";

const viewOnly = host.params.viewOnly === true;
const watchClipboard = host.params.watchClipboard === true;
const backgroundClipboardRead = signal(false);
const reads = signal(0);
const lockCalls = signal(0);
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
    if (command === "remote_desktop_open") {
      const config = (args?.request as { config: { viewOnly: boolean } }).config;
      if (host.params.controlError && !config.viewOnly) throw new Error(String(host.params.controlError));
      return {
        sessionId: "rd-mobile-harness",
        transportMode: "rustdesk_link",
        hostViewerPort: 48011,
        hostViewerPath: "/#v2." + "a".repeat(64),
        routeTier: host.params.relayed === true ? "relayed_server" : "direct_lan",
        codec: "hevc",
        chroma444: false,
        displays: [],
        capabilities: {
          supportsRustdeskLink: true,
          supportsHostViewer: true,
          supportsFileTransfer: true,
          supportsLockAndDisconnect: host.params.canLock === true,
          screenLocked: host.params.canLock !== true,
          codecs: ["hevc", "h264", "vp9", "vp8", "av1", "jpeg"],
        },
      } as T;
    }
    if (command === "remote_desktop_control") {
      const request = args?.request as { sessionId: string; control: { action: string } };
      if (request.control.action === "lock_and_disconnect" && request.sessionId === "rd-mobile-harness") {
        lockCalls.update(n => n + 1);
        if (host.params.lockBusy === true) throw new Error("lock_session_busy");
      }
      return { ok: true } as T;
    }
    return { ok: true, closed: true } as T;
  },
  subscribe() {
    return () => undefined;
  },
};

const mobilePort: ControllerPort = {
  kind: "native",
  remoteDesktopTunnel: {
    async open() {
      return { tunnelId: 12, localPort: 54001 };
    },
    async close() {},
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

installBackendConnection(fakeConn);
installControllerPort(mobilePort);
installRemoteDesktopClipboardAdapter({
  readText: async () => {
    if (watchClipboard) {
      if (lifecycle() !== "active") backgroundClipboardRead.set(true);
      reads.set(reads() + 1);
    }
    return "";
  },
  writeText: async () => undefined,
});

function RemoteDesktopMobileHarness() {
  void openRemoteDesktop("0123456789abcdef0123456789abcdef", "Studio Mac", { viewOnly }).then(() => {
    // Headless NSH has no media decoder. Deliver the viewer's first-frame event.
    if (host.params.dock === true) {
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54001", type: "keyboardDock" }));
    }
    if (typeof host.params.anchor === "number") {
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54001", type: "keyboardAnchor", y: host.params.anchor }));
    }
    if (host.params.launcher === true) {
      receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54001", type: "keyboardLauncher", visible: true }));
    }
    if (host.params.touchHost) receiveRemoteDesktopViewerEvent(JSON.stringify({
      port: "54001", type: "ready", platform: host.params.touchHost, viewOnly, nativeTouch: host.params.nativeTouch,
    }));
    receiveRemoteDesktopViewerEvent(JSON.stringify({ port: "54001", type: "frame", width: 1920, height: 1080 }));
  });
  return (
    <View
      onLayout={e => compactLayout.set(e.bounds.size.width <= layout.phoneMaxWidth)}
      style={{ flex: 1, minWidth: 0, minHeight: 0, position: "relative" }}
    >
      <RemoteDesktopOverlay />
      {host.params.canLock === true ? <Text style={{ position: "absolute", left: 0, top: 0 }}>
        {"Lock requests " + lockCalls()}
      </Text> : null}
      {watchClipboard ? <Text style={{ position: "absolute", left: 0, top: 0 }}>
        {backgroundClipboardRead() ? "Background read" : reads() > 1 ? "Resumed polling" : reads() ? "Primed" : "Waiting"}
      </Text> : null}
    </View>
  );
}

mount(RemoteDesktopMobileHarness);
