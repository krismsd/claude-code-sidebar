//! Standup update for a project (SPEC §3.20): `cc-standup` reads the project's transcripts and
//! git history since a day and asks Claude for done / next / blockers; loose ends come from git.
//! The last update per project is kept in `%APPDATA%\cc-sidebar\standups.json`, so reopening
//! the window costs nothing.
use crate::config::{self, Config};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Standup {
    pub since: String,
    #[serde(default)]
    pub sessions: u32,
    #[serde(default)]
    pub commits: u32,
    #[serde(default)]
    pub done: Vec<String>,
    #[serde(default)]
    pub next: Vec<String>,
    #[serde(default)]
    pub blockers: Vec<String>,
    #[serde(default)]
    pub loose_ends: Vec<String>,
    /// Unix seconds when it was made (set by the app, not the script).
    #[serde(default)]
    pub generated_at: u64,
}

fn cache_path() -> Option<std::path::PathBuf> {
    config::dir().map(|d| d.join("standups.json"))
}

fn load_cache() -> BTreeMap<String, Standup> {
    cache_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// The last update made for `root`, if it covers the same period.
pub fn cached(root: &str, since: &str) -> Option<Standup> {
    load_cache().remove(root).filter(|s| s.since == since)
}

fn save(root: &str, s: &Standup) {
    let mut all = load_cache();
    all.insert(root.to_string(), s.clone());
    if let (Some(p), Ok(json)) = (cache_path(), serde_json::to_string_pretty(&all)) {
        let _ = std::fs::write(p, json);
    }
}

/// Run `cc-standup <root> <since>` in WSL (~10 s: one Claude call) and keep the result.
pub async fn make(cfg: &Config, root: &str, since: &str) -> Result<Standup, String> {
    if cfg.standup_command.is_empty() {
        return Err("Standup updates are turned off (standup_command in settings).".into());
    }
    if !valid_date(since) {
        return Err(format!("Not a date: {since}"));
    }
    let mut cmd = tokio::process::Command::new("wsl.exe");
    let script = format!("{} \"$@\"", cfg.standup_command);
    cmd.args([
        "-d",
        &cfg.distro,
        "-e",
        "bash",
        "-lc",
        &script,
        "cc-standup",
        root,
        since,
    ]);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(Duration::from_secs(300), cmd.output())
        .await
        .map_err(|_| "Timed out asking Claude for the standup update.".to_string())?
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("cc-standup failed")
            .to_string());
    }
    let mut s = parse(&String::from_utf8_lossy(&out.stdout))?;
    s.generated_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    save(root, &s);
    Ok(s)
}

pub fn parse(json: &str) -> Result<Standup, String> {
    serde_json::from_str(json.trim()).map_err(|e| format!("Couldn't read the standup update: {e}"))
}

fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cc_standup_output() {
        let s = parse(r#"{"since":"2026-12-03","sessions":1,"commits":6,"done":["Merged PR #12"],"next":[],"blockers":[],"loose_ends":["Uncommitted on main: 2 changed files"]}"#).unwrap();
        assert_eq!(s.done, vec!["Merged PR #12"]);
        assert_eq!(s.loose_ends.len(), 1);
        assert_eq!(s.generated_at, 0);
        let empty = parse(r#"{"since":"2026-12-03"}"#).unwrap();
        assert!(empty.done.is_empty());
        assert!(parse("nope").is_err());
    }

    #[test]
    fn dates() {
        assert!(valid_date("2026-12-03"));
        assert!(!valid_date("2026-12-3"));
        assert!(!valid_date("2026-12-03; rm"));
        assert!(!valid_date("yesterday!"));
    }
}
