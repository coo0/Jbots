import { expect, open, test } from "nsh/test";
import type { TranscriptTurnView } from "../src/api";
import { blocksForSingleTurn, turnsBeforeLatestHandoff } from "../src/transcript/projection";
import { appendTranscriptQuote } from "../src/ui/TranscriptSelectionToolbar";
import { composerValue, createBackend, fleetDeviceRow, fleetObpHost, fleetSessionRow, openSession } from "./support";

const DESKTOP = { width: 1440, height: 900, platform: "macos" as const };
const HANDOFF_ID = "jbots_handoff_fixture";
const OLD_TEXT = "Old transcript marker, not in the summary.";
const SUMMARY = "Continue the Android reconnect work from the existing plan.";
const NOW = 1763000000000;

function handoffTurn(result: unknown, detailOmitted = false, success = true): TranscriptTurnView {
  return {
    turnId: HANDOFF_ID, turnIndex: 1, kind: "manual_compaction", status: "done", settled: true,
    user: { id: "handoff-user", text: "/handoff", timestampMs: NOW },
    startTimeMs: NOW, assistantTimestampMs: NOW,
    items: [{ kind: "tool", roundIndex: 0, tool: {
      id: "handoff-tool", name: "ContextCompression", status: "completed", result, detailOmitted, success,
    } }],
  };
}

const oldTurn: TranscriptTurnView = {
  turnId: "turn-old", turnIndex: 0, kind: "user_dialog", status: "done", settled: true,
  user: { id: "old-user", text: OLD_TEXT, timestampMs: NOW - 1 },
  startTimeMs: NOW - 1, assistantTimestampMs: NOW - 1, items: [],
};

function mockHandoff(support: "present" | "busy" | "absent" | "legacy" | "legacy-descriptor" | "unknown" | "lost-reply" | "lost-failure" | "stale-generation" | "active_goal" | "pending_decision" | "active_work") {
  const backend = createBackend();
  const base = backend.handlers["openbitfun.invoke"]!;
  const commands: Record<string, unknown>[] = [];
  const wholeReads: Record<string, unknown>[] = [];
  let generation = "initial";
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request = {} } = data as { action: string; request?: Record<string, unknown> };
    const ok = (value: unknown) => ({ ok: true, value, transport: "dev" });
    if (action === "list_session_commands") {
      if (support === "legacy") return { ok: false, error: `Command not found: ${action}` };
      if (support !== "absent") {
        return ok([{ id: "handoff", command: "/handoff", labelKey: "chat.slash.handoff",
          argHint: "[focus]", idleOnly: true, available: support !== "busy",
          ...(support === "legacy-descriptor" ? {} : { handoffGeneration: generation }) }]);
      }
    }
    if (action === "execute_session_command") {
      commands.push(request);
      if (["active_goal", "pending_decision", "active_work"].includes(support) && commands.length === 1) {
        return { ok: false, error: `session_busy: handoff_${support}: blocked` };
      }
      if (support === "unknown") return { ok: false, error: "unknown_session_command: handoff" };
      if ((support === "lost-failure" || support === "stale-generation") && commands.length === 1) {
        if (support === "stale-generation") generation = HANDOFF_ID;
        return { ok: false, error: "Handoff response lost" };
      }
      if (support === "lost-failure" && request.requestId === commands[0]?.requestId) {
        return { ok: false, error: "handoff_failed: previous attempt failed or was cancelled" };
      }
      if (support === "lost-reply" && commands.length === 2 && request.requestId === commands[0]?.requestId) {
        return ok({ id: "handoff", outcome: "compaction_started", turnId: HANDOFF_ID });
      }
      if (request.expectedGeneration !== generation) return { ok: false, error: "handoff_generation_changed: refresh session before retrying" };
      generation = HANDOFF_ID;
      if (support === "lost-reply" && commands.length === 1) return { ok: false, error: "Handoff response lost" };
      return ok({ id: "handoff", outcome: "compaction_started", turnId: HANDOFF_ID });
    }
    if (action === "get_session_transcript_view" && request.session_id === "session-1") {
      const whole = request.before_turn_index === 2 && request.tool_detail !== "summary";
      if (whole) wholeReads.push(request);
      const handoff = whole
        ? handoffTurn({ applied: true, handoffSummary: SUMMARY })
        : handoffTurn({ applied: true, handoffSummary: "Continue…" }, true);
      return ok({ sessionId: "session-1", mode: whole ? "before" : "full", hasEarlier: false,
        turns: whole ? [handoff] : generation !== "initial" ? [oldTurn, handoff] : [oldTurn] });
    }
    return base(data);
  };
  return { backend, commands, wholeReads };
}

test("handoff reuses the session catalog and forwards the full optional focus to the Fleet owner", async () => {
  const { backend, commands } = mockHandoff("present");
  const host = fleetObpHost(backend, {
    fleet: { protocol: 1, cursorState: {}, deviceId: "controller" },
    navigator: { revision: 1, full: true, removedDeviceIds: [], totals: { running: 0, unread: 0, waiting: 0 }, devices: [
      fleetDeviceRow("controller", "Controller", [], { isClientDevice: true }),
      fleetDeviceRow("session-owner", "Session owner", [{ workspaceId: "workspace-1", name: "Workspace",
        rootPath: "/workspace", kind: "local", sessions: [fleetSessionRow("session-owner", "workspace-1", "session-1", "Handoff fixture")] }],
      { hostKind: "desktop", state: "online" }),
    ] },
  });
  const app = await open("./fixtures/obpApp.tsx", { ...DESKTOP, host: { handlers: host.handlers } });
  await openSession(app, "Handoff fixture", { deviceId: "session-owner" });
  await app.waitFor(OLD_TEXT);
  await app.type("composer", "/hand");
  await app.waitFor("slash-command-handoff");
  await app.press("slash-command-handoff");
  await app.waitFor("Handoff started");
  const firstId = commands[0]?.requestId;
  expect(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(String(firstId))).toBe(true);
  expect(commands).toEqual([{
    sessionId: "session-1", workspaceId: "workspace-1", id: "handoff", requestId: firstId, expectedGeneration: "initial",
  }]);

  const focus = "继续安卓锁屏重连，保留 HTTP  及 Git HEAD";
  await app.type("composer", `/handoff ${focus}`);
  await app.submit("composer");
  await app.waitUntil(() => commands.length === 2);
  expect(commands[1]).toMatchObject({
    sessionId: "session-1", workspaceId: "workspace-1", id: "handoff", arg: focus, expectedGeneration: HANDOFF_ID,
  });
  expect(commands[1]?.requestId).not.toBe(firstId);
  const routed = host.fleetCalls.filter(call => ["list_session_commands", "execute_session_command"].includes(call.command));
  expect(routed.some(call => call.command === "list_session_commands")).toBe(true);
  expect(routed.every(call => call.target === "session-owner")).toBe(true);
  expect(host.fleetCalls.some(call => call.command === "submit_user_message")).toBe(false);
  expect(host.pageHostCalls).toEqual([]);
});

test("unsupported and busy hosts refuse handoff without sending it to the model", async () => {
  for (const support of ["absent", "legacy", "legacy-descriptor", "busy", "unknown"] as const) {
    const { backend, commands } = mockHandoff(support);
    const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
    await openSession(app, "NSH skeleton");
    await app.waitFor(OLD_TEXT);
    const draft = "/handoff 重点继续安卓锁屏重连";
    await app.type("composer", draft);
    await app.submit("composer");
    await app.waitFor(support === "busy" ? "Handoff is not available right now. Wait until the session is idle and try again."
      : "This session or its device does not support /handoff.");
    expect(commands.length).toBe(support === "unknown" ? 1 : 0);
    expect(backend.actions()).not.toContain("submit_user_message");
    expect(composerValue(app)).toBe(draft);
  }
});

test("handoff identifies in-flight blockers and preserves the draft until a fresh attempt", async () => {
  for (const [support, notice] of [
    ["active_goal", "Pause the active goal before handoff. Progress and budget will be preserved."],
    ["pending_decision", "Resolve pending approvals or questions before handoff."],
    ["active_work", "Wait for active tools or foreground tasks to finish before handoff."],
  ] as const) {
    const { backend, commands } = mockHandoff(support);
    const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
    await openSession(app, "NSH skeleton");
    await app.waitFor(OLD_TEXT);
    await app.type("composer", "/handoff ongoing work");
    await app.submit("composer");
    await app.waitFor(notice);
    expect(composerValue(app)).toBe("/handoff ongoing work");
    await app.submit("composer");
    await app.waitFor("Handoff started");
    expect(commands[1]?.requestId).not.toBe(commands[0]?.requestId);
    expect(backend.actions()).not.toContain("submit_user_message");
  }
});

test("retrying a lost handoff reply preserves the draft, UUID and original generation", async () => {
  const { backend, commands } = mockHandoff("lost-reply");
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.waitFor(OLD_TEXT);
  const draft = "/handoff 继续安卓锁屏重连";
  await app.type("composer", draft);
  await app.submit("composer");
  await app.waitFor("Handoff response lost");
  expect(composerValue(app)).toBe(draft);
  expect(commands[0]?.expectedGeneration).toBe("initial");

  await app.submit("composer");
  await app.waitFor("Handoff started");
  expect(commands).toEqual([commands[0], commands[0]]);

  await app.type("composer", draft);
  await app.submit("composer");
  await app.waitUntil(() => commands.length === 3);
  expect(commands[2]).toMatchObject({ arg: "继续安卓锁屏重连", expectedGeneration: HANDOFF_ID });
  expect(commands[2]?.requestId).not.toBe(commands[0]?.requestId);
  expect(backend.actions()).not.toContain("submit_user_message");
});

test("terminal handoff rejections clear the pending request without clearing the draft", async () => {
  for (const [support, error, generation] of [
    ["lost-failure", "handoff_failed: previous attempt failed or was cancelled", "initial"],
    ["stale-generation", "handoff_generation_changed: refresh session before retrying", HANDOFF_ID],
  ] as const) {
    const { backend, commands } = mockHandoff(support);
    const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
    await openSession(app, "NSH skeleton");
    await app.waitFor(OLD_TEXT);
    const draft = "/handoff 继续验证";
    await app.type("composer", draft);
    await app.submit("composer");
    await app.waitFor("Handoff response lost");
    await app.submit("composer");
    await app.waitFor(error);
    expect(commands).toEqual([commands[0], commands[0]]);
    expect(composerValue(app)).toBe(draft);

    await app.submit("composer");
    await app.waitFor("Handoff started");
    expect(commands[2]?.requestId).not.toBe(commands[0]?.requestId);
    expect(commands[2]?.expectedGeneration).toBe(generation);
    expect(backend.actions()).not.toContain("submit_user_message");
  }
});

test("a successful handoff stays in the same transcript and reads the complete summary only on expansion", async () => {
  const { backend, wholeReads } = mockHandoff("present");
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.waitFor(OLD_TEXT);
  await app.type("composer", "/handoff");
  await app.submit("composer");
  await app.waitFor(`id:handoff-divider-${HANDOFF_ID}`);
  expect(app.shows(OLD_TEXT)).toBe(true);
  expect(app.shows(SUMMARY)).toBe(false);
  expect(wholeReads).toEqual([]);
  await app.press(`id:handoff-summary-toggle-${HANDOFF_ID}`);
  await app.waitFor(SUMMARY);
  expect(wholeReads).toMatchObject([{ session_id: "session-1", workspace_id: "workspace-1", limit: 1, before_turn_index: 2 }]);
  await app.press(`id:handoff-summary-toggle-${HANDOFF_ID}`);
  await app.waitFor(`id:handoff-summary-${HANDOFF_ID}`, { state: "gone" });
  expect(backend.actions()).not.toContain("submit_user_message");
});

test("only settled, successful handoff turns with a usable summary produce a divider", () => {
  const result = { applied: true, handoffSummary: SUMMARY };
  const turn = handoffTurn(JSON.stringify(result));
  const rows = (view: TranscriptTurnView) => blocksForSingleTurn({ key: "turn", sessionKey: "session-1", turn: view }, false, new Set());
  expect(rows(turn).map(row => row.kind)).toEqual(["handoff"]);
  for (const rejected of [
    { ...turn, status: "active", settled: false }, { ...turn, status: "failed" }, { ...turn, status: "cancelled" },
    { ...turn, turnId: "compact-turn" }, handoffTurn({ ...result, applied: false }),
    handoffTurn(result, false, false), handoffTurn({ applied: true }), handoffTurn("invalid JSON"),
  ]) {
    expect(rows(rejected).some(row => row.kind === "handoff")).toBe(false);
    expect([...turnsBeforeLatestHandoff([oldTurn, rejected])]).toEqual([]);
  }
});

test("ten handoffs keep one ordered timeline; a failed handoff does not lock the current segment", () => {
  const result = { applied: true, handoffSummary: SUMMARY };
  const history = Array.from({ length: 10 }, (_, i) => [
    { ...oldTurn, turnId: `work-${i}`, turnIndex: 2 * i },
    { ...handoffTurn(result, true), turnId: `${HANDOFF_ID}-${i}`, turnIndex: 2 * i + 1 },
  ]).flat();
  const active = { ...oldTurn, turnId: "current", turnIndex: 20 };
  const failed = { ...handoffTurn(result, false, false), turnId: `${HANDOFF_ID}-failed`, turnIndex: 21 };
  const archived = turnsBeforeLatestHandoff([...history, active, failed]);
  expect([...archived]).toEqual(history.slice(0, -1).map(turn => turn.turnId));
  expect(archived.has(history[history.length - 1]!.turnId)).toBe(false);
  expect(archived.has(active.turnId)).toBe(false);
  expect(archived.has(failed.turnId)).toBe(false);
});

test("an explicit history quote adds only the selected excerpt and its original turn", () => {
  const draft = appendTranscriptQuote("Existing draft", "transcript marker\r\nsecond line", {
    sessionKey: "owner/session-1", turnId: oldTurn.turnId,
  });
  expect(draft).toBe("Existing draft\n\n> Source: session owner/session-1 · turn turn-old\n> transcript marker\n> second line\n\n");
  expect(draft).not.toContain(OLD_TEXT);
  expect(draft).not.toContain(SUMMARY);
});

test("history keeps its missing image and old prompts read-only, while the current turn stays actionable", async () => {
  const backend = createBackend();
  const base = backend.handlers["openbitfun.invoke"]!;
  const archived = { ...oldTurn, user: { ...oldTurn.user, images: [{ name: "expired.png", imagePath: "/repo/expired.png" }] } };
  const earlierFailure = { ...oldTurn, turnId: "old-failure", turnIndex: 1, status: "failed", error: "Fixture failure",
    user: { ...oldTurn.user, id: "failed-user", text: "Prior failed task" } };
  const boundary = { ...handoffTurn({ applied: true, handoffSummary: SUMMARY }), turnIndex: 2 };
  const current = { ...oldTurn, turnId: "current-turn", turnIndex: 3, user: { ...oldTurn.user, id: "current-user", text: "Current segment text" } };
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request } = data as { action: string; request?: Record<string, unknown> };
    if (action === "get_session_transcript_view" && request?.session_id === "session-1") {
      return { ok: true, value: { sessionId: "session-1", mode: "full", hasEarlier: false,
        turns: [archived, earlierFailure, boundary, current] }, transport: "dev" };
    }
    if (action === "read_file_content" && request?.filePath === "/repo/expired.png") {
      return { ok: false, error: "File not found" };
    }
    return base(data);
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.waitFor(`id:handoff-divider-${HANDOFF_ID}`);
  await app.waitFor("Image not found: expired.png");
  await app.waitFor("Current segment text");
  expect(app.shows("id:message-actions-turn-old")).toBe(false);
  expect(app.shows("retry-turn-old-failure")).toBe(false);
  await app.press("id:message-actions-current-turn");
  await app.waitFor("Edit Message");
  await app.keyboard.press("escape");
  for (const turnId of [oldTurn.turnId, current.turnId]) {
    await app.host.send("openbitfun.event", { event: "permission://event", payload: { event: "asked", request: {
      sessionId: "session-1", requestId: `approval-${turnId}`, action: "Read", resources: ["README.md"],
      displayMetadata: { acpTurnId: turnId },
    } } });
  }
  await app.waitFor("allow-once-approval-current-turn");
  expect(app.shows("allow-once-approval-turn-old")).toBe(false);
  expect(backend.actions()).not.toContain("submit_user_message");
  expect(backend.actions()).not.toContain("respond_permission");
});

test("opening an older message search hit reads earlier history without sending a message", async () => {
  const snippet = "historical-handoff-search-needle";
  const archived = { ...oldTurn, user: { ...oldTurn.user,
    text: `${OLD_TEXT}\n${"Earlier work stays in the transcript. ".repeat(25)}\n${snippet}`,
  } };
  const result = `id:global-search-item-message:workspace-1:session-1:${archived.turnId}:${snippet}`;
  const backend = createBackend({ sessionSearch: [{ kind: "message", matchedField: "content", sessionId: "session-1",
    sessionTitle: "NSH skeleton", turnId: archived.turnId, snippet, archived: false, updatedAtMs: NOW, score: 1 }] });
  const base = backend.handlers["openbitfun.invoke"]!;
  const earlierReads: unknown[] = [];
  // A settled tail of ten turns keeps the idle backfill from preempting the search.
  const tail = [handoffTurn({ applied: true, handoffSummary: SUMMARY }), ...Array.from({ length: 9 }, (_, i) => ({
    ...oldTurn, turnId: `new-turn-${i}`, turnIndex: i + 2,
    user: { ...oldTurn.user, id: `new-user-${i}`, text: `Current segment message ${i}` },
  }))];
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request } = data as { action: string; request?: Record<string, unknown> };
    if (action !== "get_session_transcript_view" || request?.session_id !== "session-1") return base(data);
    const before = request.before_turn_index;
    if (before !== undefined) earlierReads.push(before);
    return { ok: true, value: { sessionId: "session-1", mode: before === undefined ? "full" : "before",
      hasEarlier: before === undefined, turns: before === undefined ? tail : [archived] }, transport: "dev" };
  };
  const app = await open("../App.tsx", { ...DESKTOP, host: { handlers: backend.handlers } });
  await openSession(app, "NSH skeleton");
  await app.waitFor("Current segment message 8");
  expect(earlierReads).toEqual([]);
  await app.press("global-search-trigger");
  await app.press("id:global-search-scope-content");
  await app.type("global-search-input", "historical-handoff");
  // The input value and the result description are not pressable result rows.
  await app.waitFor(result);
  await app.press(result);
  await app.waitFor("global-search-dialog", { state: "gone" });
  // Paging alone leaves this long message collapsed; revealing the hit expands it.
  await app.waitFor("Show less");
  expect(app.texts().some(text => text.includes(OLD_TEXT))).toBe(true);
  expect(earlierReads).toEqual([1]);
  expect(app.shows("id:message-actions-turn-old")).toBe(false);
  expect(backend.actions()).not.toContain("submit_user_message");
});
