import { cleanup, computed, context, effect, signal, untracked } from "nsh";
import { backendConnection, connectionState, fleetActive, invokeCommand, listenEvent } from "../../../bridge";
import { isCommandUnavailable } from "../../../hostCommands";
import { pushToast } from "../../../ui/overlays";
import { teamText } from "./messages";

export type TeamWorkspace = { deviceId: string; workspaceId: string };
export type TeamTarget = TeamWorkspace & { sessionId: string };
export type TeamDraftTarget = TeamWorkspace & { sessionId: string | null };
export type Binding = { sessionId: string; epoch: number };
export type TeamMember = {
  id: string; name: string; responsibility: string; binding: Binding; ready: boolean; retired: boolean;
  provisioningError?: string | null;
};
export type MemberDisplay = { member: TeamMember; state?: "idle" | "queued" | "working" | "awaiting_user" | "technical_review" | "blocked" };
export type TeamTaskState = "queued" | "preparing" | "starting" | "running" | "releasing" | "technical_review" |
  "awaiting_user" | "blocked" | "cancelling" | "integrating" | "cleaning" | "completed" | "cancelled";
export type TeamTask = {
  id: string;
  spec: { memberId: string; objective: string; checks: string[] };
  state: TeamTaskState;
  attempt: number;
  deliveries: readonly {
    version: number;
    attempt: number;
    evidence: { summary: string; sourceDigest: string | null; artifactDigest: string | null; artifacts: string[]; checks: string[] };
    review: { passed: boolean; note: string } | null;
    feedback: string | null;
  }[];
  note: string | null;
  commit: { commitId: string } | null;
  effectError: string | null;
};
export type TeamProjection = {
  canCreateTeam: boolean;
  role?: { lead: Binding } | { member: { memberId: string; binding: Binding } } |
    { former: { memberId: string | null; successorSessionId: string | null } } | null;
  pendingUserCount: number;
  taskCount?: number;
  completedTaskCount?: number;
  team?: { id: string; lead: Binding; revision: number; dissolved: boolean; members: Record<string, TeamMember>;
    tasks?: Record<string, TeamTask> } | null;
  memberRows?: readonly MemberDisplay[];
  working?: boolean;
  canAddMember?: boolean;
};

type TeamAction = { type: "activate"; sessionId: string } | { type: "add_member"; name: string; responsibility: string } |
  { type: "edit_member"; memberId: string; name: string; responsibility: string } |
  { type: "remove_member"; memberId: string } |
  { type: "accept"; taskId: string; version: number; sourceDigest: string; artifactDigest: string | null } |
  { type: "accept_candidate"; versions: Record<string, number>; candidateDigest: string } |
  { type: "reject"; taskId: string; version: number; feedback: string };
export type TeamFence = { teamId: string; revision: number };
type TeamMutation = { operationId: string; expectedTeamId: string | null; expectedRevision: number; action: TeamAction };
type TeamPreviewResult = { text: string; candidateDigest?: string };
export type TeamPreviewRequest = { inspect: { taskIds: string[] } } | { documents: true } | { initializeDocuments: true };
const command = "jbots_team";

function request<T>(target: TeamTarget, isCurrent: () => boolean, payload?: { mutation: TeamMutation } | TeamPreviewRequest): Promise<T> {
  const { sessionId, deviceId, workspaceId } = target;
  return invokeCommand<T>(command, { sessionId, workspaceId, ...payload }, {
    target: deviceId || undefined, requireFleet: Boolean(deviceId), requireTarget: fleetActive(), isCurrent,
  });
}

function operationId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `team-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

type MemberLabel = Pick<TeamMember, "id" | "name">;
type WorkspaceTeam = { canCreateTeam: boolean; leadSessionId: string | null; memberSessions?: Record<string, MemberLabel> };

export function createTeamController(workspace: () => TeamWorkspace | null, target: () => TeamTarget | null, draftTarget: () => TeamDraftTarget | null) {
  const snapshot = signal<{ scope: TeamTarget; view: TeamProjection } | null>(null);
  const busyScope = signal<TeamTarget | null>(null);
  const index = signal<{ scope: TeamWorkspace; view: WorkspaceTeam } | null>(null);
  const knownMembers = signal<{ scope: TeamWorkspace; leadSessionId: string; labels: Map<string, MemberLabel> } | null>(null);
  const workspaceView = () => {
    const result = index();
    return result && result.scope === workspace() && connectionState() === "connected" ? result.view : null;
  };
  const isSupervisor = (scope: TeamTarget) => workspaceView()?.leadSessionId === scope.sessionId;
  const selected = signal<{ target: TeamDraftTarget; connection: ReturnType<typeof backendConnection> } | null>(null);
  const starting = signal(false);
  const select = (scope: TeamDraftTarget) => selected.set({ target: scope, connection: backendConnection() });
  const canSelect = () => Boolean(draftTarget() && workspaceView()?.canCreateTeam && workspaceView()?.leadSessionId === null);
  const selectedFor = (scope: TeamDraftTarget | null) => {
    const choice = selected();
    return Boolean(scope && choice && choice.connection === backendConnection() &&
      scope.sessionId === choice.target.sessionId && scope.workspaceId === choice.target.workspaceId &&
      scope.deviceId === choice.target.deviceId);
  };
  const draftSelected = () => selectedFor(draftTarget());
  const selectDraft = () => {
    const scope = draftTarget();
    if (scope && canSelect() && !starting()) select(scope);
  };
  const clearDraft = () => { if (!starting() && draftSelected()) selected.set(null); };
  const projection = computed(() => {
    const result = snapshot();
    return result && result.scope === target() && isSupervisor(result.scope) ? result.view : null;
  });
  const lead = computed(() => {
    const view = projection();
    const role = view?.role;
    return view?.team && !view.team.dissolved && role && typeof role === "object" && "lead" in role &&
      role.lead.sessionId === target()?.sessionId && view.team.lead.sessionId === role.lead.sessionId &&
      view.team.lead.epoch === role.lead.epoch ? view : null;
  });
  const busy = computed(() => busyScope() !== null && busyScope() === target());
  let generation = 0;
  let disposed = false;
  let retry: { scope: TeamTarget; mutation: TeamMutation; signature: string } | undefined;

  const read = async (scope: TeamTarget) => {
    const ticket = ++generation;
    const connection = backendConnection();
    const owner = workspace();
    const current = () => !disposed && ticket === generation && connection === backendConnection() &&
      workspace() === owner && target() === scope && isSupervisor(scope);
    if (!owner || !current()) return null;
    try {
      const view = await request<TeamProjection>(scope, current);
      if (!current()) return null;
      if (!view || typeof view.canCreateTeam !== "boolean") throw new Error("Invalid team projection");
      snapshot.set({ scope, view });
      const currentLead = lead();
      knownMembers.set(currentLead?.team ? {
        scope: owner, leadSessionId: scope.sessionId,
        labels: new Map(Object.values(currentLead.team.members).filter(member => !member.retired)
          .map(member => [member.binding.sessionId, { id: member.id, name: member.name }] as const)),
      } : null);
      return view;
    } catch {
      if (current()) snapshot.set(null);
      return null;
    }
  };
  const supervisorTarget = computed(() => {
    const scope = target();
    return scope && isSupervisor(scope) ? scope : null;
  });
  const refresh = () => {
    const scope = supervisorTarget();
    return scope ? read(scope) : Promise.resolve(null);
  };

  let indexGeneration = 0;
  const refreshWorkspace = async () => {
    const scope = workspace();
    const connection = backendConnection();
    const ticket = ++indexGeneration;
    if (!scope || connectionState() !== "connected") return false;
    const current = () => !disposed && ticket === indexGeneration && workspace() === scope &&
      connection === backendConnection() && connectionState() === "connected";
    try {
      const view = await invokeCommand<WorkspaceTeam>(command, { workspaceId: scope.workspaceId }, {
        target: scope.deviceId || undefined, requireFleet: Boolean(scope.deviceId), requireTarget: fleetActive(), isCurrent: current,
      });
      if (!current()) return false;
      if (typeof view?.canCreateTeam !== "boolean") throw new Error("Invalid team workspace index");
      if (knownMembers()?.leadSessionId !== view.leadSessionId) knownMembers.set(null);
      index.set({ scope, view });
      return true;
    } catch {
      if (current()) index.set(null);
      return false;
    }
  };

  effect(() => {
    workspace();
    connectionState();
    backendConnection();
    untracked(() => {
      index.set(null);
      knownMembers.set(null);
      void refreshWorkspace();
    });
  });
  effect(() => {
    const scope = supervisorTarget();
    untracked(() => {
      ++generation;
      snapshot.set(null);
      if (scope) void read(scope);
    });
  });
  const invalidate = async (_payload: unknown, meta: { origin: string }) => {
    const owner = workspace();
    if (!owner || (meta.origin && meta.origin !== owner.deviceId)) return;
    const previous = supervisorTarget();
    ++generation;
    if (await refreshWorkspace() && previous && supervisorTarget() === previous) await refresh();
  };
  const memberFor = (id: string | null, device: string, project: string | null): MemberLabel | undefined => {
    const owner = workspace();
    const view = workspaceView();
    if (!id || !owner || owner.deviceId !== device || owner.workspaceId !== project ||
      !view?.leadSessionId || id === view.leadSessionId) return;
    const members = knownMembers();
    if ((!view.memberSessions || lead()) && members?.scope === owner && members.leadSessionId === view.leadSessionId)
      return members.labels.get(id);
    return view.memberSessions && Object.hasOwn(view.memberSessions, id) ? view.memberSessions[id] : undefined;
  };
  const memberLead = () => {
    const scope = target();
    return scope && memberFor(scope.sessionId, scope.deviceId, scope.workspaceId) ? workspaceView()?.leadSessionId : null;
  };
  cleanup(listenEvent("jbots://team-changed", invalidate));
  cleanup(listenEvent("backend://events-dropped", invalidate));
  cleanup(() => { disposed = true; });

  async function mutate(action: TeamAction, fence?: TeamFence): Promise<boolean> {
    const scope = target();
    const view = projection();
    if (!scope || busy()) return false;
    if (action.type === "activate") {
      if (action.sessionId !== scope.sessionId || !selectedFor(scope)) return false;
      if (isSupervisor(scope)) return true;
    } else if (!view?.team || !lead()) return false;
    const expectedTeamId = action.type === "activate" ? null : view!.team!.id;
    const expectedRevision = action.type === "activate" ? 0 : view!.team!.revision;
    if (fence && (fence.teamId !== expectedTeamId || fence.revision !== expectedRevision)) {
      pushToast(teamText("changed"), "error");
      return false;
    }
    const signature = JSON.stringify({ expectedTeamId, expectedRevision, action });
    const mutation = retry?.scope === scope && retry.signature === signature ? retry.mutation
      : { operationId: operationId(), expectedTeamId, expectedRevision, action };
    retry = { scope, mutation, signature };
    const connection = backendConnection();
    const current = () => !disposed && connection === backendConnection() && target() === scope && connectionState() === "connected";
    busyScope.set(scope);
    try {
      const receipt = await request<{ documentWarning?: string }>(scope, current, { mutation });
      if (!current()) return false;
      if (typeof receipt?.documentWarning === "string" && receipt.documentWarning.trim()) {
        pushToast(teamText("documentWarning", receipt.documentWarning), "warning");
      }
      retry = undefined;
      if (action.type === "activate") {
        const owner = workspace();
        if (owner) {
          // A confirmed activation wins over any workspace lookup started before it.
          ++indexGeneration;
          index.set({ scope: owner, view: { canCreateTeam: false, leadSessionId: scope.sessionId } });
        }
      } else {
        await refresh();
        if (action.type === "edit_member" || action.type === "remove_member") await refreshWorkspace();
      }
      return current();
    } catch (error) {
      if (!current()) return false;
      const unavailable = isCommandUnavailable(error, command);
      const conflict = /team state changed|revision conflict|candidate changed/i.test(String(error));
      if (conflict) retry = undefined;
      pushToast(teamText(unavailable ? "unavailable" : conflict ? "changed" : "failed"), "error");
      if (action.type === "activate") await refreshWorkspace();
      else await refresh();
      return false;
    } finally {
      if (busyScope() === scope) busyScope.set(null);
    }
  }

  async function preview(payload: TeamPreviewRequest): Promise<TeamPreviewResult> {
    const scope = supervisorTarget();
    const view = lead()?.team;
    const connection = backendConnection();
    if (!scope || !view || busy()) throw new Error(teamText("changed"));
    const current = () => !disposed && connection === backendConnection() && connectionState() === "connected" &&
      scope === supervisorTarget() && view.id === lead()?.team?.id && view.lead.epoch === lead()?.team?.lead.epoch &&
      (!("inspect" in payload) || view.revision === lead()?.team?.revision);
    const initialize = "initializeDocuments" in payload;
    if (initialize) busyScope.set(scope);
    try {
      const result = await request<TeamPreviewResult>(scope, current, payload);
      if (!current()) throw new Error(teamText("changed"));
      if (typeof result?.text !== "string") throw new Error(teamText("unavailable"));
      return result;
    } finally {
      if (initialize && busyScope() === scope) busyScope.set(null);
    }
  }

  const rosterOpen = signal(false);
  effect(() => { if (!lead()) rosterOpen.set(false); });
  return { target, lead, busy, refresh, mutate, preview, rosterOpen, canSelect, draftSelected, memberFor, memberLead, refreshWorkspace,
    selectDraft, clearDraft, starting, bindDraft: select,
    finishActivation: () => selected.set(null) };
}

export type TeamController = ReturnType<typeof createTeamController>;
export const TeamContext = context<TeamController | null>(null);
