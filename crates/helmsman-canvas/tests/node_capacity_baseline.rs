//! The suite that holds the Skipper's baseline (PERFORMANCE.md, "The suite
//! that holds the baseline"), the half of it that needs no board:
//!
//! - scripts/node-capacity-baseline.json names every rung the ladder runs,
//!   with the lines the procedure asks for.
//! - Each kept baseline report (tests/fixtures/node-capacity/<rung>/
//!   report.json, the runs the lines were drawn from) is within its own
//!   lines, and a copy made worse in one number crosses that number's line
//!   and no other.
//! - `check` (scripts/node-capacity-bench.py) gives a line for every pass
//!   line, exits 1 when one is crossed or its path is not in the report, and
//!   refuses to judge a rung the baseline does not name or a run too short.
//! - `report` works out the share of loops done in one scan and over twenty,
//!   the share of late scans, and what the simulated devices saw, from the
//!   files a watched rung leaves.
//!
//! Nothing here reaches a device or reads a clock: every run is the script
//! on files in a folder of the test's own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

/// The rungs `make node-bench-check` runs (scripts/node-capacity-ladder.sh).
const RUNGS: [&str; 7] = ["real", "sim4", "sim8", "sim16", "refuse", "silent", "hammer"];
/// The rungs with half of their simulated devices away.
const AWAY: [&str; 2] = ["refuse", "silent"];
/// The node's internal heap, as every kept sample reports it.
const HEAP_BYTES: f64 = 294_912.0;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn baseline_path() -> PathBuf {
    repo().join("scripts/node-capacity-baseline.json")
}

fn fixture(rung: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/node-capacity")
        .join(rung)
}

/// The interpreter the bench is written for: Apple's on a Mac (the script's
/// own header says why), `python3` from the PATH elsewhere.
fn python() -> Option<PathBuf> {
    let apple = Path::new("/usr/bin/python3");
    if apple.exists() {
        return Some(apple.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("python3"))
        .find(|p| p.is_file())
}

/// The interpreter, or a printed reason and `None`: the caller returns.
fn python_or_skip(test: &str) -> Option<PathBuf> {
    let found = python();
    if found.is_none() {
        println!("{test}: skipped, no python3 at /usr/bin/python3 or on the PATH");
    }
    found
}

fn bench(py: &Path) -> Command {
    let mut c = Command::new(py);
    c.current_dir(repo())
        .arg("-I")
        .arg("scripts/node-capacity-bench.py")
        // A check or a report asks nothing of a Skipper; were one to try,
        // it would find nobody there.
        .env("NODE", "127.0.0.1:1")
        .env_remove("NODE_TOKEN")
        .stdin(Stdio::null());
    c
}

/// A folder of this test's own, removed when it goes.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "helmsman-node-baseline-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        Self(dir)
    }

    /// A rung's folder holding `report` as its report.json.
    fn rung(&self, name: &str, report: &Value) -> PathBuf {
        let dir = self.0.join(name);
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        write_json(&dir.join("report.json"), report);
        dir
    }

    fn file(&self, name: &str, value: &Value) -> PathBuf {
        let path = self.0.join(name);
        write_json(&path, value);
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_json(path: &Path, value: &Value) {
    let text = serde_json::to_string_pretty(value).unwrap();
    std::fs::write(path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn baseline() -> Value {
    read_json(&baseline_path())
}

fn kept_report(rung: &str) -> Value {
    read_json(&fixture(rung).join("report.json"))
}

/// The value at a dotted path, if every step of it is there.
fn dig<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |at, key| at.get(key))
}

fn number(value: &Value, path: &str) -> f64 {
    dig(value, path)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("no number at {path} in {value}"))
}

/// Puts `new` at a dotted path whose parents are there.
fn put(value: &mut Value, path: &str, new: Value) {
    let (parents, last) = path.rsplit_once('.').map_or((None, path), |(p, l)| (Some(p), l));
    let mut at = value;
    for key in parents.into_iter().flat_map(|p| p.split('.')) {
        at = at
            .get_mut(key)
            .unwrap_or_else(|| panic!("no {key} on the way to {path}"));
    }
    at.as_object_mut()
        .unwrap_or_else(|| panic!("{path}: its parent is not an object"))
        .insert(last.to_owned(), new);
}

/// The pass lines of one rung of a baseline: (kind, path, limit).
fn lines_of(baseline: &Value, rung: &str) -> Vec<(&'static str, String, f64)> {
    let mut lines = Vec::new();
    for kind in ["max", "min"] {
        let Some(of_kind) = dig(baseline, &format!("rungs.{rung}")).and_then(|r| r.get(kind)) else {
            continue;
        };
        for (path, limit) in of_kind
            .as_object()
            .unwrap_or_else(|| panic!("{rung}.{kind} is not an object"))
        {
            let limit = limit
                .as_f64()
                .unwrap_or_else(|| panic!("{rung}.{kind}.{path} is not a number"));
            lines.push((kind, path.clone(), limit));
        }
    }
    lines
}

/// What one `check` said.
struct Verdict {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Verdict {
    fn said(&self) -> String {
        format!(
            "exit {:?}\nstdout:\n{}\nstderr:\n{}",
            self.code, self.stdout, self.stderr
        )
    }

    /// The lines that give a verdict on a pass line: (crossed, the line).
    fn judged(&self) -> Vec<(bool, &str)> {
        self.stdout
            .lines()
            .filter_map(|line| match line.split_whitespace().next() {
                Some("ok") => Some((false, line)),
                Some("FAIL") => Some((true, line)),
                _ => None,
            })
            .collect()
    }

    /// The paths of the lines with this verdict. A line names its path as a
    /// word of its own.
    fn paths(&self, crossed: bool, of: &[(&'static str, String, f64)]) -> BTreeSet<String> {
        self.judged()
            .into_iter()
            .filter(|(c, _)| *c == crossed)
            .map(|(_, line)| {
                of.iter()
                    .map(|(_, path, _)| path)
                    .filter(|path| line.split_whitespace().any(|word| word == path.as_str()))
                    .max_by_key(|path| path.len())
                    .unwrap_or_else(|| panic!("a verdict names no pass line: {line:?}\n{}", self.said()))
                    .clone()
            })
            .collect()
    }

    /// A refusal to judge: an error exit, a reason, and no verdict on any
    /// line that could be read as one.
    fn assert_refused(&self, why: &str) {
        assert!(
            matches!(self.code, Some(code) if code != 0),
            "{why}: not an error exit\n{}",
            self.said()
        );
        assert!(
            self.judged().is_empty(),
            "{why}: lines were judged all the same\n{}",
            self.said()
        );
        assert!(
            !self.stderr.trim().is_empty(),
            "{why}: refused without a word\n{}",
            self.said()
        );
        assert!(
            !self.stderr.contains("Traceback"),
            "{why}: a stack trace, not a reason\n{}",
            self.said()
        );
    }
}

fn check(py: &Path, rung: &Path, baseline: &Path, name: Option<&str>) -> Verdict {
    let mut c = bench(py);
    c.arg("check")
        .arg("--rung")
        .arg(rung)
        .arg("--baseline")
        .arg(baseline);
    if let Some(name) = name {
        c.args(["--name", name]);
    }
    let out = c.output().unwrap_or_else(|e| panic!("{}: {e}", py.display()));
    Verdict {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn set(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_owned()).collect()
}

// ---- the baseline file ----

#[test]
fn the_baseline_names_every_ladder_rung_with_the_lines_the_procedure_asks_for() {
    let baseline = baseline();
    let named: BTreeSet<&str> = baseline["rungs"]
        .as_object()
        .expect("the baseline has no rungs")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        named,
        RUNGS.into_iter().collect(),
        "the rungs with pass lines, against the ladder's"
    );
    for part in ["image", "date", "seconds_per_rung", "devices"] {
        assert!(
            dig(&baseline, &format!("measured.{part}")).is_some(),
            "the baseline does not say what it was measured on: measured.{part}"
        );
    }
    for rung in RUNGS {
        let lines = lines_of(&baseline, rung);
        let has = |kind: &str, path: &str| lines.iter().any(|(k, p, _)| *k == kind && p == path);
        assert_eq!(
            dig(&baseline, &format!("rungs.{rung}.seconds_min")),
            Some(&json!(1700)),
            "{rung}: a half-hour rung, less the little a watch runs short"
        );
        let mut wanted = vec![
            "exec_us.mean",
            "exec_us.max",
            "late_scans_pct",
            "late_us_max",
            "loop_pct.over_20_scans",
            "loop_ms.lost",
            "unanswered",
        ];
        if rung != "real" {
            wanted.extend(["sim.reconnects", "sim.resent_pct"]);
        }
        // A loop is given up at 3 s, which twice `refuse`'s worst is past.
        if rung != "refuse" {
            wanted.push("loop_ms.worst");
        }
        for path in wanted {
            assert!(has("max", path), "{rung}: no max line for {path}");
        }
        assert!(
            has("max", "heap_used_max") || has("max", "heap_external_used_max"),
            "{rung}: no line on the heap"
        );
        let loops = lines
            .iter()
            .find(|(k, p, _)| *k == "min" && p == "loops")
            .unwrap_or_else(|| panic!("{rung}: no min line for loops"));
        assert!(loops.2 >= 1.0, "{rung}: a run that measured no loop would pass");
        // An internal heap line at or past the whole heap holds nothing.
        if let Some((_, _, limit)) = lines.iter().find(|(_, p, _)| p == "heap_used_max") {
            assert!(*limit < HEAP_BYTES, "{rung}: the heap line is the whole heap");
        }
        // The rungs with devices away lose those devices' loops: a rung
        // that lost none did not take them away.
        if AWAY.contains(&rung) {
            assert!(
                has("min", "loop_ms.lost"),
                "{rung}: nothing says its devices were away"
            );
        }
        // The scan's mean is held within a quarter of what was measured.
        let measured = number(&kept_report(rung), "exec_us.mean");
        let line = lines
            .iter()
            .find(|(k, p, _)| *k == "max" && p == "exec_us.mean")
            .unwrap()
            .2;
        assert!(
            line >= measured && line <= measured * 1.25 + 1e-9,
            "{rung}: scan mean line {line} against {measured} measured"
        );
    }
}

#[test]
fn every_kept_baseline_report_is_within_its_own_pass_lines() {
    let Some(py) = python_or_skip("every_kept_baseline_report_is_within_its_own_pass_lines") else {
        return;
    };
    let baseline = baseline();
    for rung in RUNGS {
        let report = kept_report(rung);
        assert_eq!(report["rung"], rung, "the kept report under {rung}");
        assert!(
            number(&report, "seconds") >= 1700.0,
            "{rung}: the kept report is no half-hour run"
        );
        let lines = lines_of(&baseline, rung);
        // No --name: the report says which rung it is.
        let got = check(&py, &fixture(rung), &baseline_path(), None);
        assert_eq!(got.code, Some(0), "{rung}\n{}", got.said());
        assert_eq!(
            got.paths(false, &lines),
            lines.iter().map(|(_, p, _)| p.clone()).collect(),
            "{rung}: an ok for every pass line\n{}",
            got.said()
        );
        assert_eq!(
            got.judged().len(),
            lines.len(),
            "{rung}: one verdict a pass line\n{}",
            got.said()
        );
        assert!(
            got.paths(true, &lines).is_empty(),
            "{rung}: a line crossed by its own baseline\n{}",
            got.said()
        );
    }
}

/// One way a rung gets worse: the path it shows in, and the new value from
/// the baseline's.
struct Worse {
    what: &'static str,
    path: &'static str,
    to: fn(f64) -> f64,
}

/// The ways every rung can get worse, each past any margin the procedure
/// allows (PERFORMANCE.md, "The pass lines").
const WORSE: [Worse; 9] = [
    Worse {
        what: "the scan's mean up 30 %",
        path: "exec_us.mean",
        to: |v| v * 1.3,
    },
    Worse {
        what: "the scan's worst three times as long",
        path: "exec_us.max",
        to: |v| v * 3.0,
    },
    Worse {
        what: "three times the late scans (90 where there were none)",
        path: "late_scans_pct",
        to: |v| (v * 3.0).max(0.05),
    },
    Worse {
        what: "the latest scan three times as late",
        path: "late_us_max",
        to: |v| v * 3.0,
    },
    Worse {
        what: "three times the loops over 20 scans (1 in 200 where there were none)",
        path: "loop_pct.over_20_scans",
        to: |v| (v * 3.0).max(0.5),
    },
    Worse {
        what: "half the samples unanswered",
        path: "unanswered",
        to: |_| 900.0,
    },
    Worse {
        what: "no loop measured",
        path: "loops",
        to: |_| 0.0,
    },
    Worse {
        what: "two loops in five of the baseline's",
        path: "loops",
        to: |v| (v * 0.4).floor(),
    },
    Worse {
        what: "twice the baseline's unanswered samples and three more",
        path: "unanswered",
        to: |v| v * 2.0 + 3.0,
    },
];

/// A copy of `rung`'s kept report with one number changed is checked: the
/// run fails, and the crossed lines are exactly `crossed`.
fn assert_crosses(py: &Path, rung: &str, what: &str, change: impl FnOnce(&mut Value), crossed: &[&str]) {
    let baseline = baseline();
    let lines = lines_of(&baseline, rung);
    let mut report = kept_report(rung);
    change(&mut report);
    let scratch = Scratch::new();
    let dir = scratch.rung(rung, &report);
    let got = check(py, &dir, &baseline_path(), None);
    assert_eq!(got.code, Some(1), "{rung}, {what}\n{}", got.said());
    assert_eq!(
        got.paths(true, &lines),
        set(crossed),
        "{rung}, {what}: the lines crossed\n{}",
        got.said()
    );
    assert_eq!(
        got.judged().len(),
        lines.len(),
        "{rung}, {what}: one verdict a pass line\n{}",
        got.said()
    );
}

#[test]
fn a_baseline_report_made_worse_in_one_number_crosses_that_line_alone() {
    let Some(py) = python_or_skip("a_baseline_report_made_worse_in_one_number_crosses_that_line_alone")
    else {
        return;
    };
    for rung in RUNGS {
        for worse in &WORSE {
            let now = (worse.to)(number(&kept_report(rung), worse.path));
            assert_crosses(
                &py,
                rung,
                worse.what,
                |r| put(r, worse.path, json!(now)),
                &[worse.path],
            );
        }
    }
}

#[test]
fn a_scan_mean_a_fifth_over_the_baseline_is_still_within_its_line() {
    let Some(py) = python_or_skip("a_scan_mean_a_fifth_over_the_baseline_is_still_within_its_line") else {
        return;
    };
    for rung in RUNGS {
        let mut report = kept_report(rung);
        let mean = number(&report, "exec_us.mean") * 1.2;
        put(&mut report, "exec_us.mean", json!(mean));
        let scratch = Scratch::new();
        let got = check(&py, &scratch.rung(rung, &report), &baseline_path(), None);
        assert_eq!(got.code, Some(0), "{rung}, scan mean {mean}\n{}", got.said());
    }
}

#[test]
fn a_lost_loop_on_a_device_that_is_up_fails_the_rung() {
    let Some(py) = python_or_skip("a_lost_loop_on_a_device_that_is_up_fails_the_rung") else {
        return;
    };
    for rung in RUNGS {
        let lost = number(&kept_report(rung), "loop_ms.lost");
        if AWAY.contains(&rung) {
            // Seven devices are away; the eighth loop past theirs is a
            // healthy device's.
            assert_crosses(
                &py,
                rung,
                "eight loops lost beyond the absent devices'",
                |r| put(r, "loop_ms.lost", json!(lost + 8.0)),
                &["loop_ms.lost"],
            );
            assert_crosses(
                &py,
                rung,
                "no loop lost: the devices never went away",
                |r| put(r, "loop_ms.lost", json!(0)),
                &["loop_ms.lost"],
            );
        } else {
            assert!(lost < 0.5, "{rung}: every device is up in its baseline");
            assert_crosses(
                &py,
                rung,
                "one loop lost",
                |r| put(r, "loop_ms.lost", json!(1)),
                &["loop_ms.lost"],
            );
        }
    }
}

#[test]
fn a_worst_loop_three_times_the_baseline_fails_the_rung() {
    let Some(py) = python_or_skip("a_worst_loop_three_times_the_baseline_fails_the_rung") else {
        return;
    };
    for rung in RUNGS {
        // `refuse` has no such line: see the baseline's own note.
        if rung == "refuse" {
            continue;
        }
        let worst = number(&kept_report(rung), "loop_ms.worst") * 3.0;
        assert_crosses(
            &py,
            rung,
            "the worst loop three times as long",
            |r| put(r, "loop_ms.worst", json!(worst)),
            &["loop_ms.worst"],
        );
    }
}

#[test]
fn a_heap_that_grew_fails_the_rung() {
    let Some(py) = python_or_skip("a_heap_that_grew_fails_the_rung") else {
        return;
    };
    let baseline = baseline();
    for rung in RUNGS {
        let lines = lines_of(&baseline, rung);
        if lines.iter().any(|(_, p, _)| p == "heap_used_max") {
            assert_crosses(
                &py,
                rung,
                "the internal heap full",
                |r| put(r, "heap_used_max", json!(HEAP_BYTES)),
                &["heap_used_max"],
            );
        } else {
            let external = number(&kept_report(rung), "heap_external_used_max") * 1.5;
            assert_crosses(
                &py,
                rung,
                "half as much PSRAM again",
                |r| put(r, "heap_external_used_max", json!(external)),
                &["heap_external_used_max"],
            );
        }
    }
}

#[test]
fn simulated_devices_that_reconnect_or_resend_three_times_as_much_fail_the_rung() {
    let Some(py) =
        python_or_skip("simulated_devices_that_reconnect_or_resend_three_times_as_much_fail_the_rung")
    else {
        return;
    };
    for rung in RUNGS.into_iter().filter(|r| *r != "real") {
        let report = kept_report(rung);
        let reconnects = (number(&report, "sim.reconnects") * 3.0).max(30.0);
        assert_crosses(
            &py,
            rung,
            "three times the reconnects (30 where there were none)",
            |r| put(r, "sim.reconnects", json!(reconnects)),
            &["sim.reconnects"],
        );
        let resent = (number(&report, "sim.resent_pct") * 3.0).max(0.1);
        assert_crosses(
            &py,
            rung,
            "three times the replies sent again (1 in 1000 where there were none)",
            |r| put(r, "sim.resent_pct", json!(resent)),
            &["sim.resent_pct"],
        );
        // The simulator's own file went missing: nothing says how its
        // devices fared, and that is not a pass.
        assert_crosses(
            &py,
            rung,
            "no word from the simulated devices",
            |r| {
                r.as_object_mut().unwrap().remove("sim");
            },
            &["sim.reconnects", "sim.resent_pct"],
        );
    }
}

// ---- check, on lines of the test's own ----

/// A baseline of one rung, `r`.
fn one_rung(lines: &Value) -> Value {
    json!({ "rungs": { "r": lines } })
}

#[test]
fn a_number_at_its_limit_is_within_the_line_and_one_past_it_is_not() {
    let Some(py) = python_or_skip("a_number_at_its_limit_is_within_the_line_and_one_past_it_is_not") else {
        return;
    };
    let scratch = Scratch::new();
    let report = json!({
        "rung": "r",
        "seconds": 1800,
        "late_scans": 18,
        "loops": 5000,
        "exec_us": { "mean": 547.5, "max": 1829.0 },
        "loop_ms": { "lost": 0, "hist_scans": { "h1": 4000 } },
    });
    let dir = scratch.rung("r", &report);

    let at_the_limit = one_rung(&json!({
        "seconds_min": 1800,
        "max": { "late_scans": 18, "exec_us.mean": 547.5, "loop_ms.lost": 0, "loop_ms.hist_scans.h1": 4000 },
        "min": { "loops": 5000, "exec_us.max": 1829.0 },
    }));
    let got = check(&py, &dir, &scratch.file("at.json", &at_the_limit), None);
    assert_eq!(got.code, Some(0), "every number at its limit\n{}", got.said());
    assert_eq!(got.judged().len(), 6, "one verdict a pass line\n{}", got.said());
    assert!(got.judged().iter().all(|(crossed, _)| !crossed), "{}", got.said());

    // Each line in turn drawn just inside the number; the rest stay put.
    let tighter = [
        ("max", "late_scans", json!(17)),
        ("max", "exec_us.mean", json!(547.4)),
        ("max", "loop_ms.hist_scans.h1", json!(3999)),
        ("min", "loops", json!(5001)),
        ("min", "exec_us.max", json!(1829.5)),
    ];
    for (kind, path, limit) in tighter {
        let mut baseline = at_the_limit.clone();
        baseline["rungs"]["r"][kind][path] = limit.clone();
        let lines = lines_of(&baseline, "r");
        let got = check(&py, &dir, &scratch.file("past.json", &baseline), None);
        assert_eq!(got.code, Some(1), "{kind} {path} {limit}\n{}", got.said());
        assert_eq!(
            got.paths(true, &lines),
            set(&[path]),
            "{kind} {path} {limit}: the lines crossed\n{}",
            got.said()
        );
        assert_eq!(
            got.judged().len(),
            6,
            "{kind} {path} {limit}: the other lines are still judged\n{}",
            got.said()
        );
    }
}

#[test]
fn a_pass_line_on_a_path_the_report_does_not_have_fails() {
    let Some(py) = python_or_skip("a_pass_line_on_a_path_the_report_does_not_have_fails") else {
        return;
    };
    let scratch = Scratch::new();
    let dir = scratch.rung("r", &kept_report("real"));
    // The real rung's report has no `sim`; nor has any a `nope`.
    for (kind, path) in [
        ("max", "sim.reconnects"),
        ("min", "sim.requests"),
        ("max", "nope"),
        ("min", "nope.deeper.still"),
        ("max", "loop_ms.hist_scans.h99"),
    ] {
        let mut lines =
            json!({ "seconds_min": 1700, "max": { "exec_us.mean": 1000 }, "min": { "loops": 1 } });
        lines[kind][path] = json!(5);
        let baseline = one_rung(&lines);
        let got = check(&py, &dir, &scratch.file("b.json", &baseline), Some("r"));
        assert_eq!(got.code, Some(1), "{kind} {path:?}\n{}", got.said());
        assert_eq!(
            got.paths(true, &lines_of(&baseline, "r")),
            set(&[path]),
            "{kind} {path:?}: the lines crossed\n{}",
            got.said()
        );
        assert_eq!(
            got.judged().len(),
            3,
            "{kind} {path:?}: the lines that are there are still judged\n{}",
            got.said()
        );
    }
}

#[test]
fn a_pass_line_on_a_path_that_runs_through_a_number_fails_like_any_missing_path() {
    let Some(py) =
        python_or_skip("a_pass_line_on_a_path_that_runs_through_a_number_fails_like_any_missing_path")
    else {
        return;
    };
    let scratch = Scratch::new();
    let dir = scratch.rung("r", &kept_report("sim4"));
    // A slip of the hand in the baseline: one key too many.
    for (kind, path) in [
        ("max", "exec_us.mean.max"),
        ("min", "loops.count"),
        ("max", "rung.name"),
    ] {
        let mut lines =
            json!({ "seconds_min": 1700, "max": { "exec_us.mean": 1000 }, "min": { "loops": 1 } });
        lines[kind][path] = json!(5);
        let baseline = one_rung(&lines);
        let got = check(&py, &dir, &scratch.file("b.json", &baseline), Some("r"));
        assert_eq!(got.code, Some(1), "{kind} {path}\n{}", got.said());
        assert!(
            !got.stderr.contains("Traceback"),
            "{kind} {path}: a stack trace, not a verdict\n{}",
            got.said()
        );
        assert_eq!(
            got.paths(true, &lines_of(&baseline, "r")),
            set(&[path]),
            "{kind} {path}: the lines crossed\n{}",
            got.said()
        );
    }
}

#[test]
fn a_rung_the_baseline_does_not_name_is_refused_not_passed() {
    let Some(py) = python_or_skip("a_rung_the_baseline_does_not_name_is_refused_not_passed") else {
        return;
    };
    let scratch = Scratch::new();
    // A new rung, with numbers no line anywhere could object to.
    let mut report = kept_report("real");
    put(&mut report, "rung", json!("sim32"));
    let dir = scratch.rung("sim32", &report);
    let by_its_own_name = check(&py, &dir, &baseline_path(), None);
    by_its_own_name.assert_refused("a report of a rung with no lines");
    assert!(
        by_its_own_name.stderr.contains("sim32"),
        "the refusal does not say which rung\n{}",
        by_its_own_name.said()
    );

    for name in ["sim32", "Real", "real ", "rungs", "sim4.max"] {
        let got = check(&py, &fixture("real"), &baseline_path(), Some(name));
        got.assert_refused(&format!("--name {name:?}"));
    }

    // A baseline with no rung at all.
    let empty = scratch.file("empty.json", &json!({ "rungs": {} }));
    check(&py, &fixture("real"), &empty, None).assert_refused("a baseline of no rungs");
}

#[test]
fn name_picks_the_lines_a_report_is_held_to() {
    let Some(py) = python_or_skip("name_picks_the_lines_a_report_is_held_to") else {
        return;
    };
    let scratch = Scratch::new();
    let baseline = json!({ "rungs": {
        "sim4": { "seconds_min": 1700, "max": { "late_scans": 1000 } },
        "strict": { "seconds_min": 1700, "max": { "late_scans": 1 } },
    }});
    let file = scratch.file("b.json", &baseline);
    // The kept sim4 report had 18 late scans.
    let own = check(&py, &fixture("sim4"), &file, None);
    assert_eq!(own.code, Some(0), "its own lines\n{}", own.said());
    let named = check(&py, &fixture("sim4"), &file, Some("sim4"));
    assert_eq!(named.code, Some(0), "its own lines, by name\n{}", named.said());
    let strict = check(&py, &fixture("sim4"), &file, Some("strict"));
    assert_eq!(strict.code, Some(1), "another rung's lines\n{}", strict.said());
    assert_eq!(
        strict.paths(true, &lines_of(&baseline, "strict")),
        set(&["late_scans"]),
        "{}",
        strict.said()
    );
}

#[test]
fn a_run_shorter_than_the_lines_ask_for_is_refused_whatever_its_numbers() {
    let Some(py) = python_or_skip("a_run_shorter_than_the_lines_ask_for_is_refused_whatever_its_numbers")
    else {
        return;
    };
    let scratch = Scratch::new();
    for rung in RUNGS {
        for seconds in [1699, 600, 1, 0] {
            let mut report = kept_report(rung);
            put(&mut report, "seconds", json!(seconds));
            let got = check(&py, &scratch.rung(rung, &report), &baseline_path(), None);
            got.assert_refused(&format!("{rung} watched for {seconds} s"));
        }
        // And at the least the lines ask for, it is judged.
        let mut report = kept_report(rung);
        put(&mut report, "seconds", json!(1700));
        let got = check(&py, &scratch.rung(rung, &report), &baseline_path(), None);
        assert_eq!(got.code, Some(0), "{rung} watched for 1700 s\n{}", got.said());
    }
    // A short run that is also past its lines is short first: ten minutes
    // of late scans are not held to half an hour's.
    let mut report = kept_report("sim4");
    put(&mut report, "seconds", json!(600));
    put(&mut report, "exec_us.mean", json!(9000));
    check(&py, &scratch.rung("sim4", &report), &baseline_path(), None)
        .assert_refused("a short run past its lines");
}

// ---- report ----

/// One sample of a watched rung, as `watch` writes them to samples.jsonl.
/// `hist` is h1, h2, h20, hmore; the other bins stay empty.
fn sample(t: f64, scans: u64, overruns: u64, hist: [u64; 4]) -> Value {
    let [h1, h2, h20, hmore] = hist;
    json!({
        "t": t,
        "uptime_ms": 44_000,
        "heap": { "external": { "size": 33_554_432, "used": 58_208 }, "peak": 368_528, "size": 294_912, "used": 229_000 },
        "stats": { "held": 0, "last_overrun_ms_ago": 500, "overruns": overruns, "scans": scans },
        "timing": {
            "exec_us": { "max": 700.0, "mean": 500.0, "min": 400.0, "p99": 650.0 },
            "late_us": { "max": 6000.0, "mean": 200.0, "min": 30.0, "p99": 5000.0 },
            "window": 128
        },
        "state": "running",
        "devices": { "moxa": "up", "s01": "up", "s02": "up" },
        "probe": {
            "n": h1 + h2 + h20 + hmore, "lost": 0, "worst": 25,
            "h1": h1, "h2": h2, "h3": 0, "h4": 0, "h5": 0, "h10": 0, "h20": h20, "hmore": hmore
        },
        "worst_by": { "moxa": 25, "s01": 3, "s02": 2 },
        "api_ms": 35.0
    })
}

/// One line of the simulator's `--stats` file: two devices, each with its
/// (connects, requests, resent, longest poll round).
fn sim_line(t: f64, devices: [(u64, u64, u64, f64); 2]) -> Value {
    let one = |(connects, requests, resent, round_max): (u64, u64, u64, f64)| {
        json!({
            "mode": "up", "connects": connects, "requests": requests, "resent": resent,
            "round_max_ms": round_max, "round_mean_ms": 5.0
        })
    };
    json!({ "t": t, "devices": {
        "192.168.33.10:1502": one(devices[0]),
        "192.168.33.10:1503": one(devices[1]),
    }})
}

fn jsonl(path: &Path, lines: &[Value]) {
    let mut text = String::new();
    for line in lines {
        text += &line.to_string();
        text.push('\n');
    }
    std::fs::write(path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

/// A watched rung's folder: 200 s of samples from `FROM` on, in which the
/// node ran 20 000 scans, 250 of them late, and closed 8 000 loops: 7 000
/// in one scan, 500 in two, 372 in 11 to 20 and 128 in more.
const FROM: f64 = 1_000_000_000.0;

fn watched(scratch: &Scratch, name: &str) -> PathBuf {
    let dir = scratch.0.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("watch-from"), "1000000000\n").unwrap();
    jsonl(
        &dir.join("samples.jsonl"),
        &[
            // The counters do not start at nothing: the probe had run its
            // warm-up and more before the watch began.
            sample(FROM + 1.0, 4000, 10, [900, 60, 40, 0]),
            sample(FROM + 100.0, 14_000, 100, [4000, 300, 200, 50]),
            sample(FROM + 201.0, 24_000, 260, [7900, 560, 412, 128]),
        ],
    );
    dir
}

fn report(py: &Path, dir: &Path) -> Value {
    let out = bench(py)
        .arg("report")
        .arg("--rung")
        .arg(dir)
        .output()
        .unwrap_or_else(|e| panic!("{}: {e}", py.display()));
    assert!(
        out.status.success(),
        "report on {}: exit {:?}\nstdout: {}\nstderr: {}",
        dir.display(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    read_json(&dir.join("report.json"))
}

fn assert_near(report: &Value, path: &str, want: f64) {
    let got = number(report, path);
    assert!(
        (got - want).abs() < 1e-6,
        "{path} is {got}, {want} expected\n{report:#}"
    );
}

#[test]
fn a_report_gives_the_share_of_loops_in_one_scan_and_over_twenty_and_of_late_scans() {
    let Some(py) =
        python_or_skip("a_report_gives_the_share_of_loops_in_one_scan_and_over_twenty_and_of_late_scans")
    else {
        return;
    };
    let scratch = Scratch::new();
    let got = report(&py, &watched(&scratch, "plain"));
    // What the watch saw happen, not what the counters stood at.
    assert_near(&got, "scans", 20_000.0);
    assert_near(&got, "late_scans", 250.0);
    assert_near(&got, "loops", 8000.0);
    assert_near(&got, "loop_ms.hist_scans.h1", 7000.0);
    assert_near(&got, "loop_ms.hist_scans.hmore", 128.0);
    // 7 000 of 8 000, 128 of 8 000, 250 of 20 000.
    assert_near(&got, "loop_pct.one_scan", 87.5);
    assert_near(&got, "loop_pct.over_20_scans", 1.6);
    assert_near(&got, "late_scans_pct", 1.25);
    // No simulator ran beside this rung, and the report does not make one up.
    assert!(got.get("sim").is_none(), "a `sim` with no sim.jsonl\n{got:#}");
}

#[test]
fn a_report_of_a_rung_with_simulated_devices_says_how_they_fared_while_it_was_watched() {
    let Some(py) =
        python_or_skip("a_report_of_a_rung_with_simulated_devices_says_how_they_fared_while_it_was_watched")
    else {
        return;
    };
    let scratch = Scratch::new();
    let dir = watched(&scratch, "sims");
    jsonl(
        &dir.join("sim.jsonl"),
        &[
            // Before the watch: the load, with its connections and one
            // long round. None of it is the rung's.
            sim_line(FROM - 30.0, [(1, 10, 0, 9999.0), (1, 10, 5, 0.0)]),
            sim_line(FROM - 20.0, [(2, 500, 0, 2800.0), (1, 500, 10, 12.0)]),
            // While it was watched.
            sim_line(FROM + 5.0, [(2, 1000, 0, 21.0), (1, 1000, 10, 20.0)]),
            sim_line(FROM + 105.0, [(4, 26_000, 40, 40.5), (1, 26_000, 60, 22.0)]),
            sim_line(FROM + 195.0, [(5, 51_000, 100, 23.0), (2, 51_000, 110, 30.0)]),
        ],
    );
    let got = report(&py, &dir);
    // 100 000 requests in the watch, 200 of their replies sent again, four
    // connections made anew, and the longest round the 40.5 ms of the
    // middle line.
    assert_near(&got, "sim.requests", 100_000.0);
    assert_near(&got, "sim.resent_pct", 0.2);
    assert_near(&got, "sim.reconnects", 4.0);
    assert_near(&got, "sim.round_max_ms", 40.5);
    assert_near(&got, "sim.round_mean_ms", 5.0);
    // The node's side of the report is what it is without the simulator.
    assert_near(&got, "loop_pct.one_scan", 87.5);
    assert_near(&got, "loop_pct.over_20_scans", 1.6);
    assert_near(&got, "late_scans_pct", 1.25);

    // And the report is one `check` can hold to lines on those numbers.
    let lines = one_rung(&json!({
        "seconds_min": 100,
        "max": { "loop_pct.over_20_scans": 1.6, "late_scans_pct": 1.25, "sim.reconnects": 4, "sim.resent_pct": 0.2 },
        "min": { "loop_pct.one_scan": 87.5, "loops": 8000 },
    }));
    let within = check(&py, &dir, &scratch.file("b.json", &lines), Some("r"));
    assert_eq!(within.code, Some(0), "{}", within.said());
    assert_eq!(within.judged().len(), 6, "{}", within.said());
}
