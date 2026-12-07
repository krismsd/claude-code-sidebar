//! Card actions on Windows Terminal (SPEC §3.6): focus a session's tab via UI Automation, or
//! resume a closed session in a new tab.
use crate::config::Config;
use crate::session::{Session, Status};
use serde::Serialize;
use uiautomation::UIAutomation;
use uiautomation::patterns::UISelectionItemPattern;
use uiautomation::types::ControlType;

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Focused,
    Resumed,
    /// A tmux session with no terminal showing it: opened in a new tab.
    Reopened,
    /// The card says closed, but a `claude --resume <id>` for it is running (the sidebar missed
    /// its events): resuming again would run the conversation twice.
    AlreadyRunning,
    /// Open session but no matching tab (e.g. running in VS Code or tmux).
    TabNotFound,
    /// Started with plain `claude` (no tag), and no tab title gave it away.
    Untagged,
    Failed,
}

/// Click on a card: closed → resume in a new tab; open → focus its tab (a tmux session with no
/// tab gets a new one). In "window" mode the caller shows tmux sessions in the sidebar's own
/// window instead; resuming then returns the new tmux session's name for it.
pub fn activate(s: &Session, cfg: &Config) -> (Outcome, Option<String>) {
    if s.status == Status::Closed {
        match resumed_elsewhere(s, cfg) {
            // Running in one of our tmux sessions (e.g. resumed while the card missed it, or
            // the view closed): show that session instead of refusing.
            Some(Some(name)) => return reopen(s, cfg, name),
            Some(None) => return (Outcome::AlreadyRunning, None),
            None => {}
        }
        return match resume(s, cfg) {
            Ok(hosted) => (Outcome::Resumed, hosted),
            Err(e) => {
                log::warn!("resume {}: {e}", s.session_id);
                (Outcome::Failed, None)
            }
        };
    }
    (focus_open(s, cfg), None)
}

fn focus_open(s: &Session, cfg: &Config) -> Outcome {
    // Tagged sessions (started with `claudes`) have "[cc:<tag>]" in the tab title; plain `claude`
    // sessions fall back to the project name.
    let needle = match (&s.tag, &s.project) {
        (Some(tag), _) => format!("[cc:{tag}]"),
        // Plain `claude` sets its own task-summary titles, so this rarely matches.
        (None, Some(p)) => p.name.clone(),
        (None, None) => return Outcome::Untagged,
    };
    match focus_tab(&needle) {
        Ok(true) => Outcome::Focused,
        Ok(false) if s.tmux.is_some() => match attach_tab(s, cfg) {
            Ok(()) => Outcome::Reopened,
            Err(e) => {
                log::warn!("attach {:?}: {e}", s.tmux);
                Outcome::Failed
            }
        },
        Ok(false) if s.tag.is_none() => Outcome::Untagged,
        Ok(false) => Outcome::TabNotFound,
        Err(e) => {
            log::warn!("focus {needle}: {e}");
            Outcome::Failed
        }
    }
}

/// Select the first WT tab whose name contains `needle` and bring its window forward.
fn focus_tab(needle: &str) -> Result<bool, uiautomation::Error> {
    let ua = UIAutomation::new()?;
    let root = ua.get_root_element()?;
    let windows = ua
        .create_matcher()
        .from(root)
        .depth(2)
        .classname("CASCADIA_HOSTING_WINDOW_CLASS")
        .timeout(0)
        .find_all()
        .unwrap_or_default();
    for w in windows {
        let tabs = ua
            .create_matcher()
            .from(w.clone())
            .control_type(ControlType::TabItem)
            .timeout(0)
            .find_all()
            .unwrap_or_default();
        for tab in tabs {
            if !tab.get_name().unwrap_or_default().contains(needle) {
                continue;
            }
            // Selecting a tab moves keyboard focus to the tab strip, so only select it if it
            // isn't already the active tab, and then hand focus back to its terminal.
            let item = tab.get_pattern::<UISelectionItemPattern>()?;
            let switched = !item.is_selected().unwrap_or(false);
            if switched {
                item.select()?;
            }
            let hwnd: isize = w.get_native_window_handle()?.into();
            bring_forward(hwnd);
            if switched {
                focus_terminal(&ua, &w);
            }
            return Ok(true);
        }
    }
    Ok(false)
}

/// Give keyboard focus to the visible terminal pane (`TermControl`) of a WT window. The new
/// tab's pane can take a moment to appear after switching, so retry briefly.
fn focus_terminal(ua: &UIAutomation, window: &uiautomation::UIElement) {
    for _ in 0..10 {
        let panes = ua
            .create_matcher()
            .from(window.clone())
            .classname("TermControl")
            .timeout(0)
            .find_all()
            .unwrap_or_default();
        if let Some(p) = panes
            .into_iter()
            .find(|p| !p.is_offscreen().unwrap_or(true))
        {
            let _ = p.set_focus();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(windows)]
fn bring_forward(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    let h = HWND(hwnd as *mut _);
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        // We are the foreground process (the user just clicked us), so this is allowed.
        let _ = SetForegroundWindow(h);
    }
}

/// A new Windows Terminal tab showing a tmux-hosted session.
pub fn attach_tab(s: &Session, cfg: &Config) -> Result<(), String> {
    let name = s.tmux.as_deref().ok_or("not in tmux")?;
    let distro = s.distro.as_deref().unwrap_or(&cfg.distro);
    let title = format!(
        "[cc:{}] {}",
        s.tag.as_deref().unwrap_or(""),
        s.project.as_ref().map_or("claude", |p| p.name.as_str())
    );
    let argv = [
        "-w",
        &cfg.terminal_window,
        "new-tab",
        "--title",
        &title,
        "wsl.exe",
        "-d",
        distro,
        "-e",
        "tmux",
        "-L",
        "cc-sidebar",
        "attach",
        "-t",
        name,
    ];
    if argv.iter().any(|a| a.contains(';')) {
        return Err("argument contains ';'".into());
    }
    std::process::Command::new("wt.exe")
        .args(argv)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Six hex digits, like the wrapper's own tags.
fn new_tag() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:06x}", (nanos ^ (nanos >> 24)) as u32 & 0xff_ffff)
}

/// Is a Claude Code process already resuming this conversation in WSL? None if not;
/// Some(Some(tmux session)) if it runs in one of the sidebar's tmux sessions; Some(None) if it
/// runs somewhere else (a plain terminal).
fn resumed_elsewhere(s: &Session, cfg: &Config) -> Option<Option<String>> {
    const SCRIPT: &str = r#"p=$(pgrep -f -- "$1" | head -n 1)
[ -n "$p" ] || exit 1
tmux -L cc-sidebar list-panes -a -F '#{pane_pid} #{session_name}' 2>/dev/null |
  awk -v p="$p" '$1 == p { print $2; exit }'
true"#;
    let distro = s.distro.as_deref().unwrap_or(&cfg.distro);
    let pattern = format!("^claude .*--resume {}", s.session_id);
    let out = crate::actions::hidden(&mut std::process::Command::new("wsl.exe"))
        .args(["-d", distro, "-e", "sh", "-c", SCRIPT, "sh", &pattern])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(parse_tmux_name(&String::from_utf8_lossy(&out.stdout)))
}

/// One of our tmux session names (`cc-<tag>`) from the script's output, if it printed one.
fn parse_tmux_name(out: &str) -> Option<String> {
    let name = out.trim();
    (name.starts_with("cc-")
        && name.len() > 3
        && name[3..].chars().all(|c| c.is_ascii_alphanumeric()))
    .then(|| name.to_string())
}

/// Show a closed card's conversation that turned out to be running in tmux session `name`:
/// in "window" mode the caller opens it in the sidebar's window, otherwise in a new tab.
fn reopen(s: &Session, cfg: &Config, name: String) -> (Outcome, Option<String>) {
    log::info!("{} is running in {name}: reopening it", s.session_id);
    if cfg.viewer() {
        return (Outcome::Reopened, Some(name));
    }
    let mut running = s.clone();
    running.tag = name.strip_prefix("cc-").map(String::from);
    running.tmux = Some(name);
    match attach_tab(&running, cfg) {
        Ok(()) => (Outcome::Reopened, None),
        Err(e) => {
            log::warn!("attach {:?}: {e}", running.tmux);
            (Outcome::Failed, None)
        }
    }
}

fn resume(s: &Session, cfg: &Config) -> Result<Option<String>, String> {
    let cwd = s.cwd.as_deref().ok_or("no cwd")?;
    let distro = s.distro.as_deref().unwrap_or(&cfg.distro);
    let name = s
        .project
        .as_ref()
        .map(|p| p.name.as_str())
        .unwrap_or("claude");
    launch(
        cfg,
        distro,
        cwd,
        name,
        &format!("--resume {}", s.session_id),
        &[],
    )
}

/// Start the launcher (the `claudes` wrapper) in `cwd`. Usually in a new WT tab:
/// `wt.exe -w <window> new-tab … wsl.exe -d <distro> --cd <cwd> -e bash -lc "env … <launcher> <args> || true"`
/// (wt.exe splits its command line on `;`, so nothing we pass may contain one). In tmux modes
/// the wrapper runs it in tmux; in "window" mode it starts detached, with no tab, and the tmux
/// session's name is returned for the sidebar's window to show.
pub fn launch(
    cfg: &Config,
    distro: &str,
    cwd: &str,
    name: &str,
    args: &str,
    extra_env: &[(&str, &str)],
) -> Result<Option<String>, String> {
    let tag = new_tag();
    let mut host_env: Vec<(&str, &str)> = Vec::new();
    if cfg.tmux() {
        host_env.push(("CC_SIDEBAR_RUN_IN", "tmux"));
        host_env.push(("CC_SIDEBAR_TAG", &tag));
    }
    if cfg.viewer() {
        host_env.push(("CC_SIDEBAR_DETACHED", "1"));
    }
    let env: String = cfg
        .launch_env
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .chain(extra_env.iter().copied())
        .chain(host_env)
        .map(|(k, v)| format!("{k}={v} "))
        .collect();
    if cfg.viewer() {
        let cmd = format!("env {env}{} {args}", cfg.launcher);
        let status = crate::actions::hidden(&mut std::process::Command::new("wsl.exe"))
            .args(["-d", distro, "--cd", cwd, "-e", "bash", "-lc", &cmd])
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err(format!("{} exited with {status}", cfg.launcher));
        }
        return Ok(Some(format!("cc-{tag}")));
    }
    // `|| true`: Claude Code is the tab's only process, and Windows Terminal only closes a tab
    // by itself on a clean exit, so a session ended from the sidebar (SIGTERM, exit 143) would
    // leave a dead tab. (No `;` allowed: wt.exe splits on it.)
    let cmd = format!("env {env}{} {args} || true", cfg.launcher);
    let title = format!("[cc] {name}");
    let argv = [
        "-w",
        &cfg.terminal_window,
        "new-tab",
        "--title",
        &title,
        "wsl.exe",
        "-d",
        distro,
        "--cd",
        cwd,
        "-e",
        "bash",
        "-lc",
        &cmd,
    ];
    if argv.iter().any(|a| a.contains(';')) {
        return Err("argument contains ';'".into());
    }
    std::process::Command::new("wt.exe")
        .args(argv)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmux_names_from_the_lookup() {
        assert_eq!(parse_tmux_name("cc-4d4d27\n").as_deref(), Some("cc-4d4d27"));
        assert_eq!(parse_tmux_name(""), None);
        assert_eq!(parse_tmux_name("cc-"), None);
        assert_eq!(parse_tmux_name("main"), None);
        assert_eq!(parse_tmux_name("cc-x;y"), None);
    }
}
