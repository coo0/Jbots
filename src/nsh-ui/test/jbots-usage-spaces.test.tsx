import { expect, open, test } from "nsh/test";
import type { UsageRow } from "../src/jbots/shared/usage/types";
import { createBackend, fleetDeviceRow, fleetObpHost } from "./support";

const DESKTOP = { width: 1440, height: 900, platform: "macos" as const };
const PHONE = { width: 375, height: 812, platform: "android" as const };

async function openSubscriptions(size: typeof DESKTOP | typeof PHONE = DESKTOP, withSettings = false) {
  const backend = createBackend();
  const calls: Array<{ target: string; action: string; sourceId?: string }> = [];
  const first: UsageRow = {
    sourceId: "account-a", name: "Relay", modelIds: ["model-a", "model-b"], template: "custom",
    primary: 0, interval: 0, state: "ready", severity: "normal",
    items: [{ planName: "Account balance", remaining: 0, unit: "CNY" }, { planName: "Key limit", remaining: 7, unit: "USD" }],
  };
  let currentFirst = first;
  const second: UsageRow = {
    ...first, sourceId: "account-b", modelIds: ["model-c"],
    items: [{ planName: "Weekly quota", remaining: 68, unit: "%" }],
  };
  const host = fleetObpHost(backend, {
    fleet: { protocol: 1, cursorState: {}, deviceId: "dev-a" },
    navigator: {
      revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 },
      devices: [fleetDeviceRow("dev-a", "Workstation", [], { isClientDevice: true }), fleetDeviceRow("dev-b", "Older computer", [])],
    },
  });
  const send = host.handlers["openbitfun.obpSend"];
  host.handlers["openbitfun.obpSend"] = data => {
    const frame = JSON.parse((data as { frame: string }).frame);
    const params = frame.params;
    const reply = (body: object) => [JSON.stringify({ jsonrpc: "2.0", id: frame.id, ...body })];
    if (params?.command === "jbots_usage_settings") {
      const request = params.args.request;
      calls.push({ target: "local", action: request.action, sourceId: request.sourceId });
      return reply({ result: {
        config: { enabled: true, template: "custom", timeout: 10, interval: 0, code: "", display: "auto" },
        templates: [{ id: "custom", code: "", sample: "" }],
      } });
    }
    const fleet = params?.args?.request;
    if (params?.command !== "fleet_call" || fleet?.command !== "jbots_usage_list") return send(data);
    const request = fleet.args.request;
    calls.push({ target: fleet.target, ...request });
    if (fleet.target === "dev-b") {
      return reply({ error: { code: -32601, message: "unknown command: jbots_usage_list" } });
    }
    if (request.action === "refresh" && request.sourceId === "account-a") {
      currentFirst = { ...first, items: [{ ...first.items[0], remaining: 42 }, first.items[1]] };
      // The real targeted refresh returns only the selected row.
      return reply({ result: [currentFirst] });
    }
    return reply({ result: [currentFirst, second] });
  };
  const fixture = withSettings ? "./fixtures/jbotsSidebarApp.tsx"
    : size.platform === "android" ? "./fixtures/jbotsUsageSpacesPhoneApp.tsx" : "./fixtures/jbotsUsageSpacesApp.tsx";
  const app = await open(fixture, { ...size, host: { handlers: host.handlers },
    storage: { "openbitfun:appearance:sidebar": JSON.stringify({ version: 2, pinnedIds: ["builtin.library"] }) },
  });
  if (withSettings) {
    await app.waitFor("nav-library");
    await app.press("nav-library");
  }
  await app.press("library-tab-spaces");
  expect(calls).toEqual([]);
  await app.press("spaces-view-subscriptions");
  await app.waitFor("id:jbots-subscription-account-a");
  return { app, calls };
}

test("refreshing one supplier preserves the other same-name account and opens the local editor from Spaces", async () => {
  const { app, calls } = await openSubscriptions(DESKTOP, true);
  expect(app.count("label:library-scope-chip")).toBe(1);
  expect(app.count("id:jbots-subscription-account-a")).toBe(1);
  await app.waitFor("text:¥0.00");
  await app.press("jbots-subscription-refresh-account-a");
  await app.waitFor("text:¥42.00");
  expect(app.shows("id:jbots-subscription-account-b")).toBe(true);
  expect(app.shows("text:68%")).toBe(true);
  const refreshIndex = calls.findIndex(call => call.action === "refresh");
  expect(calls.slice(refreshIndex)).toEqual([
    { target: "dev-a", action: "refresh", sourceId: "account-a" },
    { target: "dev-a", action: "list" },
  ]);

  await app.press("id:jbots-subscription-account-a");
  await app.waitFor("text:Key limit");
  await app.press("jbots-subscription-configure");
  await app.waitFor("text:Configure usage lookup");
  await app.waitUntil(() => calls.some(call => call.target === "local" && call.action === "get" && call.sourceId === "account-a"));
});

test("the compact Spaces view refreshes all and shows read-only per-quota details", async () => {
  const { app, calls } = await openSubscriptions(PHONE);
  // The Library fixture does not include the phone shell that owns the chip.
  expect(app.count("label:library-scope-chip")).toBe(0);
  await app.press("id:jbots-subscription-refresh-all");
  await app.waitUntil(() => calls.some(call => call.target === "dev-a" && call.action === "refresh" && !call.sourceId));
  await app.press("id:jbots-subscription-account-a");
  await app.waitFor("text:Key limit");
  expect(app.shows("label:jbots-subscription-configure")).toBe(false);
  expect(app.shows("text:Auto-refresh off · manual only")).toBe(true);
});

test("switching via the existing Library chip clears the previous rows and reports an unsupported node", async () => {
  const { app, calls } = await openSubscriptions();
  const previousCalls = calls.filter(call => call.target === "dev-a").length;
  await app.press("library-scope-chip");
  await app.press("library-scope-dev-b");
  await app.waitFor("text:This computer does not support subscription queries.");
  expect(app.shows("id:jbots-subscription-account-a")).toBe(false);
  expect(app.shows("text:No subscriptions yet")).toBe(false);
  expect(calls.some(call => call.target === "dev-b" && call.action === "list")).toBe(true);
  expect(calls.filter(call => call.target === "dev-a")).toHaveLength(previousCalls);
});
