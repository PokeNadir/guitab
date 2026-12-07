//! Built-in setup: installs the analysis engine's Python environment, ffmpeg and the
//! sound banks, from the application itself (command line or HTTP), with no terminal.
//!
//! Every step is idempotent: a second run skips what is already there. A failed optional
//! step is recorded as a warning and does not stop the rest. All tool output goes to
//! `install.log`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::codes::*;

/// Steps in order, with the fraction of the whole reached when each starts.
pub const STEPS: [(&str, f64); 11] = [
    (SETUP_PYTHON, 0.01),
    (SETUP_VENV, 0.04),
    (SETUP_BASE, 0.08),
    (SETUP_TORCH, 0.25),
    (SETUP_SEPARATION, 0.60),
    (SETUP_BEATS, 0.68),
    (SETUP_MODELS, 0.70),
    (SETUP_WEIGHTS, 0.76),
    (SETUP_FFMPEG, 0.88),
    (SETUP_SOUNDFONTS, 0.91),
    (SETUP_VERIFY, 0.97),
];

/// Weight of a complete installation, in megabytes, as measured on a fresh one: the Python
/// environment for each PyTorch flavour, then the model weights and the sound banks. Only
/// used to show how far a setup is; a setup that turns out heavier simply raises the total.
const WEIGHT_ENV_CUDA: u64 = 5_480;
const WEIGHT_ENV_CPU: u64 = 1_400;
const WEIGHT_REST: u64 = 975;
const MEGABYTE: u64 = 1_000_000;

/// Bytes held by a file or a whole folder (links are not followed).
fn weight(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    std::fs::read_dir(path)
        .map(|entries| entries.flatten().map(|entry| weight(&entry.path())).sum())
        .unwrap_or(0)
}

/// Where the model libraries keep what they download: (PyTorch's hub, Hugging Face's hub).
fn model_caches() -> (PathBuf, PathBuf) {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = var("USERPROFILE").or_else(|| var("HOME")).unwrap_or_default();
    let cache = var("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache"));
    let torch = var("TORCH_HOME").unwrap_or_else(|| cache.join("torch")).join("hub");
    let hugging = var("HF_HUB_CACHE")
        .or_else(|| var("HF_HOME").map(|h| h.join("hub")))
        .unwrap_or_else(|| cache.join("huggingface").join("hub"));
    (torch, hugging)
}

const BASE_PACKAGES: [&str; 10] = [
    "numpy",
    "scipy",
    "onnxruntime",
    "librosa",
    "pretty_midi",
    "mir_eval",
    "resampy",
    "soundfile",
    "yt-dlp",
    "audioread",
];
const TORCH_CUDA_INDEX: &str = "https://download.pytorch.org/whl/cu128";
const TORCH_CPU_INDEX: &str = "https://download.pytorch.org/whl/cpu";
const BEATS_ARCHIVE: &str = "https://github.com/CPJKU/beat_this/archive/main.zip";
const GUITAR_MODEL: &str = "hf-midi-transcription @ https://github.com/xavriley/hf_midi_transcription/archive/main.zip";
const TRACKS_MODEL: &str = "mt3-infer @ https://github.com/openmirlab/mt3-infer/archive/master.zip";
const TRANSFORMERS: &str = "transformers==5.13.1";
const WINGET_ACCEPT: [&str; 2] = ["--accept-source-agreements", "--accept-package-agreements"];

/// Sound banks: (folder under `web/vendor`, file, URL). The first of each pair is the bank.
const SOUNDFONTS: [(&str, &str, &str); 4] = [
    (
        "generaluser",
        "GeneralUser-GS.sf2",
        "https://raw.githubusercontent.com/mrbumpy409/GeneralUser-GS/main/GeneralUser-GS.sf2",
    ),
    (
        "generaluser",
        "LICENSE.txt",
        "https://raw.githubusercontent.com/mrbumpy409/GeneralUser-GS/main/documentation/LICENSE.txt",
    ),
    (
        "musescore",
        "MuseScore_General.sf3",
        "https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General.sf3",
    ),
    (
        "musescore",
        "MuseScore_General_License.md",
        "https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/MuseScore_General_License.md",
    ),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Torch {
    /// CUDA build when an NVIDIA card answers, else the default build.
    Auto,
    Cuda,
    Cpu,
}

impl Torch {
    pub fn parse(text: &str) -> Option<Torch> {
        match text {
            "auto" => Some(Torch::Auto),
            "cuda" => Some(Torch::Cuda),
            "cpu" => Some(Torch::Cpu),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    /// Consent to install Python and ffmpeg with winget when they are missing.
    pub consent_winget: bool,
    pub torch: Torch,
    pub skip_soundfonts: bool,
    /// Detect and report the commands that would run, without changing anything.
    pub dry_run: bool,
    /// Run only these steps.
    pub only: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    /// idle | running | done | failed
    pub state: &'static str,
    pub step: String,
    pub fraction: f64,
    /// Bytes downloaded and installed so far, and the expected total (0 = not measured).
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Last meaningful line printed by the tool at work.
    pub detail: String,
    /// cuda | cpu | default, once chosen.
    pub chosen_torch: Option<&'static str>,
    pub warnings: Vec<Message>,
    pub error: Option<Message>,
}

/// What is missing for the application to work, found without running anything heavy.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Needs {
    /// No usable Python to create the environment with.
    pub python: bool,
    pub ffmpeg: bool,
    /// The engine's Python environment is absent or incomplete.
    pub engine: bool,
    pub soundfonts: bool,
}

impl Needs {
    pub fn setup(&self) -> bool {
        self.engine || self.ffmpeg
    }
}

enum Stop {
    Cancelled,
    Failed(Message),
}

type Step<T = ()> = Result<T, Stop>;

pub struct Setup {
    root: PathBuf,
    web: PathBuf,
    log: PathBuf,
    status: Mutex<Status>,
    cancel: AtomicBool,
    /// Process id of the tool at work (0 = none).
    child: AtomicU32,
    /// Counts finished runs: what the engine can do may have changed.
    pub finished: AtomicU64,
    system_python: Mutex<Option<PathBuf>>,
    /// Receives progress events as JSON objects (command line).
    observer: Option<Box<dyn Fn(Value) + Send + Sync>>,
}

fn venv_python(root: &Path) -> PathBuf {
    let venv = root.join(".venv");
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

/// A command that never opens a console window of its own.
pub(crate) fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

/// Folder where winget puts the commands of what it installs; a running process does not
/// see it on PATH until restarted.
fn winget_links() -> Option<PathBuf> {
    cfg!(windows)
        .then(|| std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Microsoft/WinGet/Links")))
        .flatten()
}

/// Finds a program on PATH (and where winget links its installs).
pub fn which(name: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(winget_links()).find_map(|dir| {
        extensions
            .iter()
            .map(|x| dir.join(format!("{name}{x}")))
            .find(|candidate| candidate.is_file())
    })
}

/// Makes programs installed by winget during this session visible to child processes.
pub fn adopt_winget_links() {
    let Some(links) = winget_links().filter(|l| l.is_dir()) else {
        return;
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&path).any(|dir| dir == links) {
        return;
    }
    if let Ok(joined) = std::env::join_paths(std::env::split_paths(&path).chain(Some(links))) {
        std::env::set_var("PATH", joined);
    }
}

/// Runs a short detection command; its output when it ends successfully in time.
fn probe(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Option<String> {
    let mut child = command(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut text = String::new();
                child.stdout.take()?.read_to_string(&mut text).ok()?;
                return status.success().then_some(text);
            }
            Ok(None) if started.elapsed() < Duration::from_secs(20) => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// A system Python 3.11 to 3.13, checked by running it.
fn find_python() -> Option<PathBuf> {
    const REPORT: &str = "import sys; print(sys.version_info[0], sys.version_info[1]); print(sys.executable)";
    let mut candidates: Vec<(PathBuf, Vec<&str>)> = Vec::new();
    for version in ["-3.13", "-3.12", "-3.11"] {
        candidates.push(("py".into(), vec![version]));
    }
    candidates.push(("python3".into(), vec![]));
    candidates.push(("python".into(), vec![]));
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows)) {
        for version in ["313", "312", "311"] {
            candidates.push((
                PathBuf::from(&local).join(format!("Programs/Python/Python{version}/python.exe")),
                vec![],
            ));
        }
    }
    candidates.into_iter().find_map(|(program, mut args)| {
        if program.components().count() == 1 {
            which(&program.to_string_lossy())?;
        } else if !program.is_file() {
            return None;
        }
        args.extend(["-c", REPORT]);
        let output = probe(&program, &args)?;
        let mut lines = output.lines();
        let mut version = lines.next()?.split_whitespace().map(|n| n.parse::<u32>().ok());
        let (major, minor) = (version.next()??, version.next()??);
        let executable = lines.next()?.trim();
        (major == 3 && (11..=13).contains(&minor) && !executable.is_empty()).then(|| PathBuf::from(executable))
    })
}

fn display(program: &Path, args: &[String]) -> String {
    let quote = |text: &str| {
        if text.contains([' ', '@']) {
            format!("\"{text}\"")
        } else {
            text.to_string()
        }
    };
    std::iter::once(quote(&program.to_string_lossy()))
        .chain(args.iter().map(|a| quote(a)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn looks_offline(output: &str) -> bool {
    let low = output.to_lowercase();
    [
        "getaddrinfo",
        "name resolution",
        "could not resolve",
        "connection refused",
        "connectionerror",
        "connection timed out",
        "network is unreachable",
        "failed to establish a new connection",
        "timed out",
        "max retries exceeded",
    ]
    .iter()
    .any(|sign| low.contains(sign))
}

impl Setup {
    pub fn new(
        root: &Path,
        web: &Path,
        jobs_dir: &Path,
        observer: Option<Box<dyn Fn(Value) + Send + Sync>>,
    ) -> Arc<Setup> {
        Arc::new(Setup {
            root: root.to_path_buf(),
            web: web.to_path_buf(),
            log: jobs_dir.join("install.log"),
            status: Mutex::new(Status {
                state: "idle",
                step: String::new(),
                fraction: 0.0,
                bytes_done: 0,
                bytes_total: 0,
                detail: String::new(),
                chosen_torch: None,
                warnings: Vec::new(),
                error: None,
            }),
            cancel: AtomicBool::new(false),
            child: AtomicU32::new(0),
            finished: AtomicU64::new(0),
            system_python: Mutex::new(None),
            observer,
        })
    }

    fn state(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> Status {
        self.state().clone()
    }

    pub fn is_running(&self) -> bool {
        self.state().state == "running"
    }

    fn emit(&self, event: Value) {
        if let Some(observer) = &self.observer {
            observer(event);
        }
    }

    fn log(&self, line: &str) {
        if let Some(dir) = self.log.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&self.log) {
            let _ = writeln!(file, "{line}");
        }
    }

    fn system_python(&self) -> Option<PathBuf> {
        let mut known = self.system_python.lock().unwrap_or_else(|e| e.into_inner());
        if known.is_none() {
            *known = find_python();
        }
        known.clone()
    }

    fn engine_ready(&self) -> bool {
        let python = venv_python(&self.root);
        if !python.is_file() {
            return false;
        }
        let venv = self.root.join(".venv");
        let mut site: Vec<PathBuf> = vec![venv.join("Lib").join("site-packages")];
        for entry in std::fs::read_dir(venv.join("lib")).into_iter().flatten().flatten() {
            site.push(entry.path().join("site-packages"));
        }
        ["basic_pitch", "librosa", "onnxruntime"]
            .iter()
            .all(|package| site.iter().any(|s| s.join(package).is_dir()))
    }

    fn soundfonts_missing(&self) -> bool {
        SOUNDFONTS
            .iter()
            .any(|(folder, file, _)| !self.soundfont(folder, file).metadata().is_ok_and(|m| m.len() > 0))
    }

    fn soundfont(&self, folder: &str, file: &str) -> PathBuf {
        self.web.join("vendor").join(folder).join(file)
    }

    pub fn needs(&self) -> Needs {
        let engine = !self.engine_ready();
        Needs {
            python: !venv_python(&self.root).is_file() && self.system_python().is_none(),
            ffmpeg: which("ffmpeg").is_none() || which("ffprobe").is_none(),
            engine,
            soundfonts: self.soundfonts_missing(),
        }
    }

    /// Stops the run: kills the tool at work, with the processes it started.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        let pid = self.child.load(Ordering::SeqCst);
        if pid != 0 {
            let _ = if cfg!(windows) {
                command("taskkill")
                    .args(["/T", "/F", "/PID", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
            } else {
                command("kill").arg(pid.to_string()).status()
            };
        }
    }

    fn check(&self) -> Step {
        match self.cancel.load(Ordering::SeqCst) {
            true => Err(Stop::Cancelled),
            false => Ok(()),
        }
    }

    /// Runs a tool to its end, logging its output and showing its last line. In a dry
    /// run the command is only reported. Returns its output when it fails.
    fn exec(&self, dry_run: bool, program: &Path, args: &[String]) -> Step<Result<(), String>> {
        self.exec_with(dry_run, program, args, &[])
    }

    /// `exec` with extra environment variables for the tool.
    fn exec_with(
        &self,
        dry_run: bool,
        program: &Path,
        args: &[String],
        envs: &[(&str, std::ffi::OsString)],
    ) -> Step<Result<(), String>> {
        self.check()?;
        let shown = display(program, args);
        if dry_run {
            self.log(&format!("(dry run) $ {shown}"));
            self.emit(json!({ "would_run": shown }));
            return Ok(Ok(()));
        }
        self.log(&format!("$ {shown}"));
        // downloads in progress land in a folder of ours, so that they can be weighed
        let scratch = self.scratch();
        let _ = std::fs::create_dir_all(&scratch);
        let spawned = command(program)
            .args(args)
            .envs(envs.iter().map(|(name, value)| (name, value)))
            .envs(["TMP", "TEMP", "TMPDIR"].map(|name| (name, scratch.as_os_str())))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                self.log(&format!("cannot start: {error}"));
                return Ok(Err(error.to_string()));
            }
        };
        self.child.store(child.id(), Ordering::SeqCst);
        let tail: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let follow = |stream: Box<dyn Read + Send>| {
            // tools redraw progress with carriage returns: each redraw is a line
            for line in BufReader::new(stream).split(b'\n').map_while(Result::ok) {
                let text = String::from_utf8_lossy(&line);
                let Some(last) = text.split('\r').map(str::trim).rfind(|part| !part.is_empty()) else {
                    continue;
                };
                self.log(last);
                self.state().detail = last.chars().take(160).collect();
                let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
                tail.push(last.to_string());
                if tail.len() > 60 {
                    tail.remove(0);
                }
            }
        };
        std::thread::scope(|scope| {
            let follow = &follow;
            if let Some(stdout) = child.stdout.take() {
                scope.spawn(move || follow(Box::new(stdout)));
            }
            if let Some(stderr) = child.stderr.take() {
                scope.spawn(move || follow(Box::new(stderr)));
            }
        });
        let status = child.wait();
        self.child.store(0, Ordering::SeqCst);
        self.check()?;
        let output = tail.into_inner().unwrap_or_else(|e| e.into_inner()).join("\n");
        Ok(match status {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => {
                self.log(&format!("exit status: {status}"));
                Err(output)
            }
            Err(error) => Err(error.to_string()),
        })
    }

    /// `pip install ...` in the engine's environment.
    fn pip(&self, dry_run: bool, args: &[&str]) -> Step<Result<(), String>> {
        let mut all: Vec<String> = [
            "-m",
            "pip",
            "install",
            "--no-input",
            "--disable-pip-version-check",
            "--progress-bar",
            "off",
        ]
        .iter()
        .map(|a| a.to_string())
        .collect();
        all.extend(args.iter().map(|a| a.to_string()));
        self.exec(dry_run, &venv_python(&self.root), &all)
    }

    /// Installed distributions of the engine's environment: normalised name -> version.
    fn installed(&self) -> HashMap<String, String> {
        const LIST: &str = "import json, importlib.metadata as m; print(json.dumps({(d.metadata['Name'] or '').lower().replace('_', '-').replace('.', '-'): d.version for d in m.distributions()}))";
        let python = venv_python(&self.root);
        if !python.is_file() {
            return HashMap::new();
        }
        probe(&python, &["-c", LIST])
            .and_then(|text| serde_json::from_str(text.trim()).ok())
            .unwrap_or_default()
    }

    fn failure(&self, step: &str, output: &str) -> Message {
        let code = if looks_offline(output) { NETWORK } else { SETUP_FAILED };
        Message::with(code, json!({ "step": step }))
    }

    /// Folder for the tools' temporary files during a setup.
    fn scratch(&self) -> PathBuf {
        self.root.join(".setup-tmp")
    }

    /// Bytes on disk of everything a setup brings: environment, weights, sound banks, and
    /// what is being downloaded right now.
    fn measured(&self) -> u64 {
        let (torch, hugging) = model_caches();
        let mut places = vec![
            self.root.join(".venv"),
            self.root.join("models"),
            self.root.join("modeles"),
            self.scratch(),
            torch.join("checkpoints").join("beat_this-final0.ckpt"),
            hugging.join("models--adefossez--HTDemucs-6s"),
            hugging.join("models--xavriley--midi-transcription-models"),
        ];
        let mut folders: Vec<&str> = SOUNDFONTS.iter().map(|s| s.0).collect();
        folders.dedup();
        places.extend(folders.into_iter().map(|folder| self.web.join("vendor").join(folder)));
        places.iter().map(|place| weight(place)).sum()
    }

    /// True when every model's weights are already on disk.
    fn weights_present(&self) -> bool {
        let (torch, hugging) = model_caches();
        let filled = |path: PathBuf| weight(&path) > 0;
        (filled(self.root.join("models").join("yourmt3")) || filled(self.root.join("modeles").join("yourmt3")))
            && filled(torch.join("checkpoints").join("beat_this-final0.ckpt"))
            && filled(hugging.join("models--adefossez--HTDemucs-6s"))
            && filled(hugging.join("models--xavriley--midi-transcription-models"))
    }

    /// Weighs the installation every few seconds until `stop`, and turns it into progress.
    fn watch(&self, request: &Request, stop: &AtomicBool) {
        while !stop.load(Ordering::SeqCst) {
            let started = Instant::now();
            let measured = self.measured();
            {
                let mut status = self.state();
                let cuda = match status.chosen_torch {
                    Some(chosen) => chosen == "cuda",
                    None => request.torch != Torch::Cpu,
                };
                let expected = (if cuda { WEIGHT_ENV_CUDA } else { WEIGHT_ENV_CPU } + WEIGHT_REST) * MEGABYTE;
                // a download and its unpacked copy coexist for a moment: never show more than
                // the total, and never go back
                let shown = measured
                    .min(expected / 100 * 99)
                    .max(status.bytes_done.min(expected / 100 * 99));
                status.bytes_total = expected;
                status.bytes_done = shown;
                status.fraction = shown as f64 / expected as f64;
            }
            // weighing a large environment takes a moment: leave the disk alone in between
            let pause = (started.elapsed() * 3).max(Duration::from_secs(2));
            let until = Instant::now() + pause;
            while Instant::now() < until && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    fn begin(&self, step: &str) {
        let fraction = STEPS.iter().find(|s| s.0 == step).map_or(0.0, |s| s.1);
        {
            let mut status = self.state();
            status.step = step.to_string();
            // once bytes are measured, they drive the bar: a step never moves it back
            if status.bytes_total == 0 {
                status.fraction = fraction;
            }
            status.detail.clear();
        }
        self.log(&format!("== {step}"));
        self.emit(json!({ "step": step, "fraction": fraction }));
    }

    fn warn(&self, message: Message) {
        self.log(&format!("warning: {}", message.to_value()));
        self.emit(json!({ "warning": message }));
        self.state().warnings.push(message);
    }

    fn skipped(&self, step: &str) {
        self.log("already done");
        self.emit(json!({ "skipped": step }));
    }

    /// An optional pip step: skipped when `present`, a warning when it fails.
    fn optional(&self, request: &Request, step: &str, present: bool, args: &[&str]) -> Step {
        if present {
            self.skipped(step);
        } else if let Err(output) = self.pip(request.dry_run, args)? {
            self.warn(self.failure(step, &output));
        }
        Ok(())
    }

    fn steps(&self, request: &Request) -> Step {
        let dry = request.dry_run;
        let wanted = |step: &str| request.only.as_ref().is_none_or(|only| only.iter().any(|s| s == step));
        let fatal = |step: &str, output: &str| Stop::Failed(self.failure(step, output));
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let python = venv_python(&self.root);
        let winget = if cfg!(windows) && request.consent_winget {
            which("winget")
        } else {
            None
        };
        // a mandatory part found missing late: the remaining steps still run
        let mut deferred: Option<Message> = None;

        if wanted(SETUP_PYTHON) && python.is_file() {
            self.begin(SETUP_PYTHON);
            self.skipped(SETUP_PYTHON);
        } else if wanted(SETUP_PYTHON) {
            self.begin(SETUP_PYTHON);
            let mut found = self.system_python();
            if found.is_none() {
                if let Some(winget) = &winget {
                    let mut args: Vec<String> = ["install", "-e", "--id", "Python.Python.3.13"]
                        .map(String::from)
                        .to_vec();
                    args.extend(WINGET_ACCEPT.map(String::from));
                    let _ = self.exec(dry, winget, &args)?;
                    found = self.system_python();
                }
            }
            match found {
                Some(found) => self.emit(json!({ "python": text(&found) })),
                None if dry => self.emit(json!({ "python": Value::Null })),
                None => return Err(Stop::Failed(Message::new(PYTHON_MISSING))),
            }
        }

        if wanted(SETUP_VENV) {
            self.begin(SETUP_VENV);
            if python.is_file() {
                self.skipped(SETUP_VENV);
            } else {
                let system = match self.system_python() {
                    Some(system) => system,
                    None if dry => PathBuf::from("python"),
                    None => return Err(Stop::Failed(Message::new(PYTHON_MISSING))),
                };
                let venv = text(&self.root.join(".venv"));
                self.exec(dry, &system, &["-m".into(), "venv".into(), venv])?
                    .map_err(|o| fatal(SETUP_VENV, &o))?;
                self.pip(dry, &["--upgrade", "pip"])?
                    .map_err(|o| fatal(SETUP_VENV, &o))?;
            }
        }

        let mut installed = self.installed();
        let has = |installed: &HashMap<String, String>, names: &[&str]| {
            names
                .iter()
                .all(|name| installed.contains_key(&name.to_lowercase().replace('_', "-")))
        };

        if wanted(SETUP_BASE) {
            self.begin(SETUP_BASE);
            if has(&installed, &BASE_PACKAGES) && has(&installed, &["basic-pitch"]) {
                // Already installed: only refresh the YouTube module, which goes stale within
                // weeks. A failure here (offline) must not stop a setup that is otherwise complete.
                if let Ok(Err(_)) = self.pip(dry, &["--upgrade", "yt-dlp"]) {
                    self.warn(Message::with(NETWORK, json!({ "step": SETUP_BASE })));
                }
                self.skipped(SETUP_BASE);
            } else {
                // without its dependencies: they would pull a second, unused inference runtime
                self.pip(dry, &["--no-deps", "basic-pitch"])?
                    .map_err(|o| fatal(SETUP_BASE, &o))?;
                self.pip(dry, &BASE_PACKAGES)?.map_err(|o| fatal(SETUP_BASE, &o))?;
            }
        }

        if wanted(SETUP_TORCH) {
            self.begin(SETUP_TORCH);
            let cuda = match request.torch {
                Torch::Cuda => true,
                Torch::Cpu => false,
                Torch::Auto => which("nvidia-smi").is_some_and(|tool| probe(tool, &[]).is_some()),
            };
            let (chosen, index) = match (cuda, request.torch) {
                (true, _) => ("cuda", Some(TORCH_CUDA_INDEX)),
                (false, Torch::Cpu) if cfg!(target_os = "linux") => ("cpu", Some(TORCH_CPU_INDEX)),
                (false, Torch::Cpu) => ("cpu", None),
                (false, _) => ("default", None),
            };
            self.state().chosen_torch = Some(chosen);
            self.emit(json!({ "chosen_torch": chosen }));
            let mut args = vec!["torch", "torchaudio"];
            if let Some(index) = index {
                args.extend(["--index-url", index]);
            }
            self.optional(request, SETUP_TORCH, has(&installed, &["torch", "torchaudio"]), &args)?;
            installed = self.installed();
        }

        // later steps must not swap the installed torch build for another one
        let constraints = self.root.join(".venv").join("guitab-constraints.txt");
        let pins: Vec<String> = ["torch", "torchaudio", "numpy"]
            .iter()
            .filter_map(|name| installed.get(*name).map(|version| format!("{name}=={version}")))
            .collect();
        if !dry && python.is_file() {
            let _ = std::fs::write(&constraints, pins.join("\n") + "\n");
        }
        self.log(&format!("constraints: {}", pins.join(" ")));
        let constraints = text(&constraints);

        if wanted(SETUP_SEPARATION) {
            self.begin(SETUP_SEPARATION);
            self.optional(
                request,
                SETUP_SEPARATION,
                has(&installed, &["demucs"]),
                &["-c", &constraints, "demucs"],
            )?;
        }
        if wanted(SETUP_BEATS) {
            self.begin(SETUP_BEATS);
            self.optional(
                request,
                SETUP_BEATS,
                has(&installed, &["beat-this"]),
                &["-c", &constraints, BEATS_ARCHIVE],
            )?;
        }
        if wanted(SETUP_MODELS) {
            self.begin(SETUP_MODELS);
            let present = has(&installed, &["hf-midi-transcription", "mt3-infer", "audioread"])
                && installed
                    .get("transformers")
                    .is_some_and(|v| TRANSFORMERS.ends_with(&format!("=={v}")));
            let args = [
                "-c",
                &constraints,
                GUITAR_MODEL,
                TRACKS_MODEL,
                "audioread",
                TRANSFORMERS,
            ];
            self.optional(request, SETUP_MODELS, present, &args)?;
            // the instrument-recognition checkpoint is fetched with git-lfs at first analysis
            if which("git").and_then(|git| probe(git, &["lfs", "version"])).is_none() {
                self.warn(Message::new(GIT_LFS_MISSING));
            }
        }

        if wanted(SETUP_WEIGHTS) {
            self.begin(SETUP_WEIGHTS);
            if !dry && self.weights_present() {
                self.skipped(SETUP_WEIGHTS);
            } else {
                let args: Vec<String> = ["-u", "-m", "guitab_engine", "fetch"].map(String::from).to_vec();
                let envs = [
                    ("PYTHONPATH", self.root.join("engine").into_os_string()),
                    ("PYTHONIOENCODING", "utf-8".into()),
                ];
                // never fatal: the first analysis fetches whatever is still missing
                if !matches!(self.exec_with(dry, &python, &args, &envs)?, Ok(())) || (!dry && !self.weights_present()) {
                    self.warn(Message::with(NETWORK, json!({ "step": SETUP_WEIGHTS })));
                }
            }
        }

        if wanted(SETUP_FFMPEG) {
            self.begin(SETUP_FFMPEG);
            let present = || which("ffmpeg").is_some() && which("ffprobe").is_some();
            if present() {
                self.skipped(SETUP_FFMPEG);
            } else {
                if let Some(winget) = &winget {
                    let mut args: Vec<String> = ["install", "--id", "Gyan.FFmpeg", "-e"].map(String::from).to_vec();
                    args.extend(WINGET_ACCEPT.map(String::from));
                    let _ = self.exec(dry, winget, &args)?;
                }
                if !dry && !present() {
                    deferred = Some(Message::new(FFMPEG_MISSING));
                    self.log("ffmpeg is missing");
                }
            }
            adopt_winget_links();
        }

        if wanted(SETUP_SOUNDFONTS) && !request.skip_soundfonts {
            self.begin(SETUP_SOUNDFONTS);
            match which("curl") {
                _ if !self.soundfonts_missing() => self.skipped(SETUP_SOUNDFONTS),
                None => self.warn(Message::with(SETUP_FAILED, json!({ "step": SETUP_SOUNDFONTS }))),
                Some(curl) => {
                    for (folder, file, url) in SOUNDFONTS {
                        let target = self.soundfont(folder, file);
                        if target.metadata().is_ok_and(|m| m.len() > 0) {
                            continue;
                        }
                        self.state().detail = file.to_string();
                        let partial = target.with_extension("part");
                        if !dry {
                            let _ = std::fs::create_dir_all(self.web.join("vendor").join(folder));
                        }
                        let args: Vec<String> = [
                            "-fsSL",
                            "--retry",
                            "2",
                            "--connect-timeout",
                            "20",
                            "-o",
                            &text(&partial),
                            url,
                        ]
                        .map(String::from)
                        .to_vec();
                        let fetched = self.exec(dry, &curl, &args);
                        if !matches!(fetched, Ok(Ok(()))) {
                            let _ = std::fs::remove_file(&partial);
                        }
                        match fetched? {
                            Ok(()) if dry => {}
                            Ok(()) => {
                                if std::fs::rename(&partial, &target).is_err() {
                                    self.warn(Message::with(SETUP_FAILED, json!({ "step": SETUP_SOUNDFONTS })));
                                    break;
                                }
                            }
                            // curl says little: a failed download is a network problem
                            Err(_) => {
                                self.warn(Message::with(NETWORK, json!({ "step": SETUP_SOUNDFONTS })));
                                break;
                            }
                        }
                    }
                }
            }
        }

        if wanted(SETUP_VERIFY) {
            self.begin(SETUP_VERIFY);
            if dry {
                self.emit(json!({ "would_run": display(&python, &["-u".into(), "-m".into(), "guitab_engine".into(), "info".into()]) }));
            } else {
                self.check()?;
                let mut info = command(&python);
                info.args(["-u", "-m", "guitab_engine", "info"])
                    .env("PYTHONPATH", self.root.join("engine"))
                    .env("PYTHONIOENCODING", "utf-8")
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                let capabilities = info.output().ok().and_then(|output| {
                    output.stdout.split(|b| *b == b'\n').find_map(|line| {
                        serde_json::from_slice::<Value>(line)
                            .ok()
                            .filter(|v| v.get("ffmpeg").is_some())
                    })
                });
                match capabilities {
                    Some(capabilities) => {
                        self.log(&format!("capabilities: {capabilities}"));
                        self.emit(json!({ "capabilities": capabilities }));
                    }
                    None => return Err(fatal(SETUP_VERIFY, "")),
                }
            }
        }
        match deferred {
            Some(message) => Err(Stop::Failed(message)),
            None => Ok(()),
        }
    }

    /// Marks the setup as started; false when one is already running.
    pub fn start(&self) -> bool {
        let mut status = self.state();
        if status.state == "running" {
            return false;
        }
        *status = Status {
            state: "running",
            step: String::new(),
            fraction: 0.0,
            bytes_done: 0,
            bytes_total: 0,
            detail: String::new(),
            chosen_torch: None,
            warnings: Vec::new(),
            error: None,
        };
        self.cancel.store(false, Ordering::SeqCst);
        true
    }

    /// Runs the setup to its end (call `start` first). Returns the final status.
    pub fn run(&self, request: &Request) -> Status {
        self.log(&format!(
            "==== setup{}",
            if request.dry_run { " (dry run)" } else { "" }
        ));
        let stop = AtomicBool::new(false);
        let outcome = std::thread::scope(|scope| {
            if !request.dry_run {
                scope.spawn(|| self.watch(request, &stop));
            }
            let outcome = self.steps(request);
            stop.store(true, Ordering::SeqCst);
            outcome
        });
        let _ = std::fs::remove_dir_all(self.scratch());
        let weighed = if request.dry_run { 0 } else { self.measured() };
        let status = {
            let mut status = self.state();
            match outcome {
                Ok(()) => {
                    status.state = "done";
                    status.fraction = 1.0;
                    status.bytes_done = weighed;
                    status.bytes_total = weighed;
                }
                Err(Stop::Cancelled) => {
                    status.state = "idle";
                    status.fraction = 0.0;
                    status.step.clear();
                }
                Err(Stop::Failed(message)) => {
                    status.state = "failed";
                    status.error = Some(message);
                }
            }
            status.detail.clear();
            status.clone()
        };
        self.log(&format!("==== {}", status.state));
        self.finished.fetch_add(1, Ordering::SeqCst);
        self.emit(json!({
            "state": status.state, "cancelled": self.cancel.load(Ordering::SeqCst), "chosen_torch": status.chosen_torch,
            "warnings": status.warnings, "error": status.error,
        }));
        status
    }

    /// Upgrades the YouTube download module, which goes stale quickly.
    pub fn update(&self) -> Status {
        self.begin(SETUP_BASE);
        let outcome = match venv_python(&self.root).is_file() {
            false => Err(Stop::Failed(Message::with(SETUP_FAILED, json!({ "step": SETUP_VENV })))),
            true => self
                .pip(false, &["--upgrade", "yt-dlp"])
                .and_then(|done| done.map_err(|output| Stop::Failed(self.failure(SETUP_BASE, &output)))),
        };
        let mut status = self.state();
        match outcome {
            Ok(()) => status.state = "done",
            Err(Stop::Cancelled) => status.state = "idle",
            Err(Stop::Failed(message)) => {
                status.state = "failed";
                status.error = Some(message);
            }
        }
        self.finished.fetch_add(1, Ordering::SeqCst);
        status.clone()
    }
}
