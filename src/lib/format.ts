import type { AlertKind, Session, Status, UsageWindow } from "./types";

export const STATUS_LABEL: Record<Status, string> = {
  starting: "new",
  working: "working",
  needs_permission: "permission",
  needs_input: "your turn",
  idle: "ready",
  error: "error",
  closed: "closed",
};

export const ALERT_EMOJI: Record<AlertKind, string> = {
  denied: "🚫",
  stop_failure: "⚠️",
  repeated_failure: "🔁",
  waiting: "⏳",
  job: "🚦",
  slow: "🐌",
  compact: "📦",
  finished: "✅",
  pr: "🔀",
};

const CLOSED_REASON: Record<string, string> = {
  prompt_input_exit: "exited",
  clear: "cleared",
  other: "tab closed",
  logout: "logged out",
  lost: "process gone",
  idle: "closed",
};

/** "claude-opus-5-5[1m]" → "Opus 5.5 1M"; "claude-haiku-4-5-20251001" → "Haiku 4.5". Unknown
 * shapes are shown as they are, without the "claude-" prefix. */
export function modelLabel(model: string): string {
  const [id, ctx] = model.split("[");
  const m = /^(?:claude-)?([a-z]+)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/.exec(id);
  const name = m
    ? `${m[1][0].toUpperCase()}${m[1].slice(1)} ${m[2]}${m[3] ? `.${m[3]}` : ""}`
    : id.replace(/^claude-/, "");
  return ctx ? `${name} ${ctx.replace("]", "").toUpperCase()}` : name;
}

export function closedLabel(s: Session): string {
  return CLOSED_REASON[s.closed_reason ?? ""] ?? "closed";
}

/** Largest unit only: "42s", "5m", "3h", "2d". */
export function elapsed(fromMs: number, nowMs: number): string {
  const s = Math.max(0, Math.floor((nowMs - fromMs) / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h`;
  return `${Math.floor(h / 24)}d`;
}

/** What to call a session: the name given in the sidebar, its title, its first prompt. */
export function sessionName(s: Session): string {
  return s.user_title ?? s.title ?? s.first_prompt ?? "New session";
}

export function projectName(s: Session): string {
  return s.project?.name ?? s.cwd?.split("/").pop() ?? s.session_id.slice(0, 8);
}

export function projectKey(s: Session): string {
  return s.project?.root ?? s.cwd ?? s.session_id;
}

/** "3:20 pm" today, else "Tue 9:00 am". */
export function resetTime(ms: number, now: number): string {
  const d = new Date(ms);
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }).toLowerCase();
  const sameDay = new Date(now).toDateString() === d.toDateString();
  return sameDay ? time : `${d.toLocaleDateString([], { weekday: "short" })} ${time}`;
}

/** Bar colour for a usage percentage. */
export function usageLevel(percent: number): "ok" | "high" | "critical" {
  return percent >= 90 ? "critical" : percent >= 70 ? "high" : "ok";
}

/** A usage window as of `now`: once its reset time has passed the old percentage no longer
 * applies (shown as reset until the next update). Shared by the footer and the strip. */
export function usageNow(
  w: UsageWindow | null,
  now: number,
): { percent: number; reset: boolean } | null {
  if (!w) return null;
  const reset = w.resets_at !== null && w.resets_at <= now;
  return { percent: reset ? 0 : w.percent, reset };
}
