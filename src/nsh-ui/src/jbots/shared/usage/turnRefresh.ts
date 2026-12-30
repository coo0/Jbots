import { listenEvent } from "../../../bridge";
import { onComposerTokenUsage } from "../../../composerStatusStore";
import { modelCatalogTarget } from "../../../modelStore";
import { deviceIdOfKey, runningTurns, sessionKey } from "../../../state";
import type { UsageRow } from "./types";

const SETTLE_MS = 3000;

// The selected model can change before a turn finishes. Only actual metered
// requests identify which accounts that turn used (including model pools).
export function turnRefreshQueue(
  target: string, rows: () => UsageRow[], busy: () => boolean,
  read: (action: "list" | "refresh", sourceId?: string) => Promise<void>,
) {
  const turns = new Map<string, { id: string; models: Set<string> }>();
  const pending = new Map<string, { model: string; observedAt?: number | null }>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  function record(key: string, turnId: string, modelConfigId: string) {
    const { deviceId, modelId: model } = modelCatalogTarget(modelConfigId, deviceIdOfKey(key));
    if (deviceId !== target) return;
    const current = turns.get(key);
    if (current?.id === turnId) current.models.add(model);
    else turns.set(key, { id: turnId, models: new Set([model]) });
  }

  function finish(key: string, turnId: string) {
    const turn = turns.get(key);
    if (!turn || turn.id !== turnId) return;
    turns.delete(key);
    for (const model of turn.models) {
      const matches = rows().filter(row => row.modelIds.includes(model));
      if (matches.length !== 1 || !(matches[0].interval > 0) || matches[0].state !== "ready") continue;
      const row = matches[0];
      pending.set(row.sourceId, { model, observedAt: row.observedAt });
      clearTimeout(timer);
      timer = setTimeout(flush, SETTLE_MS);
    }
  }

  async function flush() {
    if (!pending.size) return;
    if (busy()) {
      timer = setTimeout(flush, 300);
      return;
    }
    // Recheck remote visibility and manual-only mode. List already schedules
    // expired samples; don't force a second request after a newer sample.
    const batch = [...pending];
    await read("list");
    for (const [sourceId, sample] of batch) {
      if (pending.get(sourceId) !== sample) continue;
      pending.delete(sourceId);
      const row = rows().find(item => item.sourceId === sourceId);
      if (row && row.interval > 0 && row.state === "ready" && row.modelIds.includes(sample.model)
        && row.observedAt === sample.observedAt) await read("refresh", sourceId);
    }
  }

  function cancel(sourceId?: string) {
    if (sourceId) pending.delete(sourceId);
    else pending.clear();
    if (!pending.size) clearTimeout(timer);
  }

  return { record, finish, cancel };
}

export function watchTurnRefresh(queue: ReturnType<typeof turnRefreshQueue>) {
  // Terminal events may overtake the last usage frame. Match the exact session
  // and turn during settlement; don't infer the account from the next turn.
  const settled = new Map<string, { id: string; until: number }>();
  const off = onComposerTokenUsage((payload, key, seq) => {
    const { turnId, modelConfigId, totalTokens } = payload;
    if (seq === null || typeof turnId !== "string" || !turnId || typeof modelConfigId !== "string" ||
      !modelConfigId || typeof totalTokens !== "number" || !(totalTokens > 0)) return;
    const recent = settled.get(key);
    const late = recent?.id === turnId && recent.until >= Date.now();
    if (runningTurns()[key] === turnId) queue.record(key, turnId, modelConfigId);
    else if (late && !runningTurns()[key]) {
      queue.record(key, turnId, modelConfigId);
      queue.finish(key, turnId);
    }
  });
  const listeners = ["completed", "failed", "interrupted", "cancelled"].map(kind =>
    listenEvent<{ sessionId?: string; turnId?: string }>(`agentic://dialog-turn-${kind}`, (event, meta) => {
      if (!event?.sessionId || !event.turnId) return;
      const key = sessionKey(event.sessionId, meta.origin);
      const now = Date.now();
      for (const [id, recent] of settled) if (recent.until < now) settled.delete(id);
      settled.set(key, { id: event.turnId, until: now + SETTLE_MS });
      queue.finish(key, event.turnId);
    }));
  return () => {
    off();
    for (const stop of listeners) stop();
    queue.cancel();
  };
}
