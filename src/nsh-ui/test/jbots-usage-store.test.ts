import { expect, test } from "nsh/test";
import "./fixtures/installJBotsSidebarShell";
import type { BackendConnection } from "../src/backendConnection";
import { backendConnection, installBackendConnection } from "../src/bridge";
import { fleetNavigator } from "../src/fleetStore";
import type { FleetDevice } from "../src/fleetTypes";
import { fleetDeviceRow } from "./support";
import { displaySnapshot, canEditUsage, ensureUsageCurrent, refreshUsage, usageRows, usageBusy } from "../src/jbots/shared/usage/store";
import { turnRefreshQueue } from "../src/jbots/shared/usage/turnRefresh";
import type { UsageRow } from "../src/jbots/shared/usage/types";

function connect(invoke: BackendConnection["invoke"]) {
  installBackendConnection({
    kind: "websocket", invoke, ready: async () => ({ platform: "linux", version: "2.0", dataDir: null }),
    state: () => "connected", error: () => "", lastSeq: () => null, subscribe: () => () => {},
  });
}

test("usage ignores a late answer after switching hosts and denies remote configuration", async () => {
  const previous = backendConnection();
  try {
    let finish!: (result: unknown) => void;
    const delayed = new Promise(resolve => { finish = resolve; });
    connect(async () => delayed);
    expect(canEditUsage()).toBe(false);
    const old = refreshUsage();
    connect(async () => [{ sourceId: "next" }]);
    expect(usageRows().length).toBe(0);
    await refreshUsage();
    finish([{ sourceId: "old" }]);
    await old;
    expect(usageRows()[0]?.sourceId).toBe("next");
    expect(usageBusy()).toBe(false);
  } finally { installBackendConnection(previous); }
});

test("refreshing one usage source rechecks the visible set, including revoked sources", async () => {
  const previous = backendConnection();
  try {
    let visible = ["a", "b"];
    connect(async (_, args) => (args?.request as { sourceId?: string }).sourceId ? [{ sourceId: "a" }] : visible.map(sourceId => ({ sourceId })));
    await refreshUsage("a");
    expect(usageRows().length).toBe(2);
    visible = ["a"];
    await refreshUsage("a");
    expect(usageRows().length).toBe(1);
  } finally { installBackendConnection(previous); }
});

test("model switches reuse live samples and only list expired or missing ones without forcing a provider", async () => {
  const previous = backendConnection();
  const actions: string[] = [];
  try {
    connect(async (_, args) => {
      actions.push((args?.request as { action: string }).action);
      return ["fresh", "manual", "expired", "reset"].map(id => ({
        sourceId: id, modelIds: [id], state: "ready", interval: id === "manual" ? 0 : 5,
        primary: 0, items: [{ resetsAt: id === "reset" ? 1 : null }],
        expiresAt: id === "fresh" || id === "reset" ? Date.now() + 60000 : 1,
      }));
    });
    await ensureUsageCurrent("fresh");
    await ensureUsageCurrent("fresh");
    await ensureUsageCurrent("manual");
    expect(actions).toEqual(["list"]);
    await ensureUsageCurrent("expired");
    await ensureUsageCurrent("reset");
    await ensureUsageCurrent("missing");
    expect(actions).toEqual(["list", "list", "list", "list"]);
  } finally { installBackendConnection(previous); }
});

test("settled turns debounce actual suppliers and recheck permissions and samples before refreshing", async () => {
  const calls: string[] = [];
  let rows: UsageRow[] = ["a", "b", "manual", "revoked", "newer", "clicked", "unrelated", "disabled"].map(sourceId => ({
    sourceId, modelIds: [sourceId, `${sourceId}-2`], name: sourceId, template: "custom", items: [], observedAt: 1,
    state: "ready", severity: "normal", interval: sourceId === "manual" ? 0 : 5,
  }));
  const queue = turnRefreshQueue("dev", () => rows, () => false, async (action, sourceId) => {
    calls.push(sourceId ?? action);
    if (action === "list") {
      rows = rows.filter(row => row.sourceId !== "revoked");
      rows.find(row => row.sourceId === "newer")!.observedAt = 2;
      rows.find(row => row.sourceId === "disabled")!.interval = 0;
      rows.find(row => row.sourceId === "manual")!.interval = 5;
    }
  });
  try {
    queue.record("other/s", "t", "fleet:dev/b");
    queue.record("dev/s", "t", "fleet:other/unrelated");
    queue.record("other/s", "t", "unrelated");
    queue.finish("other/s", "t");
    queue.record("dev/other", "t", "unrelated");
    queue.finish("dev/other", "older");
    for (const model of ["a", "a-2", "manual", "revoked", "newer", "clicked", "disabled"]) {
      queue.record("dev/s", "t", model);
    }
    queue.finish("dev/s", "t");
    queue.record("dev/s", "next", "a");
    queue.finish("dev/s", "next");
    queue.cancel("clicked");
    await new Promise(resolve => setTimeout(resolve, 100));
    expect(calls).toEqual([]);
    await new Promise(resolve => setTimeout(resolve, 3100));
    expect(calls).toEqual(["list", "b", "a"]);
  } finally { queue.cancel(); }
});

test("refresh retains only the same authorized sample until replacement", () => {
  const old: UsageRow = { sourceId: "a", modelIds: ["m"], name: "A", template: "custom", state: "ready",
    severity: "normal", items: [{ remaining: 45 }], interval: 5, observedAt: 123 };
  const stale = { ...old, state: "stale", items: [] };
  expect(displaySnapshot([stale], [old])).toEqual([old]);
  const expired = { ...stale, interval: 0, state: "expired" };
  const historical = displaySnapshot([expired], [{ ...old, interval: 0, primary: 0 }]);
  expect(historical).toEqual([{ ...expired, primary: 0, items: old.items }]);
  expect(displaySnapshot([expired], historical)).toEqual(historical);
  expect(displaySnapshot([expired], [])).toEqual([expired]);
  expect(displaySnapshot([{ ...expired, state: "auth" }], historical)[0].items).toEqual([]);
  for (const changed of [{ state: "auth" }, { state: "failed" }, { observedAt: 124 }, { modelIds: ["other"] }, { sourceId: "b" }]) {
    const next = { ...stale, ...changed };
    expect(displaySnapshot([next], [old])).toEqual([next]);
  }
  expect(displaySnapshot([], [old])).toEqual([]);
  const fresh = { ...old, observedAt: 999, items: [{ remaining: 40 }] };
  expect(displaySnapshot([fresh], [old])).toEqual([fresh]);
});


test("same model and supplier ids on different devices keep separate balances and cannot fall back locally", async () => {
  const previous = backendConnection(), before = fleetNavigator();
  const fleet = { protocol: 1, cursorState: {}, deviceId: "entry" };
  const peer = fleetDeviceRow("peer", "Other computer", []) as unknown as FleetDevice;
  const view = { revision: 1, full: true, devices: [peer], removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 } };
  const targets: string[] = [];
  try {
    installBackendConnection({
      kind: "websocket", fleet: () => fleet, ready: async () => ({ platform: "linux", version: "2", dataDir: null, fleet }),
      state: () => "connected", error: () => "", lastSeq: () => null, subscribe: () => () => {},
      invoke: async (command, args) => {
        const request = args?.request as { target: string; command: string };
        if (command !== "fleet_call" || request.command !== "jbots_usage_list") return [];
        targets.push(request.target);
        return [{ sourceId: "a", modelIds: ["m"], items: [{ remaining: request.target === "peer" ? 29 : 86 }] }];
      },
    });
    fleetNavigator.set(view);
    await ensureUsageCurrent("m", "entry");
    await ensureUsageCurrent("m", "peer");
    expect(usageRows("entry")[0]?.items[0].remaining).toBe(86);
    expect(usageRows("peer")[0]?.items[0].remaining).toBe(29);
    const pending = refreshUsage("a", "peer");
    expect(usageBusy("peer")).toBe(true);
    expect(usageBusy("entry")).toBe(false);
    await pending;
    expect(usageBusy("peer")).toBe(false);
    fleetNavigator.set({ ...view, devices: [{ ...peer, state: "offline" }] });
    expect(usageRows("peer")).toEqual([]);
    await refreshUsage("a", "peer");
    expect(targets).toEqual(["entry", "peer", "peer", "peer"]);
  } finally {
    fleetNavigator.set(before);
    installBackendConnection(previous);
  }
});
