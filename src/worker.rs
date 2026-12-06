//! The analysis engine: a Python subprocess (the machine-learning libraries live there).
//!
//! It is run as `python -u -m guitab_engine <command>` and writes one JSON object per
//! line on standard output: `{"event":"progress","step":code,"fraction":f}`, then
//! `{"event":"done",...}` or `{"event":"error","code":code,"params":{...}}`. Any other
//! line is noise from libraries and is ignored. Standard error goes to the log file.

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::codes::{Message, INTERNAL};

/// What the engine can do on this machine.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Capabilities {
    pub ffmpeg: bool,
    pub separation: bool,
    pub beats: bool,
    pub tracks: bool,
    pub solo: bool,
    pub youtube: bool,
}

pub enum Outcome {
    /// The `done` event.
    Done(Value),
    Failed(Message),
    Cancelled,
}

pub struct Worker {
    python: PathBuf,
    engine: PathBuf,
    log: PathBuf,
    /// Engine processes currently alive.
    pub active: AtomicUsize,
}

struct Alive<'a>(&'a AtomicUsize);

impl Drop for Alive<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Worker {
    /// `root` holds `engine/` and the Python environment `.venv/`; `GUITAB_PYTHON`
    /// names another interpreter.
    pub fn new(root: &Path, log: PathBuf) -> Self {
        let python = std::env::var_os("GUITAB_PYTHON").map(PathBuf::from).unwrap_or_else(|| {
            let venv = root.join(".venv");
            if cfg!(windows) {
                venv.join("Scripts").join("python.exe")
            } else {
                venv.join("bin").join("python")
            }
        });
        Worker {
            python,
            engine: root.join("engine"),
            log,
            active: AtomicUsize::new(0),
        }
    }

    fn command(&self, args: &[OsString]) -> Command {
        let mut command = Command::new(&self.python);
        command
            .args(["-u", "-m", "guitab_engine"])
            .args(args)
            .env("PYTHONPATH", &self.engine)
            .env("PYTHONIOENCODING", "utf-8")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let log = std::fs::OpenOptions::new().create(true).append(true).open(&self.log);
        command.stderr(log.map(Stdio::from).unwrap_or_else(|_| Stdio::null()));
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        command
    }

    /// Runs an engine command to its end, reporting progress; stops (killing the
    /// process) as soon as `cancelled` resolves.
    pub async fn run(
        &self,
        args: &[OsString],
        mut progress: impl FnMut(&str, f64),
        cancelled: impl Future<Output = ()>,
    ) -> Outcome {
        let crashed = |detail: Value| Outcome::Failed(Message::with(INTERNAL, detail));
        let mut child = match self.command(args).spawn() {
            Ok(child) => child,
            Err(error) => return crashed(json!({ "exit": Value::Null, "reason": error.kind().to_string() })),
        };
        self.active.fetch_add(1, Ordering::SeqCst);
        let _alive = Alive(&self.active);
        let Some(stdout) = child.stdout.take() else {
            return crashed(json!({ "exit": Value::Null }));
        };
        let mut reader = BufReader::new(stdout);
        let mut done: Option<Value> = None;
        let mut failed: Option<Message> = None;

        let events = async {
            let mut line = Vec::new();
            loop {
                line.clear();
                match reader.read_until(b'\n', &mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let Ok(event) = serde_json::from_slice::<Value>(&line) else {
                    continue;
                };
                match event.get("event").and_then(Value::as_str) {
                    Some("progress") => {
                        if let Some(step) = event.get("step").and_then(Value::as_str) {
                            progress(step, event.get("fraction").and_then(Value::as_f64).unwrap_or(0.0));
                        }
                    }
                    Some("done") => done = Some(event),
                    Some("error") => {
                        let code = event.get("code").and_then(Value::as_str).unwrap_or(INTERNAL);
                        failed = Some(Message::with(code, event.get("params").cloned().unwrap_or(Value::Null)));
                    }
                    _ => {}
                }
            }
        };
        tokio::pin!(cancelled);
        let finished = tokio::select! {
            _ = events => true,
            _ = &mut cancelled => false,
        };
        if !finished {
            let _ = child.kill().await;
            return Outcome::Cancelled;
        }
        let status = tokio::select! {
            status = child.wait() => status.ok(),
            _ = &mut cancelled => {
                let _ = child.kill().await;
                return Outcome::Cancelled;
            }
        };
        if let Some(message) = failed {
            return Outcome::Failed(message);
        }
        match (done, status) {
            (Some(event), Some(status)) if status.success() => Outcome::Done(event),
            (_, status) => crashed(json!({ "exit": status.and_then(|s| s.code()) })),
        }
    }

    /// Asks the engine what it can do; None when it cannot be started.
    pub async fn info(&self) -> Option<Capabilities> {
        let mut command = self.command(&["info".into()]);
        let output = tokio::time::timeout(Duration::from_secs(120), command.output())
            .await
            .ok()?
            .ok()?;
        let flag = |v: &Value, key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);
        output.stdout.split(|b| *b == b'\n').find_map(|line| {
            let v: Value = serde_json::from_slice(line).ok()?;
            v.get("ffmpeg")?;
            Some(Capabilities {
                ffmpeg: flag(&v, "ffmpeg"),
                separation: flag(&v, "separation"),
                beats: flag(&v, "beats"),
                tracks: flag(&v, "tracks"),
                solo: flag(&v, "solo"),
                youtube: flag(&v, "youtube"),
            })
        })
    }
}
