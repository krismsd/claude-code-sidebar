//! Photo inbox (SPEC §3.22): a session asks for a photo with `cc-photo`, which long-polls the
//! hook server; the user sends it from a page on their phone, served over Tailscale on its own
//! port behind a secret token. Nothing is typed into the session: it pulls the photo.
use crate::server::{Ctx, now_ms, publish};
use crate::session::Ms;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const PHONE_PORT: u16 = 47822;
/// A request ends this long after its last poll ended (`cc-photo` was killed or timed out).
const IDLE_MS: Ms = 10_000;
/// How long one `/photo/wait` poll is held.
const POLL: Duration = Duration::from_secs(25);
const KEEP_MS: Ms = 7 * 24 * 3_600_000;
const MAX_FILE: usize = 25 << 20;
const PAGE: &str = include_str!("photo_page.html");
/// Ids of photos a request took, one per line, in the photos folder.
const DELIVERED: &str = "delivered";
/// The longest caption and note kept, in characters.
const MAX_CAPTION: usize = 500;
const MAX_NOTE: usize = 2000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Photo {
    pub id: String,
    pub at: Ms,
    pub ext: String,
    /// What the user said this photo shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The user's note for the whole send, on each photo of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A waiting request took it: `--latest` skips it.
    #[serde(skip)]
    pub delivered: bool,
}

impl Photo {
    pub fn file_name(&self) -> String {
        format!("{}.{}", self.id, self.ext)
    }

    /// The file beside the photo that keeps its caption and note.
    pub fn meta_name(&self) -> String {
        format!("{}.json", self.id)
    }

    /// The caption and note as JSON, or None when there are neither.
    pub fn meta_json(&self) -> Option<String> {
        (self.caption.is_some() || self.note.is_some()).then(|| {
            serde_json::to_string(&Meta {
                caption: self.caption.clone(),
                note: self.note.clone(),
            })
            .unwrap_or_default()
        })
    }

    /// Take the caption and note from the file beside the photo.
    pub fn read_meta(&mut self, json: &str) {
        if let Ok(m) = serde_json::from_str::<Meta>(json) {
            self.caption = m.caption.and_then(|c| clean_text(&c, MAX_CAPTION));
            self.note = m.note.and_then(|n| clean_text(&n, MAX_NOTE));
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

/// Text the user typed, made safe to print: line ends made `\n`, other control characters
/// dropped, at most one blank line in a row, trimmed and cut to `max` characters. None if empty.
pub fn clean_text(s: &str, max: usize) -> Option<String> {
    let s = s.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::new();
    let mut newlines = 0;
    for c in s.trim().chars() {
        if c == '\n' {
            newlines += 1;
            if newlines > 2 {
                continue;
            }
        } else if c.is_control() {
            continue;
        } else {
            newlines = 0;
        }
        out.push(c);
    }
    let out: String = out.chars().take(max).collect();
    let out = out.trim_end().to_string();
    (!out.is_empty()).then_some(out)
}

/// What a waiting session asked for, shown on its card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhotoWait {
    pub what: Option<String>,
    pub since: Ms,
}

#[derive(Debug)]
pub struct Request {
    pub id: String,
    pub session_id: Option<String>,
    pub what: Option<String>,
    pub since: Ms,
    /// How long `cc-photo` said it would wait, to tell a timeout from a kill.
    timeout_ms: Option<Ms>,
    /// Polls in flight; when none, since when.
    polls: u32,
    idle_since: Option<Ms>,
    /// Photos sent to it, not yet taken.
    pending: Vec<Photo>,
}

/// A request that ended, for the usage log (SPEC §3.21): never what it asked for.
#[derive(Debug, PartialEq)]
pub struct Ended {
    pub session_id: Option<String>,
    /// `delivered`, `timeout` (cc-photo gave up), `abandoned` (it stopped polling early: killed,
    /// or the session ended) or `lost` (photos were sent, but it stopped before taking them).
    pub outcome: &'static str,
    /// From the request to its end (or to the photos being taken).
    pub ms: Ms,
    pub n: usize,
}

/// Requests and photos. Pure: the HTTP handlers lock it and pass the time in.
#[derive(Debug, Default)]
pub struct Inbox {
    pub requests: Vec<Request>,
    /// Oldest first.
    pub photos: Vec<Photo>,
    seq: u64,
}

impl Inbox {
    /// A poll starts: register the request, or refresh it.
    pub fn poll_start(
        &mut self,
        id: &str,
        session_id: Option<String>,
        what: Option<String>,
        timeout_ms: Option<Ms>,
        now: Ms,
    ) {
        if let Some(r) = self.requests.iter_mut().find(|r| r.id == id) {
            r.polls += 1;
            r.idle_since = None;
            return;
        }
        self.requests.push(Request {
            id: id.to_string(),
            session_id,
            what,
            since: now,
            timeout_ms,
            polls: 1,
            idle_since: None,
            pending: Vec::new(),
        });
    }

    pub fn poll_end(&mut self, id: &str, now: Ms) {
        if let Some(r) = self.requests.iter_mut().find(|r| r.id == id) {
            r.polls = r.polls.saturating_sub(1);
            if r.polls == 0 {
                r.idle_since = Some(now);
            }
        }
    }

    /// The photos sent to a request, which then ends. None while there are none.
    pub fn take(&mut self, id: &str, now: Ms) -> Option<(Vec<Photo>, Ended)> {
        let i = self
            .requests
            .iter()
            .position(|r| r.id == id && !r.pending.is_empty())?;
        let r = self.requests.remove(i);
        for p in &mut self.photos {
            if r.pending.iter().any(|q| q.id == p.id) {
                p.delivered = true;
            }
        }
        let ended = Ended {
            session_id: r.session_id,
            outcome: "delivered",
            ms: now.saturating_sub(r.since),
            n: r.pending.len(),
        };
        Some((r.pending, ended))
    }

    pub fn next_id(&mut self, now: Ms) -> String {
        self.seq += 1;
        format!("p{now}-{}", self.seq)
    }

    /// Keep photos; give them to `request` if it still waits. Returns whether it did, and
    /// the session it waits for.
    pub fn add(&mut self, photos: Vec<Photo>, request: Option<&str>) -> (bool, Option<String>) {
        self.photos.extend(photos.iter().cloned());
        match request.and_then(|id| self.requests.iter_mut().find(|r| r.id == id)) {
            Some(r) => {
                r.pending.extend(photos);
                (true, r.session_id.clone())
            }
            None => (false, None),
        }
    }

    /// End requests nobody polls any more, and forget photos past their age. Returns the
    /// requests that ended and the photos to delete.
    pub fn expire(&mut self, now: Ms) -> (Vec<Ended>, Vec<Photo>) {
        let (gone, live): (Vec<_>, Vec<_>) = std::mem::take(&mut self.requests)
            .into_iter()
            .partition(|r| {
                r.idle_since
                    .is_some_and(|t| now.saturating_sub(t) >= IDLE_MS)
            });
        self.requests = live;
        let ended = gone
            .into_iter()
            .map(|r| {
                let stopped = r.idle_since.unwrap_or(now);
                let waited = stopped.saturating_sub(r.since);
                // Its last poll can end up to a poll's length either side of the deadline.
                let timed_out = r
                    .timeout_ms
                    .is_some_and(|t| waited + POLL.as_millis() as Ms + 5_000 >= t);
                Ended {
                    outcome: if !r.pending.is_empty() {
                        "lost"
                    } else if timed_out {
                        "timeout"
                    } else {
                        "abandoned"
                    },
                    ms: waited,
                    n: r.pending.len(),
                    session_id: r.session_id,
                }
            })
            .collect();
        let (old, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.photos)
            .into_iter()
            .partition(|p| now.saturating_sub(p.at) >= KEEP_MS);
        self.photos = keep;
        (ended, old)
    }

    /// Waiting requests per session (the oldest one when a session has several).
    pub fn waits(&self) -> HashMap<String, PhotoWait> {
        let mut out = HashMap::new();
        for r in &self.requests {
            if let Some(sid) = &r.session_id {
                out.entry(sid.clone()).or_insert(PhotoWait {
                    what: r.what.clone(),
                    since: r.since,
                });
            }
        }
        out
    }

    /// The newest `n` photos no request took, oldest of them first.
    pub fn latest(&self, n: usize) -> Vec<Photo> {
        let mut out: Vec<Photo> = self
            .photos
            .iter()
            .rev()
            .filter(|p| !p.delivered)
            .take(n)
            .cloned()
            .collect();
        out.reverse();
        out
    }

    /// Mark photos delivered by id (from the `delivered` file at startup).
    pub fn mark_delivered(&mut self, ids: &HashSet<&str>) {
        for p in &mut self.photos {
            if ids.contains(p.id.as_str()) {
                p.delivered = true;
            }
        }
    }

    /// The ids of delivered photos still kept, for the `delivered` file.
    pub fn delivered_ids(&self) -> String {
        self.photos
            .iter()
            .filter(|p| p.delivered)
            .map(|p| p.id.clone() + "\n")
            .collect()
    }
}

/// The file type from its first bytes: only images Claude can read.
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Ids we made (`p<ms>-<n>`), so a path can't escape the folder.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A photo from its file name (`<id>.<ext>`), for the inbox at startup.
pub fn parse_file(name: &str, at: Ms) -> Option<Photo> {
    let (id, ext) = name.rsplit_once('.')?;
    (valid_id(id) && matches!(ext, "jpg" | "png" | "gif" | "webp")).then(|| Photo {
        id: id.to_string(),
        at,
        ext: ext.to_string(),
        caption: None,
        note: None,
        delivered: false,
    })
}

/// Everything the photo feature shares.
pub struct Photos {
    pub inbox: Mutex<Inbox>,
    pub signal: tokio::sync::Notify,
    token: RwLock<String>,
    dir: Option<PathBuf>,
}

pub type Shared = Arc<Photos>;

fn random_token() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        // No OS randomness: refuse every link rather than use a guessable one.
        return String::new();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Photos {
    pub fn load() -> Shared {
        let base = crate::config::dir();
        let dir = base.as_ref().map(|d| d.join("photos"));
        let token_file = base.as_ref().map(|d| d.join("photo-token"));
        let mut token = token_file
            .as_ref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| t.trim().to_string())
            .unwrap_or_default();
        if token.len() < 32 {
            token = random_token();
            if let Some(f) = &token_file {
                let _ = std::fs::create_dir_all(f.parent().unwrap());
                let _ = std::fs::write(f, &token);
            }
        }
        let mut inbox = Inbox::default();
        if let Some(d) = &dir
            && let Ok(rd) = std::fs::read_dir(d)
        {
            for e in rd.flatten() {
                let at = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as Ms)
                    .unwrap_or(0);
                if let Some(mut p) = parse_file(&e.file_name().to_string_lossy(), at) {
                    if let Ok(json) = std::fs::read_to_string(d.join(p.meta_name())) {
                        p.read_meta(&json);
                    }
                    inbox.photos.push(p);
                }
            }
            inbox.photos.sort_by_key(|p| p.at);
            let list = std::fs::read_to_string(d.join(DELIVERED)).unwrap_or_default();
            inbox.mark_delivered(&list.lines().collect());
        }
        Arc::new(Photos {
            inbox: Mutex::new(inbox),
            signal: tokio::sync::Notify::new(),
            token: RwLock::new(token),
            dir,
        })
    }

    pub fn token(&self) -> String {
        self.token.read().unwrap().clone()
    }

    /// Replace the link's token: the old link stops working.
    pub fn new_token(&self) {
        let t = random_token();
        if let Some(f) = crate::config::dir().map(|d| d.join("photo-token")) {
            let _ = std::fs::write(f, &t);
        }
        *self.token.write().unwrap() = t;
    }

    fn token_ok(&self, given: &str) -> bool {
        let t = self.token.read().unwrap();
        t.len() >= 32 && *t == given
    }

    fn path(&self, p: &Photo) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(p.file_name()))
    }

    fn meta_path(&self, p: &Photo) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(p.meta_name()))
    }

    /// Rewrite the `delivered` file from the inbox, so it survives a restart.
    fn save_delivered(&self, inbox: &Inbox) {
        if let Some(d) = &self.dir {
            let _ = std::fs::write(d.join(DELIVERED), inbox.delivered_ids());
        }
    }
}

/// The Tailscale adapter's IPv4 address (100.64.0.0/10), if Tailscale is up.
pub fn tailscale_ip() -> Option<IpAddr> {
    let ifs = if_addrs::get_if_addrs().ok()?;
    let cgnat = |ip: &IpAddr| match ip {
        IpAddr::V4(v4) => v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64,
        _ => false,
    };
    ifs.iter()
        .find(|i| i.name.contains("Tailscale") && i.ip().is_ipv4())
        .or_else(|| ifs.iter().find(|i| cgnat(&i.ip())))
        .map(|i| i.ip())
}

fn enabled(ctx: &Ctx) -> bool {
    ctx.config.read().unwrap().photo_inbox
}

/// The project root of a session, for the usage log.
fn project_of(ctx: &Ctx, sid: Option<&str>) -> Option<String> {
    let store = ctx.store.lock().unwrap();
    store.get(sid?)?.project.as_ref().map(|p| p.root.clone())
}

/// `photo_wait` in the usage log: how a request ended and how long it waited.
fn log_ended(ctx: &Ctx, e: &Ended) {
    crate::eventlog::record(
        "photo_wait",
        serde_json::json!({
            "sid": e.session_id,
            "proj": project_of(ctx, e.session_id.as_deref()),
            "outcome": e.outcome,
            "ms": e.ms,
            "n": e.n,
        }),
    );
}

/// Put each waiting request on its session's card.
pub fn sync(ctx: &Ctx) {
    let waits = ctx.photos.inbox.lock().unwrap().waits();
    if ctx.store.lock().unwrap().set_photo_waits(&waits) {
        publish(ctx);
    }
}

// ---- Hook server side (WSL): cc-photo ----

pub fn hook_routes() -> Router<Ctx> {
    Router::new()
        .route("/photo/wait", post(wait))
        .route("/photo/list", get(list))
        .route("/photo/file/{id}", get(file))
}

#[derive(Deserialize)]
struct WaitBody {
    request: String,
    session_id: Option<String>,
    #[serde(rename = "for")]
    what: Option<String>,
    /// cc-photo's --timeout, in seconds.
    timeout_s: Option<u64>,
}

/// Ends the poll however the handler exits, a dropped connection (cc-photo killed) included.
struct PollGuard {
    ctx: Ctx,
    id: String,
}

impl Drop for PollGuard {
    fn drop(&mut self) {
        self.ctx
            .photos
            .inbox
            .lock()
            .unwrap()
            .poll_end(&self.id, now_ms());
    }
}

async fn wait(State(ctx): State<Ctx>, Json(body): Json<WaitBody>) -> Response {
    if !enabled(&ctx) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "The photo inbox is turned off in cc-sidebar's settings.",
        )
            .into_response();
    }
    if !valid_id(&body.request) {
        return (StatusCode::BAD_REQUEST, "bad request id").into_response();
    }
    let what = body
        .what
        .map(|w| w.trim().chars().take(200).collect::<String>())
        .filter(|w| !w.is_empty());
    let sid = body.session_id.filter(|s| !s.is_empty());
    let new = {
        let mut inbox = ctx.photos.inbox.lock().unwrap();
        let new = !inbox.requests.iter().any(|r| r.id == body.request);
        let timeout = body.timeout_s.map(|t| t.saturating_mul(1000) as Ms);
        inbox.poll_start(&body.request, sid, what, timeout, now_ms());
        new
    };
    if new {
        sync(&ctx);
    }
    let _guard = PollGuard {
        ctx: ctx.clone(),
        id: body.request.clone(),
    };
    let deadline = tokio::time::Instant::now() + POLL;
    loop {
        let notified = ctx.photos.signal.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let taken = {
            let mut inbox = ctx.photos.inbox.lock().unwrap();
            let taken = inbox.take(&body.request, now_ms());
            if taken.is_some() {
                ctx.photos.save_delivered(&inbox);
            }
            taken
        };
        if let Some((photos, ended)) = taken {
            log_ended(&ctx, &ended);
            sync(&ctx);
            return Json(serde_json::json!({ "photos": photos })).into_response();
        }
        if tokio::time::timeout_at(deadline, notified).await.is_err() {
            return Json(serde_json::json!({ "photos": [] })).into_response();
        }
    }
}

#[derive(Deserialize)]
struct ListQuery {
    n: Option<usize>,
}

async fn list(State(ctx): State<Ctx>, Query(q): Query<ListQuery>) -> Json<Vec<Photo>> {
    Json(
        ctx.photos
            .inbox
            .lock()
            .unwrap()
            .latest(q.n.unwrap_or(1).clamp(1, 50)),
    )
}

async fn file(State(ctx): State<Ctx>, Path(name): Path<String>) -> Response {
    let id = name.split('.').next().unwrap_or("");
    let photo = ctx
        .photos
        .inbox
        .lock()
        .unwrap()
        .photos
        .iter()
        .find(|p| p.id == id)
        .cloned();
    let Some(path) = photo.as_ref().and_then(|p| ctx.photos.path(p)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let mime = match photo.unwrap().ext.as_str() {
                "png" => "image/png",
                "gif" => "image/gif",
                "webp" => "image/webp",
                _ => "image/jpeg",
            };
            ([(header::CONTENT_TYPE, mime)], Body::from(bytes)).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

// ---- Phone side (Tailscale): the page and uploads ----

fn phone_routes(ctx: Ctx) -> Router {
    Router::new()
        .route("/p/{token}", get(page))
        .route("/p/{token}/waiting", get(waiting))
        .route("/p/{token}/upload", post(upload))
        .layer(DefaultBodyLimit::max(8 * MAX_FILE))
        .with_state(ctx)
}

/// The link is live and the token right (else a plain 404).
fn gate(ctx: &Ctx, token: &str) -> bool {
    enabled(ctx) && ctx.photos.token_ok(token)
}

const NO_STORE: [(header::HeaderName, &str); 2] = [
    (header::CACHE_CONTROL, "no-store"),
    (header::REFERRER_POLICY, "no-referrer"),
];

async fn page(State(ctx): State<Ctx>, Path(token): Path<String>) -> Response {
    if !gate(&ctx, &token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        NO_STORE,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        PAGE,
    )
        .into_response()
}

#[derive(Serialize)]
struct Waiting {
    request: String,
    project: Option<String>,
    session: Option<String>,
    what: Option<String>,
    since: Ms,
}

async fn waiting(State(ctx): State<Ctx>, Path(token): Path<String>) -> Response {
    if !gate(&ctx, &token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let reqs: Vec<_> = ctx
        .photos
        .inbox
        .lock()
        .unwrap()
        .requests
        .iter()
        .map(|r| (r.id.clone(), r.session_id.clone(), r.what.clone(), r.since))
        .collect();
    let store = ctx.store.lock().unwrap();
    let out: Vec<Waiting> = reqs
        .into_iter()
        .map(|(request, sid, what, since)| {
            let s = sid.as_deref().and_then(|id| store.get(id));
            Waiting {
                request,
                project: s.and_then(|s| s.project.as_ref().map(|p| p.name.clone())),
                session: s.map(|s| s.display_name()),
                what,
                since,
            }
        })
        .collect();
    (NO_STORE, Json(out)).into_response()
}

async fn upload(
    State(ctx): State<Ctx>,
    Path(token): Path<String>,
    mut form: Multipart,
) -> Response {
    if !gate(&ctx, &token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(dir) = ctx.photos.dir.clone() else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "no data folder").into_response();
    };
    let mut request: Option<String> = None;
    let mut note: Option<String> = None;
    let mut files: Vec<(Vec<u8>, &'static str)> = Vec::new();
    // One per photo, in the same order (empty when it has none).
    let mut captions: Vec<Option<String>> = Vec::new();
    loop {
        let field = match form.next_field().await {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        };
        let name = field.name().unwrap_or("").to_string();
        let Ok(bytes) = field.bytes().await else {
            return (StatusCode::BAD_REQUEST, "upload cut short").into_response();
        };
        match name.as_str() {
            "request" => {
                let r = String::from_utf8_lossy(&bytes).trim().to_string();
                request = valid_id(&r).then_some(r);
            }
            "note" => note = clean_text(&String::from_utf8_lossy(&bytes), MAX_NOTE),
            "caption" => captions.push(clean_text(&String::from_utf8_lossy(&bytes), MAX_CAPTION)),
            "photo" => {
                if bytes.len() > MAX_FILE {
                    return (StatusCode::PAYLOAD_TOO_LARGE, "a photo is over 25 MB")
                        .into_response();
                }
                let Some(ext) = image_ext(&bytes) else {
                    return (
                        StatusCode::UNSUPPORTED_MEDIA_TYPE,
                        "only JPEG, PNG, WebP or GIF images",
                    )
                        .into_response();
                };
                files.push((bytes.to_vec(), ext));
            }
            _ => {}
        }
    }
    if files.is_empty() {
        return (StatusCode::BAD_REQUEST, "no photo").into_response();
    }
    let _ = tokio::fs::create_dir_all(&dir).await;
    let mut photos = Vec::new();
    let bytes: usize = files.iter().map(|(b, _)| b.len()).sum();
    let mut captions = captions.into_iter();
    for (bytes, ext) in files {
        let now = now_ms();
        let id = ctx.photos.inbox.lock().unwrap().next_id(now);
        let p = Photo {
            id,
            at: now,
            ext: ext.to_string(),
            caption: captions.next().flatten(),
            note: note.clone(),
            delivered: false,
        };
        // The text first: a photo without it would go out with its caption missing.
        if let Some(json) = p.meta_json()
            && let Err(e) = tokio::fs::write(dir.join(p.meta_name()), json).await
        {
            log::warn!("photo: can't save {}: {e}", p.meta_name());
            return (StatusCode::INTERNAL_SERVER_ERROR, "couldn't save the photo").into_response();
        }
        if let Err(e) = tokio::fs::write(dir.join(p.file_name()), &bytes).await {
            log::warn!("photo: can't save {}: {e}", p.file_name());
            return (StatusCode::INTERNAL_SERVER_ERROR, "couldn't save the photo").into_response();
        }
        photos.push(p);
    }
    let n = photos.len();
    let captioned = photos.iter().filter(|p| p.caption.is_some()).count();
    let (delivered, sid) = ctx
        .photos
        .inbox
        .lock()
        .unwrap()
        .add(photos, request.as_deref());
    ctx.photos.signal.notify_waiters();
    log::info!("photo: {n} received, delivered: {delivered}");
    crate::eventlog::record(
        "photo",
        serde_json::json!({
            "n": n,
            "delivered": delivered,
            "bytes": bytes,
            // Whether the user wrote anything, never what.
            "captions": captioned,
            "note": note.is_some(),
            "sid": sid,
            "proj": project_of(&ctx, sid.as_deref()),
        }),
    );
    Json(serde_json::json!({ "saved": n, "delivered": delivered })).into_response()
}

// ---- Link for Settings and the card ----

#[derive(Serialize)]
pub struct Link {
    pub enabled: bool,
    pub url: Option<String>,
    /// The URL as a QR code (SVG).
    pub svg: Option<String>,
    /// Why there's no URL.
    pub note: Option<String>,
}

pub fn link(ctx: &Ctx) -> Link {
    if !enabled(ctx) {
        return Link {
            enabled: false,
            url: None,
            svg: None,
            note: Some("Turned off.".into()),
        };
    }
    let Some(ip) = tailscale_ip() else {
        return Link {
            enabled: true,
            url: None,
            svg: None,
            note: Some("Tailscale isn't connected on this PC.".into()),
        };
    };
    let url = format!("http://{ip}:{PHONE_PORT}/p/{}", ctx.photos.token());
    let svg = qrcode::QrCode::new(url.as_bytes()).ok().map(|c| {
        c.render::<qrcode::render::svg::Color>()
            .min_dimensions(180, 180)
            .quiet_zone(true)
            .build()
    });
    Link {
        enabled: true,
        url: Some(url),
        svg,
        note: None,
    }
}

/// Serve the phone page on loopback and the Tailscale address (re-checked every 30 s: it
/// appears when Tailscale connects); end idle requests and drop old photos.
pub async fn run(ctx: Ctx) {
    let router = phone_routes(ctx.clone());
    let mut bound: HashSet<IpAddr> = HashSet::new();
    let mut last_bind = Instant::now() - Duration::from_secs(60);
    loop {
        if last_bind.elapsed() >= Duration::from_secs(30) {
            last_bind = Instant::now();
            let mut want = vec![IpAddr::from([127, 0, 0, 1])];
            want.extend(tailscale_ip());
            for ip in want {
                if bound.contains(&ip) {
                    continue;
                }
                match tokio::net::TcpListener::bind((ip, PHONE_PORT)).await {
                    Ok(listener) => {
                        log::info!("photo page listening on {ip}:{PHONE_PORT}");
                        bound.insert(ip);
                        let r = router.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(e) = axum::serve(listener, r).await {
                                log::error!("photo page on {ip} stopped: {e}");
                            }
                        });
                    }
                    Err(e) => log::warn!("can't bind {ip}:{PHONE_PORT}: {e}"),
                }
            }
        }
        let (ended, old) = {
            let mut inbox = ctx.photos.inbox.lock().unwrap();
            let (ended, old) = inbox.expire(now_ms());
            if old.iter().any(|p| p.delivered) {
                ctx.photos.save_delivered(&inbox);
            }
            (ended, old)
        };
        for e in &ended {
            log_ended(&ctx, e);
        }
        for p in old {
            for path in [ctx.photos.path(&p), ctx.photos.meta_path(&p)]
                .into_iter()
                .flatten()
            {
                let _ = std::fs::remove_file(path);
            }
        }
        if !ended.is_empty() {
            sync(&ctx);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: &str, at: Ms) -> Photo {
        Photo {
            id: id.into(),
            at,
            ext: "jpg".into(),
            caption: None,
            note: None,
            delivered: false,
        }
    }

    #[test]
    fn request_gets_its_photos_then_ends() {
        let mut ib = Inbox::default();
        ib.poll_start(
            "r1",
            Some("s1".into()),
            Some("the meter".into()),
            None,
            1000,
        );
        assert_eq!(ib.take("r1", 1500), None);
        assert_eq!(
            ib.waits().get("s1"),
            Some(&PhotoWait {
                what: Some("the meter".into()),
                since: 1000
            })
        );
        assert_eq!(
            ib.add(vec![photo("a", 2000), photo("b", 2000)], Some("r1")),
            (true, Some("s1".into()))
        );
        let (got, ended) = ib.take("r1", 2500).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            ended,
            Ended {
                session_id: Some("s1".into()),
                outcome: "delivered",
                ms: 1500,
                n: 2
            }
        );
        assert!(ib.requests.is_empty());
        assert!(ib.waits().is_empty());
        // Kept, but --latest skips them.
        assert_eq!(ib.photos.len(), 2);
        assert!(ib.latest(5).is_empty());
        assert_eq!(ib.delivered_ids(), "a\nb\n");
    }

    #[test]
    fn unaddressed_or_stale_photos_stay_in_the_inbox() {
        let mut ib = Inbox::default();
        assert_eq!(ib.add(vec![photo("a", 1)], None), (false, None));
        assert_eq!(ib.add(vec![photo("b", 2)], Some("gone")), (false, None));
        assert_eq!(ib.latest(5).len(), 2);
    }

    #[test]
    fn latest_skips_delivered_photos() {
        let mut ib = Inbox::default();
        ib.add(vec![photo("a", 1)], None);
        ib.poll_start("r1", None, None, None, 2);
        ib.add(vec![photo("b", 3), photo("c", 3)], Some("r1"));
        ib.take("r1", 4).unwrap();
        ib.add(vec![photo("d", 5)], None);
        assert_eq!(ib.latest(1), vec![photo("d", 5)]);
        assert_eq!(ib.latest(5), vec![photo("a", 1), photo("d", 5)]);
    }

    #[test]
    fn lost_photos_stay_for_latest() {
        let mut ib = Inbox::default();
        ib.poll_start("r1", None, None, None, 0);
        ib.add(vec![photo("a", 1)], Some("r1"));
        // cc-photo was killed before it took them.
        ib.poll_end("r1", 1);
        let (ended, _) = ib.expire(1 + IDLE_MS);
        assert_eq!(ended[0].outcome, "lost");
        assert_eq!(ib.latest(5), vec![photo("a", 1)]);
    }

    #[test]
    fn delivered_marks_survive_a_restart() {
        let mut ib = Inbox::default();
        ib.add(vec![photo("a", 1), photo("b", 2)], None);
        let list = "b\ngone\n";
        ib.mark_delivered(&list.lines().collect());
        assert_eq!(ib.latest(5), vec![photo("a", 1)]);
        assert_eq!(ib.delivered_ids(), "b\n");
    }

    #[test]
    fn request_ends_only_after_polls_stop() {
        let mut ib = Inbox::default();
        ib.poll_start("r1", None, None, None, 0);
        // Still polling: never expires.
        assert!(ib.expire(60_000).0.is_empty());
        ib.poll_end("r1", 60_000);
        // The next poll comes straight away.
        ib.poll_start("r1", None, None, None, 60_100);
        ib.poll_end("r1", 85_000);
        assert!(ib.expire(85_000 + IDLE_MS - 1).0.is_empty());
        let ended = ib.expire(85_000 + IDLE_MS).0;
        assert_eq!(ended.len(), 1);
        assert_eq!((ended[0].outcome, ended[0].ms), ("abandoned", 85_000));
        assert!(ib.requests.is_empty());
    }

    #[test]
    fn ended_requests_say_how() {
        let mut ib = Inbox::default();
        // Waited out its 15 minutes: the last poll ended near the deadline.
        ib.poll_start("t", None, None, Some(900_000), 0);
        ib.poll_end("t", 880_000);
        // Killed after a minute.
        ib.poll_start("k", None, None, Some(900_000), 0);
        ib.poll_end("k", 60_000);
        // Photos sent, but it stopped before taking them.
        ib.poll_start("l", None, None, Some(900_000), 0);
        ib.add(vec![photo("x", 70_000)], Some("l"));
        ib.poll_end("l", 70_000);
        let ended = ib.expire(900_000 + IDLE_MS).0;
        let how: Vec<_> = ended.iter().map(|e| (e.outcome, e.n)).collect();
        assert_eq!(how, vec![("timeout", 0), ("abandoned", 0), ("lost", 1)]);
    }

    #[test]
    fn old_photos_are_dropped() {
        let mut ib = Inbox {
            photos: vec![photo("old", 0), photo("new", KEEP_MS)],
            ..Default::default()
        };
        let (_, old) = ib.expire(KEEP_MS + 1);
        assert_eq!(old, vec![photo("old", 0)]);
        assert_eq!(ib.photos, vec![photo("new", KEEP_MS)]);
    }

    #[test]
    fn oldest_request_per_session_shows() {
        let mut ib = Inbox::default();
        ib.poll_start("r1", Some("s".into()), Some("first".into()), None, 1);
        ib.poll_start("r2", Some("s".into()), Some("second".into()), None, 2);
        assert_eq!(ib.waits()["s"].what.as_deref(), Some("first"));
    }

    #[test]
    fn checks_files_and_ids() {
        assert_eq!(image_ext(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(image_ext(b"\x89PNG\r\n\x1a\n...."), Some("png"));
        assert_eq!(image_ext(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(image_ext(b"<html>"), None);
        assert!(valid_id("p1765400000000-3"));
        assert!(!valid_id("../config"));
        assert!(!valid_id(""));
        assert_eq!(
            parse_file("p12-1.png", 5),
            Some(Photo {
                id: "p12-1".into(),
                at: 5,
                ext: "png".into(),
                caption: None,
                note: None,
                delivered: false,
            })
        );
        assert_eq!(parse_file("notes.txt", 5), None);
        assert_eq!(parse_file("p12-1.json", 5), None);
        assert_eq!(parse_file("..\\x.jpg", 5), None);
    }

    #[test]
    fn user_text_is_cleaned() {
        assert_eq!(clean_text("  \n ", 10), None);
        assert_eq!(
            clean_text(" the old router ", 50).as_deref(),
            Some("the old router")
        );
        assert_eq!(
            clean_text("a\r\nb\rc\n\n\n\n\nd\x07\x1b[31m", 50).as_deref(),
            Some("a\nb\nc\n\nd[31m")
        );
        assert_eq!(clean_text("abcdef  gh", 7).as_deref(), Some("abcdef"));
        assert_eq!(clean_text("ééé", 2).as_deref(), Some("éé"));
    }

    #[test]
    fn captions_and_notes_round_trip_beside_the_photo() {
        let mut p = photo("p1-1", 1);
        assert_eq!(p.meta_json(), None);
        p.caption = Some("the old router".into());
        p.note = Some("compare the lights".into());
        let json = p.meta_json().unwrap();
        let mut back = photo("p1-1", 1);
        back.read_meta(&json);
        assert_eq!(back, p);
        assert_eq!(back.meta_name(), "p1-1.json");
        // Only what's there is sent to cc-photo.
        let only_note = Photo {
            caption: None,
            ..p.clone()
        };
        let v = serde_json::to_value(&only_note).unwrap();
        assert_eq!(v.get("caption"), None);
        assert_eq!(v["note"], "compare the lights");
        // A broken file leaves the photo without text.
        let mut bad = photo("x", 1);
        bad.read_meta("{not json");
        assert_eq!(bad, photo("x", 1));
    }

    #[test]
    fn latest_keeps_captions() {
        let mut ib = Inbox::default();
        let mut a = photo("a", 1);
        a.caption = Some("front".into());
        ib.add(vec![a.clone()], None);
        assert_eq!(ib.latest(1)[0].caption.as_deref(), Some("front"));
    }
}
