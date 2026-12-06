//! Compares `guitab build` with reference results.
//!
//! `GUITAB_GOLDEN` names a directory holding `cases/*.json`
//! (`{"analysis": path, "options": {...}, "expected": {...}}`) and `edits/*.json`
//! (`{"analysis", "options", "steps": [{"op", ...expected state}]}`). Without it the
//! tests pass without checking anything. Run with `--nocapture` for the per-field report.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use serde_json::{json, Value};

const TITLE: &str = "Titre d'essai";

fn golden() -> Option<PathBuf> {
    std::env::var_os("GUITAB_GOLDEN")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect("readable file")).expect("valid JSON")
}

/// Runs `guitab build` and returns its output lines as JSON.
fn run(case: &Value, out: &Path, edits: Option<&Path>) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_guitab"));
    command
        .arg("build")
        .args(["--analysis", case["analysis"].as_str().expect("analysis path")])
        .args(["--options", &case["options"].to_string()])
        .args(["--title", TITLE])
        .arg("--out")
        .arg(out);
    if let Some(edits) = edits {
        command.arg("--edits").arg(edits);
    }
    let output = command.output().expect("guitab runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Runs `work` over `items` on all cores.
fn parallel<T: Sync>(items: &[T], work: impl Fn(usize, &T) + Sync) {
    let next = Mutex::new(0usize);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let i = {
                    let mut next = next.lock().unwrap();
                    *next += 1;
                    *next - 1
                };
                let Some(item) = items.get(i) else { break };
                work(i, item);
            });
        }
    });
}

struct Report {
    mismatches: BTreeMap<String, Vec<String>>,
    failed: Vec<String>,
}

impl Report {
    fn check(&mut self, name: &str, field: &str, expected: &Value, got: &Value) -> bool {
        let same = match (expected.as_f64(), got.as_f64()) {
            (Some(a), Some(b)) => a == b,
            _ => expected == got,
        };
        if !same {
            self.mismatches
                .entry(field.to_string())
                .or_default()
                .push(name.to_string());
            if !self.failed.iter().any(|f| f == name) {
                self.failed.push(name.to_string());
            }
        }
        same
    }

    fn print(&self, what: &str, total: usize) {
        println!("{what}: {} identical / {total}", total - self.failed.len());
        for (field, names) in &self.mismatches {
            println!(
                "  {field}: {} mismatches (e.g. {})",
                names.len(),
                names[..names.len().min(4)].join(", ")
            );
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guitab-golden-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[test]
fn cases() {
    let Some(golden) = golden() else {
        println!("GUITAB_GOLDEN is not set: nothing compared");
        return;
    };
    let paths = files(&golden.join("cases"));
    let report = Mutex::new(Report {
        mismatches: BTreeMap::new(),
        failed: Vec::new(),
    });
    parallel(&paths, |i, path| {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let case = read(path);
        let out = temp_dir(&format!("case-{i}"));
        let lines = run(&case, &out, None);
        let result = lines.first().cloned().unwrap_or(Value::Null);
        let notes = std::fs::read(out.join("notes.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        let alphatex_file = std::fs::read_to_string(out.join("tab.alphatex")).unwrap_or_default();
        let ascii_file = std::fs::read_to_string(out.join("tab.txt")).unwrap_or_default();
        let midi = std::fs::read(out.join("tab.mid")).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&out);

        let mut report = report.lock().unwrap();
        let expected = &case["expected"];
        if expected.is_null() {
            let fails = result.get("error").is_some();
            report.check(&name, "expected_error", &json!(true), &json!(fails));
            return;
        }
        if result.get("schema") != Some(&json!(2)) {
            report.check(&name, "no_result", &json!(true), &json!(false));
            return;
        }
        for field in [
            "bpm",
            "ternary",
            "meter",
            "capo",
            "key",
            "notes",
            "bars",
            "highest_fret",
            "start_time",
            "source",
            "mode_used",
            "bar_slots",
            "max_fret",
            "has_percussion",
            "instruments",
            "alphatex",
        ] {
            report.check(&name, field, &expected[field], &result[field]);
        }
        report.check(&name, "tuning", &expected["tuning"], &result["tuning"]["id"]);
        report.check(
            &name,
            "difficulty",
            &expected["difficulty"],
            &result["difficulty"]["level"],
        );
        for field in ["attacks_per_second", "big_jumps", "fast_moves"] {
            report.check(&name, field, &expected[field], &result["difficulty"][field]);
        }
        report.check(
            &name,
            "melody_from",
            &expected["melody_from"],
            &result["voices"]["melody_from"],
        );
        report.check(
            &name,
            "bass_from",
            &expected["bass_from"],
            &result["voices"]["bass_from"],
        );
        for (theirs, ours) in [
            ("allegees", "dropped"),
            ("liaisons", "slurs"),
            ("glisses", "slides"),
            ("harmoniques", "harmonics"),
            ("frappes", "dead_notes"),
            ("principale", "lead_notes"),
            ("accords_roules", "rolled_chords"),
            ("notes_melodie", "melody_notes"),
            ("notes_basse", "bass_notes"),
            ("octave", "octave"),
        ] {
            match expected["counts"].get(theirs) {
                Some(count) => report.check(&name, &format!("counts.{ours}"), count, &result["voices"][ours]),
                // a count the reference did not produce reads as zero (octave: null)
                None if ours == "octave" => report.check(&name, "counts.octave", &Value::Null, &result["voices"][ours]),
                None => report.check(&name, &format!("counts.{ours}"), &json!(0), &result["voices"][ours]),
            };
        }
        let warnings = result["warnings"].as_array().map_or(0, Vec::len);
        report.check(&name, "n_warnings", &expected["n_warnings"], &json!(warnings));
        let body = result["ascii"]
            .as_str()
            .unwrap_or("")
            .split('\n')
            .skip(3)
            .collect::<Vec<_>>()
            .join("\n");
        report.check(&name, "ascii_body", &expected["ascii_body"], &json!(body));
        let header_lines = result["ascii"].as_str().unwrap_or("").split('\n').take(3).count();
        report.check(&name, "ascii_header", &json!(3), &json!(header_lines));
        let tab: Vec<Value> = notes
            .as_ref()
            .and_then(|n| n["notes"].as_array())
            .map(|rows| {
                rows.iter()
                    .map(|n| {
                        json!([
                            n["slot"],
                            n["duration"],
                            n["pitch"],
                            n["role"],
                            n["string"],
                            n["fret"],
                            n["rolled"],
                            n["harmonic"].as_bool().unwrap_or(false) as i32,
                            n["dead"].as_bool().unwrap_or(false) as i32,
                            n["link"]
                        ])
                    })
                    .collect()
            })
            .unwrap_or_default();
        report.check(&name, "tab", &expected["tab"], &Value::Array(tab));
        // written files hold the same text as the result, with \n line endings
        report.check(&name, "file.alphatex", &result["alphatex"], &json!(alphatex_file));
        report.check(&name, "file.txt", &result["ascii"], &json!(ascii_file));
        report.check(&name, "file.mid", &json!(true), &json!(midi.starts_with(b"MThd")));
    });
    let report = report.into_inner().unwrap();
    report.print("cases", paths.len());
    assert!(
        report.failed.is_empty(),
        "{} of {} cases differ",
        report.failed.len(),
        paths.len()
    );
}

#[test]
fn edit_sequences() {
    let Some(golden) = golden() else {
        println!("GUITAB_GOLDEN is not set: nothing compared");
        return;
    };
    let paths = files(&golden.join("edits"));
    let report = Mutex::new(Report {
        mismatches: BTreeMap::new(),
        failed: Vec::new(),
    });
    parallel(&paths, |i, path| {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let case = read(path);
        let steps = case["steps"].as_array().cloned().unwrap_or_default();
        let out = temp_dir(&format!("edits-{i}"));
        let ops: Vec<Value> = steps.iter().map(|s| s["op"].clone()).collect();
        let ops_file = out.join("ops.json");
        std::fs::write(&ops_file, Value::Array(ops).to_string()).expect("ops file");
        let lines = run(&case, &out, Some(&ops_file));
        let _ = std::fs::remove_dir_all(&out);

        let mut report = report.lock().unwrap();
        report.check(&name, "lines", &json!(steps.len() + 1), &json!(lines.len()));
        for (k, step) in steps.iter().enumerate() {
            let got = lines.get(k + 1).cloned().unwrap_or(Value::Null);
            for field in ["edits", "can_undo", "can_redo", "notes", "beat", "alphatex"] {
                report.check(&name, &format!("step{k}.{field}"), &step[field], &got[field]);
            }
        }
    });
    let report = report.into_inner().unwrap();
    report.print("edit sequences", paths.len());
    assert!(
        report.failed.is_empty(),
        "{} of {} edit sequences differ",
        report.failed.len(),
        paths.len()
    );
}
