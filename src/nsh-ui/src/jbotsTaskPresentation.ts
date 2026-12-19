import type { JbotsTask } from './jbotsTaskStore';

export const statuses = ['running', 'failed', 'interrupted', 'completed', 'cancelled'] as const;

export function taskTitle(row: Pick<JbotsTask, 'task' | 'title'>): string {
  const subject = row.title.trim()
    .replace(/^(?:任务\s*)?(?:[甲乙丙丁戊己庚辛壬癸]|[A-Z]|\d+)(?:\s*修订版)?\s*[:：、]\s*/u, '')
    .replace(/^(?:任务\s*)?(?:[甲乙丙丁戊己庚辛壬癸]|[A-Z]|\d+)?\s*(?:修订版|修正版|更新版)$/u, '')
    .replace(/^(?:任务\s*)?[甲乙丙丁戊己庚辛壬癸]$/u, '').trim();
  if (subject && subject !== row.task) return subject;
  return row.task.replace(/[-_]+/g, ' ').trim() || row.task;
}

function rank(row: JbotsTask) {
  return statuses.indexOf(row.status) * 2 + Number(row.status === 'completed' && !row.unread);
}
export function compareTasks(a: JbotsTask, b: JbotsTask) {
  return rank(a) - rank(b) || b.updatedAt - a.updatedAt || a.task.localeCompare(b.task);
}

export function taskCounts(rows: readonly JbotsTask[]) {
  const counts = { running: 0, failed: 0, interrupted: 0, completed: 0, cancelled: 0, unread: 0 };
  for (const row of rows) {
    counts[row.status]++;
    if (row.unread) counts.unread++;
  }
  return counts;
}
