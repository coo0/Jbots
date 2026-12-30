// Headless harness verifying the local "Allow remote desktop control" row & password modal
// directly beneath "Allow other devices to control this device" in AccountDevicesPage.
import { mount, platform, Scroll, signal, View } from "nsh";
import type { BackendConnection } from "../../src/backendConnection";
import { installBackendConnection } from "../../src/bridge";
import { installControllerPort } from "../../src/controller/controllerPort";
import { installFileDragHost } from "../../src/fileDragHost";
import { installPermissionGuideWindowHost } from "../../src/permissionGuideStore";
import { PermissionGuideContent } from "../../src/permissionGuideWindow";
import { AccountDevicesPage } from "../../src/scenes/AccountDevicesPage";
import { compactLayout, layout, palette } from "../../src/theme";
import { ToastHost } from "../../src/ui/overlays";

// macOS starts with the switch off. Windows models a switch that was on before
// its service was installed, Linux one that is on and works.
let unlockEnabled = platform.os !== "macos";
// Windows also reports an older service once after the first setup.
let updates = platform.os === "windows" ? 2 : 0;
let installed = platform.os !== "windows";
let failRefresh = platform.os === "linux";
const granted = { accessibility: false, screen_recording: false };
const opened: string[] = [];

function guideStatus() {
  const steps = (["accessibility", "screen_recording"] as const).map(list => ({
    list, filePath: "/Applications/OpenBitFun.app", fileName: "OpenBitFun.app", granted: granted[list],
  }));
  const current = steps.findIndex(step => !step.granted);
  return { steps, current: current < 0 ? null : current, settingsWindow: { x: 100, y: 80, width: 720, height: 600 } };
}

function unlockStatus() {
  return {
    enabled: unlockEnabled,
    supported: true,
    helperReady: installed,
    updateAvailable: installed && updates > 0,
    setupReason: installed ? null : "unlock_windows_setup_required",
    username: "alice",
    platform: platform.os,
    screenLocked: false,
  };
}

const fakeConn: BackendConnection = {
  kind: "native",
  state: () => "connected",
  error: () => "",
  lastSeq: () => 0,
  async ready() {
    return { version: "2.0.0", platform: platform.os, dataDir: "/tmp" };
  },
  async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    if (command === "remote_connect_status") {
      return {
        connections: [],
        relay_connected: false,
        relay_url: null,
        active_method: null,
        clients: [],
        bot_connected: false,
        bot_verbose_mode: false,
        remote_control_allowed: true,
      } as T;
    }
    if (command === "remote_connect_get_methods") {
      return [] as T;
    }
    if (command === "remote_connect_get_form_state") {
      return {} as T;
    }
    if (command === "remote_desktop_local_setup") {
      if ((args?.request as { action: string }).action !== "check") throw new Error("must not prompt");
      return (platform.os === "linux" ? "portal_consent" : "ready") as T;
    }
    if (command === "permission_guide") {
      const status = guideStatus();
      if ((args?.request as { openSettings: boolean }).openSettings && status.current !== null) {
        opened.push(status.steps[status.current].list);
      }
      return status as T;
    }
    if (command === "remote_desktop_unlock_status") {
      if (failRefresh) {
        failRefresh = false;
        throw new Error("temporarily unavailable");
      }
      return unlockStatus() as T;
    }
    if (command === "remote_desktop_set_unlock") {
      const req = (args?.request ?? {}) as { enabled?: boolean; password?: string | null };
      if (req.enabled && !unlockEnabled && platform.os !== "windows" && req.password !== "my-password") {
        throw new Error(req.password ? "unlock_invalid_password" : "unlock_password_required");
      }
      if (req.enabled && platform.os === "windows") {
        if (req.password) throw new Error("unexpected password");
        updates = Math.max(0, updates - 1);
        installed = true;
      }
      unlockEnabled = req.enabled === true;
      return unlockStatus() as T;
    }
    return {} as T;
  },
  subscribe() {
    return () => undefined;
  },
};

installControllerPort(null);
installBackendConnection(fakeConn);

// The guide's window shows beside the page here; "dropping" the file grants it.
const guideWindow = signal(false);
if (platform.os === "macos") {
  installPermissionGuideWindowHost({ show: () => guideWindow.set(true), close: () => guideWindow.set(false) });
  installFileDragHost({
    FileDrag: props => (
      <View
        testID={props.testID}
        accessibilityLabel={`opened:${opened.join(",")}`}
        style={props.style}
        onPress={() => {
          const list = opened[opened.length - 1] as keyof typeof granted;
          granted[list] = true;
          props.onDragEnd?.({ accepted: true });
        }}
      />
    ),
  });
}

function RemoteUnlockSettingsHarness() {
  return (
    <View
      onLayout={e => compactLayout.set(e.bounds.size.width <= layout.phoneMaxWidth)}
      style={{ flex: 1, backgroundColor: palette().canvas }}
    >
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: 24 }}>
          <AccountDevicesPage />
        </View>
      </Scroll>
      <If when={guideWindow()}>
        <View style={{ width: 320 }}><PermissionGuideContent /></View>
      </If>
      <ToastHost />
    </View>
  );
}

mount(RemoteUnlockSettingsHarness);
