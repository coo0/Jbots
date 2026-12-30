import { formatUsage } from "../../shared/usage/format";
import { numberFormatterAtLocale } from "../../../../../shared/i18n/formatNumber";
import type { UsageItem, UsageRow } from "../../shared/usage/types";

export function remainingRatio(usedRatio: number | null): number | null {
  return usedRatio === null || !Number.isFinite(usedRatio) ? null : Math.min(1, Math.max(0, 1 - usedRatio));
}

export function percentLabel(ratio: number, format: ReturnType<typeof numberFormatterAtLocale>): string {
  const percent = Math.floor(Math.min(1, Math.max(0, ratio)) * 100 + 1e-10);
  return (ratio > 0 && percent === 0 ? "<" : "") + format(ratio > 0 && percent === 0 ? .01 : percent / 100, { style: "percent" });
}

export function primaryUsage(rows: UsageRow[], modelId: string | null, now: number) {
  if (!modelId) return null;
  const matches = rows.filter(row => row.modelIds.includes(modelId));
  if (matches.length !== 1) return null;
  const row = matches[0];
  const item = row.primary == null ? undefined : row.items[row.primary];
  if (row.state !== "ready" || !item || item.remaining == null || !Number.isFinite(item.remaining)) return null;
  // Allow an automatic refresh to finish without blinking. Never extend a quota reset or manual sample.
  const expiry = Math.min((row.expiresAt ?? Infinity) + (row.interval > 0 && row.observedAt ? 60000 : 0), item.resetsAt ?? Infinity);
  return expiry > now ? { row, item, remaining: item.remaining, expiry } : null;
}

export function providerCapsuleLabel(item: UsageItem, remaining: number, format: ReturnType<typeof numberFormatterAtLocale>) {
  return formatUsage(item, remaining, format, true);
}

export function liveRequest(payload: Record<string, unknown>, after: number) {
  const details = payload.tokenDetails as { openbitfunModelRequest?: Record<string, unknown> } | undefined;
  const attempt = details?.openbitfunModelRequest;
  const tokens = payload.totalTokens;
  if (payload.isSubagent !== false || attempt?.version !== 1 || attempt.outcome !== "completed" || attempt.usageKnown !== true ||
    typeof attempt.attemptId !== "string" || !attempt.attemptId.trim() || typeof attempt.startedAt !== "string" ||
    typeof tokens !== "number" || !Number.isSafeInteger(tokens) || tokens <= 0) return null;
  const startedAt = Date.parse(attempt.startedAt);
  if (!(startedAt > after && startedAt <= Date.now())) return null;
  return { id: attempt.attemptId, tokens };
}
