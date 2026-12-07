//! Updating Guitab from inside the application: asks GitHub for the latest release,
//! downloads the archive built for this system and puts its files in place of the
//! installed ones. Transcriptions, the Python environment, models and sound banks are
//! left alone. The program itself is swapped while it runs; a restart starts the new one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::codes::{NETWORK, UPDATE_BUSY, UPDATE_FAILED, UPDATE_MANUAL};
use crate::install::{command, which};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Tells a restarted program which port the page it replaces is waiting on.
pub const RESTARTED: &str = "GUITAB_RESTARTED";

const LATEST: &str = "https://api.github.com/repos/PokeNadir/guitab/releases/latest";
const DOWNLOADS: &str = "https://github.com/PokeNadir/guitab/releases/download/";
const PAGE: &str = "https://github.com/PokeNadir/guitab/releases/latest";
const ARCHIVE: &str = if cfg!(windows) {
    "Guitab-windows.zip"
} else if cfg!(target_os = "macos") {
    "Guitab-macos.tar.gz"
} else {
    "Guitab-linux.tar.gz"
};
/// Name of the program inside the archive.
const PROGRAM: &str = if cfg!(windows) {
    "Guitab.exe"
} else if cfg!(target_os = "macos") {
    "Guitab"
} else {
    "guitab"
};
const SCRATCH: &str = ".update-tmp";
const MAX_ARCHIVE: u64 = 200 * 1024 * 1024;

#[derive(Clone)]
struct Release {
    version: String,
    url: String,
    size: u64,
}

pub struct Update {
    root: PathBuf,
    latest: Mutex<Option<Release>>,
    /// Version put in place, waiting for a restart.
    installed: Mutex<Option<String>>,
    busy: AtomicBool,
}

/// "v0.1.4" or "0.1.4" as numbers; nothing for anything else (a pre-release, a name).
fn numbers(version: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = version
        .trim()
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.parse().ok())
        .collect();
    parts.filter(|parts| !parts.is_empty())
}

fn newer(candidate: &str, current: &str) -> bool {
    match (numbers(candidate), numbers(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        _ => false,
    }
}

/// The archive of this system in GitHub's description of a release.
fn release_of(described: &Value) -> Option<Release> {
    let version = described["tag_name"].as_str()?.trim_start_matches('v').to_string();
    numbers(&version)?;
    let asset = described["assets"]
        .as_array()?
        .iter()
        .find(|asset| asset["name"] == ARCHIVE)?;
    let url = asset["browser_download_url"].as_str()?;
    // only ever download from this project's releases, whatever the reply says
    let size = asset["size"].as_u64().unwrap_or(0);
    (url.starts_with(DOWNLOADS) && size <= MAX_ARCHIVE).then(|| Release {
        version,
        url: url.to_string(),
        size,
    })
}

fn curl(args: &[&str]) -> Result<Vec<u8>, &'static str> {
    let curl = which("curl").ok_or(UPDATE_FAILED)?;
    let output = command(curl)
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "-A", "Guitab"])
        .args(args)
        .output()
        .map_err(|_| UPDATE_FAILED)?;
    // curl says little: a failed download is a network problem
    output.status.success().then_some(output.stdout).ok_or(NETWORK)
}

/// Unpacks a release archive into `into`.
fn unpack(archive: &Path, into: &Path) -> bool {
    let ran = |command: &mut Command| command.output().is_ok_and(|output| output.status.success());
    if cfg!(windows) {
        // the tar of Windows reads zip files; a tar found on PATH may be another one that does not
        let system = std::env::var_os("SystemRoot").map(|root| PathBuf::from(root).join("System32"));
        let tar = system.map(|dir| dir.join("tar.exe")).filter(|tar| tar.is_file());
        if let Some(tar) = tar {
            if ran(command(tar).arg("-xf").arg(archive).arg("-C").arg(into)) {
                return true;
            }
        }
        let quoted = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "''"));
        let script = format!(
            "Expand-Archive -LiteralPath {} -DestinationPath {} -Force",
            quoted(archive),
            quoted(into)
        );
        ran(command("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &script]))
    } else {
        ran(command("tar").arg("-xzf").arg(archive).arg("-C").arg(into))
    }
}

/// Copies a folder over another, file by file; what the target holds besides is kept
/// (downloaded sound banks live inside `web/`).
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn retired(program: &Path) -> PathBuf {
    let mut name = program.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    program.with_file_name(name)
}

impl Update {
    pub fn new(root: &Path) -> Self {
        Update {
            root: root.to_path_buf(),
            latest: Mutex::new(None),
            installed: Mutex::new(None),
            busy: AtomicBool::new(false),
        }
    }

    /// Removes what a previous update left behind (the program it replaced cannot be
    /// deleted while it still runs).
    pub fn clean(&self) {
        let _ = std::fs::remove_dir_all(self.root.join(SCRATCH));
        if let Ok(program) = std::env::current_exe() {
            let _ = std::fs::remove_file(retired(&program));
        }
    }

    /// The installed program, when this copy is one an update may overwrite: the program
    /// sits in the application folder, and that folder is not a source checkout.
    fn program(&self) -> Option<PathBuf> {
        let program = std::env::current_exe().ok()?;
        let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
        let installed = same(program.parent()?, &self.root)
            && self.root.join("web").is_dir()
            && !self.root.join(".git").exists()
            && !self.root.join("Cargo.toml").exists();
        installed.then_some(program)
    }

    fn known(&self) -> Option<Release> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn waiting(&self) -> Option<String> {
        self.installed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Asks GitHub for the latest release; remembered until asked `fresh`.
    fn check(&self, fresh: bool) -> Result<Release, &'static str> {
        if let Some(known) = self.known().filter(|_| !fresh) {
            return Ok(known);
        }
        let reply = curl(&["--max-time", "20", "-H", "Accept: application/vnd.github+json", LATEST])?;
        let described: Value = serde_json::from_slice(&reply).map_err(|_| UPDATE_FAILED)?;
        let release = release_of(&described).ok_or(UPDATE_FAILED)?;
        *self.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(release.clone());
        Ok(release)
    }

    /// What the page shows: versions, whether a newer one exists and can be installed here.
    pub fn status(&self, fresh: bool) -> Value {
        let checked = self.check(fresh);
        let latest = checked.as_ref().ok().map(|release| release.version.clone());
        json!({
            "current": VERSION,
            "latest": latest,
            "available": latest.as_deref().is_some_and(|latest| newer(latest, VERSION)),
            "can_install": self.program().is_some(),
            "installed": self.waiting(),
            "page": PAGE,
            "error": checked.err(),
        })
    }

    /// Downloads the latest release and puts it in place of this one.
    pub fn install(&self) -> Result<String, &'static str> {
        if let Some(version) = self.waiting() {
            return Ok(version);
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return Err(UPDATE_BUSY);
        }
        let scratch = self.root.join(SCRATCH);
        let outcome = self.replace(&scratch);
        let _ = std::fs::remove_dir_all(&scratch);
        self.busy.store(false, Ordering::SeqCst);
        if let Ok(version) = &outcome {
            *self.installed.lock().unwrap_or_else(|e| e.into_inner()) = Some(version.clone());
        }
        outcome
    }

    fn replace(&self, scratch: &Path) -> Result<String, &'static str> {
        let program = self.program().ok_or(UPDATE_MANUAL)?;
        let release = self.check(true)?;
        if !newer(&release.version, VERSION) {
            return Err(UPDATE_FAILED);
        }
        let _ = std::fs::remove_dir_all(scratch);
        // a folder that cannot be written (installed by another account) needs a manual update
        std::fs::create_dir_all(scratch).map_err(|_| UPDATE_MANUAL)?;
        let archive = scratch.join(ARCHIVE);
        curl(&["--max-time", "900", "-o", &archive.to_string_lossy(), &release.url])?;
        let size = archive.metadata().map(|m| m.len()).unwrap_or(0);
        if size == 0 || (release.size > 0 && size != release.size) {
            return Err(NETWORK);
        }
        if !unpack(&archive, scratch) {
            return Err(UPDATE_FAILED);
        }
        let fresh = scratch.join("Guitab");
        let fresh_program = fresh.join(PROGRAM);
        if !fresh_program.is_file() || !fresh.join("web").join("index.html").is_file() {
            return Err(UPDATE_FAILED);
        }
        // interface, engine and notices first; the program last, so that a failure
        // half-way leaves a program that still starts
        for entry in std::fs::read_dir(&fresh).map_err(|_| UPDATE_FAILED)?.flatten() {
            let (from, to) = (entry.path(), self.root.join(entry.file_name()));
            let copied = if from.is_dir() {
                copy_tree(&from, &to)
            } else if from == fresh_program {
                Ok(())
            } else {
                std::fs::copy(&from, &to).map(|_| ())
            };
            copied.map_err(|_| UPDATE_FAILED)?;
        }
        // a running program cannot be overwritten, but it can be renamed
        let old = retired(&program);
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&program, &old).map_err(|_| UPDATE_FAILED)?;
        let placed =
            std::fs::rename(&fresh_program, &program).or_else(|_| std::fs::copy(&fresh_program, &program).map(|_| ()));
        if placed.is_err() {
            let _ = std::fs::remove_file(&program);
            let _ = std::fs::rename(&old, &program);
            return Err(UPDATE_FAILED);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755));
        }
        Ok(release.version)
    }

    /// Starts the program just installed, on the port the open page talks to. The caller
    /// then ends this process.
    pub fn restart(&self, port: u16) -> Result<(), &'static str> {
        self.waiting().ok_or(UPDATE_FAILED)?;
        let program = std::env::current_exe().map_err(|_| UPDATE_FAILED)?;
        Command::new(program)
            .args(std::env::args_os().skip(1))
            .env(RESTARTED, port.to_string())
            .spawn()
            .map(|_| ())
            .map_err(|_| UPDATE_FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("v0.1.10", "0.1.9"));
        assert!(newer("0.2.0", "0.1.14"));
        assert!(!newer("0.1.4", "0.1.4"));
        assert!(!newer("0.1.3", "0.1.4"));
        assert!(!newer("0.2.0-beta", "0.1.4"));
        assert!(!newer("latest", "0.1.4"));
    }

    #[test]
    fn release_must_come_from_the_project() {
        let described = |url: &str| {
            json!({ "tag_name": "v9.0.0", "assets": [
                { "name": "notes.txt", "browser_download_url": format!("{DOWNLOADS}v9.0.0/notes.txt"), "size": 1 },
                { "name": ARCHIVE, "browser_download_url": url, "size": 1234 },
            ] })
        };
        let good = format!("{DOWNLOADS}v9.0.0/{ARCHIVE}");
        let release = release_of(&described(&good)).expect("release");
        assert_eq!(
            (release.version.as_str(), release.url.as_str(), release.size),
            ("9.0.0", good.as_str(), 1234)
        );
        assert!(release_of(&described("https://example.com/Guitab.zip")).is_none());
        assert!(release_of(&json!({ "tag_name": "v9.0.0", "assets": [] })).is_none());
    }

    #[test]
    fn copy_keeps_what_the_target_holds_besides() {
        let base = std::env::temp_dir().join(format!("guitab-update-test-{}", std::process::id()));
        let (from, to) = (base.join("from"), base.join("to"));
        std::fs::create_dir_all(from.join("vendor")).unwrap();
        std::fs::create_dir_all(to.join("vendor/bank")).unwrap();
        std::fs::write(from.join("app.js"), "new").unwrap();
        std::fs::write(from.join("vendor/lib.js"), "lib").unwrap();
        std::fs::write(to.join("app.js"), "old").unwrap();
        std::fs::write(to.join("vendor/bank/sound.sf2"), "bank").unwrap();
        copy_tree(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("app.js")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(to.join("vendor/lib.js")).unwrap(), "lib");
        assert_eq!(
            std::fs::read_to_string(to.join("vendor/bank/sound.sf2")).unwrap(),
            "bank"
        );
        let _ = std::fs::remove_dir_all(base);
    }
}
