import { expect, test } from "nsh/test";
import type { BackendEvent } from "../../../src/backendConnection";
import { installBackendConnection } from "../../../src/bridge";
import { createIdleConnection } from "../../../src/controller/controllerStore";
import { fleetNavigator, fleetPrompts } from "../../../src/fleetStore";
import type { FleetNavigator } from "../../../src/fleetTypes";
import { alertPresentation, readAlertSettings } from "../../../src/jbots/mobile/notifications/phoneAlerts";
import { startPhoneAlertEvents, type PhoneAlertEvent } from "../../../src/jbots/mobile/notifications/phoneAlertEvents";
import { fleetDeviceRow, fleetSessionRow } from "../../support";

const done: PhoneAlertEvent = { kind: "completed", deviceId: "a", sessionId: "s", eventId: "t", label: "private project" };

test("alerts default to private and never use the label in a receipt", () => {
  const settings = readAlertSettings({ private: "false", enabled: 0 });
  const item = alertPresentation(done, settings);
  expect(item.enabled).toBe(true);
  expect(item.body.includes("private project")).toBe(false);
  expect(item.key.includes("private project")).toBe(false);
  expect(alertPresentation(done, { ...settings, private: false }).body).toBe("private project");
});

test("a replay shares its key but another device, turn or outcome does not", () => {
  const key = (event: PhoneAlertEvent) => alertPresentation(event, readAlertSettings(null)).key;
  expect(key(done)).toBe(key({ ...done, label: "renamed" }));
  for (const change of [{ deviceId: "b" }, { eventId: "t2" }, { kind: "failed" as const }]) {
    expect(key({ ...done, ...change }) === key(done)).toBe(false);
  }
});

test("master and category switches remain independent", () => {
  const settings = readAlertSettings({ sound: false, vibration: true, completed: false });
  expect(settings.sound).toBe(false);
  expect(settings.vibration).toBe(true);
  expect(alertPresentation(done, settings).enabled).toBe(false);
  for (const kind of ["permission", "failed", "question"] as const) {
    expect(alertPresentation({ ...done, kind }, settings).urgent).toBe(true);
    expect(alertPresentation({ ...done, kind }, { ...settings, enabled: false }).enabled).toBe(false);
  }
  expect(alertPresentation({ ...done, kind: "online" }, settings).enabled).toBe(false);
  expect(alertPresentation({ ...done, kind: "offline" }, { ...settings, connection: true }).enabled).toBe(true);
});

test("fleet events use origin and reject ambiguous or mismatched targets", async () => {
  let push: (batch: readonly BackendEvent[]) => void = () => {};
  const fleet = { protocol: 1, cursorState: {}, deviceId: "a" };
  installBackendConnection({ ...createIdleConnection(), state: () => "connected", fleet: () => fleet,
    ready: async () => ({ version: "2", platform: "linux", dataDir: null, fleet }),
    subscribe: listen => { push = listen; return () => {}; },
  });
  await Promise.resolve();
  const devices = ["a", "b"].map(id => fleetDeviceRow(id, id, [{ workspaceId: "w", name: "repo", rootPath: "/repo",
    sessions: [fleetSessionRow(id, "w", "s", id)] }])) as unknown as FleetNavigator["devices"];
  fleetNavigator.set({ revision: 1, full: true, devices, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 } });
  const seen: PhoneAlertEvent[] = [];
  const stop = startPhoneAlertEvents(event => seen.push(event));
  try {
    const event = "agentic://dialog-turn-completed";
    const payload = { sessionId: "s", turnId: "t" };
    push([{ event, origin: "a", payload }, { event, origin: "b", payload: { ...payload, success: false } },
      { event, origin: "c", payload }, { event, origin: "a", payload: { ...payload, workspaceId: "other" } },
      { event: "permission://event", origin: "b", payload: { event: "asked", request: { sessionId: "s", requestId: "r" } } }]);
    expect(seen.map(x => `${x.deviceId}:${x.kind}`).join(",")).toBe("a:completed,b:failed,b:permission");
    const prompt = { deviceId: "b", workspaceId: "w", sessionId: "s", kind: "permission", promptId: "r",
      revision: 1, title: "private", payloadTruncated: false, answerable: true };
    fleetPrompts.set({ revision: 1, prompts: [prompt, { ...prompt, kind: "question", promptId: "q" }] });
    await new Promise(resolve => setTimeout(resolve, 20));
    const keys = seen.map(item => alertPresentation(item, readAlertSettings(null)).key);
    expect(keys.length).toBe(5);
    expect(new Set(keys).size).toBe(4);
    expect(seen[4]?.kind).toBe("question");
  } finally {
    stop();
    fleetPrompts.set(null);
    fleetNavigator.set(null);
    installBackendConnection(createIdleConnection());
  }
});
