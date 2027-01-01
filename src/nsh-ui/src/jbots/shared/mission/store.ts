import { cleanup, effect, signal, untracked } from "nsh";
import { backendConnection, connectionState, entryDeviceId, fleetActive, invokeCommand, listenEvent, transport } from "../../../bridge";
import { isCommandUnavailable } from "../../../hostCommands";
import { promptReferencesIn } from "../../../promptReferences";
import type { FileAttachment } from "../../../attachmentStore";
import { toRelativeWorkspacePath } from "../../../attachmentStore";
import { isNewMissionEvent, matchesMissionDetail, missionEventMatches, type MissionControl, type MissionSelection,
  type MissionSlash, type MissionSource, type MissionTarget, type MissionView } from "./model";

const command = "jbots_mission";
type ReadStatus = "unread" | "idle" | "loading" | "unsupported" | "error";
type Intent = { command: "create"; objective: string; mode: "confirm" | "auto"; sources: MissionSource[] }
  | (MissionControl & { command: "control"; missionId: string; expectedRevision: number });
type Request = ({ command: "get" } & MissionSelection) | (Intent & { operationId: string });
export type MissionProblem = "attachments" | "unavailable" | "readOnly" | "busy" | "usage" | "noMission" | "denied" | "changed" | "failed";
export type MissionResult = { ok: true } | { ok: false; problem: MissionProblem; reason?: unknown };
const failure = (problem: MissionProblem, reason?: unknown): MissionResult => ({ ok: false, problem, reason });

function unavailable(error: unknown): boolean {
  return isCommandUnavailable(error, command) ||
    isCommandUnavailable(error, command, /Mission is not supported (?:by|on) this (?:product|device|host)/i);
}

function request(target: MissionTarget, isCurrent: () => boolean, fields: Request) {
  return invokeCommand<unknown>(command, {
    sessionId: target.sessionId,
    // The host uses workspaceId to restore the session, then strips it before decoding the Mission command.
    ...(target.workspaceId ? { workspaceId: target.workspaceId } : {}),
    ...fields,
  }, {
    target: target.deviceId || undefined, requireFleet: Boolean(target.deviceId), requireTarget: fleetActive(), isCurrent,
  });
}

function readView(raw: unknown, target: MissionTarget): MissionView | null {
  if (raw === null) return null;
  const view = raw as MissionView | undefined;
  if (view?.schemaVersion !== 1 || view.sessionId !== target.sessionId || !view.missionId ||
      !Number.isSafeInteger(view.revision) || typeof view.objective !== "string" || typeof view.step !== "string" ||
      !Array.isArray(view.phases) || !Array.isArray(view.sources) || !Array.isArray(view.allowedActions) ||
      !Array.isArray(view.acceptedTaskIds) || !Array.isArray(view.pendingChecks) || !Array.isArray(view.evidence)) {
    throw new Error("Invalid Mission projection");
  }
  return view;
}

function makeOperationId(): string {
  return globalThis.crypto?.randomUUID?.() ?? `mission-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

export type MissionComposerContext = {
  files: readonly FileAttachment[];
  workspaceRoot: string;
  hasOtherReferences: boolean;
  /** Only used to guard composer clearing by the caller; an already-sent intent is not cancelled by a draft edit. */
  busy: boolean;
};

function sourceOf(file: FileAttachment, root: string): MissionSource | null {
  if (file.source !== "file" || file.isDirectory || file.whiteboardContext || file.sourcePath ||
      (root.startsWith("/") && file.path.includes("\\"))) return null;
  const path = root === "/" && file.path.startsWith("/") ? file.path.slice(1) : toRelativeWorkspacePath(file.path, root);
  if (!path || !/\.(md|txt|rst|adoc)$/i.test(path)) return null;
  return { path, label: file.name };
}

/** One controller per pane; target must be a stable computed accessor, not a newly allocated object per read. */
export function createMissionController(target: () => MissionTarget | null) {
  const snapshot = signal<{ scope: MissionTarget; connection: ReturnType<typeof backendConnection>; view: MissionView } | null>(null);
  const readStatus = signal<ReadStatus>("unread");
  const busyScope = signal<MissionTarget | null>(null);
  const openScope = signal<MissionTarget | null>(null);
  const view = () => {
    const stored = snapshot();
    return stored && stored.scope === target() && stored.connection === backendConnection() ? stored.view : null;
  };
  const busy = () => busyScope() !== null && busyScope() === target();
  const readOnly = () => transport() === "websocket" || transport() === "mesh" ||
    (fleetActive() && target()?.deviceId !== entryDeviceId());
  const open = () => openScope() !== null && openScope() === target();
  const close = () => openScope.set(null);
  const show = () => openScope.set(target());
  let epoch = 0;
  let ticket = 0;
  let observedRevision = 0;
  let lastConnection = backendConnection();
  let retry: { scope: MissionTarget; signature: string; operationId: string } | undefined;

  function capture(scope: MissionTarget) {
    const generation = epoch;
    const connection = backendConnection();
    return () => generation === epoch && scope === target() && connection === backendConnection() &&
      connectionState() === "connected" && (!fleetActive() || Boolean(scope.deviceId));
  }

  async function refresh(): Promise<void> {
    const scope = target();
    if (!scope || connectionState() !== "connected") return;
    const generation = ++ticket;
    const connection = backendConnection();
    const current = capture(scope);
    const applicable = () => current() && generation === ticket;
    readStatus.set("loading");
    try {
      const result = readView(await request(scope, applicable, { command: "get" }), scope);
      if (!applicable()) return;
      if (result && result.revision < observedRevision) throw new Error("Mission projection is stale");
      if (result) observedRevision = result.revision;
      snapshot.set(result && result.step !== "cleared" ? { scope, connection, view: result } : null);
      readStatus.set("idle");
    } catch (error) {
      if (!applicable()) return;
      readStatus.set(unavailable(error) ? "unsupported" : "error");
    }
  }

  effect(() => {
    const scope = target();
    const connected = connectionState() === "connected";
    const connection = backendConnection();
    untracked(() => {
      ++epoch;
      observedRevision = 0;
      const previous = snapshot();
      if (previous?.connection !== connection || previous.scope !== scope) snapshot.set(null);
      if (openScope() !== scope || connection !== lastConnection) close();
      if (connection !== lastConnection) retry = undefined;
      lastConnection = connection;
      readStatus.set("unread");
      if (scope && connected) void refresh();
    });
  });
  cleanup(() => { ++epoch; });

  function forSession(payload: { sessionId?: string } | null, origin: string): boolean {
    const scope = target();
    return !!scope && missionEventMatches(scope, origin, payload?.sessionId, fleetActive());
  }
  cleanup(listenEvent<{ sessionId?: string; revision?: number }>("agentic://mission-updated", (payload, meta) => {
    if (forSession(payload, meta.origin) && isNewMissionEvent(payload?.revision, observedRevision)) {
      observedRevision = payload.revision!;
      void refresh();
    }
  }));
  for (const event of ["agentic://thread-goal-updated", "agentic://dialog-turn-started", "agentic://dialog-turn-completed",
    "agentic://dialog-turn-cancelled", "agentic://dialog-turn-interrupted", "agentic://dialog-turn-failed"]) {
    cleanup(listenEvent<{ sessionId?: string }>(event, (payload, meta) => {
      if (forSession(payload, meta.origin) && (view() || readStatus() === "loading")) void refresh();
    }));
  }
  cleanup(listenEvent<{ origin?: string }>("backend://events-dropped", (payload, meta) => {
    const origin = payload?.origin || meta.origin;
    if (!origin || origin === target()?.deviceId) void refresh();
  }));

  async function detail(summary: MissionView, selection: MissionSelection, selected: () => boolean) {
    const scope = target();
    if (!scope) return null;
    const current = capture(scope);
    const applicable = () => current() && selected();
    const result = readView(await request(scope, applicable, { command: "get", ...selection }), scope);
    if (!applicable()) return null;
    if (!result || !matchesMissionDetail(summary, result, selection) || observedRevision > summary.revision) {
      if (result && result.revision > summary.revision) void refresh();
      throw new Error("Mission detail is no longer current");
    }
    return result;
  }

  async function mutate(intent: Intent): Promise<MissionResult> {
    const scope = target();
    if (!scope || connectionState() !== "connected") return failure("unavailable");
    if (readOnly()) return failure("readOnly");
    if (busy()) return failure("busy");
    const signature = JSON.stringify(intent);
    const operationId = retry?.scope === scope && retry.signature === signature ? retry.operationId : makeOperationId();
    const attempt = { scope, signature, operationId };
    retry = attempt;
    busyScope.set(scope);
    const connection = backendConnection();
    const current = capture(scope);
    try {
      const result = readView(await request(scope, current, { ...intent, operationId }), scope);
      if (!current()) return failure("changed");
      if (!result) throw new Error("Missing Mission mutation projection");
      if (retry === attempt) retry = undefined;
      // Don't let an earlier read overwrite a committed mutation. A newer event may already be in flight.
      if (result.revision >= observedRevision) {
        ++ticket;
        observedRevision = result.revision;
        snapshot.set(result.step === "cleared" ? null : { scope, connection, view: result });
        if (result.step === "cleared") close();
      }
      void refresh();
      return { ok: true };
    } catch (error) {
      if (!current()) return failure("changed");
      const conflict = /mission (?:revision|id) (?:changed|conflict|is not current|is stale)/i.test(String(error));
      if (conflict && retry === attempt) retry = undefined;
      void refresh();
      return failure(unavailable(error) ? "unavailable" : conflict ? "changed" : "failed", error);
    } finally {
      if (busyScope() === scope) busyScope.set(null);
    }
  }

  function control(intent: MissionControl, expected = view()): Promise<MissionResult> {
    const latest = view();
    if (!latest) return Promise.resolve(failure("noMission"));
    if (!expected || expected.missionId !== latest.missionId || expected.revision !== latest.revision ||
        latest.revision < observedRevision || readStatus() !== "idle") return Promise.resolve(failure("changed"));
    if (!latest.allowedActions.includes(intent.action)) return Promise.resolve(failure("denied"));
    return mutate({ command: "control", ...intent, missionId: latest.missionId, expectedRevision: latest.revision });
  }

  async function submitSlash(intent: MissionSlash, context: MissionComposerContext): Promise<MissionResult> {
    if (intent.kind === "invalid") return failure("usage");
    if (context.hasOtherReferences || (intent.kind !== "create" && context.files.length)) return failure("attachments");
    if (!target() || connectionState() !== "connected" || readStatus() === "unsupported") return failure("unavailable");
    if (intent.kind === "show") {
      show();
      void refresh();
      return { ok: true };
    }
    if (intent.kind === "control") return control({ action: intent.action });
    if (context.busy) return failure("busy");
    if (promptReferencesIn(intent.objective).length) return failure("attachments");
    const sources: MissionSource[] = [];
    for (const file of context.files) {
      const source = sourceOf(file, context.workspaceRoot);
      if (!source) return failure("attachments");
      sources.push(source);
    }
    const result = await mutate({ command: "create", mode: intent.mode, objective: intent.objective, sources });
    if (result.ok) show();
    return result;
  }

  return { target, view, readStatus, readOnly, busy, open, show, close, refresh, detail, control, submitSlash };
}

export type MissionController = ReturnType<typeof createMissionController>;
