import { expect, test } from "nsh/test";
import "./fixtures/installJBotsSidebarShell";
import type { BackendEvent } from "../src/backendConnection";
import { backendConnection, installBackendConnection } from "../src/bridge";
import { contextUsage, onComposerTokenUsage, subscribeContextUsage } from "../src/composerStatusStore";
import { createIdleConnection } from "../src/controller/controllerStore";
import { fleetNavigator } from "../src/fleetStore";
import type { FleetDevice } from "../src/fleetTypes";
import { balanceTracker, motionSessionKey, tokenBurstListener } from "../src/jbots/desktop/usage/capsuleMotion";
import { fleetDeviceRow } from "./support";

function sample(observedAt: number, remaining: number, sourceId = "a", unit = "USD", planName = "plan") {
  const item = { remaining, unit, planName };
  const row = { sourceId, modelIds: ["m"], name: "provider", template: "custom", items: [item], primary: 0,
    observedAt, interval: 60, state: "ready", severity: "normal" as const };
  return { row, item, remaining };
}

test("balance changes use newer samples only and rebase after a top-up", () => {
  const track = balanceTracker();
  expect(track(sample(10, 50)).amount).toBe(0);
  expect(track(sample(11, 49.5)).amount).toBe(.5);
  expect(track(sample(11, 20)).amount).toBe(0);
  expect(track(sample(10, 80)).amount).toBe(0);
  expect(track(sample(12, 48)).amount).toBe(1.5);
  expect(track(sample(13, 70)).amount).toBe(0);
  expect(track(sample(14, 69)).amount).toBe(1);
});

test("provider, unit, plan, quota and visibility changes discard old balance comparisons", () => {
  const track = balanceTracker();
  track(sample(1, 100));
  for (const next of [sample(2, 95, "b"), sample(3, 90, "b", "CNY"), sample(4, 85, "b", "CNY", "other"), null, sample(5, 80)]) {
    expect(track(next)).toEqual({ changed: true, amount: 0 });
  }
  track({ ...sample(5, 80), deviceId: "entry" });
  expect(track({ ...sample(6, 20), deviceId: "peer" })).toEqual({ changed: true, amount: 0 });
  const reset = sample(6, 50);
  expect(track({ ...reset, item: { ...reset.item, resetsAt: 1000 } })).toEqual({ changed: true, amount: 0 });
});

function usage(attemptId: string, totalTokens: number, started: number) {
  return {
    isSubagent: false, turnId: "turn", totalTokens,
    tokenDetails: { openbitfunModelRequest: {
      attemptId, startedAt: new Date(started).toISOString(), version: 1, usageKnown: true, outcome: "completed",
    } },
  };
}

test("token bursts start independently within one turn, even after the running turn was cleared", () => {
  const now = Date.now();
  const bursts: number[] = [];
  const receive = tokenBurstListener("local/session", now - 1000, burst => bursts.push(burst.tokens));
  receive(usage("a", 234, now - 500), "local/session", 1);
  receive(usage("b", 345, now - 300), "local/session", 2);
  expect(bursts).toEqual([234, 345]);
  receive(usage("b", 345, now - 300), "local/session", 3);
  receive(usage("last", 456, now - 100), "local/session", 4);
  expect(bursts).toEqual([234, 345, 456]);
});

test("token bursts reject replay, other device/session, unsequenced and subagent usage", () => {
  const now = Date.now();
  const bursts: string[] = [];
  const receive = tokenBurstListener("local/session", now - 1000, burst => bursts.push(burst.id));
  const valid = usage("local", 200, now - 100);
  receive(usage("replay", 100, now - 1100), "local/session", 1);
  receive(valid, "remote/session", 2);
  receive(valid, "local/other", 3);
  receive(valid, "local/session", null);
  receive({ ...valid, isSubagent: true }, "local/session", 4);
  expect(bursts).toEqual([]);
  receive(valid, "local/session", 5);
  expect(bursts).toEqual(["local"]);
});

test("Fleet context and spend use the pane owner, not the entry's same-id session", () => {
  const connection = backendConnection(), navigator = fleetNavigator(), previous = contextUsage();
  const fleet = { protocol: 1, cursorState: {}, deviceId: "entry" };
  let push: (batch: readonly BackendEvent[]) => void = () => {};
  installBackendConnection({ ...createIdleConnection(), state: () => "connected", fleet: () => fleet,
    ready: async () => ({ version: "2", platform: "linux", dataDir: null, fleet }),
    subscribe: listen => { push = listen; return () => {}; },
  });
  const peer = fleetDeviceRow("peer", "peer", []) as unknown as FleetDevice;
  const view = { revision: 1, full: true, devices: [peer], removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 } };
  fleetNavigator.set(view);
  subscribeContextUsage();
  const bursts: number[] = [], now = Date.now();
  const key = motionSessionKey("s", "peer");
  const off = onComposerTokenUsage(tokenBurstListener(key!, now - 1000, burst => bursts.push(burst.tokens)));
  try {
    expect(key).toBe("peer/s");
    expect(motionSessionKey("s", "entry")).toBe("entry/s");
    const event = "agentic://token-usage-updated";
    const payload = { ...usage("same", 400, now - 100), sessionId: "s", inputTokens: 250, maxContextTokens: 1000 };
    push([{ event, seq: 1, payload: { ...payload, inputTokens: 50, totalTokens: 80 } },
      { event, origin: "peer", seq: 1, payload }, { event, origin: "peer", seq: 2, payload }]);
    expect(contextUsage()["entry/s"]?.used).toBe(50);
    expect(contextUsage()["peer/s"]?.used).toBe(250);
    expect(bursts).toEqual([400]);
    fleetNavigator.set({ ...view, devices: [{ ...peer, state: "offline" }] });
    expect(motionSessionKey("s", "peer")).toBe(null);
    fleetNavigator.set(view);
    expect(motionSessionKey("s", "peer")).toBe(key);
  } finally {
    off();
    contextUsage.set(previous);
    fleetNavigator.set(navigator);
    installBackendConnection(connection);
  }
});
