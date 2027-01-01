import "./fixtures/installJBotsSidebarShell";
import { expect, test } from "nsh/test";
import { assignmentOf, recordReport } from "../src/jbots/shared/team/TaskBubble";
import { turnToText } from "../src/format";
import { blocksForLiveTurn, blocksForSingleTurn } from "../src/transcript/projection";

const session = "device/jbots-team-member-9b381161-585a-43b5-9176-a3886416cdef";
const task = "6418ae67-b96d-4a19-b4c6-db91f6cb026c";
const id = `jbots_team_${task}_1`;
const text = "**盘点**\n\n核对项目\n\n范围：src\n\n验收要求：\n- 路径\n- 依据";
const legacy = `Team task ${task} (attempt 1). Objective: 核对项目
Request: 盘点
Write scope: ["src"]
Checks: ["路径", "依据"]
Use relative paths in the Team workspace. This is a read-only task. Report through the structured Team report channel; final text alone does not deliver the task.`;
const fields = { title: "盘点", objective: "核对项目", scope: ["src"], checks: ["路径", "依据"] };

test("member assignment reads structured metadata and both transcript formats", () => {
  const card = { ...fields, kind: "code" };
  expect(assignmentOf(session, id, text, { jbotsTeamTask: card })).toEqual(card);
  expect(assignmentOf(session, id, text)).toEqual(fields);
  expect(assignmentOf(session, id, legacy)).toEqual({ ...fields, kind: "analysis" });
});

test("ordinary messages, mismatched attempts and malformed history retain the user bubble", () => {
  expect(assignmentOf("device/session", id, text)).toBe(undefined);
  expect(assignmentOf(session, "ordinary", legacy)).toBe(undefined);
  expect(assignmentOf(session, id, legacy.replace("attempt 1", "attempt 2"))).toBe(undefined);
  expect(assignmentOf(session, id, legacy.replace('["src"]', '[bad]'))).toBe(undefined);
});

test("a settled member turn alone never proves delivery", () => {
  const turn = { turnId: id, kind: "user_dialog", status: "done", settled: true, user: { text }, items: [] };
  const row = blocksForSingleTurn({ key: id, sessionKey: session, turn }, false, new Set())[0];
  expect(row.kind === "user" && row.assignment).toEqual(fields);
});

test("only actual report calls update the card; delivery is not approval", () => {
  const card = assignmentOf(session, id, text)!;
  const call = { name: "report_team_task", status: "completed", input: { type: "delivery" } };
  recordReport(card, call);
  recordReport(card, { ...call, name: "other", success: true });
  expect(card.report).toBe(undefined);
  recordReport(card, { ...call, input: { type: "progress" } }, true);
  expect(card.report).toBe("progress");
  recordReport(card, { ...call, success: false });
  expect(card.report).toBe("failed");
  recordReport(card, { ...call, success: true, input: { type: "blocked" } });
  expect(card.report).toBe("blocked");
  recordReport(card, { ...call, success: true });
  expect(card.report).toBe("delivery");
});

test("team wake does not impersonate a user in saved or live transcripts", () => {
  const notification = "Team member results are ready for supervisor review.";
  const lead = "device/supervisor";
  const wakeId = `jbots_lead_wake_${task}`;
  for (const turnId of [wakeId, id, "ordinary-turn"]) {
    const ordinary = turnId !== wakeId;
    const turn = { turnId, kind: "user_dialog", status: "done", settled: true, user: { text: notification },
      items: [{ kind: "text", id: "answer", text: "I checked the delivery.", roundIndex: 0 }] };
    const saved = blocksForSingleTurn({ key: turnId, sessionKey: lead, turn }, false, new Set());
    expect(saved.some(row => row.kind === "user")).toBe(ordinary);
    expect(saved.some(row => row.kind === "text")).toBe(true);
    expect(turnToText(turn).includes(notification)).toBe(ordinary);

    const live = blocksForLiveTurn({ pane: 0, sessionKeyId: lead, liveTurnId: turnId, pendingTurnId: "",
      userPrompt: { text: notification, images: [] },
      liveDisplayBlocks: [{ kind: "liveText", key: "answer", roundId: "round-1", start: 0 }],
      awaitingResponse: false, trailingGroupAwaitingNext: false, waitingStartedAt: () => undefined,
      reserveFooterSpace: false, cardPrefix: "",
    });
    expect(live?.blocks.some(row => row.kind === "user")).toBe(ordinary);
    expect(live?.blocks.some(row => row.kind === "text")).toBe(true);
  }
});


test("structured rework keeps the exact returned version and source without trusting invalid feedback", () => {
  const revision = { source: "user", version: 3, feedback: "Verify the device again" };
  const card = { ...fields, kind: "code", revision };
  const next = `jbots_team_${task}_2`;
  expect(assignmentOf(session, next, text, { jbotsTeamTask: card })).toEqual(card);
  expect(assignmentOf(session, next, text, { jbotsTeamTask: { ...card, revision: { ...revision, source: "unknown" } } })?.revision).toBe(undefined);
});

test("a revision receipt with a legacy task card retains the readable feedback", () => {
  const next = `jbots_team_${task}_2`;
  const note = "主管退回 v1 · 第 2 次执行\n补充验收记录";
  const assignment = assignmentOf(session, next, `${text}\n\n${note}`, {
    jbotsTeamTask: { ...fields, kind: "analysis" }, jbotsTeamTurnReceipt: { revision: { version: 1 } },
  });
  expect(assignment?.checks.join("\n").includes(note)).toBe(true);
});
