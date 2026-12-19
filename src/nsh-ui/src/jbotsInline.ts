import { signal } from "nsh";

export interface JbotsInlineQuestion {
  requestId: string;
  sessionId: string;
  question: string;
  answer?: string;
  startedAt: number;
  turnId: string;
}

/** Transient optimistic messages; persisted transcript rows replace these by requestId. */
export const jbotsInlineQuestions = signal<readonly JbotsInlineQuestion[]>([]);
const inFlight = new Set<string>();

export function createJbotsInline(sessionId: string, question: string, requestId: string): JbotsInlineQuestion | null {
  const key = `${sessionId}\u0000${question.trim()}`;
  if (inFlight.has(key)) return null;
  inFlight.add(key);
  const entry = {
    requestId,
    turnId: `jbots-inline-${requestId}`,
    sessionId,
    question,
    startedAt: Date.now(),
  };
  jbotsInlineQuestions.update(items => [...items, entry]);
  return entry;
}

export function finishJbotsInline(requestId: string, keepOptimistic = false): void {
  const entry = jbotsInlineQuestions().find(item => item.requestId === requestId);
  if (entry) inFlight.delete(`${entry.sessionId}\u0000${entry.question.trim()}`);
  if (!keepOptimistic) jbotsInlineQuestions.update(items => items.filter(item => item.requestId !== requestId));
}

/** Call when a persisted main-transcript exchange with this request id is visible. */
export function reconcileJbotsInline(persistedRequestIds: ReadonlySet<string>): void {
  const completed = jbotsInlineQuestions().filter(item =>
    persistedRequestIds.has(item.requestId) || persistedRequestIds.has(item.turnId));
  for (const item of completed) inFlight.delete(`${item.sessionId}\u0000${item.question.trim()}`);
  if (completed.length) {
    const ids = new Set(completed.map(item => item.requestId));
    jbotsInlineQuestions.update(items => items.filter(item => !ids.has(item.requestId)));
  }
}

export function inlineEvent(event: string, data: Record<string, unknown>): void {
  const id = data.turnId ?? data.turn_id;
  if (typeof id !== "string" || !id.startsWith("btw-turn-jbots-lite-")) return;
  const requestId = id.slice("btw-turn-".length);
  const current = jbotsInlineQuestions().find(q => q.requestId === requestId);
  if (!current) return;
  const failed = /dialog-turn-(failed|cancelled|interrupted)$/.test(event);
  if (failed || (event === "agentic://text-chunk" && typeof data.text === "string")) {
    const answer = failed ? "问题未能完成，请重新发送。" : (current.answer ?? "") + String(data.text);
    jbotsInlineQuestions.update(items => items.map(q => q === current ? { ...q, answer } : q));
    if (failed) finishJbotsInline(requestId, true);
  }
}
