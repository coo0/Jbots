import { effect, signal, untracked } from "nsh";
import { backendConnection, connectionState, entryDeviceId, fleetActive, listenEvent } from "../../../bridge";
import { fleetDeviceById, fleetNavigator, fleetPrompts, fleetSessionOwner, fleetSessionRow } from "../../../fleetStore";
import type { FleetDevice } from "../../../fleetTypes";
import { readQuestions } from "../../../questionDraft";
import { sessionSummaryOnDevice } from "../../../state";

export interface PhoneAlertEvent {
  kind: "completed" | "failed" | "permission" | "question" | "offline" | "online";
  deviceId: string;
  workspaceId?: string;
  sessionId?: string;
  eventId: string;
  label?: string;
}

type WirePayload = Record<string, unknown>;
type SessionAlertKind = Exclude<PhoneAlertEvent["kind"], "offline" | "online">;

const OFFLINE_DEBOUNCE_MS = 5_000;
let presenceSequence = 0;

function asRecord(value: unknown): WirePayload | undefined {
  return value && typeof value === "object" ? value as WirePayload : undefined;
}

function nonBlank(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value : undefined;
}

function isComputer(device: FleetDevice | null): device is FleetDevice {
  return device?.hostKind === "desktop" || device?.hostKind === "cli";
}

function hasConfirmedOfflineState(device: FleetDevice): boolean {
  return device.state === "offline" && device.stateReason !== "presence_unknown";
}

/** Emits notification candidates only; the caller owns deduplication and presentation. */
export function startPhoneAlertEvents(emit: (event: PhoneAlertEvent) => void): () => void {
  const stopped = signal(false);

  function emitSession(kind: SessionAlertKind, deviceId: string, payload: WirePayload | undefined, eventId: unknown): void {
    const sessionId = nonBlank(payload?.sessionId ?? payload?.session_id);
    const id = nonBlank(eventId);
    if (stopped() || !fleetActive() || !deviceId || !sessionId || !id) return;
    if (!isComputer(fleetDeviceById(deviceId))) return;

    // Confirm the stream's origin, never the current device/workspace selection.
    const row = fleetSessionRow(deviceId, sessionId);
    if (row && (row.deviceId !== deviceId || row.parentSessionId)) return;
    const indexedOwner = row ? deviceId : fleetSessionOwner(sessionId);
    if (indexedOwner && indexedOwner !== deviceId) return;
    // An older session can be absent from the bounded navigator but already paged in.
    const summary = row ? null : sessionSummaryOnDevice(sessionId, deviceId);
    if (!row && summary?.deviceId !== deviceId) return;

    const workspaceId = nonBlank(row?.workspaceId ?? summary?.workspaceId);
    const claimedWorkspace = nonBlank(payload?.workspaceId ?? payload?.workspace_id);
    if (claimedWorkspace && workspaceId && claimedWorkspace !== workspaceId) return;
    const label = (row?.title ?? summary?.sessionName)?.trim();
    emit({ kind, deviceId, sessionId, eventId: id, ...(workspaceId ? { workspaceId } : {}), ...(label ? { label } : {}) });
  }

  const unsubscribers = [
    listenEvent<WirePayload>("agentic://dialog-turn-completed", (payload, { origin }) => {
      emitSession(payload?.success === false ? "failed" : "completed", origin, payload, payload?.turnId ?? payload?.turn_id);
    }),
    listenEvent<WirePayload>("agentic://dialog-turn-failed", (payload, { origin }) => {
      emitSession("failed", origin, payload, payload?.turnId ?? payload?.turn_id);
    }),
    listenEvent<WirePayload>("permission://event", (payload, { origin }) => {
      if (payload?.event !== "asked") return;
      const request = asRecord(payload.request);
      emitSession("permission", origin, request, request?.requestId);
    }),
    listenEvent<WirePayload>("backend-event-toolawaitinguserinput", (payload, { origin }) => {
      const question = asRecord(payload?.value ?? payload);
      if (readQuestions(question?.questions).length === 0) return;
      emitSession("question", origin, question, question?.toolId ?? question?.tool_id);
    }),
  ];

  // A live event may have arrived while Android suspended the link. The
  // restored mailbox and live prompts use the same request/tool IDs.
  effect(() => {
    if (stopped() || !fleetActive() || connectionState() !== "connected") return;
    const mailbox = fleetPrompts();
    const index = fleetNavigator();
    if (!mailbox || !index) return;
    untracked(() => {
      for (const item of mailbox.prompts) {
        if (!item.answerable || (item.kind !== "permission" && item.kind !== "question")) continue;
        emitSession(item.kind === "question" ? "question" : "permission", item.deviceId,
          { sessionId: item.sessionId, workspaceId: item.workspaceId }, item.promptId);
      }
    });
  });

  // Only a device seen online in this listener can go offline. A reported
  // outage keeps the same receipt until that device is explicitly online again.
  const presence = new Map<string, { outageId?: string }>();
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  let source = backendConnection();
  let previousEntry = entryDeviceId();
  let previousView = fleetNavigator();
  let suspendedView: ReturnType<typeof fleetNavigator> = null;

  function cancelTimer(deviceId: string): void {
    const timer = timers.get(deviceId);
    if (timer !== undefined) clearTimeout(timer);
    timers.delete(deviceId);
  }

  function cancelTimers(): void {
    for (const deviceId of timers.keys()) cancelTimer(deviceId);
  }

  effect(() => {
    // NSH effects have no disposer. When stopped this branch stops tracking
    // every fleet signal, in addition to explicit timer and event cleanup.
    if (stopped()) return;
    const connection = backendConnection();
    const entry = entryDeviceId();
    const connected = connectionState() === "connected" && fleetActive();
    const view = fleetNavigator();
    untracked(() => {
      if (source !== connection) {
        source = connection;
        presence.clear();
        cancelTimers();
        suspendedView = previousView;
      }
      if (previousEntry !== entry) {
        previousEntry = entry;
        cancelTimers();
        suspendedView = previousView;
      }
      previousView = view;
      if (!connected || !view || view === suspendedView) {
        if (!connected) suspendedView = view;
        cancelTimers();
        return;
      }
      suspendedView = null;

      const computers = view.devices.filter(isComputer);
      const ids = new Set(computers.map(device => device.deviceId));
      for (const deviceId of presence.keys()) {
        if (ids.has(deviceId)) continue;
        cancelTimer(deviceId);
        presence.delete(deviceId);
      }
      for (const device of computers) {
        if (stopped()) return;
        const { deviceId } = device;
        const tracked = presence.get(deviceId);
        const label = device.name.trim();
        if (device.state === "online") {
          cancelTimer(deviceId);
          presence.set(deviceId, {});
          if (tracked?.outageId) {
            emit({ kind: "online", deviceId, eventId: tracked.outageId, ...(label ? { label } : {}) });
          }
        } else if (!hasConfirmedOfflineState(device)) {
          cancelTimer(deviceId);
        } else if (tracked && !tracked.outageId && !timers.has(deviceId)) {
          timers.set(deviceId, setTimeout(() => {
            timers.delete(deviceId);
            if (stopped() || backendConnection() !== connection || entryDeviceId() !== entry ||
                connectionState() !== "connected" || !fleetActive()) return;
            const current = fleetDeviceById(deviceId);
            if (!isComputer(current) || !hasConfirmedOfflineState(current)) return;
            const eventId = `presence:${Date.now()}:${++presenceSequence}`;
            presence.set(deviceId, { outageId: eventId });
            const currentLabel = current.name.trim();
            emit({ kind: "offline", deviceId, eventId, ...(currentLabel ? { label: currentLabel } : {}) });
          }, OFFLINE_DEBOUNCE_MS));
        }
      }
    });
  });

  return () => {
    if (stopped()) return;
    stopped.set(true);
    for (const unsubscribe of unsubscribers) unsubscribe();
    cancelTimers();
    presence.clear();
  };
}
