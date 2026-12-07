//! Card and sidebar actions (SPEC §3.6, §3.11): interrupt/end a session, open its folder or
//! VS Code, list recent projects and start a new session.
use crate::config::Config;
use crate::project::{self, Overrides};
use crate::session::Session;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn distro<'a>(s: &'a Session, cfg: &'a Config) -> &'a str {
    s.distro.as_deref().unwrap_or(&cfg.distro)
}

/// End a session and everything it started (background tasks, jobs, servers): signal its
/// process tree from the leaves up, then close its tmux session. "TERM" lets Claude Code shut
/// down cleanly (its SessionEnd hook runs); "KILL" is the force-end for a stuck one.
pub fn end_tree(s: &Session, cfg: &Config, sig: &str) -> Result<(), String> {
    let pid = s
        .pid
        .ok_or("This session wasn't started with claudes, so its process isn't known.")?;
    let mut script = format!(
        "t() {{ for c in $(pgrep -P \"$1\"); do t \"$c\"; done; kill -{sig} \"$1\" 2>/dev/null; }}; t {pid}"
    );
    if let Some(name) = &s.tmux {
        script.push_str(&format!(
            "; sleep 1; tmux -L cc-sidebar kill-session -t {name} 2>/dev/null"
        ));
    }
    script.push_str("; true");
    let status =
        hidden(Command::new("wsl.exe").args(["-d", distro(s, cfg), "-e", "sh", "-c", &script]))
            .status()
            .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("couldn't end process {pid}"))
    }
}

/// Detach every terminal showing a tmux-hosted session: tabs close, Claude keeps running.
pub fn hide(s: &Session, cfg: &Config) -> Result<(), String> {
    let name = s
        .tmux
        .as_deref()
        .ok_or("This session isn't running in tmux.")?;
    let status = hidden(Command::new("wsl.exe").args([
        "-d",
        distro(s, cfg),
        "-e",
        "tmux",
        "-L",
        "cc-sidebar",
        "detach-client",
        "-s",
        name,
    ]))
    .status()
    .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("couldn't detach {name}"))
    }
}

/// Tell `claudes` in WSL what the settings say (SPEC §3.14, §3.11): ~/.config/cc-sidebar/host
/// holds "tmux" when sessions are hosted in tmux (absent otherwise), and projects-dir the
/// folder `claudes new` creates projects in. Runs whenever the config is applied.
pub fn sync_host(cfg: &Config) {
    let script = format!(
        "mkdir -p ~/.config/cc-sidebar && cd ~/.config/cc-sidebar && printf %s \"$1\" > projects-dir && {}",
        if cfg.tmux() {
            "printf tmux > host"
        } else {
            "rm -f host"
        }
    );
    let _ = hidden(Command::new("wsl.exe").args([
        "-d",
        &cfg.distro,
        "-e",
        "sh",
        "-c",
        &script,
        "sh",
        &cfg.projects_dir,
    ]))
    .status();
}

/// Check a name for "New project" / `claudes new`: one folder name of letters, digits, `.`,
/// `_` and `-`, not starting with `.` or `-` (so it is safe on any command line).
pub fn check_project_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Give the project a name".into());
    }
    if name.len() > 100 {
        return Err("That name is too long".into());
    }
    if name.starts_with('.') || name.starts_with('-') {
        return Err("A project name can't start with . or -".into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err("Use only letters, digits, . _ and - in a project name".into());
    }
    Ok(())
}

/// Create `<projects_dir>/<name>` in WSL (with `git init` if asked) and return its Linux path.
/// Refuses a folder that already exists.
#[cfg(windows)]
pub fn create_project_dir(cfg: &Config, name: &str, git: bool) -> Result<String, String> {
    check_project_name(name)?;
    const SCRIPT: &str = r#"d=$1
case $d in "~") d=$HOME ;; "~/"*) d=$HOME/${d#"~/"} ;; esac
p=${d%/}/$2
if [ -e "$p" ]; then echo "$p already exists" >&2; exit 3; fi
mkdir -p -- "$p" || exit 1
if [ "$3" = 1 ]; then git -C "$p" init -q || exit 1; fi
printf %s "$p""#;
    let out = hidden(Command::new("wsl.exe").args([
        "-d",
        &cfg.distro,
        "-e",
        "sh",
        "-c",
        SCRIPT,
        "sh",
        &cfg.projects_dir,
        name,
        if git { "1" } else { "0" },
    ]))
    .output()
    .map_err(|e| e.to_string())?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || !path.starts_with('/') {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            format!("Couldn't create {name} ({})", out.status)
        } else {
            err
        });
    }
    Ok(path)
}

/// Write a session's first prompt to a file in WSL's /tmp, for `claudes` to read and delete
/// (CC_SIDEBAR_PROMPT_FILE), so the text never goes through wt.exe's command line.
pub fn prompt_file(cfg: &Config, label: &str, text: &str) -> Result<String, String> {
    let safe: String = label
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let linux = format!("/tmp/cc-sidebar-prompt-{safe}-{nonce}.md");
    std::fs::write(project::windows_path(&cfg.distro, &linux), text).map_err(|e| e.to_string())?;
    Ok(linux)
}

pub fn open_folder(s: &Session, cfg: &Config) -> Result<(), String> {
    open_folder_at(distro(s, cfg), s.cwd.as_deref().ok_or("no folder")?)
}

pub fn open_vscode(s: &Session, cfg: &Config) -> Result<(), String> {
    open_vscode_at(distro(s, cfg), s.cwd.as_deref().ok_or("no folder")?)
}

/// Explorer on a WSL path (via \\wsl.localhost).
pub fn open_folder_at(distro: &str, path: &str) -> Result<(), String> {
    Command::new("explorer.exe")
        .arg(project::windows_path(distro, path))
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// VS Code connected to WSL, opened on `path`.
pub fn open_vscode_at(distro: &str, path: &str) -> Result<(), String> {
    let remote = format!("wsl+{distro}");
    hidden(Command::new("cmd.exe").args(["/c", "code", "--remote", &remote, path]))
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Recent {
    /// Linux path to start the session in (the project root).
    pub path: String,
    pub name: String,
    pub color: String,
    pub last_used: u64,
}

/// Map a folder picked in the Windows dialog back to a WSL path:
/// `\\wsl.localhost\<distro>\x\y` or `\\wsl$\<distro>\x\y` → `/x/y`; `C:\x` → `/mnt/c/x`.
pub fn linux_path(windows: &str) -> Option<String> {
    let w = windows.replace('/', "\\");
    for prefix in [r"\\wsl.localhost\", r"\\wsl$\"] {
        if let Some(rest) = w.strip_prefix(prefix) {
            let rest = rest.split_once('\\').map_or("", |(_, r)| r);
            return Some(
                format!("/{}", rest.replace('\\', "/"))
                    .trim_end_matches('/')
                    .to_string(),
            )
            .map(|p| if p.is_empty() { "/".into() } else { p });
        }
    }
    let mut chars = w.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(d), Some(':'), Some('\\') | None) if d.is_ascii_alphabetic() => {
            let rest = w[2..].trim_start_matches('\\').replace('\\', "/");
            Some(
                format!("/mnt/{}/{rest}", d.to_ascii_lowercase())
                    .trim_end_matches('/')
                    .to_string(),
            )
        }
        _ => None,
    }
}

/// The `cwd` recorded in a transcript (first lines that carry one).
fn transcript_cwd(path: &Path) -> Option<String> {
    use std::io::{BufRead, BufReader};
    let f = std::fs::File::open(path).ok()?;
    BufReader::new(f)
        .lines()
        .take(40)
        .map_while(Result::ok)
        .find_map(|l| {
            serde_json::from_str::<serde_json::Value>(&l)
                .ok()?
                .get("cwd")?
                .as_str()
                .map(String::from)
        })
}

/// Recent projects: from known sessions plus the newest transcript in each folder of
/// `~/.claude/projects` (found next to a known session's transcript_path). Newest first,
/// one entry per project root.
pub fn recent_projects(
    sessions: &[Session],
    cfg: &Config,
    overrides: &Overrides,
    limit: usize,
) -> Vec<Recent> {
    let mut seen: HashMap<String, u64> = HashMap::new();
    for s in sessions {
        if let Some(cwd) = &s.cwd {
            let e = seen.entry(cwd.clone()).or_default();
            *e = (*e).max(s.last_event_at);
        }
    }
    // ~/.claude/projects/<dir>/<id>.jsonl → ~/.claude/projects
    let projects_dir = sessions.iter().find_map(|s| {
        let t = s.transcript_path.as_deref()?;
        let dir = Path::new(t).parent()?.parent()?;
        Some(project::windows_path(
            distro(s, cfg),
            &dir.to_string_lossy(),
        ))
    });
    if let Some(dir) = projects_dir
        && let Ok(entries) = std::fs::read_dir(&dir)
    {
        for e in entries.flatten() {
            let newest = std::fs::read_dir(e.path())
                .into_iter()
                .flatten()
                .flatten()
                .filter(|f| f.path().extension().is_some_and(|x| x == "jsonl"))
                .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
                .max_by_key(|(t, _)| *t);
            if let Some((mtime, path)) = newest
                && let Some(cwd) = transcript_cwd(&path)
            {
                let ms = mtime
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let e = seen.entry(cwd).or_default();
                *e = (*e).max(ms);
            }
        }
    }
    let mut by_root: HashMap<String, Recent> = HashMap::new();
    for (cwd, last_used) in seen {
        let p = project::resolve(&cwd, |l| project::windows_path(&cfg.distro, l), overrides);
        if !project::windows_path(&cfg.distro, &p.root).is_dir() {
            continue; // deleted since
        }
        let r = by_root.entry(p.root.clone()).or_insert(Recent {
            path: p.root,
            name: p.name,
            color: p.color,
            last_used,
        });
        r.last_used = r.last_used.max(last_used);
    }
    let mut v: Vec<Recent> = by_root.into_values().collect();
    v.sort_by(|a, b| b.last_used.cmp(&a.last_used).then(a.path.cmp(&b.path)));
    v.truncate(limit);
    v
}

/// Resolve a WSL folder the user picked into its project (repo root), checking it exists.
pub fn project_at(
    path: &str,
    cfg: &Config,
    overrides: &Overrides,
) -> Result<project::Project, String> {
    let path = path.trim().trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    if !path.starts_with('/') {
        return Err("Use a WSL path such as /home/you/dev/project".into());
    }
    if !project::windows_path(&cfg.distro, path).is_dir() {
        return Err(format!("{path} doesn't exist"));
    }
    Ok(project::resolve(
        path,
        |l| project::windows_path(&cfg.distro, l),
        overrides,
    ))
}

/// Start a new session in `path` (a WSL path that must exist).
#[cfg(windows)]
pub fn new_session(
    path: &str,
    cfg: &Config,
    overrides: &Overrides,
) -> Result<Option<String>, String> {
    let path = path.trim().trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    if !path.starts_with('/') {
        return Err("Use a WSL path such as /home/you/dev/project".into());
    }
    let dir: PathBuf = project::windows_path(&cfg.distro, path);
    if !dir.is_dir() {
        return Err(format!("{path} doesn't exist"));
    }
    let name = project::resolve(path, |l| project::windows_path(&cfg.distro, l), overrides).name;
    crate::focus::launch(cfg, &cfg.distro, path, &name, "", &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_to_linux_paths() {
        assert_eq!(
            linux_path(r"\\wsl.localhost\Ubuntu\home\u\dev\app").as_deref(),
            Some("/home/u/dev/app")
        );
        assert_eq!(
            linux_path(r"\\wsl$\Ubuntu\home\u\").as_deref(),
            Some("/home/u")
        );
        assert_eq!(linux_path(r"\\wsl.localhost\Ubuntu").as_deref(), Some("/"));
        assert_eq!(
            linux_path(r"C:\dev\cc-sidebar").as_deref(),
            Some("/mnt/c/dev/cc-sidebar")
        );
        assert_eq!(linux_path(r"D:\").as_deref(), Some("/mnt/d"));
        assert_eq!(linux_path("relative\\x"), None);
    }

    /// Runs against WSL: `cargo test --lib -- --ignored creates_project_dirs`. Makes folders
    /// under ~/cc-sidebar-sandbox/new-test only.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn creates_project_dirs() {
        let cfg = Config {
            projects_dir: "~/cc-sidebar-sandbox/new-test".into(),
            ..Config::default()
        };
        let name = format!("rs-{}", std::process::id());
        let path = create_project_dir(&cfg, &name, true).unwrap();
        assert!(
            path.starts_with('/')
                && path.ends_with(&format!("/cc-sidebar-sandbox/new-test/{name}"))
        );
        assert!(project::windows_path(&cfg.distro, &format!("{path}/.git")).is_dir());
        let again = create_project_dir(&cfg, &name, true).unwrap_err();
        assert!(again.contains("already exists"), "{again}");
        assert!(create_project_dir(&cfg, "a b", false).is_err());
    }

    #[test]
    fn project_names() {
        for ok in ["app", "my-app", "my_app.v2", "2026-scratch", "A"] {
            assert_eq!(check_project_name(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            ".hidden",
            "-x",
            "a b",
            "a/b",
            "../x",
            "x;y",
            "café",
            "x".repeat(101).as_str(),
        ] {
            assert!(check_project_name(bad).is_err(), "{bad}");
        }
    }
}
