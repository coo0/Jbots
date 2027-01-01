// Reactive subagent linkage and child-session runtime status store.
// Bridges live `agentic://subagent-session-linked` events, live child turn
// events (`runningTurns`, permissions, questions, terminal outcomes), and
// persisted `get_session_lineage` snapshots so SubagentCard always renders real
// backend state across desktop, remote workspaces, fleet peers, browser, and mobile.

import { batch, signal, untracked } from "nsh";
import { getSessionLineage, getSessionTranscriptView, type SessionLineageEntry } from "./api";
import { fleetActive } from "./bridge";
import { pendingPermissions } from "./permissionStore";
import { failedAt } from "./sessionStatusStore";
import { activeWorkspaceId, deviceIdOfKey, runningTurns, secondarySessionKey, secondaryWorkspaceId, sessionIdOfKey, sessionKey } from "./state";
import { questionPrompts } from "./userQuestionStore";

export interface LinkedSubagentRecord {
  childSessionId: string;
  deviceId: string;
  parentSessionId: string;
  parentSessionKey: string;
  parentToolCallId: string;
  agentType?: string;
  modelId?: string;
  focusedReviewDisplayLabel?: string;
  linkedAt: number;
}

export interface SubagentChildRuntime {
  status: "running" | "completed" | "failed" | "cancelled";
  turnId?: string;
  startedAt?: number;
  finishedAt?: number;
  durationMs?: number;
}

/** `${parentSessionKey}|${parentToolCallId}` -> live linked subagent record. */
const linksByParentTool = signal<Record<string, LinkedSubagentRecord>>({});
/** `${childSessionKey}` -> `${parentSessionKey}|${parentToolCallId}` reverse lookup. */
const parentToolByChild = new Map<string, string>();
/** `${childSessionKey}` -> observed live turn lifecycle for child sessions. */
const childRuntimeByKey = signal<Record<string, SubagentChildRuntime>>({});
/** `${parentSessionKey}` -> hydrated lineage entries keyed by `parentToolCallId` and `sessionId`. */
const lineageByParentKey = signal<
  Record<
    string,
    {
      byToolCallId: Record<string, SessionLineageEntry>;
      bySessionId: Record<string, SessionLineageEntry>;
      byAgentId: Map<string, SessionLineageEntry>;
      loadedAt: number;
    }
  >
>({});

const lineageInFlight = new Set<string>();
const lineageLoadedKeys = new Set<string>();

function parentToolKey(parentSessionKey: string, parentToolCallId: string): string {
  return `${parentSessionKey}|${parentToolCallId}`;
}

function normalizedDevice(deviceId?: string): string {
  return fleetActive() ? (deviceId ?? "") : "";
}

/** Records a live `agentic://subagent-session-linked` backend event. */
export function linkSubagentSession(payload: {
  sessionId: string;
  parentSessionId: string;
  parentToolCallId: string;
  deviceId?: string;
  agentType?: string;
  modelId?: string;
  focusedReviewDisplayLabel?: string;
}): void {
  const childSessionId = payload.sessionId.trim();
  const parentSessionId = payload.parentSessionId.trim();
  const parentToolCallId = payload.parentToolCallId.trim();
  if (!childSessionId || !parentSessionId || !parentToolCallId) return;

  const device = normalizedDevice(payload.deviceId);
  const parentKey = sessionKey(parentSessionId, device);
  const childKey = sessionKey(childSessionId, device);
  const linkKey = parentToolKey(parentKey, parentToolCallId);
  const now = Date.now();

  batch(() => {
    parentToolByChild.set(childKey, linkKey);
    linksByParentTool.update(current => ({
      ...current,
      [linkKey]: {
        childSessionId,
        deviceId: device,
        parentSessionId,
        parentSessionKey: parentKey,
        parentToolCallId,
        ...(payload.agentType ? { agentType: payload.agentType } : {}),
        ...(payload.modelId ? { modelId: payload.modelId } : {}),
        ...(payload.focusedReviewDisplayLabel ? { focusedReviewDisplayLabel: payload.focusedReviewDisplayLabel } : {}),
        linkedAt: now,
      },
    }));
    // Mark child running immediately upon linkage until its first terminal turn event arrives.
    childRuntimeByKey.update(current => {
      const existing = current[childKey];
      if (existing?.status === "running") return current;
      return {
        ...current,
        [childKey]: {
          status: "running",
          startedAt: existing?.startedAt ?? now,
        },
      };
    });
  });
}

/** Records a live `dialog-turn-started` event for any session (tracks child subagent start time). */
export function recordSubagentTurnStarted(childSessionKey: string, turnId?: string): void {
  if (!childSessionKey) return;
  const now = Date.now();
  childRuntimeByKey.update(current => {
    const existing = current[childSessionKey];
    if (existing?.status === "running" && existing.turnId === turnId) return current;
    return {
      ...current,
      [childSessionKey]: {
        status: "running",
        turnId,
        startedAt: existing?.status === "running" && !existing.turnId ? existing.startedAt : now,
      },
    };
  });
}

/** Records a live terminal turn event (`completed` / `failed` / `cancelled` / `interrupted`) for a child session. */
export function recordSubagentTurnEnded(
  childSessionKey: string,
  kind: "completed" | "failed" | "cancelled" | "interrupted",
  turnId?: string,
): void {
  if (!childSessionKey) return;
  const now = Date.now();
  const status = kind === "completed" ? "completed" : kind === "failed" ? "failed" : "cancelled";
  childRuntimeByKey.update(current => {
    const existing = current[childSessionKey];
    if (turnId && existing?.turnId && existing.turnId !== turnId) return current;
    const startedAt = existing?.startedAt;
    const durationMs = typeof startedAt === "number" && startedAt > 0 ? Math.max(0, now - startedAt) : existing?.durationMs;
    return {
      ...current,
      [childSessionKey]: {
        status,
        turnId: turnId ?? existing?.turnId,
        ...(startedAt ? { startedAt } : {}),
        finishedAt: now,
        ...(durationMs !== undefined ? { durationMs } : {}),
      },
    };
  });
  const parentLinkKey = parentToolByChild.get(childSessionKey);
  if (parentLinkKey) {
    const parentKey = parentLinkKey.split("|")[0];
    if (parentKey) lineageLoadedKeys.delete(parentKey);
  }
}

/** Clears cached state when a session is deleted. */
export function forgetSubagentSession(targetSessionKey: string): void {
  if (!targetSessionKey) return;
  lineageLoadedKeys.delete(targetSessionKey);
  parentToolByChild.delete(targetSessionKey);
  batch(() => {
    childRuntimeByKey.update(current => {
      if (!(targetSessionKey in current)) return current;
      const next = { ...current };
      delete next[targetSessionKey];
      return next;
    });
    lineageByParentKey.update(current => {
      if (!(targetSessionKey in current)) return current;
      const next = { ...current };
      delete next[targetSessionKey];
      return next;
    });
  });
}

/** Invalidates the cached lineage snapshot for a parent session so the next check refreshes from the host. */
export function invalidateSessionLineage(parentSessionKey: string): void {
  if (!parentSessionKey) return;
  lineageLoadedKeys.delete(parentSessionKey);
}

/** Refresh known parents without scanning workspace history on every ordinary turn. */
export function refreshSubagentActivity(parentKey: string, workspaceId: string | null): void {
  if (!workspaceId) return;
  const known = lineageLoadedKeys.has(parentKey) || untracked(lineageByParentKey)[parentKey]
    || Object.values(untracked(linksByParentTool)).some(link => link.parentSessionKey === parentKey);
  if (!known) return;
  invalidateSessionLineage(parentKey);
  ensureSessionLineageLoaded(parentKey, sessionIdOfKey(parentKey), deviceIdOfKey(parentKey), workspaceId);
}

/**
 * Hydrates `get_session_lineage` once per parent session when subagent calls
 * are displayed. Gracefully no-ops if the host does not support lineage or
 * fails, keeping cards responsive on older backends and headless test fixtures.
 */
export function ensureSessionLineageLoaded(
  parentSessionKey: string | null,
  parentSessionId: string | null,
  deviceId?: string,
  workspaceId?: string | null,
): void {
  if (!parentSessionKey || !parentSessionId) return;
  if (lineageLoadedKeys.has(parentSessionKey) || lineageInFlight.has(parentSessionKey)) return;
  lineageInFlight.add(parentSessionKey);
  const device = normalizedDevice(deviceId);
  const before = untracked(childRuntimeByKey);
  void getSessionLineage(parentSessionId, workspaceId, device ? { target: device } : undefined)
    .then(snapshot => {
      lineageLoadedKeys.add(parentSessionKey);
      const list = snapshot?.entries ?? snapshot?.sessions;
      if (!Array.isArray(list)) return;
      const byToolCallId: Record<string, SessionLineageEntry> = {};
      const bySessionId: Record<string, SessionLineageEntry> = {};
      const byAgentId = new Map<string, SessionLineageEntry>();
      for (const entry of list) {
        if (!entry || typeof entry.sessionId !== "string" || !entry.sessionId.trim()) continue;
        bySessionId[entry.sessionId] = entry;
        const key = sessionKey(entry.sessionId, device);
        const child = before[key];
        // A live event received during this read is newer than the snapshot.
        if (entry.parentSessionId && untracked(childRuntimeByKey)[key] === child) {
          const turnId = entry.activeTurnId;
          if (turnId && turnId !== child?.turnId) {
            // Replace a missed turn handoff so the event filter accepts its end.
            if (child?.turnId && untracked(runningTurns)[key] === child.turnId) {
              runningTurns.update(current => ({ ...current, [key]: turnId }));
            }
            recordSubagentTurnStarted(key, turnId);
          } else if (!turnId && child?.status === "running" && child.turnId && workspaceId) {
            void confirmSubagentEnd(key, child.turnId, workspaceId);
          }
        }
        if (entry.parentSessionId === parentSessionId && entry.agentId) {
          byAgentId.set(entry.agentId, entry);
        }
        if (typeof entry.parentToolCallId === "string" && entry.parentToolCallId.trim()) {
          byToolCallId[entry.parentToolCallId.trim()] = entry;
        }
      }
      lineageByParentKey.update(current => ({
        ...current,
        [parentSessionKey]: { byToolCallId, bySessionId, byAgentId, loadedAt: Date.now() },
      }));
    })
    .catch(() => {
      // Older hosts or minimal fixtures may not answer get_session_lineage;
      // mark loaded so we never hammer an unsupported command.
      lineageLoadedKeys.add(parentSessionKey);
    })
    .finally(() => {
      lineageInFlight.delete(parentSessionKey);
    });
}

/** Resolve usage-animation ownership from known lineage, including settled children. */
export function isLinkedSubagentDescendant(childKey: string, ancestorKey: string): boolean {
  const device = deviceIdOfKey(childKey);
  if (childKey === ancestorKey || device !== deviceIdOfKey(ancestorKey)) return false;
  const links = linksByParentTool();
  const entries = lineageByParentKey()[ancestorKey]?.bySessionId;
  const visited = new Set<string>();
  for (let key = childKey; !visited.has(key);) {
    visited.add(key);
    const id = sessionIdOfKey(key);
    const live = links[parentToolByChild.get(key) ?? ""];
    const parentId = live?.childSessionId === id ? live.parentSessionId : entries?.[id]?.parentSessionId;
    if (!parentId) return false;
    key = sessionKey(parentId, device);
    if (key === ancestorKey) return true;
  }
  return false;
}

/** Include active descendants even after their parent turn has finished. */
export function runningSubagents(target: { sessionId: string; deviceId: string } | null) {
  if (!target) return [];
  const device = target.deviceId;
  const parentKey = sessionKey(target.sessionId, device);
  const workspace = parentKey === secondarySessionKey() ? secondaryWorkspaceId() : activeWorkspaceId();
  const entries = lineageByParentKey()[parentKey]?.bySessionId;
  const parents = new Map<string, string>();
  const launches = new Map<string, LinkedSubagentRecord>();
  for (const entry of Object.values(entries ?? {})) {
    if (entry.parentSessionId) parents.set(sessionKey(entry.sessionId, device), sessionKey(entry.parentSessionId, device));
  }
  for (const link of Object.values(linksByParentTool())) {
    if (link.deviceId !== device) continue;
    const key = sessionKey(link.childSessionId, device);
    parents.set(key, link.parentSessionKey);
    // A follow-up can link the same child again. Keep the original launch card's name.
    if (!launches.has(key)) launches.set(key, link);
  }
  const tasks = [];
  for (const [key, parent] of parents) {
    const child = childRuntimeByKey()[key];
    if (child?.status !== "running" || !child.turnId) continue;
    let ancestor = parent;
    for (let depth = 0; ancestor && depth < parents.size; depth++) {
      if (ancestor === parentKey) {
        const entry = entries?.[sessionIdOfKey(key)];
        const launch = launches.get(key);
        const launchId = launch?.parentToolCallId || entry?.parentToolCallId || sessionIdOfKey(key);
        tasks.push({ key, turnId: child.turnId, launchId, agentType: launch?.agentType, entry, workspace: entry?.workspaceId || workspace });
        break;
      }
      ancestor = parents.get(ancestor) ?? "";
    }
  }
  return tasks;
}

/** An accepted stop can precede the terminal event. Only a settled turn confirms it. */
export async function confirmSubagentEnd(key: string, turnId: string, workspaceId: string) {
  const child = untracked(childRuntimeByKey)[key];
  if (child?.status !== "running" || child.turnId !== turnId) return true;
  const device = deviceIdOfKey(key);
  const view = await getSessionTranscriptView(sessionIdOfKey(key), workspaceId, 1, undefined, undefined,
    device ? { target: device } : undefined).catch(() => null);
  if (untracked(childRuntimeByKey)[key] !== child) return true;
  const turn = view?.turns.find(item => item.turnId === turnId);
  if (!turn?.settled) return false;
  runningTurns.update(current => {
    if (current[key] !== turnId) return current;
    const next = { ...current };
    delete next[key];
    return next;
  });
  recordSubagentTurnEnded(key, turn.status === "done" ? "completed" : turn.status === "failed" ? "failed" : "cancelled", turnId);
  return true;
}

/** Reactive read of the linked subagent record for a parent tool call. */
export function linkedSubagentForTool(
  parentSessionKey: string | null,
  parentToolCallId?: string,
): LinkedSubagentRecord | null {
  if (!parentSessionKey || !parentToolCallId) return null;
  return linksByParentTool()[parentToolKey(parentSessionKey, parentToolCallId)] ?? null;
}

/** Resolve a child by its tool or session link, or by its parent-scoped agent id for follow-ups. */
export function lineageEntryForSubagent(
  parentSessionKey: string | null,
  parentToolCallId?: string,
  childSessionId?: string,
  agentId?: string,
): SessionLineageEntry | null {
  if (!parentSessionKey) return null;
  const bucket = lineageByParentKey()[parentSessionKey];
  if (!bucket) return null;
  if (parentToolCallId && bucket.byToolCallId[parentToolCallId]) {
    return bucket.byToolCallId[parentToolCallId]!;
  }
  if (childSessionId && bucket.bySessionId[childSessionId]) {
    return bucket.bySessionId[childSessionId]!;
  }
  return !childSessionId && agentId ? bucket.byAgentId.get(agentId) ?? null : null;
}

/** Reactive read of live child session runtime status (running / waiting / completed / failed / cancelled). */
export function childSubagentRuntimeState(
  childSessionId: string,
  deviceId?: string,
): {
  status: "running" | "waiting" | "completed" | "failed" | "cancelled" | null;
  startedAt?: number;
  durationMs?: number;
} {
  if (!childSessionId) return { status: null };
  const device = normalizedDevice(deviceId);
  const childKey = sessionKey(childSessionId, device);

  const hasPermission = pendingPermissions().some(
    entry => entry.sessionId === childSessionId && (!fleetActive() || (entry.deviceId ?? "") === device),
  );
  const hasQuestion = questionPrompts().some(
    entry => entry.sessionId === childSessionId && (!fleetActive() || (entry.deviceId ?? "") === device),
  );
  const tracked = childRuntimeByKey()[childKey];
  if (hasPermission || hasQuestion) {
    return { status: "waiting", startedAt: tracked?.startedAt, durationMs: tracked?.durationMs };
  }
  if (runningTurns()[childKey]) {
    return { status: "running", startedAt: tracked?.startedAt, durationMs: tracked?.durationMs };
  }
  if (tracked) {
    return { status: tracked.status, startedAt: tracked.startedAt, durationMs: tracked.durationMs };
  }
  if (failedAt()[childKey]) {
    return { status: "failed" };
  }
  return { status: null };
}

/** Test helper: resets all subagent link & lineage caches cleanly between test runs. */
export function resetSubagentLinkStore(): void {
  lineageInFlight.clear();
  lineageLoadedKeys.clear();
  parentToolByChild.clear();
  batch(() => {
    if (Object.keys(untracked(linksByParentTool)).length) linksByParentTool.set({});
    if (Object.keys(untracked(childRuntimeByKey)).length) childRuntimeByKey.set({});
    if (Object.keys(untracked(lineageByParentKey)).length) lineageByParentKey.set({});
  });
}
