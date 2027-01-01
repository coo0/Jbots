import { expect, test } from "nsh/test";
import "./fixtures/installJBotsSidebarShell";
import type { BackendEvent } from "../src/backendConnection";
import { backendConnection, installBackendConnection } from "../src/bridge";
import { contextUsage, onComposerTokenUsage, subscribeContextUsage } from "../src/composerStatusStore";
import { createIdleConnection } from "../src/controller/controllerStore";
import { fleetNavigator } from "../src/fleetStore";
import type { FleetDevice } from "../src/fleetTypes";
import { drawTokenBurst, motionSessionKey, tokenBurstLayout, tokenBurstListener } from "../src/jbots/desktop/usage/capsuleMotion";
import { palette } from "../src/theme";
import { linkSubagentSession, recordSubagentTurnEnded, resetSubagentLinkStore } from "../src/subagentLinkStore";
import { fleetDeviceRow } from "./support";

test("burst fits the live toolbar gap or floats clear of controls in a narrow pane", () => {
  for (const width of [760, 600, 551, 550, 549, 490, 450, 420, 360]) {
    const { floating, width: canvas, distance, right } = tokenBurstLayout(width, 100, 230, false);
    expect(canvas >= 80).toBe(true);
    expect(width - right - distance - canvas * 1.77 >= (floating ? 0 : 100)).toBe(true);
    if (width <= 450) expect(floating && distance === 0).toBe(true);
    if (width === 760) expect(!floating && distance === 100).toBe(true);
  }
  expect(tokenBurstLayout(760, 100, 230, true).floating).toBe(true);
});

test("small positive counts are not a width threshold", () => {
  const counts = [1, 234, 549, 550, 551];
  const bursts: number[] = [];
  const now = Date.now();
  const receive = tokenBurstListener("local/session", now - 1000, burst => bursts.push(burst.tokens));
  for (const count of counts) receive(usage(String(count), count, now - 100), "local/session", count);
  expect(bursts).toEqual(counts);
});

test("token text keeps the desktop gradient in Android's local glyph coordinates", () => {
  for (const width of [80, 200]) {
    const stops: [number, string][] = [];
    const gradient = { addColorStop: (offset: number, color: string) => stops.push([offset, color]) };
    const transforms: number[][] = [];
    const ctx = {
      save() {}, restore() {}, measureText: () => ({ width }),
      translate: (...xy: number[]) => transforms.push(xy),
      scale: (...xy: number[]) => transforms.push(xy),
      createLinearGradient: (...xy: number[]) => {
        expect(xy).toEqual([-width, 0, 0, 0]);
        return gradient;
      },
      fillText: (...args: unknown[]) => expect(args).toEqual(["−9012 Tokens", 0, 0]),
    } as unknown as import("nsh").CanvasRenderingContext2D;
    expect(drawTokenBurst(ctx, "−9012 Tokens", 160, 24)).toBe(Math.min(width, 160));
    expect(ctx.textAlign).toBe("right");
    expect(transforms).toEqual(width > 160 ? [[160, 12], [160 / width, 1]] : [[160, 12]]);
    expect(Object.is(ctx.fillStyle, gradient)).toBe(true);
    expect(stops).toEqual([[0, palette().text], [.62, palette().danger], [1, palette().warning]]);
  }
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

test("nested and settled child requests join the main queue once without adopting unrelated usage", () => {
  const now = Date.now();
  const bursts: number[] = [];
  const receive = tokenBurstListener("/main", now - 1000, burst => bursts.push(burst.tokens));
  const child = { ...usage("round-1", 300, now - 100), isSubagent: true };
  const nested = { ...usage("round-2", 450, now - 100), isSubagent: true };
  try {
    linkSubagentSession({ sessionId: "child", parentSessionId: "main", parentToolCallId: "spawn" });
    linkSubagentSession({ sessionId: "nested", parentSessionId: "child", parentToolCallId: "nested-spawn" });
    linkSubagentSession({ sessionId: "other-child", parentSessionId: "other-main", parentToolCallId: "other-spawn" });
    linkSubagentSession({ sessionId: "cycle-a", parentSessionId: "cycle-b", parentToolCallId: "cycle-1" });
    linkSubagentSession({ sessionId: "cycle-b", parentSessionId: "cycle-a", parentToolCallId: "cycle-2" });
    recordSubagentTurnEnded("/nested", "completed", "turn");
    receive(child, "/other-child", 1);
    receive(child, "/unlinked", 2);
    receive(child, "/cycle-a", 3);
    receive({ ...child, isSubagent: false }, "/child", 4);
    receive({ ...child, isSubagent: undefined }, "/child", 5);
    receive({ ...usage("replay", 100, now - 1500), isSubagent: true }, "/child", 6);
    receive(usage("main", 120, now - 200), "/main", 7);
    receive(child, "/child", 8);
    receive(nested, "/nested", 9);
    receive(child, "/child", 10);
    receive({ ...usage("round-3", 550, now - 50), isSubagent: true }, "/nested", 11);
    expect(bursts).toEqual([120, 300, 450, 550]);
  } finally {
    resetSubagentLinkStore();
  }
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
    for (const deviceId of ["entry", "peer"]) {
      linkSubagentSession({ sessionId: "child", parentSessionId: "s", parentToolCallId: "spawn", deviceId });
    }
    const childUsage = { ...usage("child-attempt", 600, now - 100), sessionId: "child", inputTokens: 530,
      maxContextTokens: 2000, isSubagent: true };
    push([{ event, seq: 1, payload: { ...payload, inputTokens: 50, totalTokens: 80 } },
      { event, origin: "peer", seq: 1, payload }, { event, origin: "peer", seq: 2, payload },
      { event, seq: 2, payload: { ...childUsage, totalTokens: 560 } },
      { event, origin: "peer", seq: 3, payload: childUsage }]);
    expect(contextUsage()["entry/s"]?.used).toBe(50);
    expect(contextUsage()["peer/s"]).toEqual({ used: 250, max: 1000 });
    expect(contextUsage()["peer/child"]).toEqual({ used: 530, max: 2000 });
    expect(bursts).toEqual([400, 600]);
    fleetNavigator.set({ ...view, devices: [{ ...peer, state: "offline" }] });
    expect(motionSessionKey("s", "peer")).toBe(null);
    fleetNavigator.set(view);
    expect(motionSessionKey("s", "peer")).toBe(key);
  } finally {
    off();
    resetSubagentLinkStore();
    contextUsage.set(previous);
    fleetNavigator.set(navigator);
    installBackendConnection(connection);
  }
});
