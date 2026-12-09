//! Usage event log (SPEC §3.22): one JSON line per event, in daily files
//! `%APPDATA%\cc-sidebar\events\YYYY-MM-DD.jsonl` (UTC days), kept for `KEEP_DAYS`. It records
//! hook events, status changes, sidebar actions and health events, so later analysis can ask
//! how sessions and the sidebar are used. Metadata only: never prompt, answer, command or file
//! text. Writing is best effort and never fails a caller.
use crate::session::{Ms, Session, Status};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const KEEP_DAYS: i64 = 90;
const DAY_MS: i64 = 86_400_000;

struct Log {
    dir: PathBuf,
    day: i64,
    file: Option<std::fs::File>,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

/// Start logging into `dir` (created if needed) and delete files past the retention period.
pub fn init(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    prune(&dir, now() as i64 / DAY_MS);
    let _ = LOG.set(Mutex::new(Log {
        dir,
        day: -1,
        file: None,
    }));
}

fn now() -> Ms {
    crate::server::now_ms()
}

/// Record an event of kind `k` now. `fields` is a JSON object; null fields are left out.
pub fn record(kind: &str, fields: Value) {
    record_at(now(), kind, fields);
}

/// Record an event that happened at `t` (ms since the epoch), e.g. a status change.
pub fn record_at(t: Ms, kind: &str, fields: Value) {
    let Some(log) = LOG.get() else { return };
    let mut log = log.lock().unwrap();
    let day = now() as i64 / DAY_MS;
    if day != log.day || log.file.is_none() {
        if log.day >= 0 && day != log.day {
            prune(&log.dir, day);
        }
        log.day = day;
        log.file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log.dir.join(file_name(day)))
            .map_err(|e| log::warn!("event log: {e}"))
            .ok();
    }
    if let Some(f) = log.file.as_mut()
        && writeln!(f, "{}", line(t, kind, fields)).is_err()
    {
        log.file = None;
    }
}

/// One log line: `{"t":…,"k":…, …fields}` with null fields dropped.
pub fn line(t: Ms, kind: &str, fields: Value) -> String {
    let mut m = Map::new();
    m.insert("t".into(), t.into());
    m.insert("k".into(), kind.into());
    if let Value::Object(f) = fields {
        m.extend(f.into_iter().filter(|(_, v)| !v.is_null()));
    }
    Value::Object(m).to_string()
}

/// `YYYY-MM-DD.jsonl` for a day number (days since 1970-01-01, UTC).
pub fn file_name(day: i64) -> String {
    let (y, m, d) = civil(day);
    format!("{y:04}-{m:02}-{d:02}.jsonl")
}

/// The day number a log file name stands for, if it is one.
pub fn file_day(name: &str) -> Option<i64> {
    let s = name.strip_suffix(".jsonl")?;
    let mut it = s.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    if s.len() != 10 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// Delete log files older than `KEEP_DAYS` before `today`.
pub fn prune(dir: &Path, today: i64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        if let Some(day) = name.to_str().and_then(file_day)
            && day < today - KEEP_DAYS
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// Howard Hinnant's civil-date algorithms (proleptic Gregorian).
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn status_name(s: Status) -> Value {
    serde_json::to_value(s).unwrap_or(Value::Null)
}

/// What an action on a session finds: its status, for how long, whether it was unread, and
/// its project. The wait (`for_ms`) is how long the session had been waiting on the user.
pub fn session_fields(s: &Session, now: Ms) -> Value {
    json!({
        "sid": s.session_id,
        "st": status_name(s.status),
        "for_ms": now.saturating_sub(s.status_since),
        "unread": s.unread,
        "proj": s.project.as_ref().map(|p| p.root.clone()),
    })
}

/// Status changes, found by comparing each tick's sessions with the last. Catches every
/// cause (hooks, timers, liveness) in one place, timed by the session's `status_since`.
#[derive(Default)]
pub struct Watcher {
    last: Option<HashMap<String, (Status, bool)>>,
    /// When the last call ran.
    last_now: Ms,
}

impl Watcher {
    /// `(t, kind, fields)` for each change since the last call. The first call only takes a
    /// baseline: sessions restored at startup aren't news.
    pub fn diff<'a>(
        &mut self,
        sessions: impl IntoIterator<Item = &'a Session>,
        now: Ms,
    ) -> Vec<(Ms, &'static str, Value)> {
        let mut out = Vec::new();
        let mut next = HashMap::new();
        // Some changes don't move `status_since` (closing keeps it): then it's older than the
        // last call, and the change happened since, so it's timed now.
        let since_last = self.last_now;
        let at = |s: &Session| {
            if s.status_since > since_last {
                s.status_since
            } else {
                now
            }
        };
        for s in sessions {
            let cur = (s.status, s.unread);
            if let Some(last) = &self.last {
                let proj = s.project.as_ref().map(|p| p.root.clone());
                match last.get(&s.session_id) {
                    Some(&(st, _)) if st != s.status => out.push((
                        at(s),
                        "status",
                        json!({
                            "sid": s.session_id,
                            "from": status_name(st),
                            "to": status_name(s.status),
                            "proj": proj,
                            "why": (s.status == Status::Closed)
                                .then(|| s.closed_reason.clone())
                                .flatten(),
                        }),
                    )),
                    None => out.push((
                        at(s),
                        "status",
                        json!({
                            "sid": s.session_id,
                            "to": status_name(s.status),
                            "proj": proj,
                        }),
                    )),
                    _ => {}
                }
                if let Some(&(_, was_unread)) = last.get(&s.session_id)
                    && was_unread != s.unread
                {
                    out.push((
                        now,
                        if s.unread { "unread" } else { "read" },
                        json!({ "sid": s.session_id, "st": status_name(s.status) }),
                    ));
                }
            }
            next.insert(s.session_id.clone(), cur);
        }
        if let Some(last) = &self.last {
            for sid in last.keys().filter(|k| !next.contains_key(*k)) {
                out.push((now, "status", json!({ "sid": sid, "to": "gone" })));
            }
        }
        self.last = Some(next);
        self.last_now = now;
        out
    }
}

/// A hook event's log fields: its name, tool and other metadata, never its text (a prompt
/// is logged by length only).
pub fn hook_fields(hook: &crate::events::Hook) -> Value {
    use crate::events::Event as E;
    let c = &hook.common;
    let mut v = json!({
        "sid": c.session_id,
        "ev": event_name(&hook.event),
        "agent": c.agent_id.is_some().then_some(true),
    });
    let extra = match &hook.event {
        E::SessionStart { source } => json!({
            "source": source,
            "model": c.model,
            "mode": c.permission_mode,
            "tagged": hook.meta.tag.is_some(),
            "tmux": hook.meta.tmux.is_some(),
        }),
        E::SessionEnd { reason } => json!({ "reason": reason }),
        E::UserPromptSubmit { prompt } => json!({
            "len": prompt.chars().count(),
            "model": c.model,
            "mode": c.permission_mode,
        }),
        E::PreToolUse { tool_name, .. }
        | E::PostToolUse { tool_name }
        | E::PermissionRequest { tool_name, .. }
        | E::PermissionApproved { tool_name, .. }
        | E::PermissionDenied { tool_name, .. } => json!({ "tool": tool_name }),
        E::PostToolUseFailure {
            tool_name,
            is_interrupt,
            ..
        } => json!({ "tool": tool_name, "interrupt": is_interrupt.then_some(true) }),
        E::Notification {
            notification_type, ..
        } => json!({ "ntype": notification_type }),
        E::Stop {
            background_tasks, ..
        } => json!({ "bg": background_tasks.iter().filter(|b| b.running()).count() }),
        E::StopFailure { error, .. } => json!({
            "error": error.as_deref().map(|e| crate::events::truncate(e, 40)),
        }),
        E::PreCompact { trigger } => json!({ "trigger": trigger }),
        E::SubagentStart { agent_type } | E::SubagentStop { agent_type, .. } => {
            json!({ "atype": agent_type })
        }
        E::CwdChanged { .. } | E::Other => Value::Null,
    };
    if let (Value::Object(m), Value::Object(x)) = (&mut v, extra) {
        m.extend(x);
    }
    v
}

pub fn event_name(e: &crate::events::Event) -> &'static str {
    use crate::events::Event as E;
    match e {
        E::SessionStart { .. } => "SessionStart",
        E::SessionEnd { .. } => "SessionEnd",
        E::UserPromptSubmit { .. } => "UserPromptSubmit",
        E::PreToolUse { .. } => "PreToolUse",
        E::PostToolUse { .. } => "PostToolUse",
        E::PostToolUseFailure { .. } => "PostToolUseFailure",
        E::PermissionRequest { .. } => "PermissionRequest",
        E::PermissionApproved { .. } => "PermissionApproved",
        E::PermissionDenied { .. } => "PermissionDenied",
        E::Notification { .. } => "Notification",
        E::Stop { .. } => "Stop",
        E::StopFailure { .. } => "StopFailure",
        E::PreCompact { .. } => "PreCompact",
        E::CwdChanged { .. } => "CwdChanged",
        E::SubagentStart { .. } => "SubagentStart",
        E::SubagentStop { .. } => "SubagentStop",
        E::Other => "Other",
    }
}

/// A sidebar action (`k: "ui"`), with any extra fields.
pub fn ui(action: &str, fields: Value) {
    let mut v = json!({ "a": action });
    if let (Value::Object(m), Value::Object(x)) = (&mut v, fields) {
        m.extend(x);
    }
    record("ui", v);
}
