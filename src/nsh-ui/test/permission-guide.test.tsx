// The macOS permission guide: following the grants, and where its window goes.

import type { WindowOptions } from "nsh/desktop";
import { expect, test } from "nsh/test";
import type { BackendConnection } from "../src/backendConnection";
import { backendConnection, installBackendConnection } from "../src/bridge";
import { computerPermissionGuideScope, computerUseStatus, guideComputerPermission } from "../src/computerUseStore";
import { installControllerPort } from "../src/controller/controllerPort";
import { installFileDragHost } from "../src/fileDragHost";
import {
  closePermissionGuide,
  installPermissionGuideWindowHost,
  permissionGuide,
  permissionGuideAvailable,
  permissionGuideError,
  recheckPermissions,
  startPermissionGuide,
  type PermissionGuideStatus,
} from "../src/permissionGuideStore";
import { deviceContext, selectWorkspace, workspaces } from "../src/state";
import {
  installPermissionGuideWindowDriver,
  PERMISSION_GUIDE_WINDOW_ID,
  permissionGuidePosition,
  startPermissionGuideWindow,
} from "../src/permissionGuideWindow";

const WINDOW = { x: 200, y: 100, width: 720, height: 600 };
const SCREEN = { x: 0, y: 30, width: 1512, height: 900 };
const SIZE = { width: 320, height: 400 };

interface Fake {
  granted: boolean[];
  restartRequired: boolean;
  settingsWindow: typeof WINDOW | null;
  error: string;
  opened: number;
  reads: number;
}

function useFakeMac(): Fake {
  const fake: Fake = { granted: [false, false], restartRequired: false, settingsWindow: WINDOW, error: "", opened: 0, reads: 0 };
  const connection: BackendConnection = {
    kind: "native", state: () => "connected", error: () => "", lastSeq: () => 0,
    subscribe: () => () => undefined,
    ready: async () => ({ version: "2.0.0", platform: "macos", dataDir: "/tmp" }),
    async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
      // The fleet event poll would spin on an immediate answer.
      if (command !== "permission_guide") return new Promise<T>(() => undefined);
      fake.reads++;
      if (fake.error) throw new Error(fake.error);
      const current = fake.granted.indexOf(false);
      if ((args?.request as { openSettings: boolean }).openSettings && current >= 0) fake.opened++;
      const status: PermissionGuideStatus = {
        steps: fake.granted.map((granted, index) => ({
          list: index === 0 ? "accessibility" : "screen_recording",
          filePath: "/Applications/OpenBitFun.app",
          fileName: "OpenBitFun.app",
          granted,
          restartRequired: granted && fake.restartRequired,
        })),
        current: current < 0 ? null : current,
        settingsWindow: fake.settingsWindow,
      };
      return status as T;
    },
  };
  installControllerPort(null);
  installBackendConnection(connection);
  installFileDragHost({ FileDrag: () => null as never });
  return fake;
}

const settle = () => new Promise(resolve => setTimeout(resolve, 20));

test("the guide sits beside System Settings and never over its list", () => {
  expect(permissionGuidePosition(WINDOW, [SCREEN], SIZE)).toEqual({ x: 932, y: 100 });
  // No room on the right.
  expect(permissionGuidePosition({ ...WINDOW, x: 700 }, [SCREEN], SIZE)).toEqual({ x: 368, y: 100 });
  // No room on either side: over the sidebar, on the left.
  const narrow = permissionGuidePosition({ ...WINDOW, x: 150 }, [{ ...SCREEN, width: 1024 }], SIZE)!;
  expect(narrow.x).toBe(12);
  // The display that shows System Settings, and never below its edge.
  const second = { x: 1512, y: 0, width: 1920, height: 1080 };
  const other = permissionGuidePosition({ ...WINDOW, x: 1600, y: 900, height: 150 }, [SCREEN, second], SIZE)!;
  expect(other.x).toBe(1600 + 720 + 12);
  expect(other.y).toBe(1080 - 400 - 12);
  expect(permissionGuidePosition(WINDOW, [], SIZE)).toBeNull();
});

test("the guide opens each missing list once, keeps going after an error and ends by itself", async () => {
  const fake = useFakeMac();
  let shown = 0;
  let closed = 0;
  installPermissionGuideWindowHost({ show: () => { shown++; }, close: () => { closed++; } });
  const seen: Array<number | null> = [];
  await startPermissionGuide("remote_desktop", status => seen.push(status.current));
  expect(shown).toBe(1);
  expect(fake.opened).toBe(1);

  recheckPermissions();
  await settle();
  expect(fake.opened).toBe(1);

  fake.error = "temporarily unavailable";
  recheckPermissions();
  await settle();
  expect(permissionGuideError()).toContain("temporarily unavailable");
  fake.error = "";
  fake.granted[0] = true;
  recheckPermissions();
  await settle();
  expect(permissionGuideError()).toBe("");
  expect(permissionGuide()?.status.current).toBe(1);
  expect(fake.opened).toBe(2);

  fake.granted[1] = true;
  recheckPermissions();
  await settle();
  expect(permissionGuide()?.status.current).toBeNull();
  expect(seen[seen.length - 1]).toBeNull();
  await new Promise(resolve => setTimeout(resolve, 1700));
  expect(permissionGuide()).toBeNull();
  expect(closed).toBe(1);

  // Nothing missing: no window.
  const first = await startPermissionGuide("remote_desktop");
  expect(first.current).toBeNull();
  expect(shown).toBe(1);
});

test("a permission that needs a restart keeps the guide open, and turning control off closes it", async () => {
  const fake = useFakeMac();
  installPermissionGuideWindowHost({ show: () => undefined, close: () => undefined });
  fake.granted = [false];
  fake.restartRequired = true;
  await startPermissionGuide("screen_recording");
  fake.granted = [true];
  recheckPermissions();
  await settle();
  await new Promise(resolve => setTimeout(resolve, 1700));
  expect(permissionGuide()?.status.current).toBeNull();
  closePermissionGuide();

  fake.granted = [false];
  await startPermissionGuide("remote_desktop");
  fake.error = "remote_control_disabled";
  recheckPermissions();
  await settle();
  expect(permissionGuide()).toBeNull();
});

test("the guide cannot take keyboard focus, follows System Settings and closes with its window", async () => {
  const fake = useFakeMac();
  const moves: Array<{ x: number; y: number }> = [];
  let options: WindowOptions | null = null;
  let closeWindow = () => undefined as void;
  let closes = 0;
  installPermissionGuideWindowDriver({
    areas: () => [SCREEN],
    open(_render, opened, onClose) {
      options = opened;
      closeWindow = onClose;
      return { show: () => undefined, close: () => { closes++; }, moveTo: origin => { moves.push(origin); }, height: () => 400 };
    },
  });
  const stop = startPermissionGuideWindow({ force: true });
  try {
    await startPermissionGuide("remote_desktop");
    expect(options).toMatchObject({
      id: PERMISSION_GUIDE_WINDOW_ID, kind: "panel", activate: false, focusable: false,
      level: "floating", workspaces: "all",
      defaultPosition: { x: 932, y: 100 },
    });
    recheckPermissions();
    await settle();
    expect(moves).toEqual([]);
    fake.settingsWindow = { ...WINDOW, x: 300 };
    recheckPermissions();
    await settle();
    expect(moves).toEqual([{ x: 1032, y: 100 }]);
    closeWindow();
    expect(permissionGuide()).toBeNull();
    const reads = fake.reads;
    recheckPermissions();
    await settle();
    expect(fake.reads).toBe(reads);

    await startPermissionGuide("remote_desktop");
    closePermissionGuide();
    expect(closes).toBe(1);
  } finally {
    stop();
    installPermissionGuideWindowDriver(null);
  }
});

test("only a host that can start a file drag offers the guide", () => {
  useFakeMac();
  expect(permissionGuideAvailable()).toBe(true);
  installFileDragHost(null);
  expect(permissionGuideAvailable()).toBe(false);
});

test("desktop control uses the guide for this Mac only", async () => {
  const fake = useFakeMac();
  let shown = 0;
  installPermissionGuideWindowHost({ show: () => { shown++; }, close: () => undefined });
  computerUseStatus.set({ enabled: true, platform: "macos", permissions: [] });
  expect(computerPermissionGuideScope("accessibility")).toBe("accessibility");
  expect(computerPermissionGuideScope("input_monitoring")).toBeNull();
  await guideComputerPermission("accessibility");
  expect(permissionGuide()?.scope).toBe("accessibility");
  expect(shown).toBe(1);
  expect(fake.opened).toBe(1);
  closePermissionGuide();

  // Another Mac of the account keeps its own two buttons.
  const local = backendConnection();
  installBackendConnection({ ...local, fleet: () => ({ protocol: 1, cursorState: {}, deviceId: "dev-a" }) });
  const before = workspaces();
  workspaces.set(["dev-a", "dev-b"].map(deviceId => (
    { id: `ws-${deviceId}`, name: deviceId, rootPath: `/${deviceId}`, workspaceKind: "normal", deviceId })));
  selectWorkspace("ws-dev-b", { deviceId: "dev-b", loadSessions: false });
  expect(deviceContext()).toBe("dev-b");
  expect(computerPermissionGuideScope("accessibility")).toBeNull();
  selectWorkspace("ws-dev-a", { deviceId: "dev-a", loadSessions: false });
  expect(computerPermissionGuideScope("accessibility")).toBe("accessibility");
  workspaces.set(before);
  installBackendConnection(local);
  computerUseStatus.set({ enabled: true, platform: "linux", permissions: [] });
  expect(computerPermissionGuideScope("accessibility")).toBeNull();
  computerUseStatus.set(null);
});
