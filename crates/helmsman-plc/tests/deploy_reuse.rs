//! Deploy speed-ups must not move a guard: the requirement tests' verdicts
//! are the same in the same order whatever runs them, a verdict is reused by
//! a deploy only when nothing it depends on differs, the running set's names
//! are what a fresh compile gives, and a store that refuses the commit still
//! gets the old program back. Real sockets, a real store, a runtime
//! scanning on its own thread (the `projects.rs` bench).
#![allow(dead_code)]
#![allow(clippy::many_single_char_names)]
#![allow(clippy::too_many_lines)]
#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use helmsman_iec::{ImageSizes, compile};
use helmsman_io::Value;
use helmsman_io::local::Channels;
use helmsman_plc::api::swap::Scene;
use helmsman_plc::api::{
    Api, Approval, Catalog, Config, Devices, Extras, Limits, Live, MemAudit, MemProposals, ModuleInfo, More,
    Plant, Publisher, Shared, swap,
};
use helmsman_plc::force::{self, Forces};
use helmsman_plc::link::LinkSet;
use helmsman_plc::manifest::ModuleDir;
use helmsman_plc::policy::account::{Accounts, Logins};
use helmsman_plc::policy::pin::{Gate, Pins};
use helmsman_plc::policy::{FLOOR, Policy, Role};
use helmsman_plc::project::Projects;
use helmsman_plc::record::{RecordConfig, Recorder};
use helmsman_plc::spec::Defaults;
use helmsman_plc::store::{ChangeSet, Meta, ModuleFiles, Store};
use helmsman_plc::{Runtime, SignalTable, Window};
use serde_json::{Value as Json, json};

/// Set to `1`, the box exits when its stdin closes: every box a test starts
/// gets it with a piped stdin its handle holds, so the box dies with the
/// test even when the test is killed outright.
const EXIT_WITH_STDIN: &str = "HELMSMAN_EXIT_WITH_STDIN";

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ALICE: &str = "alice-engineer-pw";
const BOB: &str = "bob-operator-pw";
const CAROL: &str = "carol-integrator-pw";

const MANIFEST: &str = "\
name     conveyor
author   Test
scan_ms  2
reads    start
drives   lamp
";

const SOURCE: &str = "
PROGRAM conveyor
VAR_INPUT start : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := start;
END_PROGRAM";

const MAP: &str = "\
in  start bool box di:0
out lamp  bool box do:0 safe=false
out horn  bool box do:1 safe=false
";

/// A function block in one file, used by a PROGRAM in another.
const BLOCKS: &str = "\
FUNCTION_BLOCK Latch
VAR_INPUT set : BOOL; reset : BOOL; END_VAR
VAR_OUTPUT q : BOOL; END_VAR
  q := (q OR set) AND NOT reset;
END_FUNCTION_BLOCK
";

const MAIN: &str = "\
PROGRAM conveyor
VAR_INPUT start : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
VAR l : Latch; END_VAR
  l(set := start, reset := FALSE);
  lamp := l.q;
END_PROGRAM
";

const COUNTER: &str = "\
PROGRAM counter
VAR n : UDINT; END_VAR
  n := n + 1;
END_PROGRAM
";

const SETTINGS: &str = "\
# how the programs run
program conveyor scan_ms=2
program counter  scan_ms=5
";

fn defaults() -> Defaults {
    Defaults {
        period: Duration::from_millis(2),
        i: Window::new(0, 0),
        q: Window::new(0, 0),
        m: 16,
    }
}

fn running_of(source: &str) -> ChangeSet {
    ChangeSet {
        modules: BTreeMap::from([("conveyor".to_string(), ModuleFiles::st(MANIFEST, source))]),
        io_map: Some(MAP.into()),
        calendar: None,
    }
}

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "projects-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn meta() -> Meta {
    Meta {
        author: "Test".into(),
        prompt: String::new(),
        approver: None,
        time_ms: 1,
    }
}

/// The box: a runtime scanning on its own thread, the API with projects
/// and accounts (alice engineer, bob operator, carol integrator) over it,
/// a store whose head is [`running`].
struct Bench {
    api: Option<Api>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    scan: Option<JoinHandle<()>>,
    store: PathBuf,
    state: PathBuf,
    /// Seconds added to the login clock.
    clock: Arc<AtomicU64>,
    table: Arc<Mutex<SignalTable>>,
    /// The input image the last scan ran on, forces applied.
    image: Arc<Mutex<Vec<u8>>>,
    ticks: Arc<AtomicU64>,
}

impl Bench {
    fn new() -> Self {
        Self::with_policy(FLOOR)
    }

    /// A box that runs `source` as its one module, `conveyor`.
    fn with_links() -> Self {
        Self::build(FLOOR, true)
    }

    fn booted(source: &str) -> Self {
        Self::build_from(FLOOR, false, source, source)
    }

    /// A box that runs `runs`, whose recorded running set holds `set`.
    fn split(runs: &str, set: &str) -> Self {
        Self::build_from(FLOOR, false, runs, set)
    }

    fn with_policy(policy: Policy) -> Self {
        Self::build(policy, false)
    }

    /// `links`: run device links as the real binary does, so a deploy may
    /// change the I/O map (its `box` channels are in memory: no device).
    /// Without them `start` is held on.
    #[allow(clippy::too_many_lines)]
    fn build(policy: Policy, links: bool) -> Self {
        Self::build_from(policy, links, SOURCE, SOURCE)
    }

    #[allow(clippy::too_many_lines)]
    fn build_from(policy: Policy, links: bool, runs: &str, set: &str) -> Self {
        let d = defaults();
        let md = ModuleDir::from_text(Path::new("conveyor"), MANIFEST, runs.into(), &d).unwrap();
        let sizes = ImageSizes {
            i: md.spec.i.len,
            q: md.spec.q.len,
            m: md.spec.m,
        };
        let module = md.module(compile(runs, sizes).unwrap()).unwrap();
        let parsed = helmsman_io::text::parse(MAP).unwrap();
        let table = SignalTable::new(&parsed.map, &parsed.safe).unwrap();
        let mut rt = Runtime::with_signals(32, 32, vec![module], &table).unwrap();
        let start = table.index("start").unwrap();
        let modules = vec![
            ModuleInfo::of(
                &rt,
                "conveyor",
                "conveyor".into(),
                runs.into(),
                Some(md.manifest.clone()),
            )
            .unwrap(),
        ];
        let catalog = Catalog {
            signals: Catalog::signals(&table, Some(&parsed.map), &modules),
            modules,
        };
        let store = tmp("store");
        Store::open(&store)
            .unwrap()
            .commit(&running_of(set), &meta())
            .unwrap();
        let state = tmp("state");
        let mut a = Accounts::default();
        a.add("alice", Role::Engineer, ALICE, 1, [1; 16]).unwrap();
        a.add("bob", Role::Operator, BOB, 1, [2; 16]).unwrap();
        a.add("carol", Role::Integrator, CAROL, 1, [3; 16]).unwrap();
        a.save(&state).unwrap();
        let recorder = Recorder::new(&table, RecordConfig::default(), None);
        let (handle, swapper) = swap::channel(Duration::from_secs(5));
        let t0 = Instant::now();
        let clock = Arc::new(AtomicU64::new(0));
        let c = Arc::clone(&clock);
        let now: helmsman_plc::policy::pin::Clock =
            Arc::new(move || t0 + Duration::from_secs(c.load(Ordering::SeqCst)));
        let approval = Approval {
            policy,
            gate: Gate::new(Pins::default(), policy.lockout, Arc::clone(&now)).with_logins(Logins::new(
                state.clone(),
                1,
                policy.lockout,
                now,
            )),
            plant: Plant {
                table: table.clone(),
                i_len: 32,
                q_len: 32,
                defaults: d,
                record: Some(recorder.tap()),
            },
            swap: handle,
        };
        let table = Arc::new(Mutex::new(table));
        let devices = Arc::new(Devices::new(["box".to_string()]));
        let mut approval = approval;
        if links {
            let dv = Arc::clone(&devices);
            let mut set = LinkSet::new(
                Arc::clone(&table),
                Arc::new(helmsman_io::open),
                Arc::new(|| Box::new(Channels::new())),
                Arc::new(move |r: &helmsman_plc::link::LinkReport| dv.set(&r.name, r.error.clone())),
            );
            set.start(&parsed.map).unwrap();
            approval.swap = approval.swap.with_links(Arc::new(Mutex::new(set)));
        }
        let live = Arc::new(Live::default());
        let cfg = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: TOKEN.into(),
            limits: Limits::default(),
            stream_every: Duration::from_millis(20),
            memory: 16,
            log: Arc::new(|_: &str| {}),
        };
        let shared = Shared {
            catalog,
            live: Arc::clone(&live),
            devices,
            audit: Box::new(MemAudit::new(100_000)),
            proposals: Box::new(MemProposals::new(1000)),
            running: Some(running_of(set)),
            snapshots: Some(Mutex::new(Store::open(&store).unwrap())),
            approval: Some(approval),
            chat: None,
        };
        let forces = Arc::new(Forces::default());
        let more = More {
            projects: Some(Projects::in_state_dir(&state).unwrap()),
            forces: Some(Arc::clone(&forces)),
            ..More::default()
        };
        let image = Arc::new(Mutex::new(vec![0u8; 32]));
        let api = Api::start_box(cfg, shared, Extras::default(), None, more).unwrap();
        let addr = api.addr();
        let stop = Arc::new(AtomicBool::new(false));
        let ticks = Arc::new(AtomicU64::new(0));
        let scan = {
            let (stop, table, ticks) = (Arc::clone(&stop), Arc::clone(&table), Arc::clone(&ticks));
            let (forces, image) = (Arc::clone(&forces), Arc::clone(&image));
            let mut publisher = Publisher::new(live, Duration::from_millis(5));
            let mut reader = force::Reader::default();
            let mut scene = Scene {
                calendar: None,
                recorder: Some(recorder),
                wall: None,
            };
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    {
                        let mut t = table.lock().unwrap_or_else(PoisonError::into_inner);
                        // The I/O read: start is held on, the image zero.
                        if !links {
                            t.set_input(start, Some(Value::Bool(true)));
                        }
                        let mut inputs = vec![0u8; 32];
                        if links {
                            swapper.serve_scene(&mut rt, &mut t, Some(&mut scene));
                        } else {
                            swapper.serve(&mut rt, &mut t);
                        }
                        reader.apply(&forces, &mut inputs, &mut t);
                        let now = t0.elapsed();
                        if let Some(r) = &mut scene.recorder {
                            r.observe(now, &t);
                        }
                        rt.tick_with(now, &inputs, &mut t);
                        publisher.publish(now, &rt, &t);
                        image
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .clone_from(&inputs);
                    }
                    ticks.fetch_add(1, Ordering::Relaxed);
                    thread::sleep(Duration::from_millis(1));
                }
            })
        };
        wait("a recorded window", || ticks.load(Ordering::Relaxed) > 20);
        Self {
            api: Some(api),
            addr,
            stop,
            scan: Some(scan),
            store,
            state,
            clock,
            table,
            image,
            ticks,
        }
    }

    fn cmd(&self, signal: &str) -> Option<Value> {
        let t = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        t.command(t.index(signal).unwrap())
    }

    fn forces(&self) -> Vec<Json> {
        get(self.addr, "/api/forces").json()["forces"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn login(&self, user: &str, password: &str) -> String {
        let r = send(
            self.addr,
            "POST",
            "/api/login",
            None,
            "application/json",
            json!({ "user": user, "password": password })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(r.status, 200, "{r:?}");
        r.json()["token"].as_str().unwrap().to_string()
    }

    fn alice(&self) -> String {
        self.login("alice", ALICE)
    }

    fn head(&self) -> String {
        Store::open(&self.store)
            .unwrap()
            .head()
            .unwrap()
            .unwrap()
            .id
            .to_string()
    }

    fn modules(&self) -> Vec<String> {
        get(self.addr, "/api/modules")
            .json()
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["name"].as_str().unwrap().to_string())
            .collect()
    }

    fn projects_root(&self) -> PathBuf {
        self.state.join("projects")
    }

    /// A project with the given files, made through the API.
    fn project(&self, s: &str, name: &str, files: &[(&str, &str)]) {
        let r = post_json(self.addr, "/api/projects", Some(s), &json!({ "name": name }));
        assert_eq!(r.status, 201, "{r:?}");
        for (f, text) in files {
            let r = put_file(self.addr, s, name, f, text, None);
            assert_eq!(r.status, 200, "{r:?}");
        }
    }

    /// Replays then deploys `name` with session `s`.
    fn deploy(&self, s: &str, name: &str) -> Resp {
        let r = post_json(
            self.addr,
            &format!("/api/projects/{name}/replay"),
            Some(s),
            &json!({}),
        );
        if r.status != 201 {
            return r;
        }
        let n = r.json()["replay"].as_u64().unwrap();
        post_json(
            self.addr,
            &format!("/api/projects/{name}/deploy"),
            Some(s),
            &json!({ "replay": n }),
        )
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.api.take();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.scan.take() {
            let _ = t.join();
        }
    }
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if ok() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

#[derive(Debug)]
struct Resp {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> Json {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| {
            panic!(
                "not JSON ({e}): {} {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_string()
    }
}

fn send(addr: SocketAddr, method: &str, path: &str, bearer: Option<&str>, ctype: &str, body: &[u8]) -> Resp {
    let auth = bearer.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: box\r\n{auth}Content-Type: {ctype}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(head.as_bytes()).unwrap();
    // The box may answer (413) and close before a refused body is sent.
    let _ = s.write_all(body);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(out.len());
    let head = String::from_utf8_lossy(&out[..split]).into_owned();
    let body = out.get(split + 4..).unwrap_or_default().to_vec();
    Resp {
        status: head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0),
        head,
        body,
    }
}

/// A read with the box token (every read needs a session: card read-lock).
fn get(addr: SocketAddr, path: &str) -> Resp {
    send(addr, "GET", path, Some(TOKEN), "application/json", b"")
}

fn post_json(addr: SocketAddr, path: &str, bearer: Option<&str>, body: &Json) -> Resp {
    send(
        addr,
        "POST",
        path,
        bearer,
        "application/json",
        body.to_string().as_bytes(),
    )
}

fn put_file(addr: SocketAddr, s: &str, p: &str, f: &str, text: &str, _version: Option<&str>) -> Resp {
    send(
        addr,
        "PUT",
        &format!("/api/projects/{p}/files/{f}"),
        Some(s),
        "application/json",
        json!({ "text": text }).to_string().as_bytes(),
    )
}

fn upload(addr: SocketAddr, s: &str, p: &str, zip: &[u8], replace: bool) -> Resp {
    let q = if replace { "?replace=true" } else { "" };
    send(
        addr,
        "POST",
        &format!("/api/projects/{p}/zip{q}"),
        Some(s),
        "application/zip",
        zip,
    )
}

fn file(addr: SocketAddr, p: &str, f: &str) -> Resp {
    get(addr, &format!("/api/projects/{p}/files/{f}"))
}

// ---- sources ---------------------------------------------------------------------

/// Green against MAIN: the lamp follows start.
const T_PASS: &str = "\
(* The lamp is on within 50 ms of start. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR t : TON; lamp_follows_start : ASSERT; END_VAR
  start := TRUE;
  t(IN := TRUE, PT := T#50ms);
  IF t.Q THEN
    lamp_follows_start(COND := lamp);
    done := TRUE;
  END_IF;
END_PROGRAM
";

/// Red against MAIN: it demands the opposite.
const T_FAIL: &str = "\
(* The lamp stays off while start is held. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR t : TON; lamp_stays_off : ASSERT; END_VAR
  start := TRUE;
  t(IN := TRUE, PT := T#50ms);
  IF t.Q THEN
    lamp_stays_off(COND := NOT lamp);
    done := TRUE;
  END_IF;
END_PROGRAM
";

const T_UNTESTED: &str = "(* The horn sounds on a fault. *)\nPROGRAM NAME\nEND_PROGRAM\n";

const T_BROKEN: &str = "(* Does not compile. *)\nPROGRAM NAME\n  x := ;\nEND_PROGRAM\n";

const T_NEVER_DONE: &str = "\
(* Never ends. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR a : ASSERT; END_VAR
  start := TRUE;
  a(COND := TRUE);
END_PROGRAM
";

const T_NO_ASSERT: &str = "\
(* Checks nothing. *)
PROGRAM NAME
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
  start := TRUE;
  done := TRUE;
END_PROGRAM
";

/// (label, source, state the box must report).
const KINDS: [(&str, &str, &str); 6] = [
    ("pass", T_PASS, "passed"),
    ("fail", T_FAIL, "failed"),
    ("untested", T_UNTESTED, "untested"),
    ("broken", T_BROKEN, "failed"),
    ("never", T_NEVER_DONE, "failed"),
    ("noassert", T_NO_ASSERT, "untested"),
];

fn named(src: &str, file: &str) -> String {
    src.replace("NAME", file.trim_end_matches(".st"))
}

fn tests_of(b: &Bench, s: &str, p: &str) -> Json {
    let r = post_json(b.addr, &format!("/api/projects/{p}/tests"), Some(s), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    r.json()
}

fn deploy_ok(b: &Bench, s: &str, p: &str) -> Json {
    let r = b.deploy(s, p);
    assert_eq!(r.status, 200, "{r:?}");
    r.json()
}

fn red_of(j: &Json) -> Vec<String> {
    j["red"]
        .as_array()
        .unwrap_or_else(|| panic!("no red list: {j}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

fn audit_details(b: &Bench) -> Vec<String> {
    let audit = get(b.addr, "/api/audit?limit=1000").json();
    audit["entries"]
        .as_array()
        .or_else(|| audit.as_array())
        .map(|a| {
            a.iter()
                .map(|e| e["detail"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn base(extra: &[(&str, String)]) -> Vec<(String, String)> {
    let mut v = vec![
        ("main.st".to_string(), MAIN.to_string()),
        ("blocks.st".to_string(), BLOCKS.to_string()),
        ("io.map".to_string(), MAP.to_string()),
    ];
    v.extend(extra.iter().map(|(n, t)| ((*n).to_string(), t.clone())));
    v
}

fn make(b: &Bench, s: &str, name: &str, files: &[(String, String)]) {
    let f: Vec<(&str, &str)> = files.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
    b.project(s, name, &f);
}

fn edit(b: &Bench, s: &str, p: &str, f: &str, text: &str) {
    let r = put_file(b.addr, s, p, f, text, None);
    assert_eq!(r.status, 200, "{r:?}");
}

fn remove(b: &Bench, s: &str, p: &str, f: &str) {
    let r = send(
        b.addr,
        "DELETE",
        &format!("/api/projects/{p}/files/{f}"),
        Some(s),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 200, "{r:?}");
}

// ---- the tests' verdicts: same, in file order ------------------------------------

#[test]
fn many_tests_of_every_outcome_come_back_in_file_order_each_as_it_runs_alone() {
    let b = Bench::new();
    let s = b.alice();
    let mut tests = Vec::new();
    for round in 0..3 {
        for (k, (label, src, _)) in KINDS.iter().enumerate() {
            let file = format!("test_{:02}_{label}.st", round * KINDS.len() + k);
            tests.push((file.clone(), named(src, &file), KINDS[k].2));
        }
    }
    let extra: Vec<(&str, String)> = tests.iter().map(|(f, t, _)| (f.as_str(), t.clone())).collect();
    make(&b, &s, "many", &base(&extra));
    let first = tests_of(&b, &s, "many");
    let listed: Vec<&str> = first["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["file"].as_str().unwrap())
        .collect();
    let want: Vec<&str> = tests.iter().map(|(f, _, _)| f.as_str()).collect();
    assert_eq!(listed, want, "file order: {first}");
    for (i, (f, _, state)) in tests.iter().enumerate() {
        assert_eq!(first["tests"][i]["state"], *state, "{f}: {first}");
    }
    assert_eq!(first["untested"], 6, "{first}");
    assert_eq!(first["ok"], false, "{first}");
    // The red lines are the red tests', in file order.
    let red = red_of(&first);
    assert_eq!(red.len(), 9, "{first}");
    let red_files: Vec<&str> = tests
        .iter()
        .filter(|(_, _, st)| *st == "failed")
        .map(|(f, _, _)| f.trim_end_matches(".st"))
        .collect();
    for (line, f) in red.iter().zip(&red_files) {
        assert!(line.starts_with(&format!("{f}: ")), "{line} for {f}");
    }
    // Repeated runs, each run on all the cores, say the same thing.
    for _ in 0..4 {
        assert_eq!(tests_of(&b, &s, "many"), first);
    }
    // Each test run by itself says what it said in the crowd.
    for (k, (label, src, _)) in KINDS.iter().enumerate() {
        let file = format!("test_{k:02}_{label}.st");
        let name = format!("alone{k}");
        make(&b, &s, &name, &base(&[(file.as_str(), named(src, &file))]));
        let alone = tests_of(&b, &s, &name);
        assert_eq!(alone["tests"].as_array().unwrap().len(), 1, "{alone}");
        let crowd = &first["tests"][k];
        assert_eq!(alone["tests"][0], *crowd, "{label} alone vs in the crowd");
    }
}

#[test]
fn a_project_with_no_test_and_one_with_one_test_run_as_they_always_did() {
    let b = Bench::new();
    let s = b.alice();
    make(&b, &s, "none", &base(&[]));
    let j = tests_of(&b, &s, "none");
    assert_eq!(j["ok"], true, "{j}");
    assert_eq!(j["tests"], json!([]), "{j}");
    assert_eq!(j["red"], json!([]), "{j}");
    assert_eq!(j["untested"], 0, "{j}");
    assert_eq!(deploy_ok(&b, &s, "none")["red"], json!([]));
    for (label, src, state) in KINDS {
        let file = format!("test_one_{label}.st");
        let p = format!("one-{label}");
        make(&b, &s, &p, &base(&[(file.as_str(), named(src, &file))]));
        let j = tests_of(&b, &s, &p);
        assert_eq!(j["tests"].as_array().unwrap().len(), 1, "{label}: {j}");
        assert_eq!(j["tests"][0]["state"], state, "{label}: {j}");
        assert_eq!(j["tests"][0]["file"], file, "{label}: {j}");
        assert_eq!(j["ok"], state != "failed", "{label}: {j}");
        assert_eq!(red_of(&j).len(), usize::from(state == "failed"), "{label}: {j}");
    }
}

#[test]
fn a_project_whose_program_does_not_build_is_still_told_apart_from_its_tests() {
    let b = Bench::new();
    let s = b.alice();
    let broken_main = (
        "main.st".to_string(),
        "PROGRAM conveyor\n  x := ;\nEND_PROGRAM\n".to_string(),
    );
    let mut files = base(&[
        ("test_a.st", named(T_PASS, "test_a.st")),
        ("test_b.st", named(T_FAIL, "test_b.st")),
    ]);
    files[0] = broken_main;
    make(&b, &s, "nobuild", &files);
    let r = post_json(b.addr, "/api/projects/nobuild/tests", Some(&s), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    // Both are red, in file order, whatever order the threads finished in.
    assert_eq!(j["tests"][0]["file"], "test_a.st", "{j}");
    assert_eq!(j["tests"][1]["file"], "test_b.st", "{j}");
    assert_eq!(red_of(&j).len(), 2, "{j}");
    let r = b.deploy(&s, "nobuild");
    assert_eq!(r.status, 422, "a project that does not build is refused: {r:?}");
}

// ---- a red test is named the same by the deploy and the audit ---------------------

#[test]
fn the_deploy_and_the_audit_name_the_same_red_tests_with_or_without_a_run_before() {
    let b = Bench::new();
    let s = b.alice();
    let extra: Vec<(&str, String)> = vec![
        ("test_1_pass.st", named(T_PASS, "test_1_pass.st")),
        ("test_2_fail.st", named(T_FAIL, "test_2_fail.st")),
        ("test_3_untested.st", named(T_UNTESTED, "test_3_untested.st")),
        ("test_4_broken.st", named(T_BROKEN, "test_4_broken.st")),
        ("test_5_never.st", named(T_NEVER_DONE, "test_5_never.st")),
    ];
    make(&b, &s, "ran", &base(&extra));
    make(&b, &s, "cold", &base(&extra));
    let run = tests_of(&b, &s, "ran");
    let want = red_of(&run);
    assert_eq!(want.len(), 3, "{run}");
    let warm = deploy_ok(&b, &s, "ran");
    let cold = deploy_ok(&b, &s, "cold");
    assert_eq!(red_of(&warm), want, "after a run: {warm}");
    assert_eq!(red_of(&cold), want, "with no run before: {cold}");
    let details = audit_details(&b);
    let line = |p: &str| {
        details
            .iter()
            .find(|d| d.contains("applied") && d.contains("requirement test(s) red") && d.contains(p))
            .cloned()
            .unwrap_or_else(|| panic!("no audit line for {p}: {details:?}"))
    };
    for p in ["ran", "cold"] {
        let l = line(p);
        assert!(l.contains("deployed with 3 requirement test(s) red: "), "{l}");
        let at = |n: &str| l.find(n).unwrap_or_else(|| panic!("{n} missing: {l}"));
        assert!(
            at("test_2_fail") < at("test_4_broken") && at("test_4_broken") < at("test_5_never"),
            "{l}"
        );
        assert!(
            !l.contains("test_1_pass") && !l.contains("test_3_untested"),
            "{l}"
        );
    }
}

// ---- a deploy never uses verdicts of other files ----------------------------------

#[test]
fn an_edit_after_a_test_run_is_never_answered_with_the_run() {
    let b = Bench::new();
    let s = b.alice();
    make(
        &b,
        &s,
        "line",
        &base(&[("test_lamp.st", named(T_FAIL, "test_lamp.st"))]),
    );
    // The test file itself: red then fixed.
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 1);
    edit(&b, &s, "line", "test_lamp.st", &named(T_PASS, "test_lamp.st"));
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "line")),
        Vec::<String>::new(),
        "fixed test, stale red"
    );
    // ... and green then broken.
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 0);
    edit(&b, &s, "line", "test_lamp.st", &named(T_FAIL, "test_lamp.st"));
    let red = red_of(&deploy_ok(&b, &s, "line"));
    assert_eq!(red.len(), 1, "broken test, stale green: {red:?}");
    assert!(red[0].starts_with("test_lamp: "), "{red:?}");
    // The program under test: red, then main.st makes the lamp follow NOT.
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 1);
    let flipped = MAIN.replace("lamp := l.q;", "lamp := NOT l.q;");
    assert_ne!(flipped, MAIN);
    edit(&b, &s, "line", "main.st", &flipped);
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "line")),
        Vec::<String>::new(),
        "edited program, stale red"
    );
    // And back: green, then main.st restored.
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 0);
    edit(&b, &s, "line", "main.st", MAIN);
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "line")).len(),
        1,
        "restored program, stale green"
    );
    // A shared block another file holds: the latch never sets.
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 1);
    edit(
        &b,
        &s,
        "line",
        "blocks.st",
        &BLOCKS.replace("q := (q OR set) AND NOT reset;", "q := FALSE;"),
    );
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "line")),
        Vec::<String>::new(),
        "edited block, stale red"
    );
    edit(&b, &s, "line", "blocks.st", BLOCKS);
    // A red test removed, a red test added.
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 1);
    remove(&b, &s, "line", "test_lamp.st");
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "line")),
        Vec::<String>::new(),
        "removed test, stale red"
    );
    assert_eq!(red_of(&tests_of(&b, &s, "line")).len(), 0);
    edit(&b, &s, "line", "test_new.st", &named(T_FAIL, "test_new.st"));
    let red = red_of(&deploy_ok(&b, &s, "line"));
    assert_eq!(red.len(), 1, "added test, stale green: {red:?}");
    assert!(red[0].starts_with("test_new: "), "{red:?}");
}

const PMAIN: &str = "\
PROGRAM conveyor
VAR_INPUT start : BOOL; valve_open : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; vcmd : BOOL; seen_open : BOOL; END_VAR
  vcmd := start;
  seen_open := valve_open;
  lamp := start;
END_PROGRAM
";

const PMAP: &str = "\
in  start bool box di:0
in  valve_open bool box di:1
out lamp  bool box do:0 safe=false
out vcmd  bool box do:1 safe=false
out seen_open bool box do:2 safe=false
";

const PTEST: &str = "\
(* The valve is seen open within 4 s of start. *)
PROGRAM test_valve
VAR_INPUT seen_open : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR t : TON; opens : ASSERT; END_VAR
  start := TRUE;
  t(IN := TRUE, PT := T#4s);
  IF t.Q THEN
    opens(COND := seen_open);
    done := TRUE;
  END_IF;
END_PROGRAM
";

#[test]
fn a_changed_plant_is_never_answered_with_the_verdict_of_the_old_one() {
    let b = Bench::with_links();
    let s = b.alice();
    let plant = |travel: &str| format!("valve v1 open=vcmd opened=valve_open travel={travel}\n");
    b.project(
        &s,
        "plant",
        &[("main.st", PMAIN), ("io.map", PMAP), ("test_valve.st", PTEST)],
    );
    // No plant: the valve never opens, red.
    assert_eq!(red_of(&tests_of(&b, &s, "plant")).len(), 1);
    edit(&b, &s, "plant", "plant.sim", &plant("2s"));
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "plant")),
        Vec::<String>::new(),
        "a plant that opens in time, stale red"
    );
    // A slow valve: red again, though the run before was green.
    assert_eq!(red_of(&tests_of(&b, &s, "plant")).len(), 0);
    edit(&b, &s, "plant", "plant.sim", &plant("9s"));
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "plant")).len(),
        1,
        "a slow valve, stale green"
    );
    // The plant file removed.
    edit(&b, &s, "plant", "plant.sim", &plant("2s"));
    assert_eq!(red_of(&tests_of(&b, &s, "plant")).len(), 0);
    remove(&b, &s, "plant", "plant.sim");
    assert_eq!(
        red_of(&deploy_ok(&b, &s, "plant")).len(),
        1,
        "no plant at all, stale green"
    );
}

#[test]
fn runs_of_other_projects_never_stand_in_and_the_oldest_run_falling_out_changes_nothing() {
    let b = Bench::new();
    let s = b.alice();
    // Six projects, a run each: the box keeps only the last few.
    for i in 0..6 {
        let test = if i % 2 == 0 { T_FAIL } else { T_PASS };
        make(
            &b,
            &s,
            &format!("p{i}"),
            &base(&[("test_lamp.st", named(test, "test_lamp.st"))]),
        );
        assert_eq!(
            red_of(&tests_of(&b, &s, &format!("p{i}"))).len(),
            usize::from(i % 2 == 0)
        );
    }
    for i in [0, 5, 1, 4, 2, 3] {
        let red = red_of(&deploy_ok(&b, &s, &format!("p{i}")));
        assert_eq!(red.len(), usize::from(i % 2 == 0), "p{i}: {red:?}");
    }
    // Two projects the same but for one test: a run of one says nothing of the other.
    make(
        &b,
        &s,
        "red-twin",
        &base(&[("test_lamp.st", named(T_FAIL, "test_lamp.st"))]),
    );
    make(
        &b,
        &s,
        "green-twin",
        &base(&[("test_lamp.st", named(T_PASS, "test_lamp.st"))]),
    );
    assert_eq!(red_of(&tests_of(&b, &s, "red-twin")).len(), 1);
    assert_eq!(red_of(&deploy_ok(&b, &s, "green-twin")), Vec::<String>::new());
    assert_eq!(red_of(&tests_of(&b, &s, "green-twin")).len(), 0);
    assert_eq!(red_of(&deploy_ok(&b, &s, "red-twin")).len(), 1);
}

#[test]
fn a_test_run_always_runs_and_is_audited_each_time() {
    let b = Bench::new();
    let s = b.alice();
    make(
        &b,
        &s,
        "line",
        &base(&[("test_lamp.st", named(T_FAIL, "test_lamp.st"))]),
    );
    let one = tests_of(&b, &s, "line");
    assert_eq!(tests_of(&b, &s, "line"), one);
    let runs = |b: &Bench| {
        audit_details(b)
            .iter()
            .filter(|d| d.contains("1 test(s), 1 red"))
            .count()
    };
    assert_eq!(runs(&b), 2, "two runs, two audit lines");
    // A deploy between two runs, an edit after it: the run follows the file.
    assert_eq!(red_of(&deploy_ok(&b, &s, "line")).len(), 1);
    edit(&b, &s, "line", "test_lamp.st", &named(T_PASS, "test_lamp.st"));
    let after = tests_of(&b, &s, "line");
    assert_eq!(after["ok"], true, "{after}");
    assert_eq!(after["red"], json!([]), "{after}");
    // Deploying twice in a row says the same twice.
    edit(&b, &s, "line", "test_lamp.st", &named(T_FAIL, "test_lamp.st"));
    let a = deploy_ok(&b, &s, "line");
    let c = deploy_ok(&b, &s, "line");
    assert_eq!(red_of(&a), red_of(&c));
    assert_eq!(red_of(&a).len(), 1);
}

// ---- the running set's names: what a fresh compile would say ----------------------

/// A `conveyor` with `vars` declared and `body` run, the lamp following start.
fn prog(vars: &str, body: &str) -> String {
    format!(
        "PROGRAM conveyor\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nVAR {vars} END_VAR\n  {body}\n  lamp := start;\nEND_PROGRAM\n"
    )
}

fn x_src() -> String {
    prog(
        "a : INT; b : INT; c : INT;",
        "a := a + 1; b := b + 1; c := c + 1;",
    )
}
fn y_src() -> String {
    prog(
        "b : INT; c : REAL; d : INT;",
        "b := b + 1; c := c + 1.0; d := d + 1;",
    )
}
fn z_src() -> String {
    prog("a : INT; d : INT; e : TIME;", "a := a + 1; d := d + 1;")
}

fn files_of(src: &str) -> [(&str, &str); 2] {
    [("main.st", src), ("io.map", MAP)]
}

/// What a deploy of `src` as project `name` says it carries: the whole
/// `state` of the answer and the tier.
fn carry_of(b: &Bench, s: &str, name: &str, src: &str) -> Json {
    b.project(s, name, &files_of(src));
    let j = deploy_ok(b, s, name);
    wait("the module running", || b.modules() == ["conveyor"]);
    json!({ "state": j["state"], "applied": j["applied"] })
}

/// The carry of deploying `src` onto a box that boots running `onto`:
/// nothing was deployed before, so the running set is compiled for it.
fn fresh_carry(onto: &str, src: &str) -> Json {
    let b = Bench::booted(onto);
    let s = b.alice();
    carry_of(&b, &s, "next", src)
}

#[test]
fn a_deploy_after_a_deploy_carries_what_a_deploy_onto_a_fresh_box_would() {
    let b = Bench::new();
    let s = b.alice();
    let boot = SOURCE.to_string();
    let chain = [x_src(), y_src(), z_src(), y_src(), x_src(), boot.clone(), z_src()];
    let mut running = boot;
    for (i, next) in chain.iter().enumerate() {
        let got = carry_of(&b, &s, &format!("step{i}"), next);
        let want = fresh_carry(&running, next);
        assert_eq!(got, want, "step {i}: cached vs freshly compiled");
        running.clone_from(next);
    }
    // The values the report promises, not only that two paths agree.
    let b2 = Bench::booted(&x_src());
    let s2 = b2.alice();
    let m = carry_of(&b2, &s2, "k", &y_src())["state"]["modules"][0].clone();
    assert_eq!(m["dropped"], json!(["A"]), "{m}");
    assert!(m["kept"].as_array().unwrap().contains(&json!("B")), "{m}");
    let reset: Vec<&str> = m["reset"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert!(reset.contains(&"C") && reset.contains(&"D"), "{m}");
}

#[test]
fn rollbacks_and_deploys_by_snapshot_leave_the_next_deploy_told_against_what_runs() {
    let rollback = |b: &Bench, s: &str, id: &str| {
        let n = post_json(
            b.addr,
            &format!("/api/snapshots/{id}/replay"),
            Some(s),
            &json!({}),
        )
        .json()["replay"]
            .as_u64()
            .unwrap();
        let r = post_json(
            b.addr,
            &format!("/api/snapshots/{id}/rollback"),
            Some(s),
            &json!({ "replay": n }),
        );
        assert_eq!(r.status, 200, "{r:?}");
        wait("the head", || b.head() == id);
        assert_eq!(get(b.addr, "/api/running").json()["running"], id);
    };
    let b = Bench::new();
    let s = b.alice();
    let boot = b.head();
    carry_of(&b, &s, "x", &x_src());
    let at_x = b.head();
    carry_of(&b, &s, "y", &y_src());
    assert_ne!(b.head(), at_x);
    // Back to X, then on to Z: told against X, as a fresh box that boots X is.
    rollback(&b, &s, &at_x);
    assert_eq!(
        carry_of(&b, &s, "z", &z_src()),
        fresh_carry(&x_src(), &z_src()),
        "after a rollback to x"
    );
    // Back to the boot snapshot (what the first deploy replaced), then X again.
    rollback(&b, &s, &boot);
    assert_eq!(
        carry_of(&b, &s, "x2", &x_src()),
        fresh_carry(SOURCE, &x_src()),
        "after a rollback to the boot set"
    );
    // A rollback to the snapshot that already runs, then a deploy.
    let head = b.head();
    rollback(&b, &s, &head);
    assert_eq!(carry_of(&b, &s, "y2", &y_src()), fresh_carry(&x_src(), &y_src()));
}

#[test]
fn a_running_set_that_no_longer_compiles_is_refused_with_422_and_nothing_changes() {
    let b = Bench::split(SOURCE, "PROGRAM conveyor\n  x := ;\nEND_PROGRAM\n");
    let s = b.alice();
    b.project(&s, "next", &files_of(&x_src()));
    let head = b.head();
    let r = b.deploy(&s, "next");
    assert_eq!(r.status, 422, "{r:?}");
    assert_eq!(r.json()["changed"], false, "{r:?}");
    assert_eq!(b.head(), head, "nothing committed");
    assert_eq!(b.modules(), ["conveyor"]);
    // Asked again, the same: nothing was kept from the refusal.
    assert_eq!(b.deploy(&s, "next").status, 422);
    assert_eq!(b.head(), head);
}

// ---- a store that refuses the commit: the old program comes back -------------------

fn lamp(b: &Bench) -> bool {
    get(b.addr, "/api/signals")
        .json()
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "lamp")
        .map(|s| s["value"].as_bool().unwrap())
        .unwrap()
}

fn refuse_commits(b: &Bench) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(b.store.join("snapshots.db")).unwrap();
    c.execute_batch(
        "CREATE TRIGGER no_more BEFORE INSERT ON log BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    c
}

/// Lamp follows start (start is held on in the bench): TRUE.
fn follows() -> String {
    prog("a : INT;", "a := a + 1;")
}

/// Lamp goes the other way: FALSE.
fn opposes() -> String {
    follows().replace("lamp := start;", "lamp := NOT start;")
}

#[test]
fn a_refused_commit_swaps_the_old_program_back_from_a_cold_box_and_a_warm_one() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "flip", &files_of(&opposes()));
    b.project(&s, "keep", &files_of(&follows()));
    let boot = b.head();
    wait("the boot program", || lamp(&b));
    // Cold: the first deploy after boot, the running set never compiled.
    let c = refuse_commits(&b);
    let r = b.deploy(&s, "flip");
    assert_eq!(r.status, 500, "{r:?}");
    assert!(r.error().contains("swapped back"), "{r:?}");
    assert_eq!(r.json()["changed"], false, "{r:?}");
    assert_eq!(b.head(), boot);
    assert_eq!(get(b.addr, "/api/running").json()["running"], boot);
    thread::sleep(Duration::from_millis(50));
    wait("the old program running", || lamp(&b));
    assert_eq!(b.modules(), ["conveyor"]);
    c.execute_batch("DROP TRIGGER no_more").unwrap();
    // The refusal left nothing behind: the next deploy lands, told as on a fresh box.
    let landed = deploy_ok(&b, &s, "keep");
    wait("the module running", || b.modules() == ["conveyor"]);
    assert_eq!(
        json!({ "state": landed["state"], "applied": landed["applied"] }),
        fresh_carry(SOURCE, &follows()),
        "after a refusal"
    );
    let at_keep = b.head();
    wait("the kept program running", || lamp(&b));
    // Warm: a deploy has landed, its names are kept; a refusal now.
    let c = refuse_commits(&b);
    let r = b.deploy(&s, "flip");
    assert_eq!(r.status, 500, "{r:?}");
    assert!(r.error().contains("swapped back"), "{r:?}");
    assert_eq!(b.head(), at_keep);
    assert_eq!(get(b.addr, "/api/running").json()["running"], at_keep);
    wait("the old program running", || lamp(&b));
    c.execute_batch("DROP TRIGGER no_more").unwrap();
    // And now the flip lands, so the swap is not what held it back.
    deploy_ok(&b, &s, "flip");
    wait("the new program running", || !lamp(&b));
    assert_ne!(b.head(), at_keep);
}

#[test]
fn test_runs_at_the_same_time_say_what_a_run_alone_says() {
    let b = Bench::new();
    let s = b.alice();
    let extra: Vec<(String, String)> = (0..24)
        .map(|i| {
            let (label, src, _) = KINDS[i % KINDS.len()];
            let f = format!("test_{i:02}_{label}.st");
            (f.clone(), named(src, &f))
        })
        .collect();
    let extra: Vec<(&str, String)> = extra.iter().map(|(f, t)| (f.as_str(), t.clone())).collect();
    make(&b, &s, "busy", &base(&extra));
    let alone = tests_of(&b, &s, "busy");
    let all: Vec<Json> = thread::scope(|sc| {
        let hs: Vec<_> = (0..8).map(|_| sc.spawn(|| tests_of(&b, &s, "busy"))).collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (i, j) in all.iter().enumerate() {
        assert_eq!(*j, alone, "concurrent run {i}");
    }
    // Deploys racing runs get the same red lines.
    let want = red_of(&alone);
    let reds: Vec<Vec<String>> = thread::scope(|sc| {
        let t = sc.spawn(|| tests_of(&b, &s, "busy"));
        let d = sc.spawn(|| red_of(&deploy_ok(&b, &s, "busy")));
        let _ = t.join().unwrap();
        vec![d.join().unwrap()]
    });
    assert_eq!(reds[0], want);
}
