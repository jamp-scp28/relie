// Ordering + due-date wording for the Priorities board.

export type Task = {
  id: number;
  title: string;
  due: string | null; // YYYY-MM-DD
  dueTime?: string | null; // HH:MM; with `due`, when the reminder fires
  priority: 1 | 2 | 3; // high, medium, low
  doneAt: string | null;
  sessionId: string | null;
  createdAt: string;
  project?: string | null;
  archived?: boolean;
};

export type DueTone = 'overdue' | 'soon' | 'week' | 'later';

/** Today as YYYY-MM-DD in the viewer's timezone. */
export const today = () => new Date().toLocaleDateString('en-CA');

const dayNumber = (ymd: string) => {
  const [y, m, d] = ymd.split('-').map(Number);
  return Date.UTC(y, m - 1, d) / 86_400_000;
};

export function dueLabel(due: string | null, now: string, time?: string | null): { text: string; tone: DueTone } | null {
  const label = dateLabel(due, now);
  return label && time ? { ...label, text: `${label.text} · ${time}` } : label;
}

function dateLabel(due: string | null, now: string): { text: string; tone: DueTone } | null {
  if (!due) return null;
  const days = dayNumber(due) - dayNumber(now);
  if (days < 0) return { text: `Overdue ${-days}d`, tone: 'overdue' };
  if (days === 0) return { text: 'Today', tone: 'soon' };
  if (days === 1) return { text: 'Tomorrow', tone: 'soon' };
  if (days <= 7) return { text: `in ${days}d`, tone: 'week' };
  const [y, m, d] = due.split('-').map(Number);
  return { text: new Date(y, m - 1, d).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }), tone: 'later' };
}

/** Pending first; within pending: overdue, then priority, then nearest date (undated last). Done: most recent first. */
export function sortTasks(tasks: Task[], now: string): Task[] {
  const overdue = (t: Task) => (t.due && t.due < now ? 0 : 1);
  return [...tasks].sort((a, b) => {
    if (!!a.doneAt !== !!b.doneAt) return a.doneAt ? 1 : -1;
    if (a.doneAt && b.doneAt) return b.doneAt.localeCompare(a.doneAt);
    return (
      overdue(a) - overdue(b) ||
      a.priority - b.priority ||
      (a.due ?? '9999').localeCompare(b.due ?? '9999') ||
      a.id - b.id
    );
  });
}
