// "/remind tomorrow 9am call the bank" → { title, due, dueTime }. English + basic Spanish.
// Recognized at the start of the text: today/hoy, tomorrow/mañana, weekday names, YYYY-MM-DD, "in 20m|2h|3d" /
// "en 20 min", and a time: 9am, 9:30pm, 21:00, "at 9" ("a las 9"). Whatever is left is the title.

export type Reminder = { title: string; due: string; dueTime: string | null };

const pad = (n: number) => String(n).padStart(2, '0');
const ymd = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

const WEEKDAYS: Record<string, number> = {
  sunday: 0, sun: 0, domingo: 0, monday: 1, mon: 1, lunes: 1, tuesday: 2, tue: 2, martes: 2,
  wednesday: 3, wed: 3, miercoles: 3, 'miércoles': 3, thursday: 4, thu: 4, jueves: 4,
  friday: 5, fri: 5, viernes: 5, saturday: 6, sat: 6, sabado: 6, 'sábado': 6,
};

/** null when there's no title left. `now` is injectable for the self-check. */
export function parseReminder(input: string, now = new Date()): Reminder | null {
  let rest = input.trim().replace(/^\/(remind|recordar)\s*/i, '');
  const day = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  let date: Date | null = null;
  let time: string | null = null;

  const eat = (re: RegExp) => {
    const m = rest.match(re);
    if (m) rest = rest.slice(m[0].length).trim();
    return m;
  };

  // Up to two leading tokens: a day and/or a time, in either order.
  for (let i = 0; i < 3; i++) {
    let m: RegExpMatchArray | null = null;
    if (!date && (m = eat(/^(today|hoy)\b/i))) date = day;
    else if (!date && (m = eat(/^(tomorrow|mañana|manana)\b/i))) date = new Date(day.getTime() + 86_400_000);
    else if (!date && (m = eat(/^(\d{4})-(\d{2})-(\d{2})\b/))) date = new Date(+m[1], +m[2] - 1, +m[3]);
    else if (!date && (m = eat(/^(?:next\s+|el\s+)?([a-záé]+)\b/i)) && WEEKDAYS[m[1].toLowerCase()] !== undefined) {
      const target = WEEKDAYS[m[1].toLowerCase()];
      const ahead = (target - day.getDay() + 7) % 7 || 7; // a weekday always means the next one, not today
      date = new Date(day.getTime() + ahead * 86_400_000);
    } else if (m && !date) {
      rest = `${m[0]} ${rest}`.trim(); // not a weekday: put the word back
      m = null;
    }
    if (m) continue;

    if (!time && !date && (m = eat(/^(?:in|en)\s+(\d+)\s*(m|min|mins|minutes?|minutos?|h|hrs?|hours?|horas?|d|days?|d[ií]as?)\b/i))) {
      const n = +m[1];
      const unit = m[2].toLowerCase()[0];
      const at = new Date(now.getTime() + n * (unit === 'm' ? 60_000 : unit === 'h' ? 3_600_000 : 86_400_000));
      date = new Date(at.getFullYear(), at.getMonth(), at.getDate());
      if (unit !== 'd') time = `${pad(at.getHours())}:${pad(at.getMinutes())}`;
      continue;
    }
    if (!time && (m = eat(/^(?:at\s+|a\s+las\s+|a\s+la\s+)?(\d{1,2})(?::(\d{2}))?\s*(am|pm|a\.m\.|p\.m\.)?(?=\s|$)/i))) {
      let h = +m[1];
      const min = m[2] ? +m[2] : 0;
      const ap = m[3]?.toLowerCase()[0];
      const hasMarker = !!(m[2] || m[3] || /^(at|a)\s/i.test(m[0]));
      if (!hasMarker || h > 23 || min > 59 || (ap && h > 12)) {
        rest = `${m[0]} ${rest}`.trim(); // a bare number is part of the title ("3 things to buy")
        break;
      }
      if (ap === 'p' && h < 12) h += 12;
      if (ap === 'a' && h === 12) h = 0;
      time = `${pad(h)}:${pad(min)}`;
      continue;
    }
    break;
  }

  rest = rest.replace(/^(to|que|de|:|-)\s+/i, '').trim();
  if (!rest) return null;
  // A time with no day means today, or tomorrow if that time already passed.
  if (!date) {
    date = day;
    if (time && time <= `${pad(now.getHours())}:${pad(now.getMinutes())}`) date = new Date(day.getTime() + 86_400_000);
  }
  return { title: rest, due: ymd(date), dueTime: time };
}
