import { formatUsage } from "./format";
import { computed, effect, signal, untracked } from "nsh";
import { numberFormatterAtLocale } from "../../../../../shared/i18n/formatNumber";
import { backendConnection, connectionState, entryDeviceId, fleetActive, hasLocalDesktopConnection, invokeCommand } from "../../../bridge";
import { controllerPort } from "../../../controller/controllerPort";
import { fleetDeviceById } from "../../../fleetStore";
import { isCommandUnavailable } from "../../../hostCommands";
import { currentLocale, tr } from "../../../i18n";
import { storedModels } from "../../../modelSettingsStore";
import { hasProductPolicy } from "../../../productLinks";
import { deviceContext } from "../../../state";
import { turnRefreshQueue, watchTurnRefresh } from "./turnRefresh";
import type { UsageConfig, UsageEditor, UsageItem, UsageRow, UsageTrial } from "./types";

export function usageEnabled(): boolean {
  return hasProductPolicy() || Boolean(controllerPort()?.bindNas);
}

export function canEditUsage(): boolean {
  return usageEnabled() && connectionState() === "connected" && hasLocalDesktopConnection() && (!fleetActive() || deviceContext() === entryDeviceId());
}

const format = computed(() => numberFormatterAtLocale(currentLocale()));
export function usageLabel(item: UsageItem): string {
  const amount = item.remaining;
  if (amount == null || !Number.isFinite(amount)) return "—";
  return formatUsage(item, amount, format());
}

// Keep the last painted value for the same sample, without reviving expired credit.
// Errors, revoked rows, device changes and a new sample all replace it immediately.
export function displaySnapshot(next: UsageRow[], previous: UsageRow[]): UsageRow[] {
  return next.map(row => {
    if ((row.state !== "stale" && row.state !== "expired") || !row.observedAt) return row;
    const prior = previous.find(old => ["ready", "expired", "stale"].includes(old.state) && old.sourceId === row.sourceId
      && old.observedAt === row.observedAt && old.template === row.template
      && old.modelIds.length === row.modelIds.length && old.modelIds.every((id, i) => id === row.modelIds[i]));
    if (!prior) return row;
    if (row.state === "stale" && row.interval > 0 && prior.state === "ready") return prior;
    return prior.items.length ? { ...row, items: prior.items, primary: prior.primary } : row;
  });
}

const command = "jbots_usage_list";
const stores = new Map<string, ReturnType<typeof createUsageStore>>();

function reachable(target: string) {
  return target ? fleetActive() && (target === entryDeviceId() || fleetDeviceById(target)?.state === "online") : !fleetActive();
}

// Split panes can show models owned by different peers, even with identical IDs.
function createUsageStore(target: string) {
  const rows = signal<UsageRow[]>([]);
  const usageBusy = signal(false);
  const usageError = signal("");
  let generation = 0;
  let viewers = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let scope: { connection: ReturnType<typeof backendConnection>; models: unknown } | undefined;
  let turns: ReturnType<typeof turnRefreshQueue> | undefined;
  let stopTurns: (() => void) | undefined;

  function matches(): boolean {
    return connectionState() === "connected" && scope?.connection === backendConnection() && reachable(target) && scope.models === storedModels();
  }

  function usageRows(): UsageRow[] {
    const current = rows();
    return matches() ? current : [];
  }

  function reset(): void {
    generation++;
    clearTimeout(timer);
    stopTurns?.();
    stopTurns = undefined;
    turns = undefined;
    scope = undefined;
    rows.set([]);
    usageBusy.set(false);
    usageError.set("");
  }

  // A single view subscription per connected target. Only the owner decides which
  // accounts are due for a network request; a list read never forces one.
  async function read(action: "list" | "refresh", sourceId?: string): Promise<void> {
    if (!usageEnabled() || connectionState() !== "connected" || !reachable(target)) return;
    if (!matches()) {
      reset();
      scope = { connection: backendConnection(), models: storedModels() };
    } else if (usageBusy() && action === "list") return;
    if (viewers && !turns) {
      const owner = scope;
      turns = turnRefreshQueue(target, usageRows, usageBusy, async (kind, id) => {
        if (scope === owner && matches()) await read(kind, id);
      });
      stopTurns = watchTurnRefresh(turns);
    }
    clearTimeout(timer);
    const ticket = ++generation;
    const isCurrent = () => ticket === generation && matches();
    usageBusy.set(true);
    usageError.set("");
    try {
      const route = target ? { target, requireFleet: true, isCurrent } : { isCurrent };
      let result = await invokeCommand<UsageRow[]>(command, { action, sourceId }, route);
      // A targeted refresh returns just one row. Re-read the authorized snapshot
      // rather than retaining other rows whose permissions may have changed.
      if (sourceId && isCurrent()) {
        result = await invokeCommand<UsageRow[]>(command, { action: "list" }, route);
      }
      if (!isCurrent()) return;
      rows.set(displaySnapshot(result, rows()));
      if (viewers) {
        const pending = result.some(row => row.interval > 0 && (row.state === "pending" || row.state === "stale"));
        const next = result.reduce((delay, row) => row.state === "ready" && row.interval > 0 && row.expiresAt
          ? Math.min(delay, Math.max(1500, row.expiresAt - Date.now())) : delay, 60000);
        timer = setTimeout(() => void read("list"), pending ? 1500 : next);
      }
    } catch (error) {
      if (!isCurrent()) return;
      rows.set([]);
      usageError.set(tr(isCommandUnavailable(error, command) ? "jbots.usage.unsupported" : "jbots.usage.unavailable"));
    } finally {
      if (ticket === generation) usageBusy.set(false);
    }
  }

  async function ensureUsageCurrent(modelId: string): Promise<void> {
    if (!modelId || (matches() && usageBusy())) return;
    const row = usageRows().find(item => item.modelIds.includes(modelId));
    if (row) {
      if (!(row.interval > 0) || row.state === "unsupported") return;
      const reset = row.primary == null ? undefined : row.items[row.primary]?.resetsAt;
      if (row.state === "ready" && Math.min(row.expiresAt ?? Infinity, reset ?? Infinity) > Date.now()) return;
    }
    await read("list");
  }

  function refreshUsage(sourceId?: string): Promise<void> {
    turns?.cancel(sourceId);
    return read("refresh", sourceId);
  }

  function subscribe() {
    if (++viewers === 1 || !matches()) void read("list");
    return () => {
      if (--viewers === 0) {
        stores.delete(target);
        reset();
      }
    };
  }
  function invalidate() {
    reset();
    if (viewers) void read("list");
  }
  return { usageRows, usageBusy, usageError, refreshUsage, ensureUsageCurrent, subscribe, invalidate };
}

function store(target = deviceContext()) {
  let current = stores.get(target);
  if (!current) {
    current = createUsageStore(target);
    stores.set(target, current);
  }
  return current;
}

export const usageBusy = (target = deviceContext()) => store(target).usageBusy();
export const usageError = () => connectionState() === "connected" && reachable(deviceContext())
  ? store().usageError() : tr("jbots.usage.unavailable");
export const usageRows = (target = deviceContext()) => store(target).usageRows();
export const refreshUsage = (sourceId?: string, target = deviceContext()) => store(target).refreshUsage(sourceId);
export const ensureUsageCurrent = (modelId: string, target = deviceContext()) => store(target).ensureUsageCurrent(modelId);

export function watchUsage(visible: () => boolean = () => true, device: () => string = deviceContext): void {
  const activeTarget = computed(() => {
    if (!usageEnabled() || !visible() || connectionState() !== "connected") return null;
    const target = device();
    return reachable(target) ? target : null;
  });
  effect(() => {
    const target = activeTarget();
    if (target === null) return;
    backendConnection(); storedModels();
    return untracked(() => store(target).subscribe());
  });
}

async function settings<T>(action: string, sourceId: string, config?: UsageConfig): Promise<T> {
  if (!canEditUsage()) throw new Error(tr("jbots.usage.unavailable"));
  const connection = backendConnection();
  const result = await invokeCommand<T>("jbots_usage_settings", { action, sourceId, config }, { localDesktopOnly: true });
  if (connection !== backendConnection() || !canEditUsage()) throw new Error(tr("jbots.usage.unavailable"));
  return result;
}

export const getUsage = (sourceId: string) => settings<UsageEditor>("get", sourceId);
export const testUsage = (sourceId: string, config: UsageConfig) => settings<UsageTrial>("test", sourceId, config);
export async function saveUsage(sourceId: string, config: UsageConfig): Promise<UsageEditor> {
  const saved = await settings<UsageEditor>("save", sourceId, config);
  store().invalidate();
  return saved;
}
