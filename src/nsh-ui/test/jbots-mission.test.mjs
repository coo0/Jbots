import assert from "node:assert/strict";
import test from "node:test";
import { isNewMissionEvent, matchesMissionDetail, missionEventMatches, missionPlanProblem, moveMissionPlanNode,
  parseMissionSlash, removeMissionPlanNode, updateMissionPlanItem } from "../src/jbots/shared/mission/model.ts";

test("Mission reserves exactly its own command and preserves the multiline objective", () => {
  assert.equal(parseMissionSlash("/missionary"), null);
  assert.equal(parseMissionSlash("notes /mission pause"), null);
  assert.deepEqual(parseMissionSlash(" /MISSION\n Build it\nThen verify it "), {
    kind: "create", mode: "confirm", objective: "Build it\nThen verify it",
  });
  assert.deepEqual(parseMissionSlash("/mission auto verify the project"), {
    kind: "create", mode: "auto", objective: "verify the project",
  });
  assert.deepEqual(parseMissionSlash("/mission create pause the old service"), {
    kind: "create", mode: "confirm", objective: "pause the old service",
  });
});

test("Mistyped control arguments never fall through to creating a Mission", () => {
  for (const control of ["approve", "pause", "resume"]) {
    assert.deepEqual(parseMissionSlash(`/mission ${control}`), { kind: "control", action: control });
    assert.deepEqual(parseMissionSlash(`/mission ${control} other`), { kind: "invalid" });
  }
  for (const input of ["/mission", "/mission show", "/mission get"]) {
    assert.deepEqual(parseMissionSlash(input), { kind: "show" });
  }
  for (const input of ["/mission auto", "/mission show later", "/mission clear", "/mission terminate now"]) {
    assert.deepEqual(parseMissionSlash(input), { kind: "invalid" });
  }
});

test("Mission change notices require the owning device and session and ignore duplicate or older versions", () => {
  const target = { deviceId: "desktop", sessionId: "same-name" };
  assert.equal(missionEventMatches(target, "desktop", "same-name", true), true);
  assert.equal(missionEventMatches(target, "laptop", "same-name", true), false);
  assert.equal(missionEventMatches(target, "desktop", "other", true), false);
  assert.equal(missionEventMatches(target, "", "same-name", true), false);
  assert.equal(missionEventMatches({ ...target, deviceId: "" }, "", "same-name", false), true);
  assert.equal(isNewMissionEvent(12, 4), true);
  for (const old of [12, 11, undefined, NaN, 12.5]) assert.equal(isNewMissionEvent(old, 12), false);
});

test("Only a detail matching the visible Mission, revision, phase and task may be displayed", () => {
  const summary = { sessionId: "s", missionId: "m", revision: 6 };
  const selection = { phaseId: "p", taskId: "t" };
  const detail = { ...summary, phase: { id: "p" }, task: { id: "t" } };
  assert.equal(matchesMissionDetail(summary, detail, selection), true);
  for (const change of [{ sessionId: "other" }, { missionId: "cleared-and-replaced" }, { revision: 5 }, { revision: 7 },
    { phase: { id: "previous" } }, { task: { id: "previous" } }, { task: null }]) {
    assert.equal(matchesMissionDetail(summary, { ...detail, ...change }, selection), false);
  }
});

test("editing one plan node preserves dependencies, requirements, other phases and final checks", () => {
  const task = { id: "write", title: "Write", requirementIds: ["r"], dependsOn: ["read"], checks: [{ id: "c", acceptance: "Proof" }] };
  const sibling = { id: "read", title: "Read" };
  const first = { id: "p", title: "Draft", tasks: [sibling, task], checks: [], dependsOn: [] };
  const second = { id: "other", title: "Publish", tasks: [], dependsOn: ["p"] };
  const plan = { requirements: [{ id: "r" }], phases: [first, second], finalChecks: [{ id: "finish" }] };
  const changed = { ...task, title: "Write notes", checks: [{ id: "c", acceptance: "Verified notes" }] };
  const updated = updateMissionPlanItem(plan, first.id, changed);
  assert.deepEqual(updated, { ...plan, phases: [{ ...first, tasks: [sibling, changed] }, second] });
  assert.equal(updated.phases[1], second);
  assert.equal(first.tasks[1].title, "Write");
  assert.deepEqual(updateMissionPlanItem(plan, first.id, { ...first, title: "Edit phase" }), {
    ...plan, phases: [{ ...first, title: "Edit phase" }, second],
  });
});

const checklist = (id, kind = "review") => ({ id, kind, acceptance: `Review ${id}` });
const task = (id, requirementIds, dependsOn = []) => ({ id, title: id, dependsOn, requirementIds, checks: [checklist(`${id}-check`)] });
const phase = (id, tasks, dependsOn = []) => ({ id, title: id, dependsOn, tasks, checks: [checklist(`${id}-check`)] });
const read = task("read", ["requirements"]);
const write = task("write", ["reports"], [read.id]);
const verify = task("verify", ["reports"], [write.id]);
const independent = phase("publish", [task("send", ["reports"])]);
const draft = {
  requirements: [{ id: "requirements" }, { id: "reports" }],
  phases: [phase("prepare", [read, write]), phase("review", [verify], ["prepare"]), independent],
  finalChecks: [checklist("finish"), checklist("sign-off", "manual")],
};

test("dragging phases or moving tasks across phases preserves IDs, check objects and requirements", () => {
  const phaseMove = moveMissionPlanNode(draft, { phaseId: "publish" }, { phaseId: "prepare" }, false);
  assert.deepEqual(phaseMove.phases.map(row => row.id), ["publish", "prepare", "review"]);
  assert.equal(phaseMove.phases[0], independent);
  assert.equal(missionPlanProblem(phaseMove, true), null);
  const taskMove = moveMissionPlanNode(draft, { phaseId: "prepare", taskId: "write" }, { phaseId: "review", taskId: "verify" }, false);
  assert.deepEqual(taskMove.phases[1].tasks, [write, verify]);
  assert.equal(taskMove.phases[1].tasks[0], write);
  assert.equal(taskMove.finalChecks, draft.finalChecks);
  assert.equal(taskMove.requirements, draft.requirements);
  assert.deepEqual(draft.phases[0].tasks, [read, write]);
  assert.equal(missionPlanProblem(taskMove, true), null);
});

test("preflight rejects broken or backward dependencies, lost coverage, and saving empty phases", () => {
  assert.equal(missionPlanProblem(moveMissionPlanNode(draft, { phaseId: "review" }, { phaseId: "prepare" }, false)), "dependencyConflict");
  assert.equal(missionPlanProblem(moveMissionPlanNode(draft, { phaseId: "prepare", taskId: "write" }, { phaseId: "review" }, true)), "dependencyConflict");
  assert.equal(missionPlanProblem(removeMissionPlanNode(draft, { phaseId: "prepare", taskId: "write" })), "dependencyConflict");
  const empty = removeMissionPlanNode(draft, { phaseId: "publish", taskId: "send" });
  assert.equal(missionPlanProblem(empty), null);
  assert.equal(missionPlanProblem(empty, true), "incompletePlan");
  const coverage = { ...draft, phases: [phase("first", [read]), independent] };
  assert.equal(missionPlanProblem(removeMissionPlanNode(coverage, { phaseId: "first" })), "uncoveredRequirement");
});
