use std::sync::{Arc, Mutex, RwLock};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Manager, State};

#[cfg(windows)]
mod actions;
mod alerts;
#[cfg(windows)]
mod appbar;
mod cache;
mod config;
#[cfg(windows)]
mod desktop;
mod eventlog;
pub mod events;
#[cfg(windows)]
mod focus;
mod jobs;
mod liveness;
pub mod peek;
mod photo;
pub mod project;
mod prs;
mod recap;
mod server;
pub mod session;
mod settings;
mod standup;
pub mod store;
mod tasks;
#[cfg(windows)]
mod term;
#[cfg(test)]
mod tests;
mod ui;
mod usage;

use serde_json::json;
use server::{Ctx, Shared};

/// Log a sidebar action on a session, with what it found (status, wait, unread).
fn ui_session(ctx: &Ctx, action: &str, session_id: &str, extra: serde_json::Value) {
    let mut v = ctx
        .store
        .lock()
        .unwrap()
        .get(session_id)
        .map(|s| eventlog::session_fields(s, server::now_ms()))
        .unwrap_or_else(|| json!({ "sid": session_id }));
    if let (serde_json::Value::Object(m), serde_json::Value::Object(x)) = (&mut v, extra) {
        m.extend(x);
    }
    eventlog::ui(action, v);
}

/// Actions the frontend alone handles (links, copies, menus), logged by name.
#[tauri::command]
fn track(action: String, session_id: Option<String>, root: Option<String>) {
    eventlog::ui(
        &format!("fe:{}", events::truncate(&action, 40)),
        json!({ "sid": session_id, "proj": root }),
    );
}

#[tauri::command]
fn get_state(ctx: State<'_, Ctx>) -> server::UiState {
    server::ui_state(&ctx)
}

/// List a project's tasks (SPEC §3.12). Slow: it's a Claude call (~10 s).
#[tauri::command]
async fn list_tasks(ctx: State<'_, Ctx>, root: String) -> Result<Vec<tasks::Task>, String> {
    let tc = ctx
        .overrides
        .read()
        .unwrap()
        .tasks_for(&root)
        .cloned()
        .ok_or("No tasks set up for this project (projects.toml).")?;
    let cfg = ctx.config.read().unwrap().clone();
    let started = std::time::Instant::now();
    let r = tasks::list(&cfg, &root, &tc).await;
    eventlog::ui(
        "list_tasks",
        json!({ "proj": root, "ms": started.elapsed().as_millis() as u64, "ok": r.is_ok() }),
    );
    r
}

/// The last standup update made for a project over this period, if any (SPEC §3.20).
#[tauri::command]
fn cached_standup(root: String, since: String) -> Option<standup::Standup> {
    standup::cached(&root, &since)
}

/// Write a project's standup update. Slow: it's a Claude call (~10 s).
#[tauri::command]
async fn make_standup(
    ctx: State<'_, Ctx>,
    root: String,
    since: String,
) -> Result<standup::Standup, String> {
    let cfg = ctx.config.read().unwrap().clone();
    let started = std::time::Instant::now();
    let r = standup::make(&cfg, &root, &since).await;
    eventlog::ui(
        "make_standup",
        json!({ "proj": root, "since": since, "ms": started.elapsed().as_millis() as u64, "ok": r.is_ok() }),
    );
    r
}

/// The standup window (`index.html?view=standup`), one for all projects: opening it for
/// another project switches it over. Async: see `open_settings`.
#[tauri::command]
async fn open_standup(app: tauri::AppHandle, root: String, name: String) -> Result<(), String> {
    use tauri::Emitter;
    eventlog::ui("open_standup", json!({ "proj": root }));
    if let Some(w) = app.get_webview_window("standup") {
        let _ = app.emit_to("standup", "standup-project", (&root, &name));
        let _ = w.set_title(&format!("Standup: {name}"));
        let _ = w.unminimize();
        return w.set_focus().map_err(|e| e.to_string());
    }
    let q = |v: &str| {
        v.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    let url = format!(
        "index.html?view=standup&root={}&name={}",
        q(&root),
        q(&name)
    );
    tauri::WebviewWindowBuilder::new(&app, "standup", tauri::WebviewUrl::App(url.into()))
        .title(format!("Standup: {name}"))
        .inner_size(560.0, 620.0)
        .min_inner_size(380.0, 320.0)
        .center()
        .build()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Start a session in the project with the task as its first prompt.
#[cfg(windows)]
#[tauri::command]
async fn start_task(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    root: String,
    task: tasks::Task,
) -> Result<(), String> {
    eventlog::ui("start_task", json!({ "proj": root }));
    let cfg = ctx.config.read().unwrap().clone();
    let overrides = ctx.overrides.read().unwrap().clone();
    let name = ctx
        .store
        .lock()
        .unwrap()
        .projects()
        .iter()
        .find(|t| t.project.root == root)
        .map(|t| t.project.name.clone())
        .unwrap_or_else(|| root.rsplit('/').next().unwrap_or("claude").to_string());
    let hosted = tauri::async_runtime::spawn_blocking(move || {
        tasks::start(&cfg, &root, &name, &task, overrides.tasks_for(&root))
    })
    .await
    .map_err(|e| e.to_string())??;
    show_hosted(&app, hosted, "")
}

/// "window" mode: a session just started detached in tmux; show it in the terminal window.
#[cfg(windows)]
fn show_hosted(
    app: &tauri::AppHandle,
    hosted: Option<String>,
    session_id: &str,
) -> Result<(), String> {
    match hosted {
        Some(name) => term::show(app, &name, session_id).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

/// The terminal window opens a view of tmux session `name` (see `term`).
#[cfg(windows)]
#[tauri::command]
fn term_open(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    views: State<'_, term::Views>,
    name: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let distro = ctx
        .store
        .lock()
        .unwrap()
        .ordered()
        .into_iter()
        .find(|s| s.tmux.as_deref() == Some(name.as_str()))
        .and_then(|s| s.distro.clone())
        .unwrap_or_else(|| ctx.config.read().unwrap().distro.clone());
    views.open(&app, &name, &distro, cols, rows)
}

/// The terminal window is listening: the sessions asked for while it loaded.
#[cfg(windows)]
#[tauri::command]
fn term_ready(views: State<'_, term::Views>) -> Vec<String> {
    views.ready()
}

#[cfg(windows)]
#[tauri::command]
fn term_write(views: State<'_, term::Views>, name: String, data: String) -> Result<(), String> {
    views.write(&name, &data)
}

#[cfg(windows)]
#[tauri::command]
fn term_resize(
    views: State<'_, term::Views>,
    name: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    views.resize(&name, cols, rows)
}

#[cfg(windows)]
#[tauri::command]
fn term_close(ctx: State<'_, Ctx>, views: State<'_, term::Views>, name: String) {
    views.close(&name);
    ctx.store.lock().unwrap().view_closed(&name);
    ctx.recheck.notify_one();
}

/// Open projects.toml (created from a commented template the first time).
#[tauri::command]
fn open_projects_file(app: tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    eventlog::ui("open_projects_file", json!({}));
    let path = project::Overrides::path().ok_or("no APPDATA")?;
    if !path.exists() {
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        std::fs::write(&path, project::PROJECTS_TEMPLATE).map_err(|e| e.to_string())?;
    }
    app.opener()
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// Name a session in the sidebar ("" clears it). Closed sessions get it written to their
/// transcript right away; open ones when they close.
#[tauri::command]
fn rename_session(ctx: State<'_, Ctx>, session_id: String, name: String) {
    ui_session(
        &ctx,
        "rename",
        &session_id,
        json!({ "clear": name.is_empty() }),
    );
    let closed = ctx.store.lock().unwrap().rename(&session_id, &name);
    server::publish(&ctx);
    if closed.is_some() {
        server::sync_titles(&ctx, std::time::Duration::ZERO);
    }
}

/// Collapsed strip: show / size / hide the peek card for a session (see `peek`).
#[tauri::command]
fn peek_show(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    session_id: String,
    top: f64,
) -> Result<(), String> {
    ui_session(&ctx, "peek", &session_id, json!({}));
    let left = ctx.config.read().unwrap().edge.eq_ignore_ascii_case("left");
    peek::show(&app, &session_id, top, left)
}

#[tauri::command]
fn peek_resize(app: tauri::AppHandle, height: f64) -> Result<(), String> {
    peek::resize(&app, height)
}

#[tauri::command]
fn peek_hide(app: tauri::AppHandle) {
    peek::hide(&app);
}

/// Minimise session cards to their title bar, or expand them.
#[tauri::command]
fn set_minimized(ctx: State<'_, Ctx>, session_ids: Vec<String>, minimized: bool) {
    eventlog::ui(
        "set_minimized",
        json!({ "n": session_ids.len(), "minimized": minimized }),
    );
    if ctx
        .store
        .lock()
        .unwrap()
        .set_minimized(&session_ids, minimized)
    {
        server::publish(&ctx);
    }
}

/// Remove a session: it moves to its project's "closed" section, and if it's still running it
/// is ended with everything it started (the card asks first when that loses work).
#[tauri::command]
async fn remove_session(ctx: State<'_, Ctx>, session_id: String) -> Result<(), String> {
    ui_session(&ctx, "remove_session", &session_id, json!({}));
    let s = {
        let mut store = ctx.store.lock().unwrap();
        store.set_removed(&session_id, true);
        store.get(&session_id).cloned()
    };
    server::publish(&ctx);
    #[cfg(windows)]
    if let Some(s) = s.filter(|s| s.status != session::Status::Closed && s.pid.is_some()) {
        let cfg = ctx.config.read().unwrap().clone();
        tauri::async_runtime::spawn_blocking(move || actions::end_tree(&s, &cfg, "TERM"))
            .await
            .map_err(|e| e.to_string())??;
    }
    Ok(())
}

#[tauri::command]
fn move_project(ctx: State<'_, Ctx>, root: String, to: usize) {
    eventlog::ui("move_project", json!({ "proj": root, "to": to }));
    if ctx.store.lock().unwrap().move_project(&root, to) {
        server::publish(&ctx);
    }
}

#[tauri::command]
fn set_shelved(ctx: State<'_, Ctx>, root: String, shelved: bool) {
    eventlog::ui("set_shelved", json!({ "proj": root, "shelved": shelved }));
    if ctx.store.lock().unwrap().set_shelved(&root, shelved) {
        server::publish(&ctx);
    }
}

#[tauri::command]
fn set_session_order(ctx: State<'_, Ctx>, root: String, ids: Vec<String>) {
    eventlog::ui("set_session_order", json!({ "proj": root }));
    if ctx.store.lock().unwrap().set_session_order(&root, ids) {
        server::publish(&ctx);
    }
}

/// Remove a project: end its running sessions (as Remove does for one), then untrack it and
/// drop its sessions. A new session there brings it back.
#[tauri::command]
async fn remove_project(ctx: State<'_, Ctx>, root: String) -> Result<(), String> {
    eventlog::ui("remove_project", json!({ "proj": root }));
    let running = ctx.store.lock().unwrap().running_in_project(&root);
    let mut unended = 0;
    #[cfg(windows)]
    for s in running.iter().filter(|s| s.pid.is_some()) {
        let cfg = ctx.config.read().unwrap().clone();
        let s = s.clone();
        if tauri::async_runtime::spawn_blocking(move || actions::end_tree(&s, &cfg, "TERM"))
            .await
            .map_err(|e| e.to_string())?
            .is_err()
        {
            unended += 1;
        }
    }
    unended += running.iter().filter(|s| s.pid.is_none()).count();
    ctx.store.lock().unwrap().remove_project(&root)?;
    server::publish(&ctx);
    match unended {
        0 => Ok(()),
        n => Err(format!(
            "Removed, but {n} of its sessions couldn't be ended (not started with claudes?). \
             If they carry on, the project comes back."
        )),
    }
}

#[tauri::command]
fn dismiss_alert(ctx: State<'_, Ctx>, session_id: String, alert_id: u64) {
    let kind = ctx.store.lock().unwrap().get(&session_id).and_then(|s| {
        s.alerts
            .iter()
            .find(|a| a.id == alert_id)
            .map(|a| serde_json::to_value(a.kind).unwrap_or_default())
    });
    ui_session(&ctx, "dismiss_alert", &session_id, json!({ "alert": kind }));
    ctx.store
        .lock()
        .unwrap()
        .dismiss_alert(&session_id, alert_id);
    server::publish(&ctx);
}

#[tauri::command]
fn dismiss_session(ctx: State<'_, Ctx>, session_id: String) {
    ui_session(&ctx, "dismiss_session", &session_id, json!({}));
    if ctx.store.lock().unwrap().dismiss_session(&session_id) {
        server::publish(&ctx);
    }
}

/// The terminal window shows this session and has focus: the user has read it.
#[tauri::command]
fn session_seen(ctx: State<'_, Ctx>, session_id: String) {
    // What it was before this marked it read.
    let found = ctx
        .store
        .lock()
        .unwrap()
        .get(&session_id)
        .map(|s| eventlog::session_fields(s, server::now_ms()));
    if ctx.store.lock().unwrap().seen(&session_id) {
        if let Some(v) = found {
            eventlog::ui("seen_in_window", v);
        }
        server::publish(&ctx);
    }
}

/// Cards whose click is being acted on (resumes take a second or more).
#[cfg(windows)]
static ACTIVATING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Held while a card's click is acted on; None if one already is.
#[cfg(windows)]
struct Activating(String);

#[cfg(windows)]
impl Activating {
    fn start(session_id: &str) -> Option<Self> {
        let mut busy = ACTIVATING.lock().unwrap();
        if busy.iter().any(|s| s == session_id) {
            return None;
        }
        busy.push(session_id.to_string());
        Some(Self(session_id.to_string()))
    }
}

#[cfg(windows)]
impl Drop for Activating {
    fn drop(&mut self) {
        ACTIVATING.lock().unwrap().retain(|s| *s != self.0);
    }
}

/// Card click: focus the session's Windows Terminal tab, or resume it if closed.
#[cfg(windows)]
#[tauri::command]
async fn activate_session(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    session_id: String,
) -> Result<focus::Outcome, String> {
    let session = ctx
        .store
        .lock()
        .unwrap()
        .get(&session_id)
        .cloned()
        .ok_or("unknown session")?;
    let found = eventlog::session_fields(&session, server::now_ms());
    if ctx.store.lock().unwrap().seen(&session_id) {
        server::publish(&ctx);
    }
    let cfg = ctx.config.read().unwrap().clone();
    let log = |outcome: &str| {
        let mut v = found.clone();
        v["outcome"] = outcome.into();
        eventlog::ui("activate", v);
    };
    // "window" mode: open tmux sessions show in the sidebar's own terminal window.
    if cfg.viewer()
        && session.status != session::Status::Closed
        && let Some(name) = &session.tmux
    {
        let r = term::show(&app, name, &session.session_id).map_err(|e| e.to_string());
        log(if r.is_ok() { "window" } else { "window_failed" });
        r?;
        return Ok(focus::Outcome::Focused);
    }
    // One click at a time per card: until a resume has started, the card still reads closed
    // and `pgrep` finds nothing, so each extra click resumed the conversation again
    // (2026-12-14: three clicks, three copies, one ended as unwatched).
    let Some(_busy) = Activating::start(&session_id) else {
        log("busy");
        return Ok(focus::Outcome::Resumed);
    };
    let (outcome, hosted) =
        tauri::async_runtime::spawn_blocking(move || focus::activate(&session, &cfg))
            .await
            .map_err(|e| e.to_string())?;
    log(serde_json::to_value(&outcome)
        .ok()
        .as_ref()
        .and_then(|v| v.as_str())
        .unwrap_or("?"));
    show_hosted(&app, hosted, &session_id)?;
    Ok(outcome)
}

/// Global hotkey: focus the session that has been waiting on you the longest.
#[cfg(windows)]
fn jump_to_waiting(ctx: &Ctx) {
    let target = {
        let store = ctx.store.lock().unwrap();
        store
            .ordered()
            .into_iter()
            .filter(|s| {
                matches!(
                    s.status,
                    session::Status::NeedsPermission | session::Status::NeedsInput
                )
            })
            .min_by_key(|s| s.status_since)
            .cloned()
    };
    eventlog::ui(
        "jump_hotkey",
        target
            .as_ref()
            .map(|s| eventlog::session_fields(s, server::now_ms()))
            .unwrap_or_else(|| json!({ "none": true })),
    );
    if let Some(s) = target {
        let cfg = ctx.config.read().unwrap().clone();
        if cfg.viewer()
            && let Some(name) = &s.tmux
        {
            let _ = term::show(&ctx.app, name, &s.session_id);
            return;
        }
        tauri::async_runtime::spawn_blocking(move || focus::activate(&s, &cfg));
    }
}

/// (Re)register the jump hotkey from config.
#[cfg(windows)]
fn register_hotkey(app: &tauri::AppHandle, ctx: &Ctx) {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    let key = ctx.config.read().unwrap().jump_hotkey.clone();
    if key.is_empty() {
        return;
    }
    let ctx = ctx.clone();
    if let Err(e) = gs.on_shortcut(key.as_str(), move |_, _, ev| {
        if ev.state == ShortcutState::Pressed {
            jump_to_waiting(&ctx);
        }
    }) {
        log::warn!("hotkey {key}: {e}");
    }
}

#[tauri::command]
fn answer_permission(ctx: State<'_, Ctx>, session_id: String, allow: bool) -> Result<(), String> {
    ui_session(
        &ctx,
        "answer_permission",
        &session_id,
        json!({ "allow": allow }),
    );
    server::answer_permission(&ctx, &session_id, allow)
}

/// end | folder | vscode. No "interrupt": SIGINT ends claude too, and stopping a turn needs a
/// keypress in its terminal, which we don't inject.
#[cfg(windows)]
#[tauri::command]
async fn session_action(
    ctx: State<'_, Ctx>,
    session_id: String,
    action: String,
) -> Result<(), String> {
    ui_session(
        &ctx,
        "session_action",
        &session_id,
        json!({ "action": action }),
    );
    let s = ctx
        .store
        .lock()
        .unwrap()
        .get(&session_id)
        .cloned()
        .ok_or("unknown session")?;
    let cfg = ctx.config.read().unwrap().clone();
    let (pid, forced) = (s.pid, action == "force_end");
    tauri::async_runtime::spawn_blocking(move || match action.as_str() {
        // Stuck: kill it and everything it started now. It stays in the list, resumable.
        "force_end" => actions::end_tree(&s, &cfg, "KILL"),
        "hide" => actions::hide(&s, &cfg),
        "terminal" => focus::attach_tab(&s, &cfg),
        "folder" => actions::open_folder(&s, &cfg),
        "vscode" => actions::open_vscode(&s, &cfg),
        other => Err(format!("unknown action {other}")),
    })
    .await
    .map_err(|e| e.to_string())??;
    // A killed Claude sends no SessionEnd: don't wait for the liveness check to notice.
    if forced && let Some(pid) = pid {
        ctx.store
            .lock()
            .unwrap()
            .pids_dead(&[pid], server::now_ms());
        server::publish(&ctx);
    }
    Ok(())
}

/// folder | vscode for a tracked project's root.
#[cfg(windows)]
#[tauri::command]
fn project_action(ctx: State<'_, Ctx>, root: String, action: String) -> Result<(), String> {
    eventlog::ui("project_action", json!({ "proj": root, "action": action }));
    let distro = ctx.config.read().unwrap().distro.clone();
    match action.as_str() {
        "folder" => actions::open_folder_at(&distro, &root),
        "vscode" => actions::open_vscode_at(&distro, &root),
        other => Err(format!("unknown action {other}")),
    }
}

#[cfg(windows)]
#[tauri::command]
async fn recent_projects(ctx: State<'_, Ctx>) -> Result<Vec<actions::Recent>, String> {
    let sessions = ctx.store.lock().unwrap().snapshot();
    let (cfg, overrides) = (
        ctx.config.read().unwrap().clone(),
        ctx.overrides.read().unwrap().clone(),
    );
    tauri::async_runtime::spawn_blocking(move || {
        actions::recent_projects(&sessions, &cfg, &overrides, 15)
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(windows)]
#[tauri::command]
async fn new_session(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    path: String,
) -> Result<(), String> {
    eventlog::ui("new_session", json!({ "proj": path }));
    let (cfg, overrides) = (
        ctx.config.read().unwrap().clone(),
        ctx.overrides.read().unwrap().clone(),
    );
    let hosted =
        tauri::async_runtime::spawn_blocking(move || actions::new_session(&path, &cfg, &overrides))
            .await
            .map_err(|e| e.to_string())??;
    show_hosted(&app, hosted, "")
}

/// "Add project": track a folder's project with no session yet (SPEC §3.12).
#[cfg(windows)]
#[tauri::command]
fn track_project(ctx: State<'_, Ctx>, path: String) -> Result<String, String> {
    let (cfg, overrides) = (
        ctx.config.read().unwrap().clone(),
        ctx.overrides.read().unwrap().clone(),
    );
    let p = actions::project_at(&path, &cfg, &overrides)?;
    eventlog::ui("track_project", json!({ "proj": p.root }));
    let name = p.name.clone();
    ctx.store.lock().unwrap().track(p, server::now_ms());
    server::publish(&ctx);
    Ok(name)
}

/// The phone page's link and QR code (SPEC §3.22).
#[tauri::command]
fn photo_link(ctx: State<'_, Ctx>) -> photo::Link {
    photo::link(&ctx)
}

/// Replace the phone page's token: the old link stops working.
#[tauri::command]
fn photo_new_link(ctx: State<'_, Ctx>) -> photo::Link {
    ctx.photos.new_token();
    eventlog::record("ui", serde_json::json!({ "a": "photo_new_link" }));
    photo::link(&ctx)
}

/// The folder "New project" creates projects in, as configured (`~` kept).
#[tauri::command]
fn projects_dir(ctx: State<'_, Ctx>) -> String {
    ctx.config.read().unwrap().projects_dir.clone()
}

/// "New project" (SPEC §3.11): create `<projects_dir>/<name>`, track it and, if asked, start
/// a session there with an optional first prompt. Returns the project's name.
#[cfg(windows)]
#[tauri::command]
async fn create_project(
    app: tauri::AppHandle,
    ctx: State<'_, Ctx>,
    name: String,
    git: bool,
    start: bool,
    prompt: String,
) -> Result<String, String> {
    eventlog::ui(
        "create_project",
        json!({ "git": git, "start": start, "prompt": !prompt.trim().is_empty() }),
    );
    let (cfg, overrides) = (
        ctx.config.read().unwrap().clone(),
        ctx.overrides.read().unwrap().clone(),
    );
    let (project, hosted) = tauri::async_runtime::spawn_blocking(move || {
        let path = actions::create_project_dir(&cfg, name.trim(), git)?;
        let project = actions::project_at(&path, &cfg, &overrides)?;
        if !start {
            return Ok::<_, String>((project, None));
        }
        let prompt = prompt.trim();
        let file = if prompt.is_empty() {
            None
        } else {
            Some(actions::prompt_file(&cfg, &project.name, prompt)?)
        };
        let env: Vec<(&str, &str)> = file
            .iter()
            .map(|f| ("CC_SIDEBAR_PROMPT_FILE", f.as_str()))
            .collect();
        let hosted =
            crate::focus::launch(&cfg, &cfg.distro, &project.root, &project.name, "", &env)?;
        Ok((project, hosted))
    })
    .await
    .map_err(|e| e.to_string())??;
    let name = project.name.clone();
    ctx.store.lock().unwrap().track(project, server::now_ms());
    server::publish(&ctx);
    show_hosted(&app, hosted, "")?;
    Ok(name)
}

/// Open the Windows emoji picker (Win + .) on the field the settings window just focused.
#[cfg(windows)]
#[tauri::command]
fn emoji_picker() -> Result<(), String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VIRTUAL_KEY, VK_LWIN, VK_OEM_PERIOD,
    };
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    };
    let keys = [
        key(VK_LWIN, false),
        key(VK_OEM_PERIOD, false),
        key(VK_OEM_PERIOD, true),
        key(VK_LWIN, true),
    ];
    let sent = unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == keys.len() {
        Ok(())
    } else {
        Err("Couldn't open the emoji picker; press Win + . in the box instead".into())
    }
}

/// Windows folder picker, returned as a WSL path (None if cancelled or not mappable).
#[cfg(windows)]
#[tauri::command]
async fn pick_folder(app: tauri::AppHandle, ctx: State<'_, Ctx>) -> Result<Option<String>, ()> {
    use tauri_plugin_dialog::DialogExt;
    let distro = ctx.config.read().unwrap().distro.clone();
    let picked = app
        .dialog()
        .file()
        .set_title("Start a Claude Code session in…")
        .set_directory(format!(r"\\wsl.localhost\{distro}\home"))
        .blocking_pick_folder();
    Ok(picked.and_then(|p| actions::linux_path(&p.to_string())))
}

#[tauri::command]
fn set_collapsed(app: tauri::AppHandle, ctx: State<'_, Ctx>, collapsed: bool) {
    eventlog::ui("set_collapsed", json!({ "collapsed": collapsed }));
    peek::hide(&app);
    server::set_collapsed(&ctx, collapsed);
}

/// The terminal window's font size (None: the default), kept in ui.json.
#[tauri::command]
fn get_term_font_size(ctx: State<'_, Ctx>) -> Option<u16> {
    ctx.prefs.lock().unwrap().term_font_size
}

/// `via`: the input that made the last change ("key" or "wheel"), for the usage log.
#[tauri::command]
fn set_term_font_size(ctx: State<'_, Ctx>, size: Option<u16>, via: Option<String>) {
    let mut prefs = ctx.prefs.lock().unwrap();
    if prefs.term_font_size != size {
        eventlog::ui(
            "set_term_font_size",
            json!({ "size": size, "via": via.as_deref().map(|v| events::truncate(v, 10)) }),
        );
        prefs.term_font_size = size;
        prefs.save();
    }
}

/// mode = "docked" | "floating"; monitor = 0 (primary) or n. Written to config.toml, which the
/// watcher then applies.
#[tauri::command]
fn set_window(mode: Option<String>, monitor: Option<usize>) -> Result<(), String> {
    eventlog::ui("set_window", json!({ "mode": mode, "monitor": monitor }));
    if let Some(m) = mode {
        config::set_value("mode", &format!("\"{m}\""))?;
    }
    if let Some(n) = monitor {
        config::set_value("monitor", &n.to_string())?;
    }
    Ok(())
}

#[cfg(windows)]
#[tauri::command]
fn list_monitors() -> Vec<appbar::Monitor> {
    appbar::monitors()
}

#[tauri::command]
fn open_settings_file(app: tauri::AppHandle) {
    eventlog::ui("open_settings_file", json!({}));
    let _ = config::Config::load(); // creates the file if it doesn't exist yet
    if let Some(p) = config::path() {
        use tauri_plugin_opener::OpenerExt;
        let _ = app.opener().open_path(p.to_string_lossy(), None::<&str>);
    }
}

/// The settings window (`index.html?view=settings`), created on first use. Async: on Windows a
/// window built from a synchronous command can deadlock.
#[tauri::command]
async fn open_settings(app: tauri::AppHandle, tab: Option<String>) -> Result<(), String> {
    eventlog::ui("open_settings", json!({ "tab": tab }));
    show_settings(&app, tab.as_deref()).map_err(|e| e.to_string())
}

/// Show the settings window, optionally on one tab ("general", "alerts", "projects", …).
fn show_settings(app: &tauri::AppHandle, tab: Option<&str>) -> tauri::Result<()> {
    use tauri::Emitter;
    if let Some(w) = app.get_webview_window("settings") {
        if let Some(t) = tab {
            let _ = app.emit_to("settings", "settings-tab", t);
        }
        let _ = w.unminimize();
        return w.set_focus();
    }
    let url = match tab {
        Some(t) => format!("index.html?view=settings&tab={t}"),
        None => "index.html?view=settings".into(),
    };
    tauri::WebviewWindowBuilder::new(app, "settings", tauri::WebviewUrl::App(url.into()))
        .title("cc-sidebar settings")
        .inner_size(680.0, 640.0)
        .min_inner_size(560.0, 420.0)
        .center()
        .build()?;
    Ok(())
}

#[tauri::command]
fn get_settings(ctx: State<'_, Ctx>) -> settings::Settings {
    let roots: Vec<String> = ctx
        .store
        .lock()
        .unwrap()
        .projects()
        .iter()
        .map(|t| t.project.root.clone())
        .collect();
    settings::load(&roots)
}

/// Write the settings window's changes; the file watcher applies them.
#[tauri::command]
fn save_settings(config: config::Config, projects: Vec<project::Override>) -> Result<(), String> {
    #[cfg(windows)]
    if !config.jump_hotkey.is_empty() {
        use std::str::FromStr;
        tauri_plugin_global_shortcut::Shortcut::from_str(&config.jump_hotkey)
            .map_err(|e| format!("Hotkey \"{}\": {e}", config.jump_hotkey))?;
    }
    settings::validate(&config)?;
    settings::validate_projects(&projects)?;
    // Which settings changed (names only), to see which ones get used.
    let old = serde_json::to_value(config::Config::load()).unwrap_or_default();
    let new = serde_json::to_value(&config).unwrap_or_default();
    let changed: Vec<&String> = new
        .as_object()
        .map(|n| {
            n.iter()
                .filter(|(k, v)| old.get(*k) != Some(*v))
                .map(|(k, _)| k)
                .collect()
        })
        .unwrap_or_default();
    eventlog::ui(
        "save_settings",
        json!({ "changed": changed, "projects": projects.len() }),
    );
    settings::save_projects(&projects)?;
    settings::save_config(&config)
}

/// A .wav file for an alert sound.
#[tauri::command]
async fn pick_sound(app: tauri::AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    app.dialog()
        .file()
        .set_title("Alert sound")
        .add_filter("Sounds", &["wav"])
        .set_directory(r"C:\Windows\Media")
        .blocking_pick_file()
        .map(|p| p.to_string())
}

#[cfg(windows)]
#[tauri::command]
fn list_sounds() -> alerts::SoundChoices {
    alerts::sound_choices()
}

#[cfg(windows)]
#[tauri::command]
fn play_sound(sound: String) {
    alerts::play(&sound);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let store: Shared = Arc::new(Mutex::new(store::Store::default()));
    server::load_saved(&mut store.lock().unwrap());
    tauri::Builder::default()
        // Must be the first plugin. Launching the app again (e.g. clicking the pinned taskbar
        // icon) brings the running sidebar forward instead of starting a second one.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(ctx) = app.try_state::<Ctx>()
                && ctx.prefs.lock().unwrap().collapsed
            {
                server::set_collapsed(&ctx, false);
            }
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            get_state,
            track,
            set_collapsed,
            get_term_font_size,
            set_term_font_size,
            set_window,
            open_settings_file,
            open_settings,
            get_settings,
            emoji_picker,
            save_settings,
            pick_sound,
            #[cfg(windows)]
            play_sound,
            #[cfg(windows)]
            term_open,
            #[cfg(windows)]
            term_ready,
            #[cfg(windows)]
            term_write,
            #[cfg(windows)]
            term_resize,
            #[cfg(windows)]
            term_close,
            #[cfg(windows)]
            list_sounds,
            #[cfg(windows)]
            list_monitors,
            list_tasks,
            cached_standup,
            make_standup,
            open_standup,
            open_projects_file,
            #[cfg(windows)]
            start_task,
            remove_session,
            set_minimized,
            peek_show,
            peek_resize,
            peek_hide,
            rename_session,
            move_project,
            set_shelved,
            set_session_order,
            remove_project,
            dismiss_alert,
            dismiss_session,
            answer_permission,
            #[cfg(windows)]
            activate_session,
            session_seen,
            #[cfg(windows)]
            session_action,
            #[cfg(windows)]
            project_action,
            #[cfg(windows)]
            recent_projects,
            #[cfg(windows)]
            new_session,
            #[cfg(windows)]
            track_project,
            #[cfg(windows)]
            create_project,
            projects_dir,
            photo_link,
            photo_new_link,
            #[cfg(windows)]
            pick_folder
        ])
        .setup(move |app| {
            if let Some(dir) = config::dir() {
                eventlog::init(dir.join("events"));
            }
            eventlog::record(
                "app",
                json!({ "a": "start", "ver": env!("CARGO_PKG_VERSION") }),
            );
            let window = app.get_webview_window("main").expect("main window");
            let hwnd = window.hwnd()?.0 as isize;
            let cfg = config::Config::load();
            let prefs = ui::UiPrefs::load();
            #[cfg(windows)]
            appbar::attach(
                windows::Win32::Foundation::HWND(hwnd as *mut _),
                server::placement(&cfg, &prefs),
            );
            let ctx = Ctx {
                store,
                app: app.handle().clone(),
                overrides: Arc::new(RwLock::new(project::Overrides::load())),
                config: Arc::new(RwLock::new(cfg)),
                hwnd,
                notifier: Arc::new(Mutex::new(alerts::Notifier::default())),
                recapper: recap::Recapper::default(),
                holds: Default::default(),
                prefs: Arc::new(Mutex::new(prefs)),
                usage: Default::default(),
                recheck: Default::default(),
                photos: photo::Photos::load(),
            };
            // Restored alerts are old news: mark them seen without a sound.
            ctx.notifier
                .lock()
                .unwrap()
                .scan(&ctx.store.lock().unwrap(), true);
            #[cfg(windows)]
            peek::init(app.handle());
            server::apply_config(&ctx);
            server::refresh_all_projects(&ctx);
            server::backfill_names(&ctx);
            server::backfill_answers(&ctx);
            #[cfg(windows)]
            {
                register_hotkey(app.handle(), &ctx);
                let (handle, c) = (app.handle().clone(), ctx.clone());
                tauri::Listener::listen(app, "config-reloaded", move |_| {
                    register_hotkey(&handle, &c)
                });
            }
            app.manage(ctx.clone());
            #[cfg(windows)]
            app.manage(term::Views::default());

            let collapse =
                MenuItem::with_id(app, "collapse", "Collapse / expand", true, None::<&str>)?;
            let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit cc-sidebar", true, None::<&str>)?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().cloned().expect("app icon"))
                .tooltip("cc-sidebar")
                .menu(&Menu::with_items(app, &[&collapse, &settings, &quit])?)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "collapse" => {
                        let ctx = app.state::<Ctx>();
                        let collapsed = ctx.prefs.lock().unwrap().collapsed;
                        eventlog::ui("tray_collapse", json!({ "collapsed": !collapsed }));
                        server::set_collapsed(&ctx, !collapsed);
                    }
                    "settings" => {
                        eventlog::ui("tray_settings", json!({}));
                        let _ = show_settings(app, None);
                    }
                    "quit" => {
                        eventlog::record("app", json!({ "a": "quit" }));
                        // Give the reserved space back first, so desktop icons can be restored.
                        #[cfg(windows)]
                        appbar::release(windows::Win32::Foundation::HWND(
                            app.state::<Ctx>().hwnd as *mut _,
                        ));
                        app.exit(0)
                    }
                    _ => {}
                })
                .build(app)?;

            tauri::async_runtime::spawn(server::run(ctx.clone()));
            tauri::async_runtime::spawn(photo::run(ctx.clone()));
            tauri::async_runtime::spawn(server::ticker(ctx.clone()));
            tauri::async_runtime::spawn(server::watch_config(ctx.clone()));
            tauri::async_runtime::spawn(server::probe_usage(ctx.clone()));
            tauri::async_runtime::spawn(liveness::watch_attached(ctx.clone()));
            tauri::async_runtime::spawn(jobs::watch(ctx.clone()));
            tauri::async_runtime::spawn(cache::watch(ctx.clone()));
            tauri::async_runtime::spawn(prs::watch(ctx.clone()));
            tauri::async_runtime::spawn(liveness::run(ctx));
            Ok(())
        })
        // Closed by Windows or another program (e.g. `taskkill`, an installer): give the
        // reserved space back and restore desktop icons first, like Quit in the tray.
        .on_window_event(|window, event| {
            // The terminal window closed: its views detach (sessions keep running in tmux).
            #[cfg(windows)]
            if let tauri::WindowEvent::Destroyed = event
                && window.label() == term::LABEL
            {
                let ctx = window.state::<Ctx>();
                let mut store = ctx.store.lock().unwrap();
                for name in window.state::<term::Views>().close_all() {
                    store.view_closed(&name);
                }
                drop(store);
                ctx.recheck.notify_one();
            }
            if let tauri::WindowEvent::CloseRequested { .. } = event
                && window.label() == "main"
            {
                #[cfg(windows)]
                appbar::release(windows::Win32::Foundation::HWND(
                    window.state::<Ctx>().hwnd as *mut _,
                ));
                window.app_handle().exit(0);
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
