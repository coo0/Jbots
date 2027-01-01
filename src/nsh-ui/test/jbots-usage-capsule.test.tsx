import { contextRingColor } from "../src/jbots/desktop/usage/capsuleView";
import { balanceColor, balanceLayers } from "../src/jbots/shared/usage/format";
import { palette } from "../src/theme";
import { expect, open, test } from "nsh/test";
import { numberFormatterAtLocale } from "../../shared/i18n/formatNumber";
import { liveRequest, percentLabel, primaryUsage, providerCapsuleLabel, remainingRatio } from "../src/jbots/desktop/usage/capsuleModel";
import type { UsageRow } from "../src/jbots/shared/usage/types";
import { createBackend, fleetDeviceRow, fleetObpHost, fleetSessionRow, openSession, showAllSessions } from "./support";

const format = numberFormatterAtLocale("en-US");

test("capsules distinguish full, empty, unknown, tiny percentages and signed balances", () => {
  expect(remainingRatio(0)).toBe(1);
  expect(remainingRatio(1.5)).toBe(0);
  expect(remainingRatio(null)).toBe(null);
  expect(percentLabel(remainingRatio(.41)!, format)).toBe("59%");
  expect(percentLabel(.009, format)).toBe("<1%");
  expect(percentLabel(.999, format)).toBe("99%");
  expect(percentLabel(1, format)).toBe("100%");
  expect(percentLabel(0, format)).toBe("0%");
  expect(providerCapsuleLabel({ unit: "USD" }, 12.123456, format)).toBe("$12.12");
  expect(providerCapsuleLabel({ unit: "CNY" }, 128.567891, format)).toBe("¥128.57");
  expect(providerCapsuleLabel({ unit: "%" }, 85.6678, format)).toBe("85.67%");
  expect(providerCapsuleLabel({ unit: "USD" }, .005, format)).toBe("<$0.01");
  expect(providerCapsuleLabel({ unit: "USD" }, 0, format)).toBe("$0.00");
  expect(providerCapsuleLabel({ unit: "USD", total: 100 }, -25.54, format)).toBe("-$25.54");
  expect(providerCapsuleLabel({ unit: "USD" }, -.001, format)).toBe(">-$0.01");
});

test("provider data requires an unambiguous model and valid primary sample", () => {
  const row: UsageRow = { sourceId: "account-a", modelIds: ["model-a"], name: "Provider", template: "custom",
    state: "ready", severity: "normal", interval: 5, primary: 0, expiresAt: 100, items: [{ remaining: 0, unit: "%", resetsAt: 80 }] };
  const providers = [{ ...row, modelIds: ["model-a", "model-a2"] },
    { ...row, sourceId: "account-b", modelIds: ["model-b"], items: [{ remaining: 42 }] }];
  expect(primaryUsage(providers, "model-a2", 79)?.row.sourceId).toBe("account-a");
  expect(primaryUsage(providers, "model-b", 79)?.remaining).toBe(42);
  expect(primaryUsage(providers, "missing", 79)).toBe(null);
  expect(primaryUsage([row], "model-a", 79)?.remaining).toBe(0);
  expect(primaryUsage([row], "model-a", 80)).toBe(null);
  expect(primaryUsage([row], "model-b", 79)).toBe(null);
  expect(primaryUsage([row, { ...row, sourceId: "account-b" }], "model-a", 79)).toBe(null);
  expect(primaryUsage([{ ...row, primary: null }], "model-a", 79)).toBe(null);
  expect(primaryUsage([{ ...row, state: "auth" }], "model-a", 79)).toBe(null);
});

test("request animation accepts explicit per-attempt totals, not snapshots or replay before activation", () => {
  const startedAt = "2026-01-01T00:00:00.001Z";
  const attempt = { version: 1, attemptId: "a", usageKnown: true, outcome: "completed", startedAt };
  const payload = { turnId: "same-turn", inputTokens: 100, totalTokens: 240, isSubagent: false,
    tokenDetails: { openbitfunModelRequest: attempt } };
  const after = Date.parse(startedAt) - 1;
  expect(liveRequest(payload, after)).toEqual({ id: "a", tokens: 240 });
  expect(liveRequest({ ...payload, tokenDetails: { openbitfunModelRequest: { ...attempt, attemptId: "b" } } }, after))
    .toEqual({ id: "b", tokens: 240 });
  expect(liveRequest(payload, after + 1)).toBe(null);
  expect(liveRequest({ ...payload, tokenDetails: {} }, after)).toBe(null);
  for (const attemptPatch of [{ outcome: "failed" }, { outcome: "cancelled" }, { usageKnown: false }]) {
    expect(liveRequest({ ...payload, tokenDetails: { openbitfunModelRequest: { ...attempt, ...attemptPatch } } }, after)).toBe(null);
  }
  expect(liveRequest({ ...payload, totalTokens: 0 }, after)).toBe(null);
});

for (const enabled of [true, false]) {
  test(`persisted inline preference ${enabled ? "on" : "off"} selects exactly one context control`, async () => {
    const backend = createBackend();
    const app = await open("./fixtures/jbotsToolbarApp.tsx", {
      width: 1440, height: 900, platform: "linux", host: { handlers: backend.handlers },
      storage: { "openbitfun.nsh.jbots.usage-capsules.v1.inlineUsageEnabled": String(enabled) },
    });
    await openSession(app, "NSH skeleton");
    await app.waitFor("Port the session list.");
    await app.host.send("openbitfun.event", { event: "agentic://token-usage-updated", payload: {
      sessionId: "session-1", turnId: "t", inputTokens: 4100, maxContextTokens: 10000, isSubagent: false,
    } });
    const selector = enabled ? "id:jbots-context-capsule" : "label:context-usage";
    await app.waitFor(selector);
    if (enabled) {
      expect(app.shows("id:composer-right-divider")).toBe(false);
      expect(app.shows("text:59%")).toBe(false);
    } else expect(app.shows("id:jbots-context-capsule")).toBe(false);
    await app.press(selector);
    await app.waitFor("id:context-usage-surface");
    if (enabled) {
      await app.waitFor("Context remaining: 59.00%");
      await app.host.send("openbitfun.event", { event: "agentic://context-compression-completed", payload: {
        sessionId: "session-1", turnId: "t", tokensBefore: 4100, tokensAfter: 1000, applied: true,
      } });
      await app.waitFor("Context remaining: 90.00%");
      await app.keyboard.press("escape");
      await app.waitUntil(() => !app.shows("id:context-usage-surface"));
      await app.waitFor("id:jbots-toolbar");
    }
  });
}

test("first empty session has an initial capsule before real usage arrives", async () => {
  const backend = createBackend({ sessions: [] });
  const app = await open("./fixtures/jbotsToolbarApp.tsx", {
    width: 1440, height: 900, platform: "linux", host: { handlers: backend.handlers },
  });
  await showAllSessions(app);
  await app.hover("id:sidebar-workspace-row-workspace-1");
  await app.press("sidebar-new-session-workspace-1");
  await app.waitFor("id:session-welcome");
  await app.waitFor("id:jbots-context-capsule");
  expect(app.shows("text:100%")).toBe(false);
});

for (const [hasSession, width] of [[false, 1440], [true, 1440], [true, 450]] as const) {
  test(`desktop Fleet ${width}px shows the balance ${hasSession ? "for a bound zero-message session" : "before a session is created"}`, async () => {
    const owner = "dev-a";
    const workspaceId = "workspace-1";
    const sessionId = "session-empty";
    const title = "Empty session";
    const backend = createBackend({ sessions: hasSession ? [{
      sessionId, sessionName: title, workspaceId, messageCount: 0, modelName: "cfg-fast", agentType: "Standard",
    }] : [] });
    const balance: UsageRow = {
      sourceId: "supplier", name: "Workstation provider", modelIds: [hasSession ? "cfg-fast" : "cfg-primary"],
      template: "custom", state: "ready", severity: "normal", interval: 0, primary: 0,
      items: [{ remaining: 29.21, unit: "USD" }],
    };
    const invoke = backend.handlers["openbitfun.invoke"];
    backend.handlers["openbitfun.invoke"] = data => {
      switch ((data as { action: string }).action) {
        case "jbots_team": return { ok: true, value: { canCreateTeam: true, leadSessionId: null } };
        case "jbots_usage_list": return { ok: true, value: [balance] };
        default: return invoke(data);
      }
    };
    const host = fleetObpHost(backend, {
      fleet: { protocol: 1, cursorState: {}, deviceId: owner },
      navigator: {
        revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 },
        devices: [fleetDeviceRow(owner, "Workstation", [{
          workspaceId, name: "OpenBitFun", rootPath: "/repo", isHostCurrent: true,
          sessions: hasSession ? [{ ...fleetSessionRow(owner, workspaceId, sessionId, title), messageCount: 0 }] : [],
        }], { isClientDevice: true })],
      },
    });
    const app = await open("./fixtures/jbotsSidebarApp.tsx", {
      width, height: 900, platform: "linux", host: { handlers: host.handlers },
    });
    if (hasSession) await openSession(app, title);
    await app.waitFor("id:session-welcome");
    await app.waitFor("id:jbots-provider-capsule");
    const context = app.layout("id:jbots-context-capsule")!;
    const provider = app.layout("id:jbots-provider-capsule")!;
    expect(context.x + context.width <= provider.x && provider.x + provider.width <= width).toBe(true);
    expect(app.shows("id:jbots-consumption-pop")).toBe(false);
    expect([...new Set(host.fleetCalls.filter(call => call.command === "jbots_usage_list").map(call => call.target))]).toEqual([owner]);
    expect(backend.calls.some(call => call.action === "create_session" || call.action === "submit_user_message")).toBe(false);
  });
}

test("balance text follows the visible layer at every tier boundary", () => {
  const color = (remaining: number) => balanceColor({ unit: "USD", remaining });
  const bands = [29.21, 75, 150, 350, 750, 5000, 10000].map(color);
  expect(new Set(bands).size).toBe(7);
  expect([50, 100, 200, 500, 1000, 9999.99, 15000].map(color)).toEqual(bands);
  expect([0, 50.01, 100.01, 200.01, 500.01, 1000.01, 10000].map(color)).toEqual(bands);
  expect(color(-1)).toBe(color(0));
  expect(balanceColor({ unit: "CNY", remaining: 51 })).toBe(balanceLayers(51).color);
  expect(color(50)).toBe(balanceLayers(50).base);
  expect(balanceColor()).toBe(palette().textMuted);
});

test("context ring drains as usage grows and recovers after compaction", () => {
  const inks = [0, .4, .5, .6, .7].map(used => contextRingColor(remainingRatio(used)));
  expect(new Set(inks).size).toBe(5);
  expect(inks[0]).toBe(palette().success);
  expect(contextRingColor(remainingRatio(.8))).toBe(inks[4]);
  expect(contextRingColor(remainingRatio(.15))).toBe(inks[0]);
  expect(contextRingColor(null)).toBe(palette().borderStrong);
});

test("balance ring exposes the next layer without flashing empty at tier boundaries", () => {
  const red = balanceLayers(49).color;
  const orange = balanceLayers(51).color;
  expect(balanceLayers(51).fraction).toBe(.02);
  expect(balanceLayers(51).base).toBe(red);
  expect(balanceLayers(50).fraction).toBe(0);
  expect(balanceLayers(50).base).toBe(red);
  expect(balanceLayers(49).fraction).toBe(.98);
  expect(balanceLayers(49).base).toBe(palette().borderStrong);
  expect(balanceLayers(100).base).toBe(orange);
  expect(balanceLayers(75).fraction).toBe(.5);
  expect(balanceLayers(25).fraction).toBe(.5);
  expect(balanceLayers(-1)).toEqual(balanceLayers(0));
  for (const limit of [50, 100, 200, 500, 1000]) {
    expect(balanceLayers(limit).base).toBe(balanceLayers(limit - .01).color);
  }
  expect(balanceLayers(10000).fraction).toBe(1);
  expect(balanceLayers(15000)).toEqual(balanceLayers(10000));
});

for (const width of [760, 640, 600, 549, 450, 360]) {
  const nested = width === 760;
  const narrow = width < 600;
  test(`desktop ${width}px ${narrow ? "window" : "column"} renders ${nested ? "nested subagent" : "main session"} token consumption`, async () => {
    const app = await open("./fixtures/jbotsToolbarApp.tsx", {
      width: narrow ? width : 1440, height: 900, platform: "linux", host: { handlers: createBackend().handlers },
      storage: narrow ? undefined : { "openbitfun:appearance:flowChatWidth": String(width) },
    });
    await openSession(app, "NSH skeleton");
    await app.waitFor("id:jbots-context-capsule");
    await app.wait(100);
    let seq = 0;
    if (nested) {
      for (const [sessionId, parentSessionId] of [["child", "session-1"], ["grandchild", "child"]]) {
        await app.host.send("openbitfun.event", { seq: ++seq, event: "agentic://subagent-session-linked", payload: {
          sessionId, parentSessionId, parentToolCallId: `spawn-${sessionId}`,
        } });
      }
    }
    const startedAt = new Date().toISOString();
    await app.host.send("openbitfun.event", { seq: ++seq, event: "agentic://token-usage-updated", payload: {
      sessionId: nested ? "grandchild" : "session-1", turnId: "turn", inputTokens: 120, totalTokens: 234, isSubagent: nested,
      tokenDetails: { openbitfunModelRequest: { attemptId: "one", version: 1, startedAt, outcome: "completed", usageKnown: true } },
    } });
    await app.wait(150);
    expect(app.shows("id:jbots-consumption-pop")).toBe(true);
    if (narrow) {
      const pop = app.layout("id:jbots-consumption-pop")!;
      const card = app.layout("id:chat-composer-surface")!;
      expect(pop.width > 0 && pop.height > 0 && pop.y >= 0).toBe(true);
      expect(pop.x >= card.x && pop.x + pop.width <= card.x + card.width).toBe(true);
    }
  });
}
