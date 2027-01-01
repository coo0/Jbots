import { expect, open, test } from "nsh/test";
import type { TeamTask } from "../src/jbots/shared/team/store";
import { composerValue, createBackend, openSession } from "./support";

const mode = "id:jbots-team-mode";
const trigger = "id:jbots-toolbar-team";
const menu = "id:jbots-team-menu";
const primary = "id:primary-session-pane";
const secondary = "id:secondary-session-pane";
const binding = { sessionId: "session-1", epoch: 1 };
const member = {
  id: "android", name: "Android", responsibility: "Mobile", binding: { sessionId: "session-2", epoch: 1 }, ready: true, retired: false,
};

const reviewTask: TeamTask = {
  id: "android-check", spec: { memberId: "android", objective: "Verify reconnect", checks: ["Device smoke test"] },
  state: "awaiting_user", attempt: 2, note: null, commit: null, effectError: null,
  deliveries: [{ version: 3, attempt: 2, review: { passed: true, note: "Reviewed on desktop" }, feedback: null,
    evidence: { summary: "Reconnect is ready for a device test", sourceDigest: "source-3", artifactDigest: "artifact-3",
      artifacts: ["artifact-ref-3"], checks: ["Unit tests passed"] } }],
};

async function fixture(options: { active?: boolean; otherLead?: boolean; supported?: boolean; task?: TeamTask; otherTask?: TeamTask; missingDigest?: boolean; documentWarning?: string; coldMember?: boolean; blank?: boolean; failActivation?: boolean; turns?: unknown[] } = {}) {
  const backend = createBackend(options.blank ? { sessions: [] } : options.coldMember ? { sessions: [{
    sessionId: "session-1", sessionName: "NSH skeleton", workspaceId: "workspace-1",
    lastUpdated: 1763000000000, messageCount: 4, agentType: "Standard",
  }] } : {});
  const base = backend.handlers["openbitfun.invoke"]!;
  let lead = options.otherLead ? { sessionId: "session-2", epoch: 1 } : options.active ? binding : null;
  let revision = 1;
  let members: Record<string, typeof member> = options.active ? { android: member } : {};
  let task = options.task;
  let failActivation = options.failActivation;
  const firstSendOrder: string[] = [];
  const requests: Record<string, unknown>[] = [];
  let holdNextRead: ((reply: unknown) => Promise<unknown>) | undefined;
  backend.handlers["openbitfun.invoke"] = data => {
    const call = data as { action: string; request: Record<string, unknown> };
    if (call.action === "create_session" || call.action === "submit_user_message") firstSendOrder.push(call.action);
    if (options.turns && call.action === "get_session_transcript_view" && call.request.session_id === binding.sessionId) {
      return { ok: true, value: { sessionId: binding.sessionId, mode: "full", hasEarlier: false, turns: options.turns } };
    }
    if (call.action !== "jbots_team") return base(data);
    if (options.supported === false) return { ok: false, error: "Command not found: jbots_team" };
    const ok = (value: unknown) => ({ ok: true, value, transport: "dev" });
    const request = call.request;
    requests.push(request);
    if (request.inspect) return ok({ candidateDigest: options.missingDigest ? undefined : "a".repeat(64), text: "base · candidate\ndiff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+new\n" });
    if (request.documents || request.initializeDocuments) return ok({ text: "# Team\nReview sealed deliveries" });
    if (!request.sessionId) return ok({ canCreateTeam: !lead, leadSessionId: lead?.sessionId ?? null,
      memberSessions: Object.fromEntries(Object.values(members).map(m => [m.binding.sessionId, { id: m.id, name: m.name }])),
    });
    const mutation = request.mutation as { action: { type: string; name: string; responsibility: string; sessionId: string } } | undefined;
    if (mutation?.action.type === "activate") {
      firstSendOrder.push("activate");
      if (failActivation) {
        failActivation = false;
        return { ok: false, error: "Temporary team activation failure" };
      }
      lead = { ...binding, sessionId: mutation.action.sessionId };
    }
    if (mutation?.action.type === "remove_member") {
      members = {};
      revision++;
    }
    if (mutation?.action.type === "add_member" || mutation?.action.type === "edit_member") {
      members = { ...members, android: { ...member, name: mutation.action.name, responsibility: mutation.action.responsibility } };
      revision++;
    }
    if (task && (mutation?.action.type === "accept" || mutation?.action.type === "reject")) {
      task = { ...task, state: mutation.action.type === "accept" ? "integrating" : "queued" };
      revision++;
    }
    if (mutation) return ok({ documentWarning: options.documentWarning, revision, teamId: "team-1", objectId: task?.id ?? null });
    const isLead = lead?.sessionId === request.sessionId;
    const working = task?.state === "running" || task?.state === "integrating";
    const awaiting = task?.state === "awaiting_user";
    const memberRole = member.binding.sessionId === request.sessionId && members.android
      ? { member: { memberId: member.id, binding: member.binding } } : null;
    const reply = ok(!isLead ? {
      canCreateTeam: false,
      role: memberRole,
      team: memberRole ? { lead, dissolved: false } : null,
    } : {
      canCreateTeam: !lead,
      pendingUserCount: awaiting ? 1 : 0,
      taskCount: task ? 1 : 0, completedTaskCount: task?.state === "completed" ? 1 : 0,
      role: { lead },
      canAddMember: isLead,
      working,
      memberRows: Object.values(members).map(member => ({ member, state: awaiting ? "awaiting_user" : working ? "working" : task?.state === "queued" || task?.state === "technical_review" ? task.state : "idle" })),
      team: lead ? { id: "team-1", lead, revision, dissolved: false, members, tasks: task ? { [task.id]: task, ...(options.otherTask ? { [options.otherTask.id]: options.otherTask } : {}) } : {} } : null,
    });
    const hold = holdNextRead;
    holdNextRead = undefined;
    return hold ? hold(reply) : reply;
  };
  const app = await open("./fixtures/jbotsToolbarApp.tsx", {
    width: 1440, height: 900, platform: "linux", host: { handlers: backend.handlers },
  });
  if (!options.blank) {
    await openSession(app, "NSH skeleton");
    await app.waitFor(`${primary} >> text:Port the session list.`);
  }
  function holdRead() {
    return new Promise<() => void>((started, reject) => {
      const timer = setTimeout(() => reject(new Error("Team read did not start")), 5_000);
      holdNextRead = reply => new Promise(resolve => {
        clearTimeout(timer);
        started(() => resolve(reply));
      });
    });
  }
  return {
    app, backend, requests, holdRead, firstSendOrder,
    setLead: (next: typeof binding) => { lead = next; },
    setTask: (next: TeamTask) => { task = next; revision++; },
  };
}

const composer = "composer";

async function chooseTeam(app: Awaited<ReturnType<typeof fixture>>["app"]) {
  await app.press("label:agent-picker");
  await app.waitFor(mode);
  await app.press(mode);
  expect(app.shows("id:jbots-team-confirm")).toBe(false);
  expect(app.shows("label:Could not refresh the team.")).toBe(false);
}

test("a fresh session picks Team without a dialog, activates on first send and fences member intents", async () => {
  const { app, backend, requests, firstSendOrder } = await fixture();
  await app.hover("id:sidebar-workspace-row-workspace-1");
  await app.press("sidebar-new-session-workspace-1");
  await app.waitUntil(() => app.accessibility("id:sidebar-session-session-new")?.selected === true);
  await app.type(composer, "Plan the rollout");
  await chooseTeam(app);
  expect(composerValue(app, composer)).toBe("Plan the rollout");
  expect(requests).toEqual([{ workspaceId: "workspace-1" }]);
  expect(firstSendOrder).toEqual(["create_session"]);
  expect(app.shows(trigger)).toBe(false);
  await app.submit(composer);
  await app.waitUntil(() => backend.userMessages.length === 1);
  expect(firstSendOrder).toEqual(["create_session", "activate", "submit_user_message"]);
  expect(backend.calls.find(call => call.action === "submit_user_message")?.request).toMatchObject({
    sessionId: "session-new", text: "Plan the rollout", agentType: "Standard",
  });
  await app.waitFor(trigger);
  const activate = requests.find(request => request.mutation)!;
  const activationOp = (activate.mutation as { operationId: string }).operationId;
  expect(activationOp.length > 0).toBe(true);
  expect(activate).toEqual({
    sessionId: "session-new", workspaceId: "workspace-1", mutation: {
      operationId: activationOp, expectedTeamId: null, expectedRevision: 0,
      action: { type: "activate", sessionId: "session-new" },
    },
  });
  await app.press(trigger);
  await app.press("id:jbots-team-add");
  await app.type("id:jbots-team-member-name", "Android");
  await app.type("id:jbots-team-member-responsibility", "Mobile");
  await app.press("id:jbots-team-submit-member");
  await app.waitFor("id:jbots-team-member-android");
  const add = requests.filter(request => request.mutation)[1]!;
  const memberOp = (add.mutation as { operationId: string }).operationId;
  expect(memberOp.length > 0 && memberOp !== activationOp).toBe(true);
  expect(add).toEqual({
    sessionId: "session-new", workspaceId: "workspace-1", mutation: {
      operationId: memberOp, expectedTeamId: "team-1", expectedRevision: 1,
      action: { type: "add_member", name: "Android", responsibility: "Mobile" },
    },
  });
});

test("the workspace-only draft creates a real session once and preserves text if activation fails", async () => {
  const { app, backend, requests, firstSendOrder } = await fixture({ blank: true, failActivation: true });
  await app.waitFor(composer);
  await chooseTeam(app);
  expect(requests).toEqual([{ workspaceId: "workspace-1" }]);
  expect(firstSendOrder).toEqual([]);
  await app.type(composer, "Do not lose this draft");
  await app.submit(composer);
  await app.waitFor("text:The team operation did not complete.");
  expect(composerValue(app, composer)).toBe("Do not lose this draft");
  expect(backend.userMessages).toHaveLength(0);
  expect(requests.some(request => request.sessionId && !request.mutation)).toBe(false);
  await app.waitFor("label:Send");
  await app.waitUntil(() => app.enabled("label:Send"));
  await app.submit(composer);
  await app.waitUntil(() => backend.userMessages.length === 1);
  expect(firstSendOrder).toEqual(["create_session", "activate", "activate", "submit_user_message"]);
  const activations = requests.filter(request => request.mutation);
  expect(activations).toHaveLength(2);
  expect(activations[0]).toEqual(activations[1]);
  expect(activations[0]).toMatchObject({ sessionId: "session-new", mutation: { action: { type: "activate", sessionId: "session-new" } } });
});

test("an ordinary session only reads the workspace index even when the project has a supervisor", async () => {
  const { app, requests } = await fixture({ otherLead: true });
  await app.waitUntil(() => requests.length > 0);
  await app.press("label:agent-picker");
  await app.waitFor("id:agent-picker-popover");
  expect(app.shows(mode)).toBe(false);
  expect(app.shows(trigger)).toBe(false);
  expect(requests).toEqual([{ workspaceId: "workspace-1" }]);
});

test("an empty session recognized as the supervisor loads its team before any message", async () => {
  const { app, backend, requests, setLead } = await fixture();
  await app.hover("id:sidebar-workspace-row-workspace-1");
  await app.press("sidebar-new-session-workspace-1");
  await app.waitUntil(() => app.accessibility("id:sidebar-session-session-new")?.selected === true);
  setLead({ sessionId: "session-new", epoch: 2 });
  await app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  await app.waitFor(trigger);
  expect(requests.filter(request => request.sessionId)).toEqual([{ sessionId: "session-new", workspaceId: "workspace-1" }]);
  expect(backend.userMessages).toHaveLength(0);
});

test("a new session hides Team when the project already has a supervisor", async () => {
  const { app, requests } = await fixture({ active: true });
  await app.hover("id:sidebar-workspace-row-workspace-1");
  await app.press("sidebar-new-session-workspace-1");
  await app.waitUntil(() => requests.some(request => !request.sessionId));
  await app.press("label:agent-picker");
  await app.waitFor("id:agent-picker-popover");
  expect(app.shows(mode)).toBe(false);
  expect(app.shows(trigger)).toBe(false);
});

for (const [state, label] of [["queued", "Queued"], ["technical_review", "Pending review"]] as const) {
  test(`team menu distinguishes ${state} from working and idle`, async () => {
    const { app } = await fixture({ active: true, task: { ...reviewTask, state } });
    await app.waitFor(trigger);
    await app.press(trigger);
    await app.waitFor(`id:jbots-team-member-android >> text:${label}`);
  });
}

test("the lead-only rail opens the original writable right pane and disappears on handoff", async () => {
  const { app, setLead, requests } = await fixture({ active: true, task: reviewTask });
  await app.waitFor(trigger);
  await app.waitFor("id:jbots-team-pending");
  await app.press(trigger);
  expect(app.shows("id:jbots-team-lead")).toBe(false);
  expect(app.shows(`${menu} >> text:0/1`)).toBe(true);
  const before = requests.length;
  await app.press("id:jbots-team-member-android");
  await app.waitFor(`${secondary} >> text:Port the terminal.`);
  expect(requests.length > before).toBe(true);
  await app.waitFor(`${secondary} >> text:Android`);
  await app.waitFor("id:jbots-team-focus-lead");
  expect(app.shows(`${secondary} >> ${trigger}`)).toBe(false);
  expect(app.shows(menu)).toBe(false);
  await app.type("secondary-composer", "Please check the reconnect trace.");
  expect(composerValue(app, "secondary-composer")).toBe("Please check the reconnect trace.");

  await app.press(trigger);
  await app.waitFor(menu);
  setLead({ sessionId: "session-2", epoch: 2 });
  await app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  await app.waitUntil(() => !app.shows(trigger) && !app.shows(menu));
  expect(app.shows(`${secondary} >> text:Port the terminal.`)).toBe(true);
});

test("a late projection cannot restore the former supervisor’s toolbar", async () => {
  const { app, setLead, holdRead } = await fixture({ active: true });
  await app.waitFor(trigger);
  const invalidate = () => app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  const started = holdRead();
  const oldEvent = invalidate();
  const releaseOldView = await started;
  try {
    setLead({ sessionId: "session-2", epoch: 2 });
    await invalidate();
  } finally {
    releaseOldView();
  }
  await oldEvent;
  await app.waitUntil(() => !app.shows(trigger));
});

test("a running task opens the cold internal member in the real right pane and sends only there", async () => {
  const { app, backend, requests } = await fixture({ active: true, coldMember: true,
    task: { ...reviewTask, state: "running", deliveries: [] } });
  expect(app.shows("id:sidebar-session-session-2")).toBe(false);
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-show-tasks");
  await app.press("id:jbots-team-task-android-check");
  await app.waitFor("id:jbots-team-task-detail >> text:Running");
  expect(app.shows("id:jbots-team-accept")).toBe(false);
  await app.press("id:jbots-team-open-task-member");
  await app.waitFor(`${secondary} >> text:Port the terminal.`);
  expect(app.shows(`${primary} >> text:Port the session list.`)).toBe(true);
  expect(requests.length > 0 && requests.every(request => request.workspaceId === "workspace-1")).toBe(true);
  expect(backend.calls.find(call => call.action === "get_session_transcript_view" &&
    (call.request as { session_id?: string }).session_id === "session-2")?.request).toMatchObject({
    session_id: "session-2", workspace_id: "workspace-1",
  });
  await app.type("secondary-composer", "Try reconnecting after suspend.");
  await app.press("secondary-send-turn");
  await app.waitUntil(() => backend.userMessages.length > 0);
  expect(backend.userMessages).toHaveLength(1);
  expect(backend.userMessages[0]).toMatchObject({ sessionId: "session-2", workspaceId: "workspace-1", text: "Try reconnecting after suspend." });
  await app.press("session-pane-close-1");
  await app.waitUntil(() => !app.shows(secondary));
  expect(app.shows(`${primary} >> text:Port the session list.`)).toBe(true);
  expect(requests.some(request => request.mutation)).toBe(false);
});

const taskScroll = "id:jbots-team-menu-scroll";
const submitDecision = "id:jbots-team-submit-decision";

test("a changed delivery invalidates the open approval and the new version needs explicit approval", async () => {
  const { app, requests, setTask } = await fixture({ active: true, task: reviewTask });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-show-tasks");
  await app.press("id:jbots-team-task-android-check");
  await app.scroll(taskScroll, 2_000);
  await app.press("id:jbots-team-accept");
  setTask({ ...reviewTask, deliveries: [...reviewTask.deliveries, { ...reviewTask.deliveries[0], version: 4,
    evidence: { ...reviewTask.deliveries[0].evidence, sourceDigest: "source-4", artifactDigest: null } }] });
  await app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  await app.waitFor("id:jbots-team-decision-stale");
  expect(app.shows(submitDecision)).toBe(false);
  expect(requests.some(request => request.mutation)).toBe(false);
  await app.press("id:jbots-team-cancel-decision");
  await app.press("id:jbots-team-accept");
  await app.scroll(taskScroll, 2_000);
  await app.press(submitDecision);
  await app.waitUntil(() => requests.some(request => request.mutation));
  expect(requests.find(request => request.mutation)).toMatchObject({
    sessionId: "session-1", workspaceId: "workspace-1", mutation: {
      expectedTeamId: "team-1", expectedRevision: 2,
      action: { type: "accept", taskId: reviewTask.id, version: 4, sourceDigest: "source-4", artifactDigest: null },
    },
  });
});

test("returning a delivery requires feedback and sends the inspected version", async () => {
  const { app, requests } = await fixture({ active: true, task: reviewTask });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-show-tasks");
  await app.press("id:jbots-team-task-android-check");
  await app.scroll(taskScroll, 2_000);
  await app.press("id:jbots-team-reject");
  await app.scroll(taskScroll, 2_000);
  expect(app.accessibility(submitDecision)?.disabled).toBe(true);
  await app.type("id:jbots-team-feedback", "Verify this on a physical Android device.");
  await app.press(submitDecision);
  await app.waitUntil(() => requests.some(request => request.mutation));
  expect(requests.find(request => request.mutation)).toMatchObject({
    sessionId: "session-1", workspaceId: "workspace-1", mutation: {
      expectedTeamId: "team-1", expectedRevision: 1,
      action: { type: "reject", taskId: reviewTask.id, version: 3, feedback: "Verify this on a physical Android device." },
    },
  });
});

test("an older host keeps the ordinary mode picker and the generic F07 toolbar", async () => {
  const { app } = await fixture({ supported: false });
  await app.waitFor("id:jbots-toolbar");
  await app.press("label:agent-picker");
  await app.waitFor("id:agent-picker-popover");
  expect(app.shows(mode)).toBe(false);
  expect(app.shows(trigger)).toBe(false);
});


test("editing and confirmed removal use the displayed member and revision", async () => {
  const { app, requests } = await fixture({ active: true });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-edit-android");
  await app.type("id:jbots-team-member-name", "QA");
  await app.press("id:jbots-team-submit-member");
  await app.waitFor("id:jbots-team-edit-android");
  expect(requests.find(r => r.mutation)).toMatchObject({ mutation: {
    expectedTeamId: "team-1", expectedRevision: 1, action: { type: "edit_member", memberId: "android" },
  } });
  await app.press("id:jbots-team-edit-android");
  await app.press("id:jbots-team-remove");
  await app.press("id:jbots-team-cancel-edit");
  expect(requests.filter(r => r.mutation).length).toBe(1);
  await app.press("id:jbots-team-remove");
  await app.press("id:jbots-team-submit-member");
  await app.waitFor("id:jbots-team-show-tasks");
  expect(app.shows("id:jbots-team-member-android")).toBe(false);
  expect(requests.filter(r => r.mutation)[1]).toMatchObject({ mutation: {
    expectedTeamId: "team-1", expectedRevision: 2, action: { type: "remove_member", memberId: "android" },
  } });
});

test("a changed team revision prevents a stale member edit", async () => {
  const { app, requests, setTask } = await fixture({ active: true });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-edit-android");
  setTask(reviewTask);
  await app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  await app.waitFor("id:jbots-team-pending");
  await app.press("id:jbots-team-submit-member");
  expect(requests.some(r => r.mutation)).toBe(false);
  expect(app.shows("id:jbots-team-member-name")).toBe(true);
});

test("the supervisor transcript renders a native batch summary using roster names", async () => {
  const internalId = "6418ae67-b96d-4a19-b4c6-db91f6cb026c";
  const { app } = await fixture({ active: true, turns: [{
    turnId: "batch-dispatch", turnIndex: 0, kind: "user_dialog", status: "done", settled: true,
    user: { id: "request", text: "Port the session list.", timestampMs: 1 },
    items: [{ kind: "tool", roundIndex: 0, tool: {
      id: "dispatch", name: "dispatch_team_task", status: "completed", success: true,
      input: { teamId: internalId, expectedRevision: 1, tasks: [
        { memberId: member.id, objective: "Verify reconnect" },
        { memberId: member.id, objective: "Check battery usage" },
      ] },
      result: { teamId: internalId, objectIds: [internalId, "56d93dc7-d4dd-404a-a657-2756f7c575c3"] },
    } }],
  }] });
  await app.waitFor("text:Tasks: 2 · Android");
  await app.press("label:tool-card-dispatch_team_task");
  await app.waitFor("id:jbots-team-tool-details");
  expect(app.shows(`text:${internalId}`)).toBe(false);
  expect(app.shows("text:objectIds")).toBe(false);
});


test("team documents stay read-only until explicit initialization", async () => {
  const { app, requests } = await fixture({ active: true });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-documents");
  await app.waitFor("id:jbots-team-initialize");
  expect(requests.find(request => request.documents)).toEqual({ sessionId: "session-1", workspaceId: "workspace-1", documents: true });
  expect(requests.some(request => request.initializeDocuments)).toBe(false);
  await app.press("id:jbots-team-initialize");
  await app.waitUntil(() => requests.some(request => request.initializeDocuments));
  expect(requests.find(request => request.initializeDocuments)).toEqual({ sessionId: "session-1", workspaceId: "workspace-1", initializeDocuments: true });
  expect(requests.some(request => request.mutation)).toBe(false);
});

test("single delivery preview is invalidated when the team changes", async () => {
  const { app, requests, setTask } = await fixture({ active: true, task: reviewTask });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-show-tasks");
  await app.press("id:jbots-team-task-android-check");
  await app.press("id:jbots-team-inspect");
  await app.waitFor("id:jbots-team-preview");
  expect(requests.find(request => request.inspect)).toEqual({ sessionId: "session-1", workspaceId: "workspace-1", inspect: { taskIds: [reviewTask.id] } });
  expect(app.shows("id:jbots-team-confirm-candidate")).toBe(false);
  setTask({ ...reviewTask, state: "queued" });
  await app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  await app.waitFor("id:jbots-team-preview-stale");
  expect(requests.some(request => request.mutation)).toBe(false);
});

const candidateButton = "id:jbots-team-confirm-candidate";

async function openCandidate(options: { missingDigest?: boolean; state?: TeamTask["state"] } = {}) {
  const result = await fixture({ active: true, task: reviewTask, missingDigest: options.missingDigest,
    otherTask: { ...reviewTask, id: "second", state: options.state ?? "awaiting_user",
      deliveries: [{ ...reviewTask.deliveries[0], version: 5 }] } });
  const { app } = result;
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-show-tasks");
  await app.press("id:jbots-team-select-second");
  await app.press("id:jbots-team-select-android-check");
  await app.press("id:jbots-team-inspect-selected");
  await app.waitFor("id:jbots-team-preview");
  return result;
}

test("multiple deliveries require explicit confirmation of the inspected versions and exact server digest", async () => {
  const { app, requests } = await openCandidate();
  await app.waitFor(candidateButton);
  expect(requests.filter(request => request.inspect)).toEqual([{ sessionId: "session-1", workspaceId: "workspace-1", inspect: { taskIds: ["second", reviewTask.id] } }]);
  expect(requests.some(request => request.mutation)).toBe(false);
  await app.press(candidateButton);
  await app.waitUntil(() => requests.some(request => request.mutation));
  const mutations = requests.filter(request => request.mutation);
  expect(mutations.length).toBe(1);
  expect(mutations[0]).toMatchObject({ sessionId: "session-1", workspaceId: "workspace-1", mutation: {
    expectedTeamId: "team-1", expectedRevision: 1, action: { type: "accept_candidate",
      versions: { second: 5, [reviewTask.id]: 3 }, candidateDigest: "a".repeat(64) },
  } });
});

test("changed versions invalidate combined confirmation", async () => {
  const { app, requests, setTask } = await openCandidate();
  await app.waitFor(candidateButton);
  setTask({ ...reviewTask, deliveries: [{ ...reviewTask.deliveries[0], version: 4 }] });
  await app.host.send("openbitfun.event", { event: "jbots://team-changed", payload: {} });
  await app.waitFor("id:jbots-team-preview-stale");
  expect(app.shows(candidateButton)).toBe(false);
  expect(requests.some(request => request.mutation)).toBe(false);
});

for (const options of [{ missingDigest: true }, { state: "technical_review" }] as const) {
  test(`combined preview stays read-only: ${JSON.stringify(options)}`, async () => {
    const { app, requests } = await openCandidate(options);
    await app.waitFor("id:jbots-team-raw");
    expect(app.shows(candidateButton)).toBe(false);
    expect(requests.some(request => request.mutation)).toBe(false);
  });
}

test("a document sync warning does not retry or undo a successful member change", async () => {
  const { app, requests } = await fixture({ active: true, documentWarning: "Read-only workspace" });
  await app.waitFor(trigger);
  await app.press(trigger);
  await app.press("id:jbots-team-edit-android");
  await app.type("id:jbots-team-member-name", "QA");
  await app.press("id:jbots-team-submit-member");
  await app.waitFor("label:Team change saved, but documents could not be synchronized: Read-only workspace");
  await app.waitFor("id:jbots-team-edit-android");
  expect(requests.filter(request => request.mutation).length).toBe(1);
});
