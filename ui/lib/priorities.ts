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

export interface ParsedStepCategory {
  category: 'immediate' | 'next' | 'verify' | 'optional' | 'followup' | null;
  label: string;
  badgeClass: string;
  cleanText: string;
  wave?: number;
}

export function parseStepCategory(raw: string): ParsedStepCategory {
  const trimmed = raw.trim();
  const match = trimmed.match(/^\[([a-zA-Z0-9\-_ ]+)\]\s*([\s\S]*)$/);
  if (match) {
    const rawTag = match[1].trim().toLowerCase();
    const cleanText = match[2].replace(/^[:-]\s*/, '').trim() || trimmed;
    if (['immediate', 'urgent', 'high', 'blocker', 'critical', 'fix', 'bug'].includes(rawTag)) {
      const label =
        rawTag === 'critical' ? 'Critical' :
        rawTag === 'fix' || rawTag === 'bug' ? 'Fix' : 'Immediate';
      return {
        category: 'immediate',
        label,
        badgeClass: 'bg-apricot-soft text-apricot border-apricot-line font-bold',
        cleanText,
      };
    }
    if (rawTag === 'gate') {
      return {
        category: 'immediate',
        label: 'Gate',
        badgeClass: 'bg-sun/25 text-ink border-sun font-bold',
        cleanText,
      };
    }
    if (['finding', 'findings', 'exception', 'exceptions'].includes(rawTag)) {
      return {
        category: 'immediate',
        label: 'Finding',
        badgeClass: 'bg-amber-100 text-amber-800 dark:bg-amber-950/40 dark:text-amber-300 border-amber-300 dark:border-amber-800 font-bold',
        cleanText,
      };
    }
    const waveMatch = rawTag.match(/^(?:wave\s*|w)(\d+)$/);
    if (waveMatch) {
      const wave = Math.max(1, parseInt(waveMatch[1], 10));
      return {
        category: 'next',
        label: `Wave ${wave}`,
        badgeClass: 'bg-sky-500/15 text-sky-600 dark:text-sky-300 border-sky-400/40 font-semibold',
        cleanText,
        wave,
      };
    }
    if (['next', 'priority', 'primary'].includes(rawTag)) {
      return {
        category: 'next',
        label: 'Next',
        badgeClass: 'bg-azure-soft text-azure border-azure-line font-semibold',
        cleanText,
      };
    }
    if (['verify', 'test', 'validation', 'check'].includes(rawTag)) {
      return {
        category: 'verify',
        label: 'Verify',
        badgeClass: 'bg-emerald-50 text-emerald-700 dark:bg-emerald-950/30 dark:text-emerald-400 border-emerald-300 dark:border-emerald-800 font-semibold',
        cleanText,
      };
    }
    if (['optional', 'nice-to-have', 'low', 'polish', 'chore'].includes(rawTag)) {
      return {
        category: 'optional',
        label: 'Optional',
        badgeClass: 'bg-paper text-muted border-line font-normal',
        cleanText,
      };
    }
    if (['follow-up', 'followup', 'future'].includes(rawTag)) {
      return {
        category: 'followup',
        label: 'Follow-up',
        badgeClass: 'bg-apricot-soft/60 text-apricot/90 border-apricot-line/60 font-semibold',
        cleanText,
      };
    }
    return {
      category: null,
      label: match[1].trim(),
      badgeClass: 'bg-paper text-muted border-line',
      cleanText,
    };
  }
  return {
    category: null,
    label: '',
    badgeClass: '',
    cleanText: trimmed,
  };
}
