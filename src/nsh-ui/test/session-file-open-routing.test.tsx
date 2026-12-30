import { expect, open, test } from "nsh/test";
import { createBackend, fleetDeviceRow, fleetObpHost, fleetSessionRow } from "./support";

const REVEAL = "Reveal in file manager";
const LINK = "text:build.log";
const PATH = "/repo/logs/build output.log";
const IMAGE = "text:build.dmg";
const IMAGE_PATH = "/repo/dist/build output.dmg";
const IMAGE_SIZE = 107_405_803;

async function openLinks(scope: "local" | "peer" | "ssh" | "browser", peerName = "Builder", holdDownload = false) {
  const owner = scope === "peer" ? "builder" : "entry";
  const session = scope === "peer" ? "session-peer" : "session-1";
  const workspace = {
    id: "workspace-1", name: "Project", rootPath: "/repo",
    workspaceKind: scope === "ssh" ? "remote_ssh" : "local",
  };
  const backend = createBackend({ openedWorkspaces: [workspace] });
  const invoke = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request } = data as { action: string; request?: { path?: string } };
    if (action === "fleet_attention") return { ok: true, value: { revision: 1, groups: [], badge: 0 } };
    if (action === "load_session_turns") {
      return { ok: true, value: [{
        id: "turn-1", userMessage: { content: "Show the build log." },
        modelRounds: [{ assistantMessage: {
          content: "Log: [build.log](logs/build%20output.log#L12) [build.dmg](dist/build%20output.dmg) [directory](dist)",
        } }],
      }] };
    }
    if (action === "resolve_file_open_action") {
      if (request?.path === IMAGE_PATH || request?.path === "/repo/dist") {
        const file = request.path === IMAGE_PATH;
        return { ok: true, value: {
          action: "unsupported", reason: "remote_device_external_unavailable",
          category: file ? "binary" : "directory", canDownload: file, sizeBytes: file ? IMAGE_SIZE : undefined,
        } };
      }
      // A stale host decision must never authorize a local action on a remote path.
      return { ok: true, value: {
        action: "open_external", reason: "exceeds_inline_size_limit", category: "text_or_code",
        isRemoteWorkspace: false, sizeBytes: 25 * 1024 * 1024,
      } };
    }
    if (action === "get_file_metadata" && request?.path === IMAGE_PATH) {
      return { ok: true, value: { size: IMAGE_SIZE, isDir: false } };
    }
    if (action === "save_file_to_downloads") {
      return { ok: true, value: { savedPath: "/Downloads/build output.dmg" } };
    }
    return invoke(data);
  };
  const rows = [{
    workspaceId: workspace.id, name: workspace.name, rootPath: workspace.rootPath, kind: workspace.workspaceKind,
    sessions: [fleetSessionRow(owner, workspace.id, session, "Build")],
  }];
  const fleet = { protocol: 1, cursorState: {}, deviceId: "entry" };
  const host = fleetObpHost(backend, {
    fleet,
    navigator: {
      revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 },
      devices: [
        fleetDeviceRow("entry", "Desktop", owner === "entry" ? rows : [{
          workspaceId: "ws-local", name: "Local", rootPath: "/local",
          sessions: [fleetSessionRow("entry", "ws-local", "session-local", "Local task")],
        }], { isClientDevice: true }),
        ...(owner === "builder" ? [fleetDeviceRow(owner, peerName, rows)] : []),
      ],
    },
  });
  // Drive the native and browser shells against the same simulated fleet.
  let id = 0;
  let cancel: (() => void) | undefined;
  host.handlers["openbitfun.wireReady"] = () => JSON.stringify({ version: "9.9.9", platform: "macos", dataDir: null, fleet });
  host.handlers["openbitfun.wireInvoke"] = data => {
    const { command, argsJson } = data as { command: string; argsJson: string };
    if (command === "fleet_events") return new Promise(() => undefined);
    if (command === "host_shell_attach" || command === "host_shell_respond") return "null";
    const params = { command, args: JSON.parse(argsJson) };
    const frame = JSON.stringify({ jsonrpc: "2.0", id: ++id, method: "call", params });
    const replies = host.handlers["openbitfun.obpSend"]({ frame }) as string[];
    if (holdDownload && command === "save_file_to_downloads") {
      return new Promise<string>((_, reject) => { cancel = () => reject(new Error("Transfer cancelled")); });
    }
    if (command === "fleet_call" && params.args.request.command === "cancel_transfer") {
      cancel?.();
      return "null";
    }
    const reply = JSON.parse(replies[0]);
    if (reply.error) throw new Error(reply.error.message);
    return JSON.stringify(reply.result ?? null);
  };
  const browser = scope === "browser";
  const app = await open(browser ? "./fixtures/obpApp.tsx" : "./fixtures/nativeApp.tsx", {
    width: 1440, height: 900, platform: browser ? "web" : "macos", host: { handlers: host.handlers },
  });
  await app.press(`id:sidebar-session-${session}`);
  await app.waitFor(LINK);
  return { app, host, owner };
}

test("revealing a session link targets its local fleet workspace with the decoded path and no line suffix", async () => {
  const { app, host } = await openLinks("local");
  await app.rightClick(LINK);
  await app.chooseMenuItem(REVEAL);
  await app.waitUntil(() => host.fleetCalls.some(call => call.command === "reveal_in_explorer"));
  expect(host.fleetCalls.filter(call => call.command === "reveal_in_explorer")).toEqual([
    { target: "entry", command: "reveal_in_explorer", args: { request: { workspaceId: "workspace-1", path: PATH } } },
  ]);
  expect(host.fleetCalls.some(call => call.command === "resolve_file_open_action")).toBe(false);
  expect(host.calls.some(call => call.command === "open_file_in_external_app")).toBe(false);
});

for (const [scope, locality, notice] of [
  ["peer", "remote_device", "Open build output.log on Builder. It can’t open directly on this device."],
  ["ssh", "local_desktop", "build output.log is in a remote workspace and can’t open directly in a local app."],
  ["browser", "no_local_shell", "This client can’t open build output.log directly in a local app."],
] as const) {
  test(`session links on ${scope} never offer or invoke local file actions`, async () => {
    const { app, host, owner } = await openLinks(scope);
    await app.rightClick(LINK);
    // Browsers may leave right-click handling entirely to the platform.
    const labels = (app.menu() ?? []).map(item => item.label);
    if (scope !== "browser") expect(labels).toContain("Copy path");
    expect(labels).not.toContain(REVEAL);
    expect(labels).not.toContain("Open in default app");
    if (labels.length) await app.closeMenu();
    await app.press(LINK);
    await app.waitFor(notice);
    expect(app.shows("Download")).toBe(false);
    const resolve = host.fleetCalls.find(call => call.command === "resolve_file_open_action");
    expect(resolve?.target).toBe(owner);
    const request = resolve?.args.request as Record<string, unknown>;
    expect(request.clientLocality).toBe(locality);
    expect(request.path).toBe(PATH);
    expect(request.workspaceId).toBe("workspace-1");
    const commands = [...host.calls, ...host.fleetCalls].map(call => call.command);
    expect(commands).not.toContain("reveal_in_explorer");
    expect(commands).not.toContain("open_file_in_external_app");
    expect(commands).not.toContain("read_file_content");
  });
}

test("a peer file link offers a download, retaining the file owner after switching sessions", async () => {
  const { app, host } = await openLinks("peer");
  await app.press("text:directory");
  await app.waitFor("Open dist on Builder. It can’t open directly on this device.");
  expect(app.shows("Download")).toBe(false);

  await app.press(IMAGE);
  await app.waitFor("build output.dmg · 102 MB");
  await app.waitFor("Download a copy from Builder?");
  const saves = () => host.calls.filter(call => call.command === "save_file_to_downloads");
  expect(saves()).toHaveLength(0);
  await app.press("id:sidebar-session-session-local");
  await app.press("Download");
  await app.waitFor("Saved to /Downloads/build output.dmg");
  expect(saves()).toHaveLength(1);
  expect(saves()[0].args.request).toMatchObject({
    peerSource: { deviceId: "builder", workspaceId: "workspace-1", path: IMAGE_PATH },
  });
  const commands = [...host.calls, ...host.fleetCalls].map(call => call.command);
  expect(commands).not.toContain("open_file_in_external_app");
  expect(commands).not.toContain("reveal_in_explorer");
  expect(commands).not.toContain("read_file_content");
});

test("an unnamed peer stays the source of the download offer", async () => {
  const { app, host } = await openLinks("peer", "");
  await app.press(IMAGE);
  await app.waitFor("Download a copy from the owning device?");
  await app.waitFor("Download");
  expect(host.calls.some(call => call.command === "save_file_to_downloads")).toBe(false);
});

test("right-click Download saves a large peer file directly on the controller without previewing it", async () => {
  const { app, host } = await openLinks("peer");
  await app.rightClick(IMAGE);
  await app.chooseMenuItem("Download");
  await app.waitFor("Saved to /Downloads/build output.dmg");
  const saves = host.calls.filter(call => call.command === "save_file_to_downloads");
  expect(saves).toHaveLength(1);
  const request = saves[0].args.request as Record<string, unknown>;
  expect(request.peerSource).toEqual({ deviceId: "builder", workspaceId: "workspace-1", path: IMAGE_PATH });
  expect(typeof request.transferId).toBe("string");
  expect(request.path).toBe(undefined);
  expect(request.contentBase64).toBe(undefined);
  expect(host.fleetCalls.some(call => [
    "resolve_file_open_action", "read_file_content", "save_file_to_downloads",
  ].includes(call.command))).toBe(false);
});

test("session downloads report progress and cancel on the controller without opening Files", async () => {
  const { app, host } = await openLinks("peer", "Builder", true);
  await app.rightClick(IMAGE);
  await app.chooseMenuItem("Download");
  await app.waitFor("Downloading build output.dmg");
  const save = host.calls.find(call => call.command === "save_file_to_downloads")!;
  const { transferId } = save.args.request as { transferId: string };
  await app.host.send("openbitfun.wireEvents", JSON.stringify([{
    seq: 1, event: "download_progress", payload: { transferId, downloaded: 2 * 1024 * 1024, total: IMAGE_SIZE },
  }]));
  await app.waitFor("2.0 MB / 102 MB");
  await app.press("Stop");
  await app.waitFor("Cancelled download of build output.dmg");
  expect(host.fleetCalls.filter(call => call.command === "cancel_transfer")).toEqual([
    { target: "entry", command: "cancel_transfer", args: { transferId } },
  ]);
});
