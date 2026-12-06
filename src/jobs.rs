//! Job store: the library of tablatures kept on disk (one folder per job, no limit) and
//! the transcriptions currently queued or running.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use tokio::sync::Notify;

use crate::build::BuildResult;
use crate::codes::{Message, STEP_QUEUED};
use crate::options::Options;

pub fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Queued,
    Running,
    Done,
    Error,
    Cancelled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Queued => "queued",
            Status::Running => "running",
            Status::Done => "done",
            Status::Error => "error",
            Status::Cancelled => "cancelled",
        }
    }

    pub fn busy(self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }
}

pub struct Progress {
    pub status: Status,
    pub step: String,
    pub fraction: f64,
    pub queued: f64,
    pub error: Option<Message>,
}

/// A queued or running transcription.
pub struct Job {
    pub origin: &'static str,
    progress: Mutex<Progress>,
    cancel: AtomicBool,
    wake: Notify,
}

impl Job {
    pub fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn step(&self, step: &str, fraction: f64) {
        let mut p = self.progress();
        p.step = step.to_string();
        p.fraction = (fraction * 100.0).round() / 100.0;
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.wake.notify_one();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Resolves once the job is cancelled.
    pub async fn cancelled(&self) {
        while !self.is_cancelled() {
            self.wake.notified().await;
        }
    }
}

pub struct Store {
    pub dir: PathBuf,
    running: Mutex<HashMap<String, Arc<Job>>>,
}

pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Writes through a temporary file so that a reader never sees half a document.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// The uploaded or downloaded source file of a job.
pub fn source_file(job_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(job_dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.file_stem().is_some_and(|s| s == "source")
            && p.extension().is_some_and(|x| x != "part" && x != "tmp")
            && p.is_file()
    })
}

const KEY_NAMES: [&str; 12] = [
    "Do", "Do♯", "Ré", "Mi♭", "Mi", "Fa", "Fa♯", "Sol", "La♭", "La", "Si♭", "Si",
];

const SUMMARY_KEYS: [&str; 12] = [
    "bpm",
    "meter",
    "notes",
    "bars",
    "capo",
    "key",
    "tuning",
    "source",
    "mode_used",
    "difficulty",
    "edits",
    "duration",
];

/// Brings a `meta.json` to the current shape whatever version wrote it: kind, neutral
/// origin, complete options, key as {tonic, major}, every summary field (null when unknown).
pub fn normalize_meta(mut meta: Value) -> Value {
    let import = meta.get("kind").and_then(Value::as_str) == Some("import");
    let origin = match meta.get("origin").and_then(Value::as_str) {
        _ if import => "import",
        Some("YouTube") | Some("youtube") => "youtube",
        _ => "file",
    };
    meta["kind"] = json!(if import { "import" } else { "transcription" });
    meta["origin"] = json!(origin);
    meta["options"] = match import {
        true => Value::Null,
        false => json!(Options::from_value(meta.get("options").unwrap_or(&Value::Null))),
    };
    if !meta.get("params").is_some_and(Value::is_object) {
        meta["params"] = json!({});
    }
    if !meta.get("summary").is_some_and(Value::is_object) {
        meta["summary"] = json!({});
    }
    if let Some(name) = meta.pointer("/summary/key").and_then(Value::as_str) {
        let key = name.rsplit_once(' ').and_then(|(tonic, mode)| {
            let tonic = KEY_NAMES.iter().position(|k| *k == tonic)?;
            Some(json!({ "tonic": tonic, "major": mode == "majeur" }))
        });
        meta["summary"]["key"] = key.unwrap_or(Value::Null);
    }
    for key in SUMMARY_KEYS {
        if meta["summary"].get(key).is_none() {
            meta["summary"][key] = Value::Null;
        }
    }
    meta["audio"] = json!(meta.get("audio").and_then(Value::as_bool).unwrap_or(false));
    if !meta.get("created").is_some_and(Value::is_number) {
        meta["created"] = json!(0.0);
    }
    if !meta.get("modified").is_some_and(Value::is_number) {
        meta["modified"] = meta["created"].clone();
    }
    meta
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        Store {
            dir,
            running: Mutex::new(HashMap::new()),
        }
    }

    fn running(&self) -> MutexGuard<'_, HashMap<String, Arc<Job>>> {
        self.running.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Folder of a job; None when the id is not a job id.
    pub fn job_dir(&self, id: &str) -> Option<PathBuf> {
        let valid = id.len() == 12 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        valid.then(|| self.dir.join(id))
    }

    pub fn new_id(&self) -> String {
        use std::hash::{BuildHasher, Hasher};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u64(now().to_bits());
            hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
            let id = format!("{:012x}", hasher.finish() & 0xffff_ffff_ffff);
            if !self.dir.join(&id).exists() {
                return id;
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<Arc<Job>> {
        self.running().get(id).cloned()
    }

    pub fn forget(&self, id: &str) {
        self.running().remove(id);
    }

    /// True while any transcription is queued or running.
    pub fn any_busy(&self) -> bool {
        let jobs: Vec<Arc<Job>> = self.running().values().cloned().collect();
        jobs.iter().any(|job| job.progress().status.busy())
    }

    pub fn is_busy(&self, id: &str) -> bool {
        self.get(id).is_some_and(|job| job.progress().status.busy())
    }

    /// Registers a queued job.
    pub fn enqueue(&self, id: &str, origin: &'static str) -> Arc<Job> {
        let job = Arc::new(Job {
            origin,
            progress: Mutex::new(Progress {
                status: Status::Queued,
                step: STEP_QUEUED.to_string(),
                fraction: 0.0,
                queued: now(),
                error: None,
            }),
            cancel: AtomicBool::new(false),
            wake: Notify::new(),
        });
        self.running().insert(id.to_string(), job.clone());
        job
    }

    /// Busy jobs queued before `queued`.
    pub fn ahead(&self, queued: f64) -> usize {
        let jobs: Vec<Arc<Job>> = self.running().values().cloned().collect();
        jobs.iter()
            .filter(|job| {
                let p = job.progress();
                p.status.busy() && p.queued < queued
            })
            .count()
    }

    pub fn cancel_all(&self) {
        for job in self.running().values() {
            job.cancel();
        }
    }

    pub fn meta(&self, job_dir: &Path) -> Option<Value> {
        read_json(&job_dir.join("meta.json"))
            .filter(Value::is_object)
            .map(normalize_meta)
    }

    /// Every stored job, most recent first.
    pub fn history(&self) -> Vec<Value> {
        let mut items: Vec<Value> = Vec::new();
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let Some(meta) = self.meta(&entry.path()) else { continue };
            let id = meta.get("id").and_then(Value::as_str).unwrap_or("");
            if !self.is_busy(id) {
                items.push(meta);
            }
        }
        let created = |m: &Value| m.get("created").and_then(Value::as_f64).unwrap_or(0.0);
        items.sort_by(|a, b| created(b).total_cmp(&created(a)));
        items
    }

    /// Removes job folders left without a `meta.json` (an analysis that never finished).
    /// Nothing else is ever deleted: the library has no size limit.
    pub fn clean(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if self.job_dir(&name).is_some()
                && path.is_dir()
                && !path.join("meta.json").exists()
                && self.get(&name).is_none()
            {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }

    /// Stores the result of a build and the history entry of the job.
    pub fn save_done(&self, id: &str, job_dir: &Path, result: &BuildResult, entry: &Entry) -> std::io::Result<String> {
        let text = serde_json::to_string(result)?;
        write_atomic(&job_dir.join("result.json"), text.as_bytes())?;
        let meta = json!({
            "id": id,
            "title": result.title,
            "created": entry.created,
            "modified": entry.modified,
            "origin": entry.origin,
            "kind": "transcription",
            "params": entry.params,
            "options": result.options,
            "summary": {
                "bpm": result.bpm, "meter": result.meter, "notes": result.notes, "bars": result.bars,
                "capo": result.capo, "key": result.key, "tuning": result.tuning.id, "source": result.source,
                "mode_used": result.mode_used, "difficulty": result.difficulty.level, "edits": result.edits,
                "duration": entry.duration,
            },
            "audio": job_dir.join("ecoute.mp3").exists(),
        });
        write_atomic(&job_dir.join("meta.json"), meta.to_string().as_bytes())?;
        Ok(text)
    }
}

/// What a history entry holds besides the build result.
pub struct Entry {
    /// Analysis parameters (sensitivity, excerpt).
    pub params: Value,
    pub origin: String,
    /// When the tablature was first produced; never changes afterwards.
    pub created: f64,
    /// Last change (settings, edits, rename).
    pub modified: f64,
    /// Analysed duration, in seconds.
    pub duration: f64,
}

impl Entry {
    /// Entry of a brand new job.
    pub fn new(params: Value, origin: &str, duration: f64) -> Entry {
        let created = now();
        Entry {
            params,
            origin: origin.to_string(),
            created,
            modified: created,
            duration,
        }
    }

    /// Entry of a job that already has one; `touch` marks it as modified now.
    pub fn of(meta: &Value, touch: bool, duration: f64) -> Entry {
        let created = meta["created"].as_f64().unwrap_or_else(now);
        Entry {
            params: params_of(meta),
            origin: meta["origin"].as_str().unwrap_or("file").to_string(),
            created,
            modified: if touch {
                now()
            } else {
                meta["modified"].as_f64().unwrap_or(created)
            },
            duration,
        }
    }
}

pub fn params_of(meta: &Value) -> Value {
    meta.get("params").cloned().unwrap_or_else(|| Value::Object(Map::new()))
}
