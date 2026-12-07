//! Local HTTP server: the API used by the page and the page's static files.
//!
//! Responses carry no human-language text: errors are
//! `{"detail": {"code": ..., "params": {...}}}` and progress steps are codes.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::{to_bytes, Body};
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use tower::ServiceExt;
use tower_http::services::{ServeDir, ServeFile};

use crate::analysis;
use crate::build::{self, Built, MAX_MINUTES};
use crate::codes::*;
use crate::edits::{Change, EditState};
use crate::fingering::TUNINGS;
use crate::install::{Needs, Request as SetupRequest, Setup, Torch};
use crate::jobs::{self, now, source_file, write_atomic, Entry, Job, Status, Store};
use crate::note::is_youtube_url;
use crate::options::{Options, METERS};
use crate::update::{Update, VERSION};
use crate::worker::{Capabilities, Outcome, Worker};

const MAX_UPLOAD: u64 = 2 * 1024 * 1024 * 1024;
const MIN_FREE_DISK: u64 = 500 * 1024 * 1024;
const MAX_FORM: usize = 1024 * 1024;
const MAX_IMPORT: usize = 25 * 1024 * 1024;
/// Tablature formats stored as they are and rendered by the page.
const IMPORT_FORMATS: [&str; 11] = [
    "gp", "gp3", "gp4", "gp5", "gpx", "gp7", "xml", "musicxml", "mxl", "tex", "alphatex",
];

pub struct App {
    pub store: Store,
    pub worker: Worker,
    web: PathBuf,
    log: PathBuf,
    /// One analysis at a time.
    analysis_turn: tokio::sync::Mutex<()>,
    build_turn: Mutex<()>,
    /// What the engine can do, with the count of finished setups it was asked at.
    capabilities: Mutex<Option<(u64, Capabilities)>>,
    pub setup: Arc<Setup>,
    pub update: Update,
}

type Shared = Arc<App>;

struct ApiError {
    status: StatusCode,
    message: Message,
}

impl ApiError {
    fn new(status: u16, code: &str) -> Self {
        ApiError::with(status, Message::new(code))
    }

    fn with(status: u16, message: Message) -> Self {
        ApiError {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            message,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        json_response(self.status, json!({ "detail": self.message }).to_string())
    }
}

type Api = Result<Response, ApiError>;

fn json_response(status: StatusCode, body: String) -> Response {
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response
}

fn ok(body: Value) -> Api {
    Ok(json_response(StatusCode::OK, body.to_string()))
}

impl App {
    pub fn new(root: &FsPath, jobs_dir: PathBuf, web: PathBuf) -> Shared {
        let store = Store::new(jobs_dir);
        let log = store.dir.join("guitab.log");
        Arc::new(App {
            setup: Setup::new(root, &web, &store.dir, None),
            update: Update::new(root),
            worker: Worker::new(root, log.clone()),
            store,
            web,
            log,
            analysis_turn: tokio::sync::Mutex::new(()),
            build_turn: Mutex::new(()),
            capabilities: Mutex::new(None),
        })
    }

    pub fn log(&self, text: &str) {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&self.log) {
            let _ = writeln!(file, "{} {text}", timestamp(now() as i64));
        }
    }

    fn server_error(&self, context: &str, error: impl std::fmt::Display) -> ApiError {
        self.log(&format!("ERROR {context}: {error}"));
        ApiError::new(500, SERVER_ERROR)
    }

    /// Engine capabilities, asked once (asked again while the engine cannot start, and
    /// after each setup).
    async fn capabilities(&self) -> Option<Capabilities> {
        let setups = self.setup.finished.load(std::sync::atomic::Ordering::SeqCst);
        let known = *self.capabilities.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, capabilities)) = known.filter(|(at, _)| *at == setups) {
            return Some(capabilities);
        }
        let found = self.worker.info().await;
        if let Some(found) = found {
            *self.capabilities.lock().unwrap_or_else(|e| e.into_inner()) = Some((setups, found));
        }
        found
    }

    fn job_dir(&self, id: &str) -> Result<PathBuf, ApiError> {
        self.store.job_dir(id).ok_or_else(|| ApiError::new(404, JOB_NOT_FOUND))
    }

    /// History entry of a transcription; an imported tablature has no analysis to work on.
    fn transcription(&self, dir: &FsPath) -> Result<Value, ApiError> {
        let meta = self.store.meta(dir).ok_or_else(|| ApiError::new(404, JOB_GONE))?;
        match is_import(&meta) {
            true => Err(ApiError::new(409, IMPORTED_TAB)),
            false => Ok(meta),
        }
    }

    /// Runs a build off the async threads, one at a time.
    async fn blocking<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&App) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let app = self.clone();
        let task = tokio::task::spawn_blocking(move || {
            let _turn = app.build_turn.lock().unwrap_or_else(|e| e.into_inner());
            work(&app)
        });
        match task.await {
            Ok(outcome) => outcome,
            Err(error) => Err(self.server_error("build task", error)),
        }
    }

    /// Writes the files of a build and its history entry; returns `result.json`.
    fn store_built(&self, id: &str, dir: &FsPath, built: &Built, entry: &Entry) -> Result<String, ApiError> {
        built
            .write(dir)
            .and_then(|_| self.store.save_done(id, dir, &built.result, entry))
            .map_err(|e| self.server_error("writing the tablature", e))
    }

    /// The body returned for a finished job.
    fn public(&self, id: &str, dir: &FsPath, result: &str) -> Response {
        let params = self
            .store
            .meta(dir)
            .map(|m| jobs::params_of(&m))
            .unwrap_or_else(|| json!({}));
        let body = format!(
            r#"{{"status":"done","id":"{id}","result":{result},"params":{params},"audio":{},"can_reanalyze":{}}}"#,
            dir.join("ecoute.mp3").exists(),
            source_file(dir).is_some(),
        );
        json_response(StatusCode::OK, body)
    }
}

fn is_import(meta: &Value) -> bool {
    meta["kind"] == "import"
}

/// `Content-Disposition` of a download named after the job.
fn attachment(title: &str, extension: &str) -> Option<HeaderValue> {
    let cleaned: String = title
        .chars()
        .map(|c| {
            if r#"\/:*?"<>|"#.contains(c) || (c as u32) < 0x20 {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = match cleaned.trim_matches([' ', '.']) {
        "" => "tab",
        name => name,
    };
    let mut encoded = String::new();
    for byte in format!("{name}{extension}").bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    HeaderValue::from_str(&format!("attachment; filename*=utf-8''{encoded}")).ok()
}

fn title_of(meta: &Value) -> &str {
    meta["title"].as_str().unwrap_or("")
}

/// UTC date and time of a Unix timestamp.
fn timestamp(seconds: i64) -> String {
    let (days, rest) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + (month <= 2) as i64;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(windows)]
fn free_disk(dir: &FsPath) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` is a NUL-terminated path and `available` a valid output location.
    let done = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (done != 0).then_some(available)
}

#[cfg(unix)]
fn free_disk(dir: &FsPath) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` is a valid C string and `stat` a valid output location.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stat) == 0).then(|| stat.f_bavail as u64 * stat.f_frsize as u64)
    }
}

#[cfg(not(any(windows, unix)))]
fn free_disk(_dir: &FsPath) -> Option<u64> {
    None
}

// ------------------------------------------------------------------ forms

fn url_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() && hex(bytes[i + 1]).is_some() && hex(bytes[i + 2]).is_some() => {
                out.push((hex(bytes[i + 1]).unwrap_or(0) * 16 + hex(bytes[i + 2]).unwrap_or(0)) as u8);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn url_pairs(text: &str) -> HashMap<String, String> {
    text.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (url_decode(key), url_decode(value))
        })
        .collect()
}

fn is_multipart(request: &Request) -> bool {
    request
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("multipart/form-data"))
}

/// Text fields of a form, multipart or URL-encoded.
async fn read_form(request: Request) -> Result<HashMap<String, String>, ApiError> {
    let bad = || ApiError::new(400, BAD_REQUEST);
    if is_multipart(&request) {
        let mut multipart = Multipart::from_request(request, &()).await.map_err(|_| bad())?;
        let mut fields = HashMap::new();
        while let Some(field) = multipart.next_field().await.map_err(|_| bad())? {
            let Some(name) = field.name().map(str::to_string) else {
                continue;
            };
            if field.file_name().is_none() {
                fields.insert(name, field.text().await.map_err(|_| bad())?);
            }
        }
        return Ok(fields);
    }
    let body = to_bytes(request.into_body(), MAX_FORM).await.map_err(|_| bad())?;
    Ok(url_pairs(&String::from_utf8_lossy(&body)))
}

fn options_of(fields: &HashMap<String, String>) -> Options {
    Options::from_pairs(fields.iter())
}

/// Analysis parameters: sensitivity and excerpt bounds ("90", "1:30" or "1:02:03";
/// empty = no bound).
fn analysis_params(fields: &HashMap<String, String>) -> Result<Value, ApiError> {
    let seconds = |key: &str| -> Result<Option<f64>, ApiError> {
        let text = fields.get(key).map(|t| t.trim().replace(',', ".")).unwrap_or_default();
        if text.is_empty() {
            return Ok(None);
        }
        let bad = || ApiError::new(400, BAD_TIME);
        let parts: Vec<f64> = text
            .split(':')
            .map(|p| p.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|_| bad())?;
        if parts.len() > 3 || parts.iter().any(|p| !p.is_finite() || *p < 0.0) {
            return Err(bad());
        }
        let value = parts.iter().fold(0.0, |total, p| total * 60.0 + p);
        Ok((value != 0.0).then_some(value))
    };
    let (start, end) = (seconds("start")?, seconds("end")?);
    if let (Some(a), Some(b)) = (start, end) {
        if b <= a {
            return Err(ApiError::new(400, EMPTY_EXCERPT));
        }
    }
    let sensitivity = fields
        .get("sensitivity")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite());
    Ok(json!({ "sensitivity": sensitivity.unwrap_or(0.5).clamp(0.0, 1.0), "start": start, "end": end }))
}

// ------------------------------------------------------------------ background work

enum Stop {
    Cancelled,
    Failed(Message),
}

impl From<Outcome> for Result<Value, Stop> {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Done(event) => Ok(event),
            Outcome::Failed(message) => Err(Stop::Failed(message)),
            Outcome::Cancelled => Err(Stop::Cancelled),
        }
    }
}

/// Download (when there is no source file yet), analysis, then build.
/// What a transcription is asked to do.
struct Task {
    id: String,
    dir: PathBuf,
    /// Where to download from when the folder holds no source file yet.
    url: String,
    title: String,
    opts: Options,
    params: Value,
}

async fn transcribe_job(app: &Shared, job: &Job, task: Task) -> Result<(), Stop> {
    let Task {
        id,
        dir,
        url,
        mut title,
        opts,
        params,
    } = task;
    let dir = dir.as_path();
    if job.is_cancelled() {
        return Err(Stop::Cancelled);
    }
    job.progress().status = Status::Running;
    let mut src = source_file(dir);
    if src.is_none() {
        job.step(STEP_DOWNLOAD, 0.01);
        let args: Vec<OsString> = vec![
            "download".into(),
            "--url".into(),
            url.into(),
            "--out".into(),
            dir.into(),
        ];
        let done: Result<Value, Stop> = app
            .worker
            .run(&args, |step, f| job.step(step, f), job.cancelled())
            .await
            .into();
        let done = done?;
        if let Some(found) = done.get("title").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            title = found.to_string();
        }
        src = done
            .get("file")
            .and_then(Value::as_str)
            .map(|f| dir.join(f))
            .filter(|p| p.is_file())
            .or_else(|| source_file(dir));
    }
    let Some(src) = src else {
        return Err(Stop::Failed(Message::with(INTERNAL, json!({ "exit": Value::Null }))));
    };
    let mut args: Vec<OsString> = vec!["analyze".into(), "--src".into(), src.into(), "--out".into(), dir.into()];
    args.extend([
        "--sensitivity".into(),
        params["sensitivity"].as_f64().unwrap_or(0.5).to_string().into(),
    ]);
    for key in ["start", "end"] {
        if let Some(value) = params[key].as_f64() {
            args.extend([format!("--{key}").into(), value.to_string().into()]);
        }
    }
    let done: Result<Value, Stop> = app
        .worker
        .run(&args, |step, f| job.step(step, f), job.cancelled())
        .await
        .into();
    done?;
    if job.is_cancelled() {
        return Err(Stop::Cancelled);
    }
    job.step(STEP_WRITING, 0.96);
    let (dir, origin) = (dir.to_path_buf(), job.origin);
    let stored = app
        .blocking(move |app| {
            let analysis = analysis::load(&dir).ok_or_else(|| ApiError::new(500, INTERNAL))?;
            let built = build::build(&analysis, &opts, &title, None, None).map_err(|m| ApiError::with(422, m))?;
            // a new analysis of an existing job keeps its creation date
            let entry = match app.store.meta(&dir) {
                Some(meta) => Entry {
                    params,
                    ..Entry::of(&meta, true, analysis.duration)
                },
                None => Entry::new(params, origin, analysis.duration),
            };
            app.store_built(&id, &dir, &built, &entry)
        })
        .await;
    match stored {
        Ok(_) => Ok(()),
        Err(error) if error.status == StatusCode::UNPROCESSABLE_ENTITY => Err(Stop::Failed(error.message)),
        Err(_) => Err(Stop::Failed(Message::with(INTERNAL, json!({ "exit": Value::Null })))),
    }
}

fn launch(app: &Shared, task: Task, origin: &'static str) {
    let job = app.store.enqueue(&task.id, origin);
    let (id, dir) = (task.id.clone(), task.dir.clone());
    let app = app.clone();
    tokio::spawn(async move {
        let outcome = tokio::select! {
            _ = job.cancelled() => Err(Stop::Cancelled),
            outcome = async {
                let _turn = app.analysis_turn.lock().await;
                transcribe_job(&app, &job, task).await
            } => outcome,
        };
        {
            let mut progress = job.progress();
            match outcome {
                Ok(()) => {
                    progress.status = Status::Done;
                    progress.step = STEP_DONE.to_string();
                    progress.fraction = 1.0;
                }
                Err(Stop::Cancelled) => progress.status = Status::Cancelled,
                Err(Stop::Failed(message)) => {
                    app.log(&format!("ERROR transcription {id} failed: {}", message.to_value()));
                    progress.status = Status::Error;
                    progress.error = Some(message);
                }
            }
            if progress.status != Status::Done && !dir.join("meta.json").exists() {
                let _ = std::fs::remove_dir_all(&dir); // nothing worth keeping
            }
        }
    });
}

// ------------------------------------------------------------------ API

async fn info(State(app): State<Shared>) -> Api {
    let capabilities = app.capabilities().await;
    let caps = capabilities.unwrap_or_default();
    let needs = app.needs().await;
    let mut tunings: Vec<Value> = TUNINGS
        .iter()
        .map(|(id, strings)| json!({ "id": id, "strings": strings }))
        .collect();
    tunings.push(json!({ "id": "auto" }));
    ok(json!({
        "app": "guitab",
        "version": VERSION,
        "engine": capabilities.is_some(),
        "setup_needed": needs.setup() || capabilities.is_none(),
        "ffmpeg": caps.ffmpeg,
        "separation": caps.separation,
        "beats": caps.beats,
        "tracks": caps.tracks,
        "solo": caps.solo,
        "youtube": caps.youtube,
        "max_minutes": MAX_MINUTES,
        "max_upload_bytes": MAX_UPLOAD,
        "max_import_bytes": MAX_IMPORT,
        "import_formats": IMPORT_FORMATS,
        "tunings": tunings,
        "meters": METERS.iter().map(|m| m.0).collect::<Vec<_>>(),
        "defaults": Options::default(),
    }))
}

// ------------------------------------------------------------------ application update

/// Latest published version; `?fresh` asks GitHub again.
async fn update_status(State(app): State<Shared>, request: Request) -> Api {
    let fresh = request.uri().query().is_some_and(|query| query.contains("fresh"));
    let checker = app.clone();
    let status = tokio::task::spawn_blocking(move || checker.update.status(fresh))
        .await
        .map_err(|e| app.server_error("update check", e))?;
    ok(status)
}

/// Replacing or restarting the program would cut an analysis or a setup short.
fn update_allowed(app: &App) -> Result<(), ApiError> {
    let working = app.setup.is_running()
        || app.worker.active.load(std::sync::atomic::Ordering::SeqCst) > 0
        || app.store.any_busy();
    match working {
        true => Err(ApiError::new(409, UPDATE_BUSY)),
        false => Ok(()),
    }
}

async fn update_install(State(app): State<Shared>) -> Api {
    update_allowed(&app)?;
    let installer = app.clone();
    let outcome = tokio::task::spawn_blocking(move || installer.update.install())
        .await
        .map_err(|e| app.server_error("update", e))?;
    match outcome {
        Ok(version) => {
            app.log(&format!("INFO version {version} installed over {VERSION}"));
            ok(json!({ "installed": version }))
        }
        Err(code) => {
            app.log(&format!("WARNING update failed: {code}"));
            let status = match code {
                NETWORK => 502,
                UPDATE_BUSY | UPDATE_MANUAL => 409,
                _ => 500,
            };
            Err(ApiError::new(status, code))
        }
    }
}

/// Starts the version just installed on this server's port, then ends this process.
async fn update_restart(State(app): State<Shared>, request: Request) -> Api {
    update_allowed(&app)?;
    let port = request
        .headers()
        .get("host")
        .and_then(|host| host.to_str().ok())
        .and_then(|host| host.rsplit_once(':'))
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .ok_or_else(|| ApiError::new(400, BAD_REQUEST))?;
    app.update.restart(port).map_err(|code| ApiError::new(500, code))?;
    app.log("INFO restarting after an update");
    let closing = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await; // lets the answer leave
        closing.stop_work().await;
        std::process::exit(0);
    });
    ok(json!({ "restarting": true }))
}

async fn transcribe(State(app): State<Shared>, request: Request) -> Api {
    if !is_multipart(&request) {
        return Err(ApiError::new(400, NO_INPUT));
    }
    if app.setup.is_running() {
        return Err(ApiError::new(409, SETUP_RUNNING));
    }
    match app.capabilities().await {
        None => return Err(ApiError::new(503, ENGINE_MISSING)),
        Some(caps) if !caps.ffmpeg => return Err(ApiError::new(503, FFMPEG_MISSING)),
        Some(_) => {}
    }
    if free_disk(&app.store.dir).is_some_and(|free| free < MIN_FREE_DISK) {
        return Err(ApiError::with(
            507,
            Message::with(DISK_FULL, json!({ "min_mb": MIN_FREE_DISK / 1024 / 1024 })),
        ));
    }
    let id = app.store.new_id();
    let dir = app.store.dir.join(&id);
    let outcome = receive(&app, request, &id, &dir).await;
    if outcome.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    outcome
}

/// Reads the upload form (the file goes straight to disk) and queues the job.
async fn receive(app: &Shared, request: Request, id: &str, dir: &FsPath) -> Api {
    let bad = || ApiError::new(400, BAD_REQUEST);
    let mut multipart = Multipart::from_request(request, &()).await.map_err(|_| bad())?;
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut title: Option<String> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| bad())? {
        let Some(name) = field.name().map(str::to_string) else {
            continue;
        };
        let Some(file_name) = field.file_name().map(str::to_string) else {
            fields.insert(name, field.text().await.map_err(|_| bad())?);
            continue;
        };
        if name != "file" || title.is_some() {
            continue;
        }
        let base = file_name
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or("audio");
        let (stem, suffix) = match base.rfind('.') {
            Some(dot) if dot > 0 => (&base[..dot], &base[dot..]),
            _ => (base, ""),
        };
        let suffix: String = suffix
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.')
            .take(10)
            .collect();
        // Only real media containers reach ffmpeg: playlist formats could make it read other
        // local files or fetch URLs.
        if !MEDIA_EXTENSIONS.contains(&suffix.trim_start_matches('.').to_ascii_lowercase().as_str()) {
            return Err(ApiError::new(415, "unreadable"));
        }
        std::fs::create_dir_all(dir).map_err(|e| app.server_error("creating the job folder", e))?;
        let mut file = std::fs::File::create(dir.join(format!("source{suffix}")))
            .map_err(|e| app.server_error("creating the source file", e))?;
        let mut size = 0u64;
        while let Some(chunk) = field.chunk().await.map_err(|_| bad())? {
            size += chunk.len() as u64;
            if size > MAX_UPLOAD {
                return Err(ApiError::with(
                    413,
                    Message::with(FILE_TOO_LARGE, json!({ "max_gb": 2 })),
                ));
            }
            file.write_all(&chunk)
                .map_err(|e| app.server_error("writing the source file", e))?;
        }
        if size == 0 {
            return Err(ApiError::new(400, EMPTY_FILE));
        }
        title = Some(stem.chars().take(120).collect());
    }
    let opts = options_of(&fields);
    let params = analysis_params(&fields)?;
    let url = fields.get("url").map(|u| u.trim().to_string()).unwrap_or_default();
    let origin = if title.is_some() { "file" } else { "youtube" };
    if title.is_none() {
        if url.is_empty() {
            return Err(ApiError::new(400, NO_INPUT));
        }
        if !is_youtube_url(&url) {
            return Err(ApiError::new(400, BAD_YOUTUBE_URL));
        }
        std::fs::create_dir_all(dir).map_err(|e| app.server_error("creating the job folder", e))?;
    }
    let task = Task {
        id: id.to_string(),
        dir: dir.to_path_buf(),
        url,
        title: title.unwrap_or_default(),
        opts,
        params,
    };
    launch(app, task, origin);
    ok(json!({ "id": id }))
}

async fn history(State(app): State<Shared>) -> Api {
    ok(json!({ "jobs": app.store.history() }))
}

#[derive(Deserialize)]
struct Head {
    schema: Option<u32>,
}

/// An analysis made before note salience existed gets it measured from the listening
/// copy of the recording; no model runs again. Without it, or if the engine fails, the
/// tablature is simply built as before.
async fn measure_salience(app: &Shared, dir: &FsPath) {
    let recording = dir.join("ecoute.mp3");
    let wanted = analysis::load(dir).is_some_and(|a| !a.salience && a.tracks.0.iter().any(|(_, t)| t.is_some()));
    if !wanted || !recording.exists() {
        return;
    }
    let args: Vec<OsString> = vec![
        "salience".into(),
        "--analysis".into(),
        dir.join(analysis::FILE).into(),
        "--recording".into(),
        recording.into(),
    ];
    let run = app.worker.run(&args, |_, _| {}, std::future::pending());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(180), run).await;
}

/// `result.json` of a job. A result written by an older version is rebuilt from the
/// analysis (keeping manual edits) instead of being served stale.
async fn current_result(app: &Shared, id: &str, dir: &FsPath) -> Result<String, ApiError> {
    let gone = || ApiError::new(404, JOB_GONE);
    let text = std::fs::read_to_string(dir.join("result.json")).map_err(|_| gone())?;
    let head: Head = serde_json::from_str(&text).map_err(|_| gone())?;
    if head.schema == Some(build::SCHEMA) {
        return Ok(text);
    }
    measure_salience(app, dir).await;
    let (id, dir) = (id.to_string(), dir.to_path_buf());
    app.blocking(move |app| {
        let analysis = analysis::load(&dir).ok_or_else(gone)?;
        let meta = app.store.meta(&dir).ok_or_else(gone)?;
        let opts = Options::from_value(&meta["options"]);
        let title = meta["title"].as_str().unwrap_or("");
        // notes kept as they were only when they were edited by hand; an untouched
        // tablature is written again, with whatever the new version does better
        let edited = EditState::load(&dir)
            .filter(|state| state.edits > 0)
            .and_then(|state| build::build(&analysis, &opts, title, Some(state), None).ok());
        let built = match edited {
            Some(built) => built,
            None => build::build(&analysis, &opts, title, None, None).map_err(|_| gone())?,
        };
        app.store_built(&id, &dir, &built, &Entry::of(&meta, false, analysis.duration))
    })
    .await
}

async fn status(State(app): State<Shared>, Path(id): Path<String>) -> Api {
    let dir = app.job_dir(&id)?;
    if let Some(job) = app.store.get(&id) {
        let (state, step, fraction, queued, error) = {
            let p = job.progress();
            (p.status, p.step.clone(), p.fraction, p.queued, p.error.clone())
        };
        if state.busy() {
            let ahead = app.store.ahead(queued);
            return ok(json!({ "status": state.as_str(), "step": step, "progress": fraction, "ahead": ahead }));
        }
        if state != Status::Done {
            // reported once; an older result, if any, stays readable
            app.store.forget(&id);
            return ok(json!({ "status": state.as_str(), "error": error }));
        }
    }
    if let Some(meta) = app.store.meta(&dir).filter(is_import) {
        let format = meta["format"].as_str().unwrap_or("");
        return ok(json!({
            "status": "done", "id": id, "kind": "import", "title": meta["title"], "created": meta["created"],
            "format": format, "file": format!("/api/jobs/{id}/file/imported"), "summary": meta["summary"],
            "audio": false, "can_reanalyze": false,
        }));
    }
    let result = current_result(&app, &id, &dir).await?;
    app.store.forget(&id);
    Ok(app.public(&id, &dir, &result))
}

/// Rebuilds a job from its analysis, with new settings or a change to its edited notes.
async fn rebuild(app: &Shared, id: String, opts: Option<Options>, change: Option<Change>, edited: bool) -> Api {
    let dir = app.job_dir(&id)?;
    let (job_id, job_dir) = (id.clone(), dir.clone());
    let result = app
        .blocking(move |app| {
            let gone = || ApiError::new(404, JOB_GONE);
            let meta = app.transcription(&job_dir)?;
            let analysis = analysis::load(&job_dir).ok_or_else(gone)?;
            let state = match edited {
                true => Some(EditState::load(&job_dir).ok_or_else(|| ApiError::new(409, NO_EDIT_STATE))?),
                false => None,
            };
            let opts = opts.unwrap_or_else(|| Options::from_value(&meta["options"]));
            let title = meta["title"].as_str().unwrap_or("");
            let built =
                build::build(&analysis, &opts, title, state, change.as_ref()).map_err(|m| ApiError::with(422, m))?;
            app.store_built(&job_id, &job_dir, &built, &Entry::of(&meta, true, analysis.duration))
        })
        .await?;
    Ok(app.public(&id, &dir, &result))
}

/// Applies new settings to an already analysed transcription (fast).
async fn set_options(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Api {
    app.job_dir(&id)?;
    let opts = options_of(&read_form(request).await?);
    rebuild(&app, id, Some(opts), None, false).await
}

/// Frets played on a slot, from the low string to the high string.
async fn beat(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Api {
    let dir = app.job_dir(&id)?;
    let query = url_pairs(request.uri().query().unwrap_or(""));
    let slot: i32 = query
        .get("slot")
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| ApiError::new(422, BAD_REQUEST))?;
    if app.store.meta(&dir).is_some_and(|meta| is_import(&meta)) {
        return Err(ApiError::new(409, IMPORTED_TAB));
    }
    let state = EditState::load(&dir).ok_or_else(|| ApiError::new(409, NO_EDIT_STATE))?;
    ok(json!({ "slot": slot, "frets": state.beat(slot) }))
}

/// A loosely typed integer: number, or text holding one.
fn integer(value: &Value) -> Option<i32> {
    match value {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .and_then(|i| i32::try_from(i).ok()),
        Value::String(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(*b as i32),
        _ => None,
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Replaces the notes of a slot: `{slot, frets: [string 6 ... string 1], upper}`.
async fn edit(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Api {
    app.job_dir(&id)?;
    let bad = || ApiError::new(400, EDIT_UNREADABLE);
    let body = to_bytes(request.into_body(), MAX_FORM).await.map_err(|_| bad())?;
    let data: Value = serde_json::from_slice(&body).map_err(|_| bad())?;
    let slot = data.get("slot").and_then(integer).ok_or_else(bad)?;
    let frets = data
        .get("frets")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
        .iter()
        .map(|f| match f {
            Value::Null => Ok(None),
            Value::String(s) if s.is_empty() => Ok(None),
            other => integer(other).map(Some).ok_or_else(bad),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let upper = data.get("upper").is_none_or(truthy);
    rebuild(&app, id, None, Some(Change::Set { slot, frets, upper }), true).await
}

async fn undo(State(app): State<Shared>, Path(id): Path<String>) -> Api {
    rebuild(&app, id, None, Some(Change::Undo), true).await
}

async fn redo(State(app): State<Shared>, Path(id): Path<String>) -> Api {
    rebuild(&app, id, None, Some(Change::Redo), true).await
}

/// Runs the analysis of the same piece again (other sensitivity or other excerpt).
async fn reanalyze(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Api {
    let dir = app.job_dir(&id)?;
    if app.store.meta(&dir).is_some_and(|meta| is_import(&meta)) {
        return Err(ApiError::new(409, IMPORTED_TAB));
    }
    let meta = app
        .store
        .meta(&dir)
        .filter(|_| source_file(&dir).is_some())
        .ok_or_else(|| ApiError::new(404, SOURCE_GONE))?;
    if app.store.is_busy(&id) {
        return Err(ApiError::new(409, ALREADY_RUNNING));
    }
    let fields = read_form(request).await?;
    let params = analysis_params(&fields)?;
    if app.setup.is_running() {
        return Err(ApiError::new(409, SETUP_RUNNING));
    }
    if app.capabilities().await.is_none() {
        return Err(ApiError::new(503, ENGINE_MISSING));
    }
    let origin = if meta["origin"] == "youtube" { "youtube" } else { "file" };
    let title = meta["title"].as_str().unwrap_or("").to_string();
    let task = Task {
        id: id.clone(),
        dir,
        url: String::new(),
        title,
        opts: options_of(&fields),
        params,
    };
    launch(&app, task, origin);
    ok(json!({ "id": id }))
}

async fn cancel(State(app): State<Shared>, Path(id): Path<String>) -> Api {
    app.job_dir(&id)?;
    if let Some(job) = app.store.get(&id).filter(|job| job.progress().status.busy()) {
        job.cancel();
    }
    ok(json!({ "ok": true }))
}

async fn delete(State(app): State<Shared>, Path(id): Path<String>) -> Api {
    let dir = app.job_dir(&id)?;
    if app.store.is_busy(&id) {
        return Err(ApiError::new(409, JOB_BUSY));
    }
    app.store.forget(&id);
    let _ = std::fs::remove_dir_all(dir);
    ok(json!({ "ok": true }))
}

async fn download(State(app): State<Shared>, Path((id, kind)): Path<(String, String)>, request: Request) -> Api {
    let dir = app.job_dir(&id)?;
    let missing = || ApiError::new(404, FILE_NOT_FOUND);
    let meta = app.store.meta(&dir);
    let title = meta.as_ref().map(title_of).unwrap_or("");
    if kind == "bundle" {
        return bundle(&app, &dir, meta.as_ref().filter(|m| !is_import(m)).ok_or_else(missing)?);
    }
    let imported = meta
        .as_ref()
        .filter(|m| is_import(m))
        .and_then(|m| m["format"].as_str())
        .unwrap_or("");
    let (file, mime, extension) = match kind.as_str() {
        "midi" => ("tab.mid".to_string(), "audio/midi", Some(".mid".to_string())),
        "txt" => (
            "tab.txt".to_string(),
            "text/plain; charset=utf-8",
            Some(".txt".to_string()),
        ),
        "audio" => ("ecoute.mp3".to_string(), "audio/mpeg", None),
        "imported" if !imported.is_empty() => (
            format!("imported.{imported}"),
            "application/octet-stream",
            Some(format!(".{imported}")),
        ),
        _ => return Err(missing()),
    };
    let path = dir.join(file);
    if !path.is_file() {
        return Err(missing());
    }
    let served = ServeFile::new(&path).oneshot(request).await;
    let mut response = served
        .map_err(|e| app.server_error("serving a file", e))?
        .map(Body::new);
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    if let Some(value) = extension.and_then(|extension| attachment(title, &extension)) {
        response.headers_mut().insert(CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

// ------------------------------------------------------------------ setup

impl App {
    async fn needs(self: &Arc<Self>) -> Needs {
        let app = self.clone();
        let found = tokio::task::spawn_blocking(move || app.setup.needs()).await;
        found.unwrap_or(Needs {
            python: false,
            ffmpeg: false,
            engine: false,
            soundfonts: false,
        })
    }
}

/// State of the built-in setup and what is missing on this machine.
async fn setup_status(State(app): State<Shared>) -> Api {
    let needs = app.needs().await;
    let mut body = serde_json::to_value(app.setup.status()).map_err(|e| app.server_error("setup status", e))?;
    body["needs"] = json!(needs);
    ok(body)
}

/// Starts the setup in the background: `{"consent_winget": bool, "torch": "auto|cuda|cpu"}`.
async fn setup_start(State(app): State<Shared>, request: Request) -> Api {
    let body = to_bytes(request.into_body(), MAX_FORM)
        .await
        .map_err(|_| ApiError::new(400, BAD_REQUEST))?;
    let data: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let torch = data
        .get("torch")
        .and_then(Value::as_str)
        .map_or(Some(Torch::Auto), Torch::parse);
    let request = SetupRequest {
        consent_winget: data.get("consent_winget").is_some_and(truthy),
        torch: torch.ok_or_else(|| ApiError::new(400, BAD_REQUEST))?,
        skip_soundfonts: data.get("skip_soundfonts").is_some_and(truthy),
        dry_run: false,
        only: None,
    };
    // the environment cannot change under a running analysis
    if app.store.any_busy() {
        return Err(ApiError::new(409, JOB_BUSY));
    }
    if !app.setup.start() {
        return Err(ApiError::new(409, SETUP_RUNNING));
    }
    let setup = app.setup.clone();
    let log = app.clone();
    std::thread::spawn(move || {
        let status = setup.run(&request);
        log.log(&format!("INFO setup finished: {}", status.state));
    });
    ok(json!({ "ok": true }))
}

async fn setup_cancel(State(app): State<Shared>) -> Api {
    let setup = app.setup.clone();
    let _ = tokio::task::spawn_blocking(move || setup.cancel()).await;
    ok(json!({ "ok": true }))
}

// ------------------------------------------------------------------ library

/// A transcription as one portable file (no audio): its analysis, settings and edited
/// notes. Importing it elsewhere gives the same tablature, manual edits included.
#[derive(serde::Serialize, Deserialize)]
struct Bundle {
    guitab: u32,
    #[serde(default)]
    title: String,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    options: Value,
    analysis: Box<serde_json::value::RawValue>,
    #[serde(default)]
    notes: Option<Box<serde_json::value::RawValue>>,
}

fn bundle(app: &Shared, dir: &FsPath, meta: &Value) -> Api {
    let raw = |name: &str| -> Option<Box<serde_json::value::RawValue>> {
        serde_json::from_str(&std::fs::read_to_string(dir.join(name)).ok()?).ok()
    };
    let bundle = Bundle {
        guitab: 1,
        title: title_of(meta).to_string(),
        origin: meta["origin"].as_str().unwrap_or("file").to_string(),
        params: jobs::params_of(meta),
        options: meta["options"].clone(),
        analysis: raw(analysis::FILE).ok_or_else(|| ApiError::new(404, FILE_NOT_FOUND))?,
        notes: raw(crate::edits::FILE),
    };
    let body = serde_json::to_vec(&bundle).map_err(|e| app.server_error("writing a bundle", e))?;
    let mut response = Response::new(Body::from(body));
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    if let Some(value) = attachment(title_of(meta), ".guitab") {
        response.headers_mut().insert(CONTENT_DISPOSITION, value);
    }
    Ok(response)
}

/// What the page measured on an imported tablature: the valid subset is kept.
fn import_summary(text: Option<&String>) -> Value {
    let given: Value = text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    let mut summary = serde_json::Map::new();
    for key in ["bpm", "bars", "notes", "capo"] {
        if let Some(n) = given
            .get(key)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 0.0)
        {
            summary.insert(key.into(), if key == "bpm" { json!(n) } else { json!(n as u64) });
        }
    }
    for key in ["meter", "tuning"] {
        if let Some(text) = given
            .get(key)
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && t.len() <= 64)
        {
            summary.insert(key.into(), json!(text));
        }
    }
    Value::Object(summary)
}

fn valid_title(title: &str) -> Option<String> {
    let title = title.trim();
    (1..=200).contains(&title.chars().count()).then(|| title.to_string())
}

/// Adds a tablature file, or a Guitab bundle, to the library.
async fn import(State(app): State<Shared>, request: Request) -> Api {
    let bad = || ApiError::new(400, BAD_REQUEST);
    let too_big = || {
        ApiError::with(
            413,
            Message::with(IMPORT_TOO_BIG, json!({ "max_mb": MAX_IMPORT / 1024 / 1024 })),
        )
    };
    if !is_multipart(&request) {
        return Err(bad());
    }
    let mut multipart = Multipart::from_request(request, &()).await.map_err(|_| bad())?;
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut file: Option<(String, Vec<u8>)> = None;
    while let Some(mut field) = multipart.next_field().await.map_err(|_| too_big())? {
        let Some(name) = field.name().map(str::to_string) else {
            continue;
        };
        let Some(file_name) = field.file_name().map(str::to_string) else {
            fields.insert(name, field.text().await.map_err(|_| too_big())?);
            continue;
        };
        if name != "file" || file.is_some() {
            continue;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = field.chunk().await.map_err(|_| too_big())? {
            if bytes.len() + chunk.len() > MAX_IMPORT {
                return Err(too_big());
            }
            bytes.extend_from_slice(&chunk);
        }
        file = Some((file_name, bytes));
    }
    let (file_name, bytes) = file.ok_or_else(bad)?;
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or("");
    let (stem, extension) = match base.rfind('.') {
        Some(dot) if dot > 0 => (&base[..dot], base[dot + 1..].to_ascii_lowercase()),
        _ => (base, String::new()),
    };
    let given_title = fields.get("title").and_then(|t| valid_title(t));
    let id = app.store.new_id();
    let dir = app.store.dir.join(&id);

    if extension == "guitab" {
        let invalid = || ApiError::new(400, IMPORT_INVALID);
        let bundle: Bundle = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if bundle.guitab != 1 {
            return Err(invalid());
        }
        let job_id = id.clone();
        let stored = app
            .blocking(move |app| {
                let analysis: analysis::Analysis =
                    serde_json::from_str(bundle.analysis.get()).map_err(|_| invalid())?;
                let state: Option<EditState> = match &bundle.notes {
                    Some(notes) => Some(serde_json::from_str(notes.get()).map_err(|_| invalid())?),
                    None => None,
                };
                if !plausible_analysis(&analysis) || !state.as_ref().is_none_or(plausible_edits) {
                    return Err(invalid());
                }
                // notes travel with the file only to carry manual edits; untouched, the
                // tablature is written again by this version
                let state = state.filter(|state| state.edits > 0);
                let opts = Options::from_value(&bundle.options);
                let title = given_title
                    .or_else(|| valid_title(&bundle.title))
                    .unwrap_or_else(|| "tab".into());
                let built = build::build(&analysis, &opts, &title, state, None).map_err(|_| invalid())?;
                let origin = if bundle.origin == "youtube" { "youtube" } else { "file" };
                let params = if bundle.params.is_object() {
                    bundle.params
                } else {
                    json!({})
                };
                std::fs::create_dir_all(&dir)
                    .and_then(|_| std::fs::write(dir.join(analysis::FILE), bundle.analysis.get()))
                    .map_err(|e| app.server_error("storing an imported bundle", e))?;
                let entry = Entry::new(params, origin, analysis.duration);
                let stored = app.store_built(&job_id, &dir, &built, &entry);
                if stored.is_err() {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                stored
            })
            .await;
        stored?;
        return ok(json!({ "id": id }));
    }
    if !IMPORT_FORMATS.contains(&extension.as_str()) {
        return Err(ApiError::with(
            415,
            Message::with(IMPORT_UNSUPPORTED, json!({ "format": extension })),
        ));
    }
    if bytes.is_empty() {
        return Err(ApiError::new(400, EMPTY_FILE));
    }
    let title = given_title
        .or_else(|| valid_title(stem))
        .unwrap_or_else(|| "tab".into());
    let created = now();
    let meta = json!({
        "id": id, "title": title, "created": created, "modified": created, "origin": "import", "kind": "import", "format": extension,
        "params": {}, "options": Value::Null, "summary": import_summary(fields.get("summary")), "audio": false,
    });
    let written = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join(format!("imported.{extension}")), &bytes))
        .and_then(|_| write_atomic(&dir.join("meta.json"), meta.to_string().as_bytes()));
    if let Err(error) = written {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(app.server_error("storing an imported tablature", error));
    }
    ok(json!({ "id": id }))
}

/// Renames a job: `{"title": "..."}`. A transcription is rebuilt at once (manual edits
/// kept) so that its result and files carry the new title.
async fn rename(State(app): State<Shared>, Path(id): Path<String>, request: Request) -> Api {
    let dir = app.job_dir(&id)?;
    let bad = || ApiError::new(400, BAD_TITLE);
    let body = to_bytes(request.into_body(), MAX_FORM).await.map_err(|_| bad())?;
    let data: Value = serde_json::from_slice(&body).map_err(|_| bad())?;
    let title = data
        .get("title")
        .and_then(Value::as_str)
        .and_then(valid_title)
        .ok_or_else(bad)?;
    if app.store.is_busy(&id) {
        return Err(ApiError::new(409, JOB_BUSY));
    }
    let (job_id, new_title) = (id.clone(), title.clone());
    app.blocking(move |app| {
        let mut meta = jobs::read_json(&dir.join("meta.json"))
            .filter(Value::is_object)
            .ok_or_else(|| ApiError::new(404, JOB_GONE))?;
        meta["title"] = json!(new_title);
        meta["modified"] = json!(now());
        write_atomic(&dir.join("meta.json"), meta.to_string().as_bytes())
            .map_err(|e| app.server_error("renaming", e))?;
        let meta = jobs::normalize_meta(meta);
        if is_import(&meta) {
            return Ok(());
        }
        let Some(analysis) = analysis::load(&dir) else {
            return Ok(());
        };
        let opts = Options::from_value(&meta["options"]);
        let state = EditState::load(&dir);
        if let Ok(built) = build::build(&analysis, &opts, &new_title, state, None) {
            app.store_built(&job_id, &dir, &built, &Entry::of(&meta, false, analysis.duration))?;
        }
        Ok(())
    })
    .await?;
    ok(json!({ "ok": true, "id": id, "title": title }))
}

/// The page is local and changes with the application: always revalidate.
async fn revalidate(mut response: Response) -> Response {
    response
        .headers_mut()
        .entry(CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-cache"));
    response
}

/// A bundle comes from someone else's computer: before anything is built from it, its numbers
/// must describe a piece of music that could exist (bounded length, real pitches, real strings).
/// Out-of-range values would otherwise turn into huge grids and note lists.
const BUNDLE_MAX_SECONDS: f64 = 3600.0;
const BUNDLE_MAX_SLOT: i32 = 400_000;

fn plausible_note(note: &crate::note::Note) -> bool {
    note.start.is_finite()
        && note.end.is_finite()
        && (0.0..=BUNDLE_MAX_SECONDS).contains(&note.start)
        && (0.0..=BUNDLE_MAX_SECONDS).contains(&note.end)
        && (0..=127).contains(&note.pitch)
        && note.velocity.is_finite()
}

fn plausible_analysis(analysis: &analysis::Analysis) -> bool {
    let beats = &analysis.beats;
    analysis.duration.is_finite()
        && (0.0..=BUNDLE_MAX_SECONDS).contains(&analysis.duration)
        && beats.times.len() <= 40_000
        && beats
            .times
            .iter()
            .all(|t| t.is_finite() && (-60.0..=BUNDLE_MAX_SECONDS).contains(t))
        && beats.times.windows(2).all(|pair| pair[1] > pair[0])
        && beats.downbeats.len() <= beats.times.len()
        && beats
            .downbeats
            .iter()
            .all(|&i| i >= 0 && (i as usize) < beats.times.len().max(1))
        && (0..=64).contains(&beats.per_bar)
        && analysis
            .notes
            .values()
            .flatten()
            .all(|notes| notes.len() <= 200_000 && notes.iter().all(plausible_note))
        && analysis
            .tracks
            .0
            .iter()
            .filter_map(|(_, notes)| notes.as_ref())
            .all(|notes| notes.len() <= 200_000 && notes.iter().all(plausible_note))
        && analysis.percussion.len() <= 200_000
        && analysis.percussion.iter().all(plausible_note)
        && analysis.guitar_features.len() <= 200_000
        && analysis
            .guitar_features
            .iter()
            .all(|row| row.len() <= 8 && row.iter().all(|v| v.is_finite()))
}

fn plausible_edits(state: &EditState) -> bool {
    let tab = |notes: &Vec<crate::fingering::TabNote>| {
        notes.len() <= 200_000
            && notes.iter().all(|n| {
                (0..=BUNDLE_MAX_SLOT).contains(&n.slot)
                    && (1..=4096).contains(&n.duration)
                    && (0..=127).contains(&n.pitch)
                    && (1..=6).contains(&n.string)
                    && (0..=36).contains(&n.fret)
                    && (-1..=1).contains(&n.rolled)
                    && n.velocity.is_finite()
            })
    };
    tab(&state.notes)
        && state.undo.len() <= 200
        && state.redo.len() <= 200
        && state.undo.iter().all(tab)
        && state.redo.iter().all(tab)
}

/// Audio and video containers accepted for upload.
const MEDIA_EXTENSIONS: [&str; 24] = [
    "mp3", "wav", "flac", "m4a", "ogg", "oga", "opus", "aac", "wma", "aiff", "aif", "mp4", "m4v", "mkv", "mov", "webm",
    "avi", "wmv", "flv", "mpg", "mpeg", "3gp", "mka", "weba",
];

fn is_local_host(value: &str) -> bool {
    let host = value.rsplit_once(':').map_or(value, |(host, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            host
        } else {
            value
        }
    });
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// The API has no login: it trusts whoever can reach 127.0.0.1. A web page opened in the
/// user's browser can reach it too, so requests are only accepted when they are addressed to
/// the local host by name (blocks DNS rebinding) and, when the browser says where they come
/// from, when they come from this application's own pages (blocks cross-site requests).
async fn local_only(request: Request, next: axum::middleware::Next) -> Response {
    let allowed = {
        let headers = request.headers();
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let host_ok = header("host").is_some_and(is_local_host);
        let origin_ok = header("origin").is_none_or(|origin| {
            origin
                .split_once("://")
                .is_some_and(|(scheme, host)| scheme == "http" && is_local_host(host))
        });
        let site_ok = header("sec-fetch-site").is_none_or(|site| site != "cross-site");
        host_ok && origin_ok && site_ok
    };
    if allowed {
        next.run(request).await
    } else {
        ApiError::new(403, BAD_REQUEST).into_response()
    }
}

pub fn router(app: Shared) -> Router {
    let pages = ServeDir::new(&app.web);
    Router::new()
        .route("/api/info", get(info))
        .route("/api/setup", get(setup_status).post(setup_start))
        .route("/api/setup/cancel", post(setup_cancel))
        .route("/api/update", get(update_status))
        .route("/api/update/install", post(update_install))
        .route("/api/update/restart", post(update_restart))
        .route("/api/transcribe", post(transcribe).layer(DefaultBodyLimit::disable()))
        .route("/api/jobs", get(history))
        .route(
            "/api/import",
            post(import).layer(DefaultBodyLimit::max(MAX_IMPORT + MAX_FORM)),
        )
        .route("/api/jobs/{id}", get(status).delete(delete).patch(rename))
        .route("/api/jobs/{id}/options", post(set_options))
        .route("/api/jobs/{id}/beat", get(beat))
        .route("/api/jobs/{id}/edit", post(edit))
        .route("/api/jobs/{id}/undo", post(undo))
        .route("/api/jobs/{id}/redo", post(redo))
        .route("/api/jobs/{id}/reanalyze", post(reanalyze))
        .route("/api/jobs/{id}/cancel", post(cancel))
        .route("/api/jobs/{id}/file/{kind}", get(download))
        .fallback_service(pages)
        .layer(axum::middleware::map_response(revalidate))
        .layer(axum::middleware::from_fn(local_only))
        .with_state(app)
}

/// Serves until `shutdown` resolves, then stops running analyses.
pub async fn serve(
    app: Shared,
    listener: std::net::TcpListener,
    shutdown: impl std::future::Future<Output = ()>,
) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    app.store.clean();
    app.log("INFO server started");
    let warm = app.clone();
    tokio::spawn(async move {
        warm.capabilities().await;
    });
    let served = tokio::select! {
        served = axum::serve(listener, router(app.clone())) => served,
        _ = shutdown => Ok(()),
    };
    app.stop_work().await;
    served
}

impl App {
    /// Cancels every analysis and waits (briefly) for engine processes to be gone.
    pub async fn stop_work(&self) {
        self.store.cancel_all();
        for _ in 0..40 {
            if self.worker.active.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
}
