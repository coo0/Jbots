export type MissionTarget = { sessionId: string; deviceId: string; workspaceId?: string | null };
export type MissionMode = "confirm" | "auto";
export type MissionSource = { path: string; label: string };
export type MissionStep = "planning" | "awaiting_approval" | "execute_task" | "review_phase" | "review_final" | "delivered" | "terminated" | "cleared";
export type MissionAction = "approve" | "pause" | "resume" | "retry" | "confirm_evidence" | "terminate" | "clear" | "adjust" |
  "apply_preview" | "discard_preview";
export type MissionCheck = { id: string; kind: "review" | "executable" | "manual"; acceptance: string };
export type MissionTask = { id: string; title: string; requirementIds: string[]; dependsOn: string[]; checks: MissionCheck[] };
export type MissionPhase = { id: string; title: string; dependsOn: string[]; tasks: MissionTask[]; checks: MissionCheck[] };
export type MissionPhaseSummary = {
  id: string; title: string; accepted: boolean; acceptedTasks: number; totalTasks: number;
};
export type MissionPlan = {
  requirements: { id: string; sourceRef?: string | null; locator: string; text: string; acceptance: string }[];
  phases: MissionPhase[];
  finalChecks: MissionCheck[];
};
export type MissionEvidence = { checkId: string; kind: string; summary: string; artifactRef?: string | null };

export interface MissionView {
  schemaVersion: number;
  missionId: string;
  sessionId: string;
  revision: number;
  objective: string;
  title?: string | null;
  sources: { path: string; label?: string | null }[];
  step: MissionStep;
  goalStatus?: string | null;
  currentPhaseId?: string | null;
  currentTaskId?: string | null;
  activeTaskIds?: string[] | null;
  acceptedTasks: number;
  totalTasks: number;
  acceptedPhases: number;
  totalPhases: number;
  phases: MissionPhaseSummary[];
  phase?: MissionPhase | null;
  task?: MissionTask | null;
  acceptedTaskIds: string[];
  pendingChecks: MissionCheck[];
  evidence: MissionEvidence[];
  allowedActions: MissionAction[];
  blocker?: string | null;
  /** Complete draft returned in the unscoped summary while awaiting approval. */
  draftPlan?: MissionPlan | null;
  /** Unapplied suggestion; never use it as the base for a manual edit. */
  draftPreview?: MissionPlan | null;
}

export type MissionSelection = { phaseId?: string; taskId?: string };
export type MissionControl =
  | { action: Exclude<MissionAction, "confirm_evidence" | "adjust"> }
  | { action: "confirm_evidence"; checkId: string; summary: string }
  | { action: "adjust"; plan: MissionPlan };
export type MissionSlash =
  | { kind: "show" }
  | { kind: "control"; action: "approve" | "pause" | "resume" }
  | { kind: "create"; mode: MissionMode; objective: string }
  | { kind: "invalid" };

export function parseMissionSlash(draft: string): MissionSlash | null {
  const match = /^\/mission(?:\s+([\s\S]*))?$/i.exec(draft.trim());
  if (!match) return null;
  const args = match[1]?.trim() ?? "";
  if (!args) return { kind: "show" };
  const first = /^\S+/.exec(args)![0];
  const tail = args.slice(first.length).trim();
  switch (first.toLowerCase()) {
    case "get":
    case "show": return tail ? { kind: "invalid" } : { kind: "show" };
    case "approve": return tail ? { kind: "invalid" } : { kind: "control", action: "approve" };
    case "pause": return tail ? { kind: "invalid" } : { kind: "control", action: "pause" };
    case "resume": return tail ? { kind: "invalid" } : { kind: "control", action: "resume" };
    case "retry":
    case "clear":
    case "terminate":
    case "adjust":
    case "confirm_evidence": return { kind: "invalid" }; // Only available in the Mission panel.
    case "auto": return tail ? { kind: "create", mode: "auto", objective: tail } : { kind: "invalid" };
    case "create": return tail ? { kind: "create", mode: "confirm", objective: tail } : { kind: "invalid" };
    default: return { kind: "create", mode: "confirm", objective: args };
  }
}

export function missionEventMatches(target: MissionTarget, origin: string, sessionId: string | undefined, fleet: boolean): boolean {
  return sessionId === target.sessionId && (origin ? origin === target.deviceId : !fleet);
}

/** Events are invalidations, never an alternate source of the Mission state. */
export function isNewMissionEvent(revision: number | undefined, observedRevision: number): boolean {
  return typeof revision === "number" && Number.isSafeInteger(revision) && revision > observedRevision;
}

/** Replace only the selected item while retaining the host's full draft. */
export function updateMissionPlanItem(plan: MissionPlan, phaseId: string, item: MissionPhase | MissionTask): MissionPlan {
  return { ...plan, phases: plan.phases.map(phase => {
    if (phase.id !== phaseId) return phase;
    if ("tasks" in item) return item.id === phase.id ? item : phase;
    return { ...phase, tasks: phase.tasks.map(task => task.id === item.id ? item : task) };
  }) };
}

type PlanEditProblem = "dependencyConflict" | "uncoveredRequirement" | "emptyPlan" | "incompletePlan" | "planLimit";

/** Feedback for draft manipulations only; Rust remains authoritative for the entire plan. */
export function missionPlanProblem(plan: MissionPlan, saving = false): PlanEditProblem | null {
  const phases = new Set<string>();
  const tasks = new Set<string>();
  const covered = new Set<string>();
  const validText = (text: string, max: number) => Boolean(text.trim()) && new TextEncoder().encode(text).length <= max;
  for (const phase of plan.phases) {
    if (phase.dependsOn.some(id => !phases.has(id))) return "dependencyConflict";
    phases.add(phase.id);
    for (const task of phase.tasks) {
      if (task.dependsOn.some(id => !tasks.has(id))) return "dependencyConflict";
      tasks.add(task.id);
      for (const id of task.requirementIds) covered.add(id);
    }
  }
  if (!phases.size) return "emptyPlan";
  if (plan.requirements.some(req => !covered.has(req.id))) return "uncoveredRequirement";
  if (phases.size > 32 || tasks.size > 256) return "planLimit";
  if (saving) {
    const checksValid = (checks: MissionCheck[]) => checks.length > 0 && checks.every(check => validText(check.acceptance, 1024));
    if (plan.phases.some(phase => !phase.tasks.length || !validText(phase.title, 256) || !checksValid(phase.checks) ||
        phase.tasks.some(task => !task.requirementIds.length || !validText(task.title, 256) || !checksValid(task.checks)))) return "incompletePlan";
    if (new TextEncoder().encode(JSON.stringify(plan)).length > 160 * 1024) return "planLimit";
  }
  return null;
}

export type MissionPlanNode = { phaseId: string; taskId?: string };

/** Moving a node preserves its ID, checks and references. An omitted target task means a phase boundary. */
export function moveMissionPlanNode(plan: MissionPlan, from: MissionPlanNode, to: MissionPlanNode, after: boolean): MissionPlan {
  if (from.phaseId === to.phaseId && from.taskId === to.taskId) return plan;
  const source = plan.phases.find(phase => phase.id === from.phaseId);
  if (!source || !plan.phases.some(phase => phase.id === to.phaseId)) return plan;
  if (!from.taskId) {
    const phases = plan.phases.filter(phase => phase !== source);
    phases.splice(phases.findIndex(phase => phase.id === to.phaseId) + Number(after), 0, source);
    return phases.every((phase, index) => phase === plan.phases[index]) ? plan : { ...plan, phases };
  }
  const item = source.tasks.find(task => task.id === from.taskId);
  if (!item || (to.taskId && !plan.phases.find(phase => phase.id === to.phaseId)?.tasks.some(task => task.id === to.taskId))) return plan;
  let changed = false;
  const phases = plan.phases.map(phase => {
    if (phase.id !== from.phaseId && phase.id !== to.phaseId) return phase;
    const tasks = phase.tasks.filter(task => task !== item);
    if (phase.id === to.phaseId) {
      const index = to.taskId ? tasks.findIndex(task => task.id === to.taskId) + Number(after) : after ? tasks.length : 0;
      tasks.splice(index, 0, item);
    }
    if (tasks.length === phase.tasks.length && tasks.every((task, index) => task === phase.tasks[index])) return phase;
    changed = true;
    return { ...phase, tasks };
  });
  return changed ? { ...plan, phases } : plan;
}

export function removeMissionPlanNode(plan: MissionPlan, node: MissionPlanNode): MissionPlan {
  return { ...plan, phases: node.taskId ? plan.phases.map(phase => phase.id === node.phaseId
    ? { ...phase, tasks: phase.tasks.filter(task => task.id !== node.taskId) } : phase)
    : plan.phases.filter(phase => phase.id !== node.phaseId) };
}

export function matchesMissionDetail(summary: MissionView, detail: MissionView, selection: MissionSelection): boolean {
  return detail.sessionId === summary.sessionId && detail.missionId === summary.missionId && detail.revision === summary.revision &&
    (selection.phaseId === undefined || selection.phaseId === detail.phase?.id) &&
    (selection.taskId === undefined || selection.taskId === detail.task?.id);
}
