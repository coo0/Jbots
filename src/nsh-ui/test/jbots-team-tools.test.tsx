import { expect, test } from "nsh/test";
import type { ToolCallView } from "../src/format";
import { currentLocale } from "../src/i18n";
import { teamToolKind, teamToolSummary } from "../src/jbots/shared/team/toolSummary";
import { persistedToolState, toolTargetOf, toolTitleOf } from "../src/ui/toolCards";

const memberId = "6418ae67-b96d-4a19-b4c6-db91f6cb026c";
const taskId = "56d93dc7-d4dd-404a-a657-2756f7c575c3";
const memberName = (id: string) => id === memberId ? "Android" : undefined;
const step = (name: string, input: unknown, extra?: Partial<ToolCallView>): ToolCallView => ({
  name, input, detail: `teamId: ${memberId}`, status: "completed", ...extra,
});
const details = (call: ToolCallView) => teamToolSummary(call, teamToolKind(call.name)!, memberName, true).lines;

function english(run: () => void) {
  const previous = currentLocale();
  currentLocale.set("en-US");
  try { run(); } finally { currentLocale.set(previous); }
}

test("native team cards summarize batch and legacy dispatch without identifiers", () => english(() => {
  const task = { memberId, objective: "Verify reconnect", dependencies: [taskId] };
  const call = step("dispatch_team_task", { tasks: [task, { ...task, objective: "Check battery usage" }] }, {
    result: { teamId: memberId, revision: 42, objectIds: [taskId, memberId] },
  });
  expect(toolTitleOf(call, "completed")).toBe("Dispatch team tasks");
  expect(toolTargetOf(call, undefined, memberName)).toBe("Tasks: 2 · Android");
  expect(details(call)).toEqual(["Android · Verify reconnect", "Android · Check battery usage"]);
  expect(toolTargetOf(step(call.name, task), undefined, memberName)).toBe("Android · Verify reconnect");
  expect(toolTargetOf(step(call.name, task))).toBe("Verify reconnect");
  expect(toolTargetOf(step(call.name, undefined))).toBe("");
}));

test("technical review shows separate decisions only once the operation completes", () => english(() => {
  const input = { reviews: [{ taskId, version: 2, passed: true, note: "Verified on desktop" },
    { taskId: memberId, version: 1, passed: false, note: "Add missing evidence" }] };
  const call = step("review_team_task", input);
  expect(toolTargetOf(call)).toBe("Reviews: 2");
  expect(details(call)).toEqual(["Technical review passed · Verified on desktop", "Changes requested · Add missing evidence"]);
  expect(details({ ...call, status: "running" })).toEqual(["Verified on desktop", "Add missing evidence"]);
}));

test("team reads and reports render only readable snapshot and report fields", () => english(() => {
  const view = step("get_team_view", {}, { resultForAssistant: JSON.stringify({ teamId: taskId,
    members: [{ memberId, name: "Android", responsibility: "Mobile" }],
    tasks: [{ taskId, spec: { memberId, objective: "Reconnect" }, state: "blocked", effectError: "Device offline" }],
  }) });
  expect(toolTargetOf(view)).toBe("Members: 1 · Tasks: 1");
  expect(details(view)).toEqual(["Android · Mobile", "Android · Reconnect · Blocked · Device offline"]);
  expect(toolTargetOf(step("report_team_task", { type: "delivery", summary: "Ready for verification", checks: [taskId] })))
    .toBe("Delivery · Ready for verification");
  expect(toolTargetOf(step("report_team_task", { type: "blocked", summary: "No device attached" })))
    .toBe("Blocker · No device attached");
}));

test("team errors survive redaction, and real approval tools are not overridden", () => english(() => {
  const call = step("review_team_task", { reviews: [{ taskId, passed: true, note: "This was not accepted" }] }, {
    status: "failed", error: `Delivery ${taskId} changed; refresh the team.`, result: { objectIds: [memberId] },
  });
  expect(persistedToolState(call)).toBe("failed");
  expect(toolTargetOf(call)).toBe("Delivery [ID] changed; refresh the team.");
  expect(details(call)).toEqual(["Delivery [ID] changed; refresh the team."]);
  const approval = step("add_team_member", { members: [{ name: "Android" }] }, { status: "confirmation" });
  expect(teamToolKind(approval.name)).toBe(undefined);
  expect(persistedToolState(approval)).toBe("confirmation");
}));
