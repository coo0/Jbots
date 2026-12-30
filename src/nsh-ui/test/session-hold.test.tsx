// Switching to a session whose transcript still loads keeps the one on screen
// for a moment, so a quick load never shows an empty pane.

import { expect, open, test } from "nsh/test";
import { MOTION_DURATION } from "../src/ui/motion";
import { createBackend, fleetDeviceRow, fleetObpHost, fleetSessionRow, openSession } from "./support";

const DESKTOP = { width: 1280, height: 850, platform: "macos" as const };
const DEVICE = "entry";
const WORKSPACE = "workspace-1";

function fixture() {
  const backend = createBackend();
  const original = backend.handlers["openbitfun.invoke"];
  backend.handlers["openbitfun.invoke"] = raw => {
    const { action, request } = raw as { action: string; request?: Record<string, unknown> };
    if (action !== "get_session_transcript_view") return original(raw);
    const id = String(request?.session_id);
    return { ok: true, value: { sessionId: id, mode: "full", hasEarlier: false, turns: [{
      turnId: `turn-${id}`, turnIndex: 0, kind: "user_dialog", status: "done", settled: true,
      user: { id: `user-${id}`, text: `Question of ${id}`, timestampMs: 1 }, startTimeMs: 1, assistantTimestampMs: 2,
      items: [{ kind: "text", id: `text-${id}`, roundIndex: 0, text: `Answer of ${id}` }],
    }] } };
  };
  const host = fleetObpHost(backend, {
    fleet: { protocol: 1, cursorState: {}, deviceId: DEVICE },
    navigator: { revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, unread: 0, waiting: 0 }, devices: [
      fleetDeviceRow(DEVICE, "This Mac", [{ workspaceId: WORKSPACE, name: "Project", rootPath: "/project", kind: "local",
        sessions: [fleetSessionRow(DEVICE, WORKSPACE, "first", "First session"),
          fleetSessionRow(DEVICE, WORKSPACE, "second", "Second session")] }], { isClientDevice: true }),
    ] },
  });
  // The transcript of the second session answers when the test says so.
  const late: string[] = [];
  const send = host.handlers["openbitfun.obpSend"]!;
  host.handlers["openbitfun.obpSend"] = data => {
    const { frame } = data as { frame: string };
    const frames = send(data) as string[];
    if (!frame.includes("get_session_transcript_view") || !frame.includes('"second"')) return frames;
    late.push(...frames);
    return [];
  };
  return { host, late };
}

async function onFirstSession(host: ReturnType<typeof fixture>["host"]) {
  const app = await open("./fixtures/obpApp.tsx", { ...DESKTOP, clock: {}, host: { handlers: host.handlers } });
  await openSession(app, "First session");
  await app.waitFor("Answer of first");
  return app;
}

test("a quick load replaces the previous transcript with nothing in between", async () => {
  const { host, late } = fixture();
  const app = await onFirstSession(host);
  await openSession(app, "Second session");
  expect(late.length > 0).toBe(true);
  expect(app.shows("Answer of first")).toBe(true);
  await app.host.send("openbitfun.obpFrames", late.splice(0));
  expect(app.shows("Answer of second")).toBe(true);
  expect(app.shows("Answer of first")).toBe(false);
});

test("a slow load takes the previous transcript off and shows the new one when it comes", async () => {
  const { host, late } = fixture();
  const app = await onFirstSession(host);
  await openSession(app, "Second session");
  await app.clock!.runFor(MOTION_DURATION.sessionHold + 10);
  expect(app.shows("Answer of first")).toBe(false);
  await app.clock!.runFor(MOTION_DURATION.sessionLoadingGrace);
  await app.host.send("openbitfun.obpFrames", late.splice(0));
  await app.waitFor("Answer of second");
  expect(app.shows("Answer of first")).toBe(false);
});

test("coming back while the other session loads leaves the transcript on screen", async () => {
  const { host } = fixture();
  const app = await onFirstSession(host);
  await openSession(app, "Second session");
  await openSession(app, "First session");
  expect(app.shows("Answer of first")).toBe(true);
  await app.clock!.runFor(400);
  expect(app.shows("Answer of first")).toBe(true);
});
