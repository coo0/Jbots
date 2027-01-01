import { expect, open, test } from "nsh/test";
import type { MissionPlan, MissionView } from "../src/jbots/shared/mission/model";
import { clearComposer, composerValue, createBackend, openSession } from "./support";

const strip = "id:session-mission-strip";
const goal = "session-goal-strip";
const menu = "slash-command-mission";
const objective = "Deliver the verified release notes";
const finalReview: MissionView = {
  schemaVersion: 1, sessionId: "session-1", missionId: "mission-1", revision: 4,
  objective, step: "review_final", goalStatus: "active", sources: [],
  acceptedTasks: 2, totalTasks: 2, acceptedPhases: 1, totalPhases: 1,
  phases: [{ id: "release", title: "Release notes", accepted: true, acceptedTasks: 2, totalTasks: 2 }],
  allowedActions: ["pause"], acceptedTaskIds: ["write", "verify"], pendingChecks: [], evidence: [],
};

const check = { id: "smoke", kind: "manual", acceptance: "Verify the changelog" } as const;
const review = { id: "phase-review", kind: "review", acceptance: "Review phase work" } as const;
const plan: MissionPlan = {
  requirements: [{ id: "req-release", locator: "Release", text: "Publish release notes", acceptance: "Notes verified" }],
  finalChecks: [{ id: "final", kind: "review", acceptance: "Review the deliverable" },
    { ...check, id: "final-manual" }],
  phases: [{ id: "release", title: "Release notes", dependsOn: [], checks: [review], tasks: [{
    id: "write", title: "Write release notes", dependsOn: [], requirementIds: ["req-release"], checks: [check],
  }] }, { id: "publish", title: "Publish", dependsOn: [], checks: [{ ...review, id: "publish-review" }], tasks: [{
    id: "send", title: "Send release notes", dependsOn: [], requirementIds: ["req-release"], checks: [{ ...check, id: "send-check" }],
  }] }],
};
const suggestedPlan: MissionPlan = {
  ...plan, phases: [{ ...plan.phases[0]!, tasks: [{ ...plan.phases[0]!.tasks[0]!, title: "Write concise release notes" }] }, plan.phases[1]!],
};
const awaitingApproval: MissionView = {
  ...finalReview, step: "awaiting_approval", goalStatus: null, currentPhaseId: "release", currentTaskId: "write",
  allowedActions: ["approve", "adjust", "terminate"], acceptedTasks: 0, totalTasks: 2, acceptedPhases: 0, totalPhases: 2, acceptedTaskIds: [],
  phases: plan.phases.map(phase => ({ id: phase.id, title: phase.title, accepted: false, acceptedTasks: 0, totalTasks: phase.tasks.length })),
};

async function fixture(options: { unsupported?: boolean; refuseFirstCreate?: boolean; editable?: boolean; plan?: MissionPlan } = {}) {
  const backend = createBackend();
  const base = backend.handlers["openbitfun.invoke"]!;
  const requests: Record<string, unknown>[] = [];
  let view: MissionView | null = null;
  let draft = options.plan ?? plan;
  let refuse = options.refuseFirstCreate;
  const ok = (value: unknown) => ({ ok: true, value, transport: "dev" });
  backend.handlers["openbitfun.invoke"] = data => {
    const { action, request } = data as { action: string; request: Record<string, unknown> };
    if (action === "get_session_thread_goal") return ok({ goal: {
      goalId: "goal-1", sessionId: request.sessionId, objective: "Ordinary goal", status: "active", tokensUsed: 0,
    } });
    if (action !== "jbots_mission") return base(data);
    requests.push(request);
    if (options.unsupported) return { ok: false, error: "Command not found: jbots_mission" };
    if (request.command === "get") {
      if (view && request.phaseId) {
        const phase = draft.phases.find(row => row.id === request.phaseId);
        return ok({ ...view, draftPlan: undefined, draftPreview: undefined, phase, task: phase?.tasks.find(row => row.id === request.taskId) });
      }
      return ok(view?.step === "awaiting_approval" && !request.taskId && options.editable ? { ...view, draftPlan: draft } : view);
    }
    if (request.command === "create") {
      if (view) return { ok: false, error: "Validation error: Clear the previous Mission before starting another" };
      if (refuse) {
        refuse = false;
        return { ok: false, error: "Planning temporarily unavailable" };
      }
      view = { ...finalReview, revision: requests.length + 4, sources: request.sources as MissionView["sources"] };
      return ok(view);
    }
    if (request.command === "control" && view && request.expectedRevision === view.revision) {
      const revision = view.revision + 1;
      switch (request.action) {
        case "adjust":
          draft = request.plan as MissionPlan;
          view = { ...view, revision, totalPhases: draft.phases.length,
            totalTasks: draft.phases.reduce((count, phase) => count + phase.tasks.length, 0),
            phases: draft.phases.map(phase => ({ id: phase.id, title: phase.title, accepted: false, acceptedTasks: 0, totalTasks: phase.tasks.length })) };
          return ok(view);
        case "apply_preview":
        case "discard_preview":
          if (!view.draftPreview || "plan" in request) break;
          if (request.action === "apply_preview") draft = view.draftPreview;
          view = { ...awaitingApproval, revision };
          return ok(view);
        case "approve":
          view = { ...view, revision, step: "execute_task", goalStatus: "active", allowedActions: ["pause", "terminate"] };
          return ok(view);
        case "pause":
          view = { ...view, revision, goalStatus: "paused", allowedActions: ["resume"] };
          return ok(view);
        case "retry":
          view = { ...awaitingApproval, revision };
          return ok(view);
        case "confirm_evidence":
          view = { ...view, revision, pendingChecks: [], evidence: [{ checkId: check.id, kind: "user_confirmation", summary: String(request.summary) }] };
          return ok(view);
        case "terminate":
          view = { ...view, revision, step: "terminated", allowedActions: ["clear"] };
          return ok(view);
        case "clear":
          view = null;
          return ok({ ...finalReview, revision, step: "cleared" });
      }
    }
    return { ok: false, error: "Unexpected Mission request" };
  };
  const app = await open("./fixtures/jbotsToolbarApp.tsx", {
    width: 1440, height: 900, platform: "linux", host: { handlers: backend.handlers },
  });
  await openSession(app, "NSH skeleton");
  await app.waitFor(goal);
  return { app, backend, requests, setView: (next: MissionView) => { view = next; }, publish: async (next: MissionView) => {
    view = next;
    await app.host.send("openbitfun.event", {
      event: "agentic://mission-updated", payload: { sessionId: next.sessionId, missionId: next.missionId, revision: next.revision },
    });
    await app.waitFor(strip);
  } };
}

test("Mission menu stages the command and a refused create preserves its document and draft", async () => {
  const { app, requests, backend } = await fixture({ refuseFirstCreate: true });
  expect(requests[0]).toEqual({ command: "get", sessionId: "session-1", workspaceId: "workspace-1" });
  await app.type("composer", "/miss");
  await app.waitFor(menu);
  await app.press(menu);
  expect(composerValue(app)).toBe("/mission ");
  expect(requests.some(request => request.command === "create")).toBe(false);

  const draft = `/mission ${objective} `;
  await clearComposer(app);
  await app.type("composer", `${draft}@read`);
  await app.waitFor("mention-option-README.md");
  await app.press("mention-option-README.md");
  const attachment = "file-attachment-README.md";
  await app.waitFor(attachment);
  await app.submit("composer");
  await app.waitFor("Planning temporarily unavailable");
  expect(composerValue(app)).toBe(draft);
  expect(app.shows(attachment)).toBe(true);
  expect(app.shows(goal)).toBe(true);

  await app.submit("composer");
  await app.waitFor("session-mission-details");
  await app.press(strip);
  expect(app.shows("session-mission-details")).toBe(false);
  await app.waitFor(strip);
  expect(composerValue(app)).toBe("");
  expect(app.shows(attachment)).toBe(false);
  expect(app.shows(goal)).toBe(false);
  expect(app.texts().some(text => text.includes("Final acceptance"))).toBe(true);
  expect(backend.actions()).not.toContain("submit_user_message");
  const creates = requests.filter(request => request.command === "create");
  expect(creates.length).toBe(2);
  expect(creates[0]).toEqual({ command: "create", sessionId: "session-1", workspaceId: "workspace-1", mode: "confirm", objective,
    sources: [{ path: "README.md", label: "README.md" }], operationId: creates[0]!.operationId });
  expect(typeof creates[0]!.operationId).toBe("string");
  expect(creates[1]).toEqual(creates[0]);
});

test("a Mission invalidation replaces ordinary Goal and the native control sends the visible revision", async () => {
  const { app, requests, setView } = await fixture();
  setView({ ...finalReview, revision: 5 });
  await app.host.send("openbitfun.event", {
    event: "agentic://mission-updated", payload: { sessionId: "session-1", missionId: "mission-1", revision: 5 },
  });
  await app.waitFor(strip);
  await app.press(strip);
  expect(app.shows(goal)).toBe(false);
  await app.waitFor("id:mission-pause");
  await app.press("id:mission-pause");
  await app.waitFor("id:mission-resume");
  const control = requests.find(request => request.command === "control")!;
  expect(control).toEqual({ command: "control", action: "pause", sessionId: "session-1", workspaceId: "workspace-1",
    missionId: "mission-1", expectedRevision: 5, operationId: control.operationId });
  expect(typeof control.operationId).toBe("string");
});

test("an older host keeps ordinary Goal and never sends /mission as a chat turn", async () => {
  const { app, backend, requests } = await fixture({ unsupported: true });
  await app.type("composer", "/mission");
  expect(app.shows(menu)).toBe(false);
  await app.submit("composer");
  await app.waitFor("Mission is unavailable on this device or in this session.");
  expect(composerValue(app)).toBe("/mission");
  expect(app.shows(goal)).toBe(true);
  expect(requests.every(request => request.command === "get")).toBe(true);
  expect(backend.actions()).not.toContain("submit_user_message");
});

test("the inline draft previews all phases, preserves edits on collapse, and executes the current phase only after approval", async () => {
  const { app, publish, requests } = await fixture({ editable: true });
  await publish(awaitingApproval);
  expect(app.shows("session-mission-details")).toBe(false);
  expect(requests.some(request => request.phaseId)).toBe(false);
  await app.press(strip);
  await app.waitFor("id:mission-task-write");
  await app.waitFor("id:mission-draft-phase-publish");
  expect(requests.some(request => request.phaseId)).toBe(false);
  expect(app.shows(check.acceptance)).toBe(false);
  await app.press("id:mission-task-write");
  await app.waitFor(check.acceptance);
  const readsBeforeEditing = requests.filter(request => request.command === "get").length;
  await app.press("id:mission-adjust");
  await app.waitFor("id:mission-edit-title-write");
  expect(requests.filter(request => request.command === "get").length).toBe(readsBeforeEditing);
  await app.clear("id:mission-edit-title-write");
  await app.type("id:mission-edit-title-write", "Draft and verify notes");
  await app.press(strip);
  expect(requests.some(request => request.action === "adjust")).toBe(false);
  await app.press(strip);
  await app.waitFor("id:mission-edit-title-write");
  await app.press("id:mission-save-plan");
  await app.waitUntil(() => !app.shows("id:mission-edit-title-write") && app.enabled("id:mission-approve"));
  await app.waitFor("Draft and verify notes");
  expect(requests.some(request => "includePlan" in request)).toBe(false);
  const adjusted = requests.find(request => request.action === "adjust")!;
  expect(adjusted.expectedRevision).toBe(awaitingApproval.revision);
  expect(adjusted.plan).toEqual({ ...plan, phases: [{ ...plan.phases[0], tasks: [
    { ...plan.phases[0]!.tasks[0], title: "Draft and verify notes" },
  ] }, plan.phases[1]] });
  expect(requests.some(request => request.action === "approve")).toBe(false);
  await app.press("id:mission-approve");
  await app.waitFor("id:mission-pause");
  expect(requests.find(request => request.action === "approve")?.expectedRevision).toBe(awaitingApproval.revision + 1);
  await app.waitFor("id:mission-task-write");
  expect(app.shows("id:mission-task-send")).toBe(false);
});

test("adding a task requires user-entered acceptance and an existing requirement", async () => {
  const { app, publish, requests } = await fixture({ editable: true });
  await publish(awaitingApproval);
  await app.press(strip);
  await app.press("id:mission-adjust");
  await app.press("id:mission-add-task-release");
  const add = "id:mission-confirm-add-node";
  expect(app.enabled(add)).toBe(false);
  await app.type("id:mission-new-task-title", "Verify links");
  await app.type("id:mission-new-task-criterion", "Open the links in the notes");
  expect(app.enabled(add)).toBe(false);
  await app.press("Select an existing requirement");
  await app.press("Publish release notes");
  await app.press(add);
  await app.press("id:mission-save-plan");
  await app.waitUntil(() => requests.some(request => request.action === "adjust"));
  const submitted = requests.find(request => request.action === "adjust")!.plan as MissionPlan;
  expect(submitted.phases[0]?.tasks[1]).toEqual({ id: "user-task-1", title: "Verify links", dependsOn: [],
    requirementIds: ["req-release"], checks: [{ id: "user-check-1", kind: "review", acceptance: "Open the links in the notes" }] });
  expect(submitted.finalChecks).toEqual(plan.finalChecks);
  expect(requests.some(request => request.action === "confirm_evidence")).toBe(false);
});

test("dragging moves a task across phases and confirmed removal can clear an empty phase", async () => {
  const { app, publish, requests } = await fixture({ editable: true });
  await publish(awaitingApproval);
  await app.press(strip);
  await app.press("id:mission-adjust");
  await app.waitFor("id:mission-drag-send");
  // Desktop rows are 36 points. Drop Send before Write, three rows above its starting position.
  await app.drag("id:mission-drag-send", { y: -118 });
  await app.waitFor("Phases: 2 · Tasks: 2");
  expect(app.enabled("id:mission-save-plan")).toBe(false);
  await app.press("id:mission-phase-menu-publish");
  await app.press("Delete phase");
  await app.waitFor("id:mission-confirm-delete-node");
  expect(requests.some(request => request.action === "adjust")).toBe(false);
  await app.press("id:mission-confirm-delete-node");
  await app.press("id:mission-save-plan");
  await app.waitUntil(() => requests.some(request => request.action === "adjust"));
  const submitted = requests.find(request => request.action === "adjust")!.plan as MissionPlan;
  expect(submitted.phases).toEqual([{ ...plan.phases[0], tasks: [plan.phases[1]!.tasks[0], plan.phases[0]!.tasks[0]] }]);
});

for (const action of ["apply_preview", "discard_preview"] as const) {
  test(`${action} uses the visible revision without sending either plan`, async () => {
    const { app, publish, requests } = await fixture({ editable: true });
    const preview = { ...awaitingApproval, revision: 5, draftPreview: suggestedPlan, allowedActions: [action, "terminate"] } satisfies MissionView;
    await publish(preview);
    await app.press(strip);
    await app.waitFor("Write concise release notes");
    const other = action === "apply_preview" ? "discard_preview" : "apply_preview";
    expect(app.shows(`id:mission-${other}`)).toBe(false);
    expect(app.shows("id:mission-approve")).toBe(false);
    expect(app.shows("id:mission-adjust")).toBe(false);
    await app.press("id:mission-toggle-preview");
    await app.waitFor("Write release notes");
    await app.press("id:mission-toggle-preview");
    await app.waitFor("Write concise release notes");
    await app.press(`id:mission-${action}`);
    await app.waitFor("id:mission-approve");
    await app.waitFor(action === "apply_preview" ? "Write concise release notes" : "Write release notes");
    const control = requests.find(request => request.command === "control")!;
    expect(control).toEqual({ command: "control", action, sessionId: preview.sessionId,
      workspaceId: "workspace-1", missionId: preview.missionId, expectedRevision: 5, operationId: control.operationId });
    expect(typeof control.operationId).toBe("string");
  });
}

test("an incoming suggestion and its discard do not erase unsaved manual edits", async () => {
  const { app, publish, requests } = await fixture({ editable: true });
  await publish(awaitingApproval);
  await app.press(strip);
  await app.press("id:mission-adjust");
  const input = "id:mission-edit-title-write";
  const manualTitle = "My unpublished edit";
  await app.clear(input);
  await app.type(input, manualTitle);
  await publish({ ...awaitingApproval, revision: 5, draftPreview: suggestedPlan, allowedActions: ["discard_preview", "apply_preview", "terminate"] });
  await app.waitFor("id:mission-view-latest");
  expect(app.value(input)).toBe(manualTitle);
  expect(app.enabled("id:mission-save-plan")).toBe(false);
  await app.press("id:mission-view-latest");
  await app.waitFor("Write concise release notes");
  await app.press("id:mission-discard_preview");
  await app.waitFor("Write release notes");
  await app.press("id:mission-return-to-draft");
  await app.waitFor(input);
  expect(app.value(input)).toBe(manualTitle);
  expect(app.enabled("id:mission-save-plan")).toBe(false);
  expect(requests.some(request => request.action === "adjust")).toBe(false);
  await app.press("id:mission-cancel-edit");
  await app.waitFor("id:mission-adjust");
});

test("older projections do not guess missing plan data but still permit approval", async () => {
  const { app, publish, requests } = await fixture();
  await publish(awaitingApproval);
  await app.press(strip);
  await app.waitFor("This host does not provide an editable plan. You can still review and approve it.");
  expect(app.shows("id:mission-save-plan")).toBe(false);
  expect(app.shows("id:mission-adjust")).toBe(false);
  await app.press("id:mission-approve");
  await app.waitFor("id:mission-pause");
  expect(requests.some(request => request.action === "adjust")).toBe(false);
});

test("failed planning, manual acceptance, termination and explicit clearing stay inline", async () => {
  const { app, publish, requests } = await fixture();
  const planning: MissionView = { ...awaitingApproval, step: "planning", currentPhaseId: null, currentTaskId: null,
    phases: [], totalPhases: 0, totalTasks: 0, allowedActions: ["terminate"] };
  await publish(planning);
  await app.press(strip);
  await app.waitFor("session-mission-details");
  expect(app.shows("id:mission-retry")).toBe(false);
  await publish({ ...planning, revision: 5, blocker: "Planning failed", allowedActions: ["retry", "terminate"] });
  await app.waitFor("Planning failed");
  await app.press("id:mission-retry");
  expect(requests.find(request => request.action === "retry")?.expectedRevision).toBe(5);
  await app.waitFor("id:mission-approve");
  await publish({ ...awaitingApproval, revision: 7, step: "execute_task", allowedActions: ["confirm_evidence", "terminate"], pendingChecks: [check] });
  await app.waitFor("Confirm this check");
  await app.press("Confirm this check");
  await app.type("What did you verify?", "Verified on the release branch");
  await app.press("id:mission-submit-evidence");
  await app.press("id:mission-more");
  await app.waitFor("Verified on the release branch");
  await app.press("session-mission-menu");
  await app.press("mission-menu-terminate");
  await app.waitFor("id:mission-confirm-terminate");
  expect(requests.some(request => request.action === "terminate")).toBe(false);
  await app.press("id:mission-confirm-terminate");
  await app.waitFor("session-mission-menu");
  expect(app.shows("Verified on the release branch")).toBe(true);
  await app.press("session-mission-menu");
  await app.press("mission-menu-clear");
  await app.waitFor("id:mission-confirm-clear");
  expect(requests.some(request => request.action === "clear")).toBe(false);
  await app.press("id:mission-confirm-clear");
  await app.waitFor(goal);
  expect(app.shows(strip)).toBe(false);
});


test("Mission follows the active phase, never marks later or accepted tasks as running, and preserves scoped reads", async () => {
  const release = plan.phases[0]!;
  const draft = { ...plan, phases: [{ ...release, tasks: [...release.tasks,
    { ...release.tasks[0]!, id: "verify", title: "Verify links" },
    { ...release.tasks[0]!, id: "outline", title: "Draft outline" },
  ] }, plan.phases[1]!] };
  const { app, publish, requests } = await fixture({ plan: draft });
  const running: MissionView = {
    ...awaitingApproval, step: "execute_task", goalStatus: "active", allowedActions: ["pause"],
    activeTaskIds: ["write", "verify", "outline", "send"], acceptedTaskIds: ["outline"], acceptedTasks: 1, totalTasks: 4,
    phases: [{ ...awaitingApproval.phases[0]!, totalTasks: 3, acceptedTasks: 1 }, awaitingApproval.phases[1]!],
  };
  await publish(running);
  await app.press(strip);
  await app.waitFor("id:mission-running-write");
  await app.waitFor("id:mission-running-verify");
  await app.waitFor("id:mission-task-outline");
  expect(app.shows("id:mission-running-outline")).toBe(false);
  expect(requests.some(request => request.phaseId === "publish")).toBe(false);
  await app.press("id:mission-phase-publish");
  await app.waitFor("id:mission-task-send");
  expect(app.shows("id:mission-running-send")).toBe(false);
  await app.press("Full plan");
  await app.waitFor("id:mission-running-verify");
  await publish({ ...running, revision: 5, currentPhaseId: "publish", currentTaskId: "send", activeTaskIds: ["send"],
    acceptedTaskIds: ["write", "verify", "outline"], acceptedTasks: 3, acceptedPhases: 1,
    phases: [{ ...running.phases[0]!, accepted: true, acceptedTasks: 3 }, running.phases[1]!] });
  await app.waitFor("id:mission-running-send");
  expect(app.shows("id:mission-running-write")).toBe(false);
});

test("Mission shows one status while blocked, paused or awaiting confirmation and falls back only for old hosts", async () => {
  const { app, publish } = await fixture();
  const running: MissionView = { ...awaitingApproval, step: "execute_task", goalStatus: "active", allowedActions: ["pause"] };
  await publish(running);
  await app.press(strip);
  await app.waitFor("id:mission-running-write");
  await publish({ ...running, revision: 5, goalStatus: "blocked", allowedActions: ["resume"], blocker: "Missing input" });
  await app.waitFor("Blocked");
  await app.waitFor("id:mission-task-write");
  expect(app.texts().some(text => text.includes("Executing tasks"))).toBe(false);
  expect(app.shows("id:mission-running-write")).toBe(false);
  await publish({ ...running, revision: 6, goalStatus: "paused", allowedActions: ["resume"] });
  await app.waitFor("Paused");
  expect(app.shows("id:mission-running-write")).toBe(false);
  await publish({ ...running, revision: 7, goalStatus: "blocked", allowedActions: ["confirm_evidence"], pendingChecks: [check] });
  await app.waitFor("Awaiting verification");
  await app.waitFor("Confirm this check");
  expect(app.shows("id:mission-running-write")).toBe(false);
  await publish({ ...running, revision: 8, activeTaskIds: [] });
  await app.waitFor("id:mission-pause");
  await app.waitFor("id:mission-task-write");
  expect(app.shows("id:mission-running-write")).toBe(false);
  await publish({ ...running, revision: 9 });
  await app.waitFor("id:mission-running-write");
});


test("completed Mission can be cleared from the collapsed Goal-style menu before resending the draft", async () => {
  const { app, publish, requests } = await fixture();
  await publish({ ...finalReview, step: "delivered", goalStatus: "complete", allowedActions: ["clear"] });
  const draft = "/mission Next delivery";
  await app.type("composer", draft);
  await app.submit("composer");
  await app.waitFor("A Mission already exists. Use its … menu to clear it after completion or termination, then resend.");
  expect(composerValue(app)).toBe(draft);
  await app.press("session-mission-menu");
  await app.press("mission-menu-clear");
  await app.waitFor("id:mission-confirm-clear");
  expect(requests.some(request => request.action === "clear")).toBe(false);
  await app.press("id:mission-confirm-clear");
  await app.waitFor(goal);
  await app.submit("composer");
  await app.waitFor(strip);
  expect(composerValue(app)).toBe("");
});
