/** Periods and text for the standup window (SPEC §3.20). Dates are local, as YYYY-MM-DD. */

export interface Standup {
  since: string;
  sessions: number;
  commits: number;
  done: string[];
  next: string[];
  blockers: string[];
  loose_ends: string[];
  generated_at: number;
}

const DAY = 86_400_000;

export function isoDate(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

function atMidnight(d: Date): Date {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate());
}

/** The working day `n` working days before `now` (weekends skipped): Monday's 1 is Friday. */
export function workdaysBefore(now: Date, n: number): Date {
  let d = atMidnight(now);
  while (n > 0) {
    d = new Date(d.getFullYear(), d.getMonth(), d.getDate() - 1);
    if (d.getDay() !== 0 && d.getDay() !== 6) n--;
  }
  return d;
}

export interface Period {
  since: string;
  label: string;
}

const dayLabel = (d: Date) =>
  d.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" });

/** The choices offered: the last working day first (the default), then wider and narrower. */
export function periods(now: Date): Period[] {
  const last = workdaysBefore(now, 1);
  const two = workdaysBefore(now, 2);
  const week = new Date(atMidnight(now).getTime() - 6 * DAY);
  return [
    { since: isoDate(last), label: `Since ${dayLabel(last)}` },
    { since: isoDate(two), label: `Since ${dayLabel(two)}` },
    { since: isoDate(week), label: "Last 7 days" },
    { since: isoDate(now), label: "Today" },
  ];
}

/** Plain text for pasting into chat: the three sections, loose ends left out (they're yours). */
export function standupText(s: Standup, sinceLabel: string): string {
  const list = (xs: string[]) => xs.map((x) => `• ${x}`).join("\n");
  const parts = [`${sinceLabel}:\n${s.done.length ? list(s.done) : "• Nothing recorded"}`];
  if (s.next.length) parts.push(`Next:\n${list(s.next)}`);
  parts.push(s.blockers.length ? `Blockers:\n${list(s.blockers)}` : "Blockers: none");
  return parts.join("\n\n");
}

/** Split a bullet on `code` spans: odd indexes are code. */
export function codeSpans(s: string): string[] {
  return s.split("`");
}
