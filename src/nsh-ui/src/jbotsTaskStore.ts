import { compareTasks } from './jbotsTaskPresentation';
import { computed, effect, signal, Storage } from 'nsh';
import { entryDeviceId, fleetActive, invokeCommand, listenEvent } from './bridge';
import { activeSessionId, activeSessionDevice } from './sessionIdentity';

export interface JbotsTask {
  owner: string; workerId: string; workspaceId: string; turnId: string;
  title: string; task: string; version: number; updatedAt: number;
  status: 'running' | 'completed' | 'failed' | 'cancelled' | 'interrupted';
  unread: boolean;
}
const rows = signal<JbotsTask[]>([]);
const flags = signal<Record<string, 'read' | 'hidden'>>({});
const prefKey = 'jbots.task-panel.v1';
const local = () => !fleetActive() || activeSessionDevice() === entryDeviceId();
const key = (t: JbotsTask) => `${t.owner}/${t.workerId}/${t.turnId}/${t.status}`;
export const jbotsTasks = computed(() => !local() ? [] : rows()
  .filter(t => t.owner === activeSessionId() && flags()[key(t)] !== 'hidden')
  .map(t => ({ ...t, unread: !flags()[key(t)] && (t.status === 'completed' || t.status === 'failed') }))
  .sort(compareTasks));
let saving = Promise.resolve();
function remember(tasks: JbotsTask[], flag: 'read' | 'hidden') {
  const next = { ...flags() };
  for (const t of tasks) next[key(t)] = flag;
  flags.set(next);
  saving = saving.then(() => Storage.setItem(prefKey, JSON.stringify(flags()))).catch(() => undefined);
}
export function markTaskRead(t: JbotsTask) { remember([t], 'read'); }
export function hideTask(t: JbotsTask) { remember([t], 'hidden'); }
export function clearFinishedTasks() { remember(jbotsTasks().filter(t => t.status !== 'running'), 'hidden'); }
export function isTaskTurn(id: string) { return !!id && rows().some(t => t.turnId === id); }
function merge(t: JbotsTask): boolean {
  if (!t?.workerId || !t.owner || !t.turnId) return false;
  const old = rows().find(x => x.workerId === t.workerId && x.owner === t.owner);
  if (old && (old.updatedAt > t.updatedAt || (old.turnId === t.turnId && old.status !== 'running'))) return false;
  rows.set([...rows().filter(x => x !== old), t]);
  return true;
}
export function startTaskEvents(onFinish: (task: JbotsTask) => void) {
  void Storage.getItem(prefKey).then(raw => {
    if (raw) flags.set({ ...JSON.parse(raw), ...flags() });
  }).catch(() => undefined);
  const stop = listenEvent<JbotsTask>('jbots://task-changed', (t, meta) => {
    if (fleetActive() && meta.origin && meta.origin !== entryDeviceId()) return;
    if (merge(t) && ['completed','failed','interrupted'].includes(t.status)) onFinish(t);
  });
  effect(() => {
    const sessionId = activeSessionId();
    if (!sessionId || !local()) return;
    void invokeCommand<JbotsTask[]>('jbots_list_tasks', { sessionId }, fleetActive() ? { target: activeSessionDevice() } : undefined)
      .then(items => { for (const t of items) if (t.owner === sessionId) merge(t); })
      .catch(() => { /* Unavailable on non-assistant hosts. */ });
  });
  return stop;
}
