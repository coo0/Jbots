import { expect, open, test } from "nsh/test";
import type { UsageRow } from "../src/jbots/shared/usage/types";
import { createBackend, fleetDeviceRow, fleetObpHost, fleetSessionRow, openSession } from "./support";

for (const [kind, width, height] of [
  ["tablet", 800, 1280], ["tablet", 1280, 800], ["phone", 390, 844], ["phone", 844, 390],
] as const) {
  test(`remote ${kind} ${width}x${height} ${kind === "tablet" ? "shows both usage rings" : "keeps the phone composer"}`, async () => {
    const owner = "dev-a";
    const host = fleetObpHost(createBackend(), {
      fleet: { protocol: 1, cursorState: {}, deviceId: owner },
      navigator: {
        revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, waiting: 0, unread: 0 },
        devices: [fleetDeviceRow(owner, "Workstation", [{
          workspaceId: "workspace-1", name: "OpenBitFun", rootPath: "/repo", isHostCurrent: true,
          sessions: [fleetSessionRow(owner, "workspace-1", "session-1", "NSH skeleton")],
        }], { isClientDevice: true })],
      },
    });
    const targets: string[] = [];
    const send = host.handlers["openbitfun.obpSend"];
    host.handlers["openbitfun.obpSend"] = data => {
      const frame = JSON.parse((data as { frame: string }).frame);
      const request = frame.params?.args?.request;
      if (frame.params?.command !== "fleet_call" || request?.command !== "jbots_usage_list") return send(data);
      targets.push(request.target);
      const row: UsageRow = {
        sourceId: "supplier", name: "Workstation provider", modelIds: ["cfg-primary", "model-1"],
        template: "custom", state: "ready", severity: "normal", interval: 0, primary: 0,
        items: [{ remaining: 29.21, unit: "USD" }],
      };
      return [JSON.stringify({ jsonrpc: "2.0", id: frame.id, result: [row] })];
    };
    const app = await open("./fixtures/jbotsUsageMobileSessionApp.tsx", {
      width, height, platform: "android", host: { handlers: host.handlers },
    });
    await openSession(app, "NSH skeleton");
    await app.waitFor(kind === "phone" ? "text:Primary model" : "id:composer-action-capsule");
    await app.host.send("openbitfun.obpFrames", [JSON.stringify({ jsonrpc: "2.0", method: "event", params: {
      seq: 1, origin: owner, originInstance: "entry-a", event: "agentic://token-usage-updated",
      payload: { sessionId: "session-1", turnId: "t", inputTokens: 4100, maxContextTokens: 10000, isSubagent: false,
        ...(kind === "phone" ? { totalTokens: 4300, tokenDetails: { openbitfunModelRequest: {
          attemptId: "phone-request", version: 1, startedAt: new Date().toISOString(), outcome: "completed", usageKnown: true,
        } } } : {}) },
    } })]);
    if (kind === "phone") {
      await app.wait(150);
      expect(app.shows("id:jbots-consumption-pop")).toBe(false);
      expect(app.shows("id:jbots-context-capsule")).toBe(false);
      expect(app.shows("id:jbots-provider-capsule")).toBe(false);
      expect(app.shows("id:jbots-toolbar")).toBe(false);
      expect(targets).toEqual([]);
      return;
    }
    await app.waitFor("id:jbots-context-capsule");
    await app.waitUntil(() => app.accessibility("id:jbots-context-capsule")?.description?.includes("59%") === true);
    await app.waitFor("id:jbots-provider-capsule");
    expect(app.layout("id:jbots-context-capsule")!.x).toBeLessThan(app.layout("id:jbots-provider-capsule")!.x);
    expect([...new Set(targets)]).toEqual([owner]);
    const sendEvent = (seq: number, event: string, payload: Record<string, unknown>) =>
      app.host.send("openbitfun.obpFrames", [JSON.stringify({ jsonrpc: "2.0", method: "event", params: {
        seq, origin: owner, originInstance: "entry-a", event, payload,
      } })]);
    await sendEvent(2, "agentic://subagent-session-linked", {
      sessionId: "child", parentSessionId: "session-1", parentToolCallId: "spawn",
    });
    await sendEvent(3, "agentic://subagent-session-linked", {
      sessionId: "grandchild", parentSessionId: "child", parentToolCallId: "nested-spawn",
    });
    await sendEvent(4, "agentic://token-usage-updated", {
      sessionId: "grandchild", turnId: "child-turn", inputTokens: 8000, maxContextTokens: 10000,
      totalTokens: 9012, isSubagent: true,
      tokenDetails: { openbitfunModelRequest: {
        attemptId: "child-request", version: 1, startedAt: new Date().toISOString(), outcome: "completed", usageKnown: true,
      } },
    });
    await app.waitFor("id:jbots-consumption-pop");
    expect(app.accessibility("id:jbots-context-capsule")?.description?.includes("59%")).toBe(true);
    await app.press("id:jbots-provider-capsule");
    await app.waitFor("id:jbots-provider-detail");
    await app.waitFor("text:$29.21");
    await app.press("id:jbots-provider-capsule");
    const grip = "id:jbots-toolbar-grip";
    await app.waitFor(grip);
    for (const tool of ["git", "files", "terminal", "browser", "whiteboard", "space"]) {
      expect(app.shows(`id:jbots-toolbar-${tool}`)).toBe(true);
    }
    const y = app.layout(grip)!.y;
    await app.drag(grip, { y: 36 });
    await app.waitUntil(() => app.layout(grip)!.y > y);
    await app.press("id:jbots-toolbar-files");
    await app.waitFor("id:aux-pane-header");
  });
}
