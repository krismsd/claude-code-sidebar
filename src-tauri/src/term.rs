//! The sidebar's own terminal window ("window" session mode): shows tmux-hosted sessions in a
//! webview terminal (xterm.js) instead of Windows Terminal. Each open view is a pseudo console
//! (ConPTY) running `wsl.exe -d <distro> -e tmux -L cc-sidebar attach -t <name>`, the same way
//! VS Code's terminal reaches WSL. Closing a view only detaches: Claude keeps running in tmux.
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

pub const LABEL: &str = "term";

struct View {
    /// Tells this view from a later one of the same session (see `reattach`).
    id: u64,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    distro: String,
    cols: u16,
    rows: u16,
    opened: Instant,
}

/// Open views by tmux session name, and the sessions asked for while the window loads.
#[derive(Default, Clone)]
pub struct Views {
    views: Arc<Mutex<HashMap<String, View>>>,
    /// Some while the window is loading: "term-open" events sent then are lost (its listeners
    /// aren't up yet), so they wait here until it asks (`ready`).
    loading: Arc<Mutex<Option<Vec<String>>>>,
}

static VIEW_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Serialize)]
struct Output<'a> {
    name: &'a str,
    data: String,
}

/// Show the terminal window (created on first use) and ask it to open `name`.
pub fn show(app: &tauri::AppHandle, name: &str, session_id: &str) -> tauri::Result<()> {
    let open = serde_json::json!({ "name": name, "session_id": session_id });
    let views = app.state::<Views>();
    if let Some(w) = app.get_webview_window(LABEL) {
        if let Some(waiting) = views.loading.lock().unwrap().as_mut()
            && !waiting.iter().any(|n| n == name)
        {
            waiting.push(name.to_string());
        }
        let _ = app.emit_to(LABEL, "term-open", open);
        let _ = w.unminimize();
        let _ = w.show();
        return w.set_focus();
    }
    *views.loading.lock().unwrap() = Some(vec![name.to_string()]);
    let url = format!("index.html?view=term&open={name}&session={session_id}");
    tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::App(url.into()))
        .title("Claude Code")
        // No title bar: the tabs share a row with the window buttons, as in Windows Terminal.
        .decorations(false)
        .inner_size(1100.0, 760.0)
        .min_inner_size(500.0, 300.0)
        .center()
        .build()?;
    Ok(())
}

impl Views {
    /// The window's listeners are up: the sessions asked for while it loaded.
    pub fn ready(&self) -> Vec<String> {
        self.loading.lock().unwrap().take().unwrap_or_default()
    }

    /// Attach to tmux session `name` in a new pseudo console of `cols`×`rows`. Its output is
    /// sent to the terminal window as "term-output" events, and "term-exit" when it ends
    /// (the session ended, or it was detached).
    pub fn open(
        &self,
        app: &tauri::AppHandle,
        name: &str,
        distro: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), String> {
        if self.views.lock().unwrap().contains_key(name) {
            return self.resize(name, cols, rows);
        }
        self.spawn(app, name, distro, cols, rows)
    }

    fn spawn(
        &self,
        app: &tauri::AppHandle,
        name: &str,
        distro: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(), String> {
        let pty = NativePtySystem::default()
            .openpty(size(cols, rows))
            .map_err(|e| e.to_string())?;
        let mut cmd = CommandBuilder::new("wsl.exe");
        cmd.args([
            "-d",
            distro,
            "-e",
            "tmux",
            "-L",
            "cc-sidebar",
            "attach",
            "-t",
            name,
        ]);
        let mut child = pty.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pty.slave);
        let killer = child.clone_killer();
        let mut reader = pty.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pty.master.take_writer().map_err(|e| e.to_string())?;
        let id = VIEW_SEQ.fetch_add(1, Ordering::Relaxed);
        self.views.lock().unwrap().insert(
            name.to_string(),
            View {
                id,
                master: pty.master,
                writer,
                killer,
                distro: distro.to_string(),
                cols,
                rows,
                opened: Instant::now(),
            },
        );
        // When the client exits (session ended or detached) its tab goes. Closed here, or
        // replaced by `reattach`, the view is already gone and the tab stays as it is.
        {
            let (app, views, name) = (app.clone(), self.clone(), name.to_string());
            std::thread::spawn(move || {
                let _ = child.wait();
                if views.forget(&name, id) {
                    let _ = app.emit_to(LABEL, "term-exit", &name);
                }
            });
        }
        let (app, name) = (app.clone(), name.to_string());
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            // A read can end inside a UTF-8 sequence: keep that tail for the next one.
            let mut pending: Vec<u8> = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&buf[..n]);
                        let valid = match std::str::from_utf8(&pending) {
                            Ok(_) => pending.len(),
                            Err(e) if e.error_len().is_none() => e.valid_up_to(),
                            Err(_) => pending.len(), // invalid bytes: send them lossily
                        };
                        let data = String::from_utf8_lossy(&pending[..valid]).into_owned();
                        pending.drain(..valid);
                        let _ = app.emit_to(LABEL, "term-output", Output { name: &name, data });
                    }
                }
            }
        });
        Ok(())
    }

    pub fn write(&self, name: &str, data: &str) -> Result<(), String> {
        let mut views = self.views.lock().unwrap();
        let v = views.get_mut(name).ok_or("not open")?;
        v.writer
            .write_all(data.as_bytes())
            .and_then(|_| v.writer.flush())
            .map_err(|e| e.to_string())
    }

    pub fn resize(&self, name: &str, cols: u16, rows: u16) -> Result<(), String> {
        let mut views = self.views.lock().unwrap();
        let v = views.get_mut(name).ok_or("not open")?;
        (v.cols, v.rows) = (cols, rows);
        v.master.resize(size(cols, rows)).map_err(|e| e.to_string())
    }

    /// Stop showing `name` (the tmux client goes; the session keeps running).
    pub fn close(&self, name: &str) {
        if let Some(mut v) = self.views.lock().unwrap().remove(name) {
            let _ = v.killer.kill();
        }
    }

    /// Open views, by tmux session name.
    pub fn names(&self) -> Vec<String> {
        self.views.lock().unwrap().keys().cloned().collect()
    }

    /// Square the views with tmux's list for `distro` (session name → has a client attached).
    /// A view whose session is gone loses its tab. One whose session has no client attached
    /// never reached it (2026-12-14: a `wsl.exe` started among several others hung before
    /// running tmux, leaving a blank tab, and the unwatched session was ended): it is started
    /// again. Views younger than a few seconds are still connecting and are left alone.
    pub fn reconcile(
        &self,
        app: &tauri::AppHandle,
        distro: &str,
        tmux: &HashMap<String, bool>,
    ) -> Vec<String> {
        const CONNECTING: Duration = Duration::from_secs(8);
        let mut stale = Vec::new();
        {
            let mut views = self.views.lock().unwrap();
            views.retain(|name, v| {
                let act = v.distro == distro
                    && v.opened.elapsed() >= CONNECTING
                    && tmux.get(name) != Some(&true);
                if act {
                    let _ = v.killer.kill();
                    stale.push((name.clone(), v.cols, v.rows, tmux.contains_key(name)));
                }
                !act
            });
        }
        let mut gone = Vec::new();
        for (name, cols, rows, alive) in stale {
            if alive {
                log::warn!("view of {name} never attached: starting it again");
                if self.spawn(app, &name, distro, cols, rows).is_ok() {
                    continue;
                }
            } else {
                log::info!("view of {name}: the session is gone");
            }
            let _ = app.emit_to(LABEL, "term-exit", &name);
            gone.push(name);
        }
        gone
    }

    /// Every view (the window closed). Returns the tmux sessions they showed.
    pub fn close_all(&self) -> Vec<String> {
        let mut names = Vec::new();
        *self.loading.lock().unwrap() = None;
        for (name, mut v) in self.views.lock().unwrap().drain() {
            let _ = v.killer.kill();
            names.push(name);
        }
        names
    }

    /// The view `id` of `name` ended by itself: drop it. False if it had already gone.
    fn forget(&self, name: &str, id: u64) -> bool {
        let mut views = self.views.lock().unwrap();
        if views.get(name).is_some_and(|v| v.id == id) {
            views.remove(name);
            return true;
        }
        false
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(2),
        cols: cols.max(10),
        pixel_width: 0,
        pixel_height: 0,
    }
}
