#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod arrange;
mod build;
mod codes;
mod edits;
mod fingering;
mod install;
mod jobs;
mod lead;
mod melody;
mod note;
mod num;
mod options;
mod render;
mod server;
mod update;
mod window;
mod worker;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};

use crate::edits::{Change, EditState};
use crate::options::Options;

const USAGE: &str = "\
guitab                       start the application in its own window
guitab --browser             start the local server and open the browser instead
guitab serve [--port N] [--jobs DIR] [--web DIR] [--no-browser]
guitab install [--yes] [--torch cuda|cpu|auto] [--skip-soundfonts] [--dry-run] [--only STEP,STEP] [--jobs DIR]
    installs the analysis engine (Python environment, ffmpeg, sound banks); prints one JSON
    line per event; --yes allows winget to install Python and ffmpeg; --dry-run only
    detects and prints the commands; output of the tools goes to DIR/install.log
guitab update                upgrades the YouTube download module
guitab build --analysis FILE --options JSON|@FILE --out DIR [--title T] [--edits FILE]
    writes tab.txt, tab.alphatex, tab.mid and notes.json into DIR and prints the result
    as one JSON line; with --edits (a JSON list of {\"op\":\"edit\",\"slot\":n,\"frets\":[6],
    \"upper\":bool} | {\"op\":\"undo\"} | {\"op\":\"redo\"}) one more line follows per
    operation, with a \"beat\" field holding the frets of the edited slot";

/// `--name value` pairs and bare `--flags`.
struct Args(Vec<String>);

impl Args {
    fn value(&self, name: &str) -> Option<&str> {
        let at = self.0.iter().position(|a| a == name)?;
        self.0.get(at + 1).map(String::as_str)
    }

    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }
}

/// An edit operation of `build --edits`.
fn change_of(op: &Value) -> Option<Change> {
    match op.get("op")?.as_str()? {
        "undo" => Some(Change::Undo),
        "redo" => Some(Change::Redo),
        "edit" => {
            let slot = op.get("slot")?.as_i64()? as i32;
            let frets = op
                .get("frets")?
                .as_array()?
                .iter()
                .map(|f| f.as_i64().map(|f| f as i32))
                .collect();
            let upper = op.get("upper").and_then(Value::as_bool).unwrap_or(true);
            Some(Change::Set { slot, frets, upper })
        }
        _ => None,
    }
}

fn run_build(args: &Args) -> Result<(), String> {
    let need = |name: &str| args.value(name).ok_or_else(|| format!("missing {name}\n{USAGE}"));
    let analysis_path = PathBuf::from(need("--analysis")?);
    let out = PathBuf::from(need("--out")?);
    let options_text = match need("--options")? {
        text if text.starts_with('@') => std::fs::read_to_string(&text[1..]).map_err(|e| e.to_string())?,
        text => text.to_string(),
    };
    let options: Value = serde_json::from_str(&options_text).map_err(|e| format!("--options: {e}"))?;
    let opts = Options::from_value(&options);
    let title = args.value("--title").map(str::to_string).unwrap_or_else(|| {
        analysis_path
            .parent()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    let analysis = analysis::load_file(&analysis_path)
        .ok_or_else(|| format!("{}: not a readable analysis", analysis_path.display()))?;
    let ops: Vec<Value> = match args.value("--edits") {
        Some(path) => serde_json::from_slice(&std::fs::read(path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("--edits: {e}"))?,
        None => Vec::new(),
    };

    let fail = |error: codes::Message| {
        println!("{}", json!({ "error": error }));
        "build failed".to_string()
    };
    let built = build::build(&analysis, &opts, &title, None, None).map_err(fail)?;
    built.write(&out).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string(&built.result).map_err(|e| e.to_string())?);

    let slot_of = |op: &Value| op.get("slot").and_then(Value::as_i64);
    let first_slot = ops.iter().find_map(slot_of).unwrap_or(0);
    for op in &ops {
        let change = change_of(op).ok_or_else(|| format!("unreadable operation: {op}"))?;
        let state = EditState::load(&out).ok_or("notes.json is missing")?;
        let built = build::build(&analysis, &opts, &title, Some(state), Some(&change)).map_err(fail)?;
        built.write(&out).map_err(|e| e.to_string())?;
        let mut line = serde_json::to_value(&built.result).map_err(|e| e.to_string())?;
        line["beat"] = json!(built.state.beat(slot_of(op).unwrap_or(first_slot) as i32));
        println!("{line}");
    }
    Ok(())
}

/// Application folder: `GUITAB_HOME`, else the closest folder above the executable
/// holding `web/` or `engine/` (so that it also runs from `target/release/`).
fn home() -> PathBuf {
    if let Some(home) = std::env::var_os("GUITAB_HOME") {
        return PathBuf::from(home);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    exe_dir
        .ancestors()
        .find(|dir| dir.join("web").is_dir() || dir.join("engine").is_dir())
        .unwrap_or(&exe_dir)
        .to_path_buf()
}

/// True when a Guitab server already answers on this port.
fn already_running(port: u16) -> bool {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::time::Duration;
    let timeout = Duration::from_millis(1500);
    let Ok(mut stream) = TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if stream
        .write_all(b"GET /api/info HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut reply = Vec::new();
    let _ = stream.take(65536).read_to_end(&mut reply);
    let reply = String::from_utf8_lossy(&reply);
    reply
        .split_once("\r\n\r\n")
        .is_some_and(|(_, body)| serde_json::from_str::<Value>(body).is_ok_and(|info| info["app"] == "guitab"))
}

/// Opens the page in Google Chrome when installed, else in the default browser.
fn open_browser(address: &str) {
    use std::process::Command;
    for var in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        let Some(base) = std::env::var_os(var) else { continue };
        let chrome = PathBuf::from(base).join("Google/Chrome/Application/chrome.exe");
        if chrome.is_file() {
            if Command::new(chrome).arg(address).spawn().is_ok() {
                return;
            }
            break;
        }
    }
    let _ = if cfg!(windows) {
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", address])
            .spawn()
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(address).spawn()
    } else {
        Command::new("xdg-open").arg(address).spawn()
    };
}

const FIRST_PORT: u16 = 8000;

enum Front {
    None,
    Browser,
    Window,
}

/// Starts the server and what shows it. Without `--port`, takes the first free port from
/// 8000; when an instance already answers there, shows that one instead.
fn run_server(args: &Args, front: Front) -> Result<(), String> {
    use std::net::TcpListener;
    let root = home();
    let jobs_dir = args
        .value("--jobs")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("jobs"));
    let web = args
        .value("--web")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("web"));
    // started by the version it replaces: takes over its port once it is gone, and the
    // page still open there reloads itself
    let restarted: Option<u16> = std::env::var(update::RESTARTED).ok().and_then(|port| port.parse().ok());
    std::env::remove_var(update::RESTARTED);
    let front = match front {
        Front::Browser if restarted.is_some() => Front::None,
        front => front,
    };
    let take_over = |port: u16| {
        (0..150)
            .find_map(|_| {
                let bound = TcpListener::bind(("127.0.0.1", port)).ok();
                if bound.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                bound
            })
            .ok_or(format!("port {port} is still in use"))
    };
    let listener = match (args.value("--port"), restarted) {
        (Some(port), restarted) => {
            let port: u16 = port.parse().map_err(|_| "--port: not a port number".to_string())?;
            match restarted {
                Some(_) => take_over(port)?,
                None => TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e}"))?,
            }
        }
        (None, Some(port)) => take_over(port)?,
        (None, None) => {
            if already_running(FIRST_PORT) {
                let address = format!("http://127.0.0.1:{FIRST_PORT}");
                println!("Guitab is already running: {address}");
                match front {
                    Front::None => {}
                    Front::Browser => open_browser(&address),
                    Front::Window => {
                        if !window::focus_existing() {
                            open_browser(&address);
                        }
                    }
                }
                return Ok(());
            }
            (FIRST_PORT..FIRST_PORT + 20)
                .find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
                .ok_or("no free port between 8000 and 8019")?
        }
    };
    let address = format!("http://{}", listener.local_addr().map_err(|e| e.to_string())?);
    let app = server::App::new(&root, jobs_dir, web);
    app.update.clean();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    println!("Guitab is ready: {address}");
    match front {
        Front::Window => {
            let served = app.clone();
            std::thread::spawn(move || {
                if let Err(error) = runtime.block_on(server::serve(served.clone(), listener, std::future::pending())) {
                    served.log(&format!("ERROR server stopped: {error}"));
                }
            });
            let closing = app.clone();
            let error = window::run(&address, open_browser, move || {
                // closing the window stops analyses, then the process
                closing.setup.cancel();
                closing.store.cancel_all();
                for _ in 0..40 {
                    if closing.worker.active.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            });
            // no usable webview: the browser shows the page, the server keeps running
            app.log(&format!("WARNING no window ({error}): opening the browser"));
            open_browser(&address);
            loop {
                std::thread::park();
            }
        }
        other => {
            if matches!(other, Front::Browser) {
                open_browser(&address);
            }
            runtime
                .block_on(server::serve(app, listener, std::future::pending()))
                .map_err(|e| e.to_string())
        }
    }
}

/// `install` and `update`: the built-in setup, from the command line.
fn run_setup(args: &Args, update: bool) -> Result<(), String> {
    let root = home();
    let jobs_dir = args
        .value("--jobs")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("jobs"));
    let web = args
        .value("--web")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("web"));
    let torch = match args.value("--torch") {
        Some(choice) => install::Torch::parse(choice).ok_or("--torch: cuda, cpu or auto")?,
        None => install::Torch::Auto,
    };
    let request = install::Request {
        consent_winget: args.flag("--yes"),
        torch,
        skip_soundfonts: args.flag("--skip-soundfonts"),
        dry_run: args.flag("--dry-run"),
        only: args
            .value("--only")
            .map(|steps| steps.split(',').map(|s| s.trim().to_string()).collect()),
    };
    let setup = install::Setup::new(&root, &web, &jobs_dir, Some(Box::new(|event| println!("{event}"))));
    setup.start();
    let status = if update { setup.update() } else { setup.run(&request) };
    if update {
        println!("{}", json!({ "state": status.state, "error": status.error }));
    }
    match status.state {
        "done" => Ok(()),
        state => Err(format!("setup {state}")),
    }
}

fn main() -> ExitCode {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    let command = if argv.first().is_some_and(|a| !a.starts_with('-')) {
        argv.remove(0)
    } else {
        String::new()
    };
    let args = Args(argv);
    if !command.is_empty() || args.flag("--browser") || args.flag("--help") {
        window::attach_console();
    }
    install::adopt_winget_links();
    let outcome = match command.as_str() {
        "build" => run_build(&args),
        "install" => run_setup(&args, false),
        "update" => run_setup(&args, true),
        "serve" => run_server(
            &args,
            if args.flag("--no-browser") {
                Front::None
            } else {
                Front::Browser
            },
        ),
        "" if args.flag("--help") => {
            println!("{USAGE}");
            Ok(())
        }
        "" if args.flag("--browser") => run_server(&args, Front::Browser),
        "" => run_server(&args, Front::Window),
        _ => Err(USAGE.to_string()),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
