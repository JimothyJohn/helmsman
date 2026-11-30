//! Projects on the box (`project`, `api/projects.rs`) over real sockets,
//! a real snapshot store, real accounts and a runtime scanning on its own
//! thread: the folders and their rules, the engineer gate on every write,
//! ZIP download and upload against hostile archives, deploy through the
//! approval path (compile errors with file and line, nothing changed on
//! failure, rollback after), concurrent saves and a deploy racing them,
//! `PLCopen` import, and the binary booting the deployed project.
#![allow(clippy::many_single_char_names)] // bench, session, response, file
#![allow(clippy::too_many_lines)] // each test walks one whole flow
#![allow(clippy::option_option)] // a save: no version, null (new only), or one
#![allow(clippy::type_complexity)] // tables of (files, file, line)

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use helmsman_iec::{ImageSizes, compile};
use helmsman_io::Value;
use helmsman_io::local::Channels;
use helmsman_io::sim::{Sim, State};
use helmsman_plc::api::swap::Scene;
use helmsman_plc::api::{
    Api, Approval, Catalog, Config, Devices, Extras, Limits, Live, MemAudit, MemProposals, ModuleInfo, More,
    Plant, Publisher, Shared, swap,
};
use helmsman_plc::force::{self, Forces};
use helmsman_plc::link::LinkSet;
use helmsman_plc::manifest::ModuleDir;
use helmsman_plc::policy::account::{self, Accounts, Logins};
use helmsman_plc::policy::pin::{Gate, MIN_ITERATIONS, Pins};
use helmsman_plc::policy::{FLOOR, Policy, Role};
use helmsman_plc::project::build::{self, Shape};
use helmsman_plc::project::{self, Files, Projects};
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

fn running() -> ChangeSet {
    ChangeSet {
        modules: BTreeMap::from([("conveyor".to_string(), ModuleFiles::st(MANIFEST, SOURCE))]),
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

/// What [`Bench::short`] keeps of its recording.
const SHORT: Duration = Duration::from_millis(300);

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

    fn with_policy(policy: Policy) -> Self {
        Self::build(policy, false)
    }

    fn build(policy: Policy, links: bool) -> Self {
        Self::build_on(policy, links, None, RecordConfig::default().window)
    }

    /// A box with device links that keeps only [`SHORT`] of recording, so
    /// what was recorded before an input's first reading goes out of it.
    fn short() -> Self {
        Self::build_on(FLOOR, true, None, SHORT)
    }

    /// A box that runs no module and has no I/O map, as one before its
    /// first deploy. What it records is timed by `ms`, which the test
    /// moves, so a window is as long as the test says on any machine.
    fn idle(ms: &Arc<AtomicU64>) -> Self {
        let window = RecordConfig::default().window;
        Self::build_on(FLOOR, false, Some(Arc::clone(ms)), window)
    }

    /// Waits until the scan thread has recorded at the time `ms` has now.
    fn recorded_now(&self) {
        let from = self.ticks.load(Ordering::SeqCst);
        // The first may have read the time before the test moved it.
        wait("two scans", || self.ticks.load(Ordering::SeqCst) >= from + 2);
    }

    /// `links`: run device links as the real binary does, so a deploy may
    /// change the I/O map (its `box` channels are in memory: no device).
    /// Without them `start` is held on.
    #[allow(clippy::too_many_lines)]
    fn build_on(policy: Policy, links: bool, idle: Option<Arc<AtomicU64>>, window: Duration) -> Self {
        let d = defaults();
        let md = ModuleDir::from_text(Path::new("conveyor"), MANIFEST, SOURCE.into(), &d).unwrap();
        let sizes = ImageSizes {
            i: md.spec.i.len,
            q: md.spec.q.len,
            m: md.spec.m,
        };
        let module = md.module(compile(SOURCE, sizes).unwrap()).unwrap();
        let parsed = helmsman_io::text::parse(if idle.is_some() { "" } else { MAP }).unwrap();
        let table = SignalTable::new(&parsed.map, &parsed.safe).unwrap();
        let programs = if idle.is_some() { vec![] } else { vec![module] };
        let mut rt = Runtime::with_signals(32, 32, programs, &table).unwrap();
        let start = table.index("start");
        let modules = if idle.is_some() {
            vec![]
        } else {
            vec![
                ModuleInfo::of(
                    &rt,
                    "conveyor",
                    "conveyor".into(),
                    SOURCE.into(),
                    Some(md.manifest.clone()),
                )
                .unwrap(),
            ]
        };
        let runs = if idle.is_some() {
            ChangeSet {
                modules: BTreeMap::new(),
                io_map: None,
                calendar: None,
            }
        } else {
            running()
        };
        let catalog = Catalog {
            signals: Catalog::signals(&table, Some(&parsed.map), &modules),
            modules,
        };
        let store = tmp("store");
        Store::open(&store).unwrap().commit(&runs, &meta()).unwrap();
        let state = tmp("state");
        let mut a = Accounts::default();
        a.add("alice", Role::Engineer, ALICE, 1, [1; 16]).unwrap();
        a.add("bob", Role::Operator, BOB, 1, [2; 16]).unwrap();
        a.add("carol", Role::Integrator, CAROL, 1, [3; 16]).unwrap();
        a.save(&state).unwrap();
        let keep = RecordConfig {
            window,
            ..RecordConfig::default()
        };
        let recorder = Recorder::new(&table, keep, None);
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
            running: Some(runs),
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
                        if let Some(start) = start.filter(|_| !links) {
                            t.set_input(start, Some(Value::Bool(true)));
                        }
                        let mut inputs = vec![0u8; 32];
                        if links {
                            swapper.serve_scene(&mut rt, &mut t, Some(&mut scene));
                        } else {
                            swapper.serve(&mut rt, &mut t);
                        }
                        reader.apply(&forces, &mut inputs, &mut t);
                        let now = idle.as_ref().map_or_else(
                            || t0.elapsed(),
                            |ms| Duration::from_millis(ms.load(Ordering::SeqCst)),
                        );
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

fn put_file(addr: SocketAddr, s: &str, p: &str, f: &str, text: &str, version: Option<Option<&str>>) -> Resp {
    let body = match version {
        None => json!({ "text": text }),
        Some(v) => json!({ "text": text, "version": v }),
    };
    send(
        addr,
        "PUT",
        &format!("/api/projects/{p}/files/{f}"),
        Some(s),
        "application/json",
        body.to_string().as_bytes(),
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

#[cfg(unix)]
fn is_executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    m.permissions().mode() & 0o111 != 0
}

/// Windows has no execute bit.
#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    false
}

/// Every file under `dir`, recursively, as relative paths.
fn tree(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            if e.file_type().unwrap().is_dir() {
                stack.push(p.clone());
            }
            // Slash-separated whatever the host's separator.
            out.push(
                p.strip_prefix(dir)
                    .unwrap()
                    .display()
                    .to_string()
                    .replace('\\', "/"),
            );
        }
    }
    out.sort();
    out
}

// ---- hostile ZIP archives -----------------------------------------------------

/// One entry as a hostile archive may say it: any name bytes, a method,
/// declared sizes that may lie, a Unix mode.
struct Raw {
    name: Vec<u8>,
    data: Vec<u8>,
    deflate: bool,
    /// Declared uncompressed size; `None`: the real one.
    size: Option<u32>,
    mode: u32,
    utf8: bool,
}

impl Raw {
    fn file(name: &str, data: &[u8]) -> Self {
        Self {
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            deflate: false,
            size: None,
            mode: 0o100_644,
            utf8: true,
        }
    }
}

fn crc(data: &[u8]) -> u32 {
    project::zip::crc32(data)
}

/// A ZIP written by hand, whatever it says.
fn zip_raw(entries: &[Raw]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    let p16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let p32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for e in entries {
        let offset = u32::try_from(out.len()).unwrap();
        let stored = if e.deflate {
            miniz_oxide::deflate::compress_to_vec(&e.data, 6)
        } else {
            e.data.clone()
        };
        let method = if e.deflate { 8 } else { 0 };
        let flags = if e.utf8 { 1 << 11 } else { 0 };
        let size = e.size.unwrap_or(u32::try_from(e.data.len()).unwrap());
        let csize = u32::try_from(stored.len()).unwrap();
        let nlen = u16::try_from(e.name.len()).unwrap();
        p32(&mut out, 0x0403_4b50);
        p16(&mut out, 20);
        p16(&mut out, flags);
        p16(&mut out, method);
        p16(&mut out, 0);
        p16(&mut out, 33);
        p32(&mut out, crc(&e.data));
        p32(&mut out, csize);
        p32(&mut out, size);
        p16(&mut out, nlen);
        p16(&mut out, 0);
        out.extend_from_slice(&e.name);
        out.extend_from_slice(&stored);
        p32(&mut central, 0x0201_4b50);
        p16(&mut central, (3 << 8) | 0x14);
        p16(&mut central, 20);
        p16(&mut central, flags);
        p16(&mut central, method);
        p16(&mut central, 0);
        p16(&mut central, 33);
        p32(&mut central, crc(&e.data));
        p32(&mut central, csize);
        p32(&mut central, size);
        p16(&mut central, nlen);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p16(&mut central, 0);
        p32(&mut central, e.mode << 16);
        p32(&mut central, offset);
        central.extend_from_slice(&e.name);
    }
    let cd_offset = u32::try_from(out.len()).unwrap();
    let cd_size = u32::try_from(central.len()).unwrap();
    out.extend_from_slice(&central);
    let n = u16::try_from(entries.len()).unwrap();
    p32(&mut out, 0x0605_4b50);
    p16(&mut out, 0);
    p16(&mut out, 0);
    p16(&mut out, n);
    p16(&mut out, n);
    p32(&mut out, cd_size);
    p32(&mut out, cd_offset);
    p16(&mut out, 0);
    out
}

// ---- tests ---------------------------------------------------------------------

#[test]
fn projects_and_files_are_made_saved_read_and_deleted_by_an_engineer() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "line3", &[("main.st", MAIN), ("blocks.st", BLOCKS)]);
    let list = get(b.addr, "/api/projects").json();
    assert_eq!(list["projects"][0]["name"], "line3", "{list}");
    let p = get(b.addr, "/api/projects/line3").json();
    // The list says how a project made now would be checked, the same as
    // a project's own answer does (a page with no project yet learns it
    // here).
    assert_eq!(list["tests"], p["tests"], "{list}");
    assert!(
        list["tests"]["scan_ms"].as_u64().is_some_and(|ms| ms > 0),
        "{list}"
    );
    let names: Vec<&str> = p["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["blocks.st", "main.st"]);
    let f = file(b.addr, "line3", "main.st").json();
    assert_eq!(f["text"], MAIN);
    let v = f["version"].as_str().unwrap().to_string();
    // A save names the version it read; a stale one is refused.
    let r = put_file(
        b.addr,
        &s,
        "line3",
        "main.st",
        "PROGRAM x END_PROGRAM",
        Some(Some(&v)),
    );
    assert_eq!(r.status, 200, "{r:?}");
    let r = put_file(
        b.addr,
        &s,
        "line3",
        "main.st",
        "PROGRAM y END_PROGRAM",
        Some(Some(&v)),
    );
    assert_eq!(r.status, 409, "{r:?}");
    let r = put_file(b.addr, &s, "line3", "main.st", "x", Some(None));
    assert_eq!(r.status, 409, "null version: only a new file: {r:?}");
    assert_eq!(
        file(b.addr, "line3", "main.st").json()["text"],
        "PROGRAM x END_PROGRAM"
    );
    // Copy, rename, delete a file, delete a project.
    let r = post_json(
        b.addr,
        "/api/projects",
        Some(&s),
        &json!({ "name": "copy", "from": "line3" }),
    );
    assert_eq!(r.status, 201, "{r:?}");
    let r = post_json(b.addr, "/api/projects", Some(&s), &json!({ "name": "copy" }));
    assert_eq!(r.status, 409, "{r:?}");
    let r = post_json(
        b.addr,
        "/api/projects/copy/rename",
        Some(&s),
        &json!({ "to": "line4" }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(get(b.addr, "/api/projects/copy").status, 404);
    assert_eq!(file(b.addr, "line4", "blocks.st").json()["text"], BLOCKS);
    let r = send(
        b.addr,
        "DELETE",
        "/api/projects/line4/files/blocks.st",
        Some(&s),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(file(b.addr, "line4", "blocks.st").status, 404);
    let r = send(
        b.addr,
        "DELETE",
        "/api/projects/line4",
        Some(&s),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(get(b.addr, "/api/projects/line4").status, 404);
    assert_eq!(
        tree(&b.projects_root()),
        ["line3", "line3/blocks.st", "line3/main.st"]
    );
    // Every write is audited with the person.
    let audit = get(b.addr, "/api/audit?limit=1000").json();
    let mine = audit
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["path"].as_str().unwrap().starts_with("/api/projects"))
        .collect::<Vec<_>>();
    assert!(mine.len() >= 10, "{audit}");
    assert!(mine.iter().all(|e| e["user"] == "alice"), "{audit}");
}

#[test]
fn file_contents_and_sizes_are_held_to_the_rules() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "p", &[]);
    let bad = [
        "a\u{0}b",
        "x := 1; \u{202E}// looks like a comment",
        "\u{1b}[31mred",
        "ok\u{2066}isolate",
    ];
    for text in bad {
        let r = put_file(b.addr, &s, "p", "a.st", text, None);
        assert_eq!(r.status, 422, "{text:?}: {r:?}");
    }
    // Not UTF-8, raw.
    let mut body = br#"{"text": ""#.to_vec();
    body.extend_from_slice(&[0xff, 0xfe]);
    body.extend_from_slice(br#""}"#);
    let r = send(
        b.addr,
        "PUT",
        "/api/projects/p/files/a.st",
        Some(&s),
        "application/json",
        &body,
    );
    assert_eq!(r.status, 400, "{r:?}");
    let big = "x".repeat(project::MAX_FILE + 1);
    let r = put_file(b.addr, &s, "p", "a.st", &big, None);
    assert!(r.status == 422 || r.status == 413, "{r:?}");
    // The project's total is capped across files.
    let chunk = "(* *)".repeat(project::MAX_FILE / 5 - 1);
    let mut refused = false;
    for k in 0..8 {
        let r = put_file(b.addr, &s, "p", &format!("f{k}.st"), &chunk, None);
        if r.status == 413 {
            refused = true;
            break;
        }
        assert_eq!(r.status, 200, "{r:?}");
    }
    assert!(refused, "the total cap held");
    // Case-only twins are refused.
    let r = put_file(b.addr, &s, "p", "F0.st", "x", None);
    assert_eq!(r.status, 409, "{r:?}");
    // Tabs, CRLF and non-ASCII text are fine.
    let r = put_file(b.addr, &s, "p", "f0.st", "(* Grüße *)\r\n\tx := 1;\r\n", None);
    assert_eq!(r.status, 200, "{r:?}");
}

#[test]
fn traversal_in_project_and_file_names_reaches_nothing() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "p", &[("main.st", MAIN)]);
    // A file planted beside the projects folder must stay unread and unwritten.
    std::fs::write(b.state.join("secret.st"), "SECRET").unwrap();
    let projects = [
        "..",
        "%2e%2e",
        "%2E%2E",
        ".",
        "..%2f..",
        "..%5c..",
        "a%2fb",
        "a%5cb",
        "C:",
        "c%3a",
        "%00",
        "p%00",
        ".hidden",
        "P",
        "UPPER",
        "a b",
        "%20p",
        "p%2f..%2f..%2fsecret.st",
        "%c0%ae%c0%ae",
    ];
    for name in projects {
        let r = get(b.addr, &format!("/api/projects/{name}"));
        assert!(r.status == 404 || r.status == 400, "{name}: {r:?}");
        let r = get(b.addr, &format!("/api/projects/{name}/files/secret.st"));
        assert!(r.status == 404 || r.status == 400, "{name}: {r:?}");
        let r = put_file(b.addr, &s, name, "x.st", "x", None);
        assert!(r.status == 404 || r.status == 400, "{name}: {r:?}");
        let r = post_json(b.addr, "/api/projects", Some(&s), &json!({ "name": name }));
        assert_eq!(r.status, 400, "{name}: {r:?}");
        let decoded = name.replace("%2e", ".").replace("%2f", "/").replace("%5c", "\\");
        let r = post_json(b.addr, "/api/projects", Some(&s), &json!({ "name": decoded }));
        assert_eq!(r.status, 400, "{decoded}: {r:?}");
    }
    let files = [
        "..%2fsecret.st",
        "%2e%2e%2f%2e%2e%2fsecret.st",
        "..%5c..%5csecret.st",
        "secret",
        "x.txt",
        "x.ST",
        ".x.st",
        "x.st%00.txt",
        "x.st.st",
        "a%2fb.st",
        "C%3a%5cx.st",
        "con.st%3a",
        "x%20.st",
        "-x.st",
        "_x.st",
        "%2e.st",
    ];
    for f in files {
        let r = get(b.addr, &format!("/api/projects/p/files/{f}"));
        assert!(r.status == 404 || r.status == 400, "{f}: {r:?}");
        let r = put_file(b.addr, &s, "p", f, "x", None);
        assert!(r.status == 400 || r.status == 404, "{f}: {r:?}");
        let r = send(
            b.addr,
            "DELETE",
            &format!("/api/projects/p/files/{f}"),
            Some(&s),
            "application/json",
            b"",
        );
        assert!(r.status == 404 || r.status == 400, "{f}: {r:?}");
    }
    let r = post_json(
        b.addr,
        "/api/projects/p/rename",
        Some(&s),
        &json!({ "to": "../escape" }),
    );
    assert_eq!(r.status, 400, "{r:?}");
    assert_eq!(
        std::fs::read_to_string(b.state.join("secret.st")).unwrap(),
        "SECRET"
    );
    assert_eq!(tree(&b.projects_root()), ["p", "p/main.st"]);
    let mut outside = tree(&b.state);
    outside.retain(|p| !p.starts_with("projects"));
    assert_eq!(outside, ["accounts", "secret.st"]);
}

#[cfg(unix)]
#[test]
fn links_planted_in_the_folder_are_not_followed() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "p", &[("main.st", MAIN)]);
    std::fs::write(b.state.join("secret.st"), "SECRET").unwrap();
    std::os::unix::fs::symlink(b.state.join("secret.st"), b.projects_root().join("p/leak.st")).unwrap();
    std::os::unix::fs::symlink(b.state.clone(), b.projects_root().join("linked")).unwrap();
    let r = file(b.addr, "p", "leak.st");
    assert_ne!(r.status, 200, "{r:?}");
    assert!(!String::from_utf8_lossy(&r.body).contains("SECRET"));
    assert_eq!(get(b.addr, "/api/projects/linked").status, 404);
    let r = get(b.addr, "/api/projects/p/zip");
    assert!(!String::from_utf8_lossy(&r.body).contains("SECRET"), "{r:?}");
}

#[test]
fn every_write_route_needs_an_engineer_session() {
    let b = Bench::new();
    let alice = b.alice();
    b.project(
        &alice,
        "p",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    let zip = get(b.addr, "/api/projects/p/zip").body;
    let bob = b.login("bob", BOB);
    let expired = b.login("alice", ALICE);
    let routes: Vec<(&str, &str, &str, Vec<u8>)> = vec![
        (
            "POST",
            "/api/projects",
            "application/json",
            br#"{"name":"q"}"#.to_vec(),
        ),
        (
            "POST",
            "/api/projects",
            "application/json",
            br#"{"name":"q","from":"p"}"#.to_vec(),
        ),
        (
            "POST",
            "/api/projects/p/rename",
            "application/json",
            br#"{"to":"q"}"#.to_vec(),
        ),
        ("DELETE", "/api/projects/p", "application/json", Vec::new()),
        (
            "PUT",
            "/api/projects/p/files/main.st",
            "application/json",
            br#"{"text":"x"}"#.to_vec(),
        ),
        (
            "PUT",
            "/api/projects/p/files/new.st",
            "application/json",
            br#"{"text":"x"}"#.to_vec(),
        ),
        (
            "DELETE",
            "/api/projects/p/files/main.st",
            "application/json",
            Vec::new(),
        ),
        (
            "POST",
            "/api/projects/p/zip?replace=true",
            "application/zip",
            zip.clone(),
        ),
        ("POST", "/api/projects/q/zip", "application/zip", zip),
        (
            "POST",
            "/api/projects/p/import?file=x.st",
            "text/plain",
            b"PROGRAM x END_PROGRAM".to_vec(),
        ),
        (
            "POST",
            "/api/projects/p/replay",
            "application/json",
            b"{}".to_vec(),
        ),
        (
            "POST",
            "/api/projects/p/deploy",
            "application/json",
            b"{}".to_vec(),
        ),
    ];
    // Expire one engineer session by idling past the limit (the other
    // sessions are made after, so they stay live).
    b.clock
        .fetch_add(account::SESSION_IDLE.as_secs(), Ordering::SeqCst);
    let bob = {
        let _ = bob;
        b.login("bob", BOB)
    };
    let head = b.head();
    let before = tree(&b.projects_root());
    for (method, path, ctype, body) in &routes {
        let r = send(b.addr, method, path, None, ctype, body);
        assert_eq!(r.status, 401, "{method} {path} without a credential: {r:?}");
        let r = send(b.addr, method, path, Some(TOKEN), ctype, body);
        assert_eq!(r.status, 403, "{method} {path} with the box token: {r:?}");
        assert!(r.error().contains("engineer"), "{r:?}");
        let r = send(b.addr, method, path, Some(&bob), ctype, body);
        assert_eq!(r.status, 403, "{method} {path} as an operator: {r:?}");
        let r = send(b.addr, method, path, Some(&expired), ctype, body);
        assert_eq!(r.status, 401, "{method} {path} with an expired session: {r:?}");
        let r = send(b.addr, method, path, Some("f".repeat(64).as_str()), ctype, body);
        assert_eq!(r.status, 401, "{method} {path} with a made-up session: {r:?}");
    }
    assert_eq!(tree(&b.projects_root()), before, "nothing changed");
    assert_eq!(b.head(), head);
    // Reads stay open; check takes the token.
    assert_eq!(get(b.addr, "/api/projects/p/files/main.st").status, 200);
    let r = post_json(b.addr, "/api/projects/p/check", Some(TOKEN), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    // An integrator is above an engineer.
    let carol = b.login("carol", CAROL);
    let r = put_file(b.addr, &carol, "p", "new.st", "(* *)", None);
    assert_eq!(r.status, 200, "{r:?}");
    // The refusals are audited.
    let audit = get(b.addr, "/api/audit?limit=1000").json();
    let refused = audit
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["status"] == 403 && e["path"].as_str().unwrap().starts_with("/api/projects"))
        .count();
    assert_eq!(refused, routes.len() * 2, "{audit}");
}

#[test]
fn download_then_upload_round_trips_byte_for_byte() {
    let b = Bench::new();
    let s = b.alice();
    let files = [
        ("main.st", MAIN),
        ("blocks.st", BLOCKS),
        ("counter.st", COUNTER),
        ("io.map", MAP),
        ("project.settings", SETTINGS),
        (
            "crlf.st",
            "(* Grüße *)\r\n\tFUNCTION f : INT\r\n f := 1;\r\nEND_FUNCTION\r\n",
        ),
    ];
    b.project(&s, "orig", &files);
    let r = get(b.addr, "/api/projects/orig/zip");
    assert_eq!(r.status, 200, "{r:?}");
    assert!(r.head.contains("Content-Type: application/zip"), "{}", r.head);
    assert!(r.head.contains("filename=\"orig.zip\""), "{}", r.head);
    let zip = r.body;
    let r = upload(b.addr, &s, "copy", &zip, false);
    assert_eq!(r.status, 201, "{r:?}");
    for (name, text) in files {
        let f = file(b.addr, "copy", name).json();
        assert_eq!(f["text"], text, "{name}");
        let on_disk = std::fs::read(b.projects_root().join("copy").join(name)).unwrap();
        assert_eq!(on_disk, text.as_bytes(), "{name}");
    }
    assert_eq!(get(b.addr, "/api/projects/copy/zip").body, zip, "byte-identical");
    // An existing project is replaced only when asked.
    let r = upload(b.addr, &s, "copy", &zip, false);
    assert_eq!(r.status, 409, "{r:?}");
    put_file(b.addr, &s, "copy", "extra.st", "(* *)", None);
    let r = upload(b.addr, &s, "copy", &zip, true);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(file(b.addr, "copy", "extra.st").status, 404, "replaced whole");
    // A desktop zipper's archive: deflated, in a folder, with Mac litter.
    let raw = [
        Raw {
            deflate: true,
            ..Raw::file("line3/main.st", MAIN.as_bytes())
        },
        Raw {
            mode: 0o040_755,
            ..Raw::file("line3/", b"")
        },
        Raw::file("line3/io.map", MAP.as_bytes()),
        Raw::file("__MACOSX/line3/._main.st", b"\x00\x05\x16\x07"),
        Raw::file("line3/.DS_Store", b"\x00\x00\x00\x01Bud1"),
    ];
    let r = upload(b.addr, &s, "desk", &zip_raw(&raw), false);
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(tree(&b.projects_root().join("desk")), ["io.map", "main.st"]);
    assert_eq!(file(b.addr, "desk", "main.st").json()["text"], MAIN);
}

/// A file this build has no use for (a newer release's) is kept through a
/// zip download, a replace-upload and a new upload, listed by the upload,
/// and served as opaque text (card `project-unknown-files`).
#[test]
fn a_newer_releases_file_survives_a_download_and_a_replace_upload() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "orig", &[("main.st", MAIN), ("io.map", MAP)]);
    let kept = "{\r\n  \"curve\": [0.0, 1.5]\r\n}\r\n";
    let on_disk = b.projects_root().join("orig").join("pump-curves.json");
    std::fs::write(&on_disk, kept).unwrap();

    // The download holds it; a replace-upload of that download keeps it.
    let zip = get(b.addr, "/api/projects/orig/zip");
    assert_eq!(zip.status, 200, "{zip:?}");
    let r = upload(b.addr, &s, "orig", &zip.body, true);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(
        std::fs::read(&on_disk).unwrap(),
        kept.as_bytes(),
        "kept byte for byte"
    );
    assert_eq!(r.json()["kept"], json!(["pump-curves.json"]), "{r:?}");
    let f = file(b.addr, "orig", "pump-curves.json");
    assert_eq!(f.status, 200, "{f:?}");
    assert_eq!(f.json()["text"], kept);

    // A new project from such an archive is accepted, and builds.
    let raw = [
        Raw::file("main.st", MAIN.as_bytes()),
        Raw::file("blocks.st", BLOCKS.as_bytes()),
        Raw::file("io.map", MAP.as_bytes()),
        Raw::file("recipes.v2", b"recipe 1\n\tfill 30\n"),
        Raw::file("run.sh", b"rm -rf /"),
    ];
    let r = upload(b.addr, &s, "copy", &zip_raw(&raw), false);
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(
        tree(&b.projects_root().join("copy")),
        ["blocks.st", "io.map", "main.st", "recipes.v2", "run.sh"]
    );
    let mode = std::fs::metadata(b.projects_root().join("copy/run.sh")).unwrap();
    assert!(!is_executable(&mode), "a kept file is never executable");
    let files = Projects::in_state_dir(&b.state).unwrap().read("copy").unwrap();
    let built = build::build(
        "copy",
        &files,
        None,
        &Shape {
            defaults: defaults(),
            i_len: 8,
            q_len: 8,
        },
    )
    .expect("builds");
    let mut listed: Vec<&str> = built.problems.iter().map(|p| p.file.as_str()).collect();
    listed.sort_unstable();
    assert_eq!(listed, ["recipes.v2", "run.sh"], "{:#?}", built.problems);

    // The zip it downloads again uploads to a byte-identical one.
    let again = get(b.addr, "/api/projects/copy/zip");
    let r = upload(b.addr, &s, "twice", &again.body, false);
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(get(b.addr, "/api/projects/twice/zip").body, again.body);
}

/// Kept files count toward the limits a project has: a count, a size per
/// file and a total, and a flood of them is refused like any other.
#[test]
fn kept_files_are_held_to_the_projects_limits() {
    let b = Bench::new();
    let s = b.alice();
    let many: Vec<Raw> = (0..=project::zip::MAX_ENTRIES)
        .map(|k| Raw::file(&format!("n{k}.txt"), b"x"))
        .collect();
    let few: Vec<Raw> = (0..70).map(|k| Raw::file(&format!("n{k}.txt"), b"x")).collect();
    let big = vec![b'x'; project::MAX_FILE + 1];
    let each = vec![b'x'; project::MAX_FILE];
    let total: Vec<Raw> = (0..4).map(|k| Raw::file(&format!("t{k}.dat"), &each)).collect();
    let zeros = vec![0u8; 8 << 20];
    for (what, zip) in [
        ("past the archive's entries", zip_raw(&many)),
        ("past the project's kept files", zip_raw(&few)),
        ("one past the file cap", zip_raw(&[Raw::file("big.dat", &big)])),
        ("past the project's total", zip_raw(&total)),
        ("not text", zip_raw(&[Raw::file("blob.bin", b"\xff\xfe\x00")])),
        (
            "a bomb",
            zip_raw(&[Raw {
                deflate: true,
                size: Some(100),
                ..Raw::file("bomb.dat", &zeros)
            }]),
        ),
    ] {
        let r = upload(b.addr, &s, "flood", &zip, false);
        assert!(r.status == 422 || r.status == 413, "{what}: {r:?}");
        assert!(
            !b.projects_root().join("flood").exists(),
            "{what}: wrote something"
        );
    }
}

#[test]
fn hostile_archives_are_refused_and_write_nothing() {
    let b = Bench::new();
    let s = b.alice();
    let st = b"PROGRAM p END_PROGRAM";
    let symlink = Raw {
        mode: 0o120_777,
        ..Raw::file("link.st", b"/etc/passwd")
    };
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("slip", zip_raw(&[Raw::file("../evil.st", st)])),
        ("slip deep", zip_raw(&[Raw::file("a/../../evil.st", st)])),
        (
            "slip in folder",
            zip_raw(&[Raw::file("p/../../evil.st", st), Raw::file("p/x.st", st)]),
        ),
        ("absolute", zip_raw(&[Raw::file("/tmp/evil.st", st)])),
        ("windows", zip_raw(&[Raw::file("..\\..\\evil.st", st)])),
        ("drive", zip_raw(&[Raw::file("C:\\evil.st", st)])),
        ("drive relative", zip_raw(&[Raw::file("C:evil.st", st)])),
        (
            "nested",
            zip_raw(&[Raw::file("a/b/x.st", st), Raw::file("a/c.st", st)]),
        ),
        ("symlink", zip_raw(&[symlink])),
        (
            "a path, not a name",
            zip_raw(&[Raw::file("sub/run.sh", b"rm -rf /"), Raw::file("x.st", st)]),
        ),
        (
            "space in the name",
            zip_raw(&[Raw::file("run me.sh", b"rm -rf /")]),
        ),
        ("a backslash", zip_raw(&[Raw::file("a\\b.sh", b"x")])),
        ("a reserved name", zip_raw(&[Raw::file("revision.json", b"{}")])),
        (
            "a case twin of a known file",
            zip_raw(&[Raw::file("IO.MAP", b"x")]),
        ),
        ("a dot-leading name", zip_raw(&[Raw::file(".env", b"SECRET=1")])),
        (
            "an over-long name",
            zip_raw(&[Raw::file(&format!("{}.txt", "n".repeat(70)), b"x")]),
        ),
        ("dot file", zip_raw(&[Raw::file(".evil.st", st)])),
        (
            "duplicate",
            zip_raw(&[Raw::file("a.st", st), Raw::file("a.st", b"(* other *)")]),
        ),
        (
            "case twins",
            zip_raw(&[Raw::file("a.st", st), Raw::file("A.st", st)]),
        ),
        (
            "non-UTF-8 name",
            zip_raw(&[Raw {
                name: b"caf\xe9.st".to_vec(),
                utf8: false,
                ..Raw::file("x", st)
            }]),
        ),
        (
            "non-UTF-8 content",
            zip_raw(&[Raw::file("a.st", b"(* \xff\xfe *)")]),
        ),
        ("NUL in content", zip_raw(&[Raw::file("a.st", b"x\x00y")])),
        ("not a zip", b"PK\x03\x04 this is not an archive".to_vec()),
        ("empty body", Vec::new()),
    ];
    // Bombs: a deflate stream far past its declared size, declared sizes
    // past the cap, too many entries.
    let zeros = vec![0u8; 8 << 20];
    cases.push((
        "bomb lying about its size",
        zip_raw(&[Raw {
            deflate: true,
            size: Some(100),
            ..Raw::file("a.st", &zeros)
        }]),
    ));
    cases.push((
        "bomb declaring its size",
        zip_raw(&[Raw {
            deflate: true,
            ..Raw::file("a.st", &zeros)
        }]),
    ));
    let many: Vec<Raw> = (0..=project::zip::MAX_ENTRIES)
        .map(|k| Raw::file(&format!("f{k}.st"), b"(* *)"))
        .collect();
    cases.push(("too many entries", zip_raw(&many)));
    let files: Vec<Raw> = (0..=project::MAX_FILES)
        .map(|k| Raw::file(&format!("f{k}.st"), b"(* *)"))
        .collect();
    cases.push(("too many files", zip_raw(&files)));
    for (what, zip) in &cases {
        let r = upload(b.addr, &s, "victim", zip, false);
        assert!(r.status == 422 || r.status == 413, "{what}: {r:?}");
        assert_eq!(get(b.addr, "/api/projects/victim").status, 404, "{what}");
    }
    // A project that exists is left whole when a hostile replacement fails.
    b.project(&s, "kept", &[("main.st", MAIN)]);
    for (what, zip) in &cases {
        let r = upload(b.addr, &s, "kept", zip, true);
        assert!(r.status == 422 || r.status == 413, "{what}: {r:?}");
    }
    assert_eq!(tree(&b.projects_root()), ["kept", "kept/main.st"]);
    let mut outside = tree(&b.state);
    outside.retain(|p| !p.starts_with("projects"));
    assert_eq!(outside, ["accounts"], "nothing escaped the projects folder");
    assert!(!PathBuf::from("/tmp/evil.st").exists());
    // Not application/zip: refused before reading.
    let r = send(
        b.addr,
        "POST",
        "/api/projects/x/zip",
        Some(&s),
        "text/plain",
        b"x",
    );
    assert_eq!(r.status, 415, "{r:?}");
    // The body cap: past 2 MiB is refused from the head.
    let huge = vec![b'P'; (2 << 20) + 1];
    let r = upload(b.addr, &s, "huge", &huge, false);
    assert_eq!(r.status, 413, "{r:?}");
}

#[test]
fn a_project_deploys_through_the_approval_path_and_records_what_runs() {
    let b = Bench::new();
    let s = b.alice();
    b.project(
        &s,
        "line3",
        &[
            ("main.st", MAIN),
            ("blocks.st", BLOCKS),
            ("counter.st", COUNTER),
            ("io.map", MAP),
            ("project.settings", SETTINGS),
        ],
    );
    let before = b.head();
    let check = post_json(b.addr, "/api/projects/line3/check", Some(&s), &json!({})).json();
    assert_eq!(check["ok"], true, "{check}");
    let mods: Vec<&str> = check["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(mods, ["conveyor", "counter"], "{check}");
    assert_eq!(check["modules"][0]["drives"], json!(["lamp"]), "{check}");
    assert_eq!(check["modules"][0]["file"], "main.st", "{check}");
    assert_eq!(check["approval"]["tier"], "logic", "{check}");
    // The floor wants a replay for a logic change.
    let r = post_json(b.addr, "/api/projects/line3/deploy", Some(&s), &json!({}));
    assert_eq!(r.status, 428, "{r:?}");
    assert_eq!(b.head(), before);
    let r = b.deploy(&s, "line3");
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    assert_eq!(j["project"]["name"], "line3", "{j}");
    assert_eq!(j["user"], "alice", "{j}");
    assert_eq!(j["snapshot"], check["snapshot"], "{j}");
    assert_eq!(b.head(), check["snapshot"].as_str().unwrap());
    wait("both modules running", || b.modules() == ["conveyor", "counter"]);
    let running = get(b.addr, "/api/running").json();
    assert_eq!(running["project"], "line3", "{running}");
    assert_eq!(running["current"], true, "{running}");
    assert_eq!(
        get(b.addr, "/api/projects").json()["projects"][0]["running"],
        true
    );
    // The store's history names the project and the person.
    let log = get(b.addr, "/api/snapshots").json();
    let top = &log["log"][0];
    assert!(top["author"].as_str().unwrap().contains("line3"), "{log}");
    assert!(top["approver"].as_str().unwrap().contains("alice"), "{log}");
    // The running project cannot be deleted.
    let r = send(
        b.addr,
        "DELETE",
        "/api/projects/line3",
        Some(&s),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 409, "{r:?}");
    // Editing it is a draft: what runs does not move.
    put_file(
        b.addr,
        &s,
        "line3",
        "counter.st",
        &COUNTER.replace("n + 1", "n + 2"),
        None,
    );
    assert_eq!(b.head(), check["snapshot"].as_str().unwrap());
    // Renaming it carries the record.
    let r = post_json(
        b.addr,
        "/api/projects/line3/rename",
        Some(&s),
        &json!({ "to": "line3b" }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(get(b.addr, "/api/running").json()["project"], "line3b");
    // Rollback to what ran before, through the approval path: the record
    // stays, and says it is no longer what runs.
    let n = post_json(
        b.addr,
        &format!("/api/snapshots/{before}/replay"),
        Some(&s),
        &json!({}),
    )
    .json()["replay"]
        .as_u64()
        .unwrap();
    let r = post_json(
        b.addr,
        &format!("/api/snapshots/{before}/rollback"),
        Some(&s),
        &json!({ "replay": n }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    wait("the old module set", || b.modules() == ["conveyor"]);
    assert_eq!(b.head(), before);
    let running = get(b.addr, "/api/running").json();
    assert_eq!(
        (running["project"].as_str(), running["current"].as_bool()),
        (Some("line3b"), Some(false))
    );
}

#[test]
fn a_project_that_does_not_build_names_file_and_line_and_changes_nothing() {
    let b = Bench::new();
    let s = b.alice();
    let broken = "\
PROGRAM counter
VAR n : UDINT; END_VAR
  n := n + undefined_thing;
END_PROGRAM
";
    b.project(
        &s,
        "bad",
        &[
            ("main.st", MAIN),
            ("blocks.st", BLOCKS),
            ("z.st", broken),
            ("io.map", MAP),
        ],
    );
    let head = b.head();
    for path in ["check", "deploy", "replay"] {
        let r = post_json(b.addr, &format!("/api/projects/bad/{path}"), Some(&s), &json!({}));
        assert_eq!(r.status, 422, "{path}: {r:?}");
        let d = &r.json()["diagnostics"];
        assert_eq!(d[0]["file"], "z.st", "{d}");
        assert_eq!(d[0]["line"], 3, "{d}");
        assert!(
            d[0]["message"].as_str().unwrap().contains("UNDEFINED_THING"),
            "{d}"
        );
    }
    assert_eq!(b.head(), head);
    assert_eq!(b.modules(), ["conveyor"]);
    // A syntax error, the FB defined twice, two PROGRAMs of one name, an
    // empty project, a bad settings line: each pointed at.
    let cases: [(&[(&str, &str)], &str, u32); 5] = [
        (
            &[("a.st", "PROGRAM a\nVAR x : INT END_VAR\nEND_PROGRAM\n")],
            "a.st",
            2,
        ),
        (&[("a.st", BLOCKS), ("b.st", BLOCKS), ("c.st", MAIN)], "b.st", 1),
        (
            &[("a.st", COUNTER), ("b.st", &format!("\n\n{COUNTER}"))],
            "b.st",
            3,
        ),
        (&[("a.st", BLOCKS)], "", 0),
        (
            &[
                ("a.st", COUNTER),
                ("project.settings", "\n\nprogram counter scan_ms=0\n"),
            ],
            "project.settings",
            3,
        ),
    ];
    for (k, (files, at, line)) in cases.iter().enumerate() {
        let name = format!("case{k}");
        b.project(&s, &name, files);
        let r = post_json(
            b.addr,
            &format!("/api/projects/{name}/check"),
            Some(&s),
            &json!({}),
        );
        assert_eq!(r.status, 422, "{name}: {r:?}");
        let d = &r.json()["diagnostics"];
        let hit = d
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["file"] == *at && x["line"] == *line);
        assert!(hit, "{name}: want {at}:{line}, got {d}");
    }
    assert_eq!(b.head(), head);
}

/// A function block that declares RETAIN: the checker warns (it is not
/// kept inside a function block) and the project still builds.
const RETAIN_BLOCKS: &str = "\
FUNCTION_BLOCK Latch
VAR_INPUT set : BOOL; reset : BOOL; END_VAR
VAR_OUTPUT q : BOOL; END_VAR
VAR RETAIN kept : INT; END_VAR
  q := (q OR set) AND NOT reset;
  kept := kept + 1;
END_FUNCTION_BLOCK
";

#[test]
fn warnings_are_listed_by_the_check_and_never_stop_a_deploy() {
    let b = Bench::new();
    let s = b.alice();
    b.project(
        &s,
        "warned",
        &[("main.st", MAIN), ("blocks.st", RETAIN_BLOCKS), ("io.map", MAP)],
    );
    // A layout another release wrote: the API refuses to save one that
    // does not read, but a folder can hold it.
    std::fs::write(
        b.state.join("projects/warned/diagram.layout"),
        "this is not a layout\n",
    )
    .unwrap();
    let before = b.head();
    let r = post_json(b.addr, "/api/projects/warned/check", Some(&s), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    let check = r.json();
    assert_eq!(check["ok"], true, "{check}");
    assert_eq!(check["diagnostics"], json!([]), "no errors: {check}");
    let w = check["warnings"].as_array().unwrap();
    assert_eq!(w.len(), 2, "{check}");
    assert!(w.iter().all(|x| x["severity"] == "warning"), "{check}");
    let retain = w.iter().find(|x| x["file"] == "blocks.st").expect("the RETAIN");
    assert_eq!(retain["line"], 4, "{check}");
    assert!(
        retain["message"]
            .as_str()
            .unwrap()
            .contains("RETAIN inside a function block"),
        "{check}"
    );
    let layout = w
        .iter()
        .find(|x| x["file"] == "diagram.layout")
        .expect("the layout");
    assert_eq!(layout["line"], 1, "{check}");
    assert_eq!(b.head(), before, "a check changes nothing");
    // The deploy is exactly what it is without the warnings.
    let r = b.deploy(&s, "warned");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["snapshot"], check["snapshot"]);
    wait("the module running", || b.modules() == ["conveyor"]);
}

#[test]
fn a_project_with_an_error_and_a_warning_lists_both_told_apart() {
    let b = Bench::new();
    let s = b.alice();
    let broken = "\
PROGRAM counter
VAR n : UDINT; END_VAR
  n := n + undefined_thing;
END_PROGRAM
";
    b.project(
        &s,
        "mixed",
        &[
            ("main.st", MAIN),
            ("blocks.st", RETAIN_BLOCKS),
            ("z.st", broken),
            ("io.map", MAP),
        ],
    );
    let head = b.head();
    let r = post_json(b.addr, "/api/projects/mixed/check", Some(&s), &json!({}));
    assert_eq!(r.status, 422, "the error fails the check: {r:?}");
    let j = r.json();
    let errors = j["diagnostics"].as_array().unwrap();
    assert!(
        errors.iter().all(|d| d["severity"] == "error") && errors.iter().any(|d| d["file"] == "z.st"),
        "{j}"
    );
    let warnings = j["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{j}");
    assert_eq!(warnings[0]["severity"], "warning", "{j}");
    assert_eq!(warnings[0]["file"], "blocks.st", "{j}");
    assert_eq!(warnings[0]["line"], 4, "{j}");
    assert_eq!(b.head(), head);
}

#[test]
fn concurrent_saves_never_tear_a_file() {
    let b = Arc::new(Bench::new());
    let s = b.alice();
    b.project(&s, "p", &[("main.st", MAIN)]);
    let texts: Vec<String> = (0..8)
        .map(|k| format!("(* writer {k} *)\n{}", "x".repeat(20_000 + k)))
        .collect();
    let handles: Vec<_> = texts
        .iter()
        .cloned()
        .map(|t| {
            let (b, s) = (Arc::clone(&b), s.clone());
            thread::spawn(move || {
                for _ in 0..5 {
                    let r = put_file(b.addr, &s, "p", "main.st", &t, None);
                    assert_eq!(r.status, 200, "{r:?}");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let f = file(b.addr, "p", "main.st").json();
    let text = f["text"].as_str().unwrap();
    assert!(texts.iter().any(|t| t == text), "a whole save, not a mix");
    assert_eq!(f["version"], project::version(text.as_bytes()));
    assert_eq!(
        tree(&b.projects_root()),
        ["p", "p/main.st"],
        "no temporaries left"
    );
    // Racing creates of one name: exactly one wins.
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (b, s) = (Arc::clone(&b), s.clone());
            thread::spawn(move || {
                post_json(b.addr, "/api/projects", Some(&s), &json!({ "name": "race" })).status
            })
        })
        .collect();
    let mut codes: Vec<u16> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    codes.sort_unstable();
    assert_eq!(codes, [201, 409, 409, 409, 409, 409, 409, 409]);
    // Optimistic saves from one version: exactly one lands.
    let v = file(b.addr, "p", "main.st").json()["version"]
        .as_str()
        .unwrap()
        .to_string();
    let handles: Vec<_> = (0..6)
        .map(|k| {
            let (b, s, v) = (Arc::clone(&b), s.clone(), v.clone());
            thread::spawn(move || {
                put_file(b.addr, &s, "p", "main.st", &format!("(* {k} *)"), Some(Some(&v))).status
            })
        })
        .collect();
    let mut codes: Vec<u16> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    codes.sort_unstable();
    assert_eq!(codes, [200, 409, 409, 409, 409, 409]);
}

#[test]
fn a_deploy_racing_saves_runs_one_whole_version() {
    let b = Arc::new(Bench::new());
    let s = b.alice();
    let v1 = COUNTER.to_string();
    let v2 = COUNTER.replace("n + 1", "n + 2");
    b.project(
        &s,
        "p",
        &[
            ("main.st", MAIN),
            ("blocks.st", BLOCKS),
            ("counter.st", &v1),
            ("io.map", MAP),
        ],
    );
    let shape = Shape {
        defaults: defaults(),
        i_len: 32,
        q_len: 32,
    };
    let id_of = |counter: &str| {
        let files = Files(BTreeMap::from([
            ("main.st".to_string(), MAIN.to_string()),
            ("blocks.st".to_string(), BLOCKS.to_string()),
            ("counter.st".to_string(), counter.to_string()),
            ("io.map".to_string(), MAP.to_string()),
        ]));
        build::build("p", &files, Some(&running()), &shape)
            .unwrap()
            .change
            .id()
            .to_string()
    };
    let ids = [id_of(&v1), id_of(&v2)];
    let initial = b.head();
    let stop = Arc::new(AtomicBool::new(false));
    let saver = {
        let (b, s, stop) = (Arc::clone(&b), s.clone(), Arc::clone(&stop));
        let (v1, v2) = (v1.clone(), v2.clone());
        thread::spawn(move || {
            let mut k = 0usize;
            while !stop.load(Ordering::Relaxed) {
                let t = if k.is_multiple_of(2) { &v2 } else { &v1 };
                assert_eq!(put_file(b.addr, &s, "p", "counter.st", t, None).status, 200);
                k += 1;
            }
        })
    };
    let mut landed = 0;
    for _ in 0..6 {
        let r = b.deploy(&s, "p");
        // A save between replay and deploy makes the evidence another
        // content's: refused, nothing changed. Otherwise one whole version.
        assert!(r.status == 200 || r.status == 428, "{r:?}");
        let head = b.head();
        assert!(ids.contains(&head) || head == initial, "torn: {head}");
        if r.status == 200 {
            landed += 1;
            assert!(ids.contains(&r.json()["snapshot"].as_str().unwrap().to_string()));
        }
    }
    stop.store(true, Ordering::Relaxed);
    saver.join().unwrap();
    // Quiet now: a deploy lands.
    if landed == 0 {
        let r = b.deploy(&s, "p");
        assert_eq!(r.status, 200, "{r:?}");
    }
    assert!(ids.contains(&b.head()));
}

/// `device-import`: an uploaded EDS is kept as the project's `NAME.eds`
/// (its stem as a slug), checked to read as an EDS; the map may then name
/// it with `eds=NAME.eds`.
#[test]
fn an_eds_imports_into_a_project_as_a_device_file() {
    const FACTS: &str = include_str!("../../helmsman-proto/tests/fixtures/e1213-facts.eds");
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "dev", &[]);
    let r = send(
        b.addr,
        "POST",
        "/api/projects/dev/import?file=Moxa%20E1213%20(v2.0).EDS",
        Some(&s),
        "application/octet-stream",
        FACTS.as_bytes(),
    );
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(r.json()["name"], "moxa-e1213-v2-0.eds");
    let kept = file(b.addr, "dev", "moxa-e1213-v2-0.eds").json()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(kept, FACTS, "byte for byte");
    // Garbage is not an EDS; binary is not text.
    let r = send(
        b.addr,
        "POST",
        "/api/projects/dev/import?file=junk.eds",
        Some(&s),
        "application/octet-stream",
        b"[Device]\n  this is not = an EDS ; ; ;\n[[[",
    );
    assert_eq!(r.status, 422, "{r:?}");
    let r = send(
        b.addr,
        "POST",
        "/api/projects/dev/import?file=bin.eds",
        Some(&s),
        "application/octet-stream",
        &[0xff, 0xfe, 0x00, 0x01],
    );
    assert_eq!(r.status, 422, "{r:?}");
    // A name nothing survives of.
    let r = send(
        b.addr,
        "POST",
        "/api/projects/dev/import?file=---.eds",
        Some(&s),
        "application/octet-stream",
        FACTS.as_bytes(),
    );
    assert_eq!(r.status, 400, "{r:?}");
    // The file is a project file like any other: it is in the zip.
    let zip = send(b.addr, "GET", "/api/projects/dev/zip", Some(&s), "", &[]);
    assert_eq!(zip.status, 200, "{zip:?}");
    let files = helmsman_project::read_zip(&zip.body).unwrap();
    assert_eq!(files.get("moxa-e1213-v2-0.eds"), Some(FACTS));
}

#[test]
fn plcopen_and_st_files_import_into_a_project_and_build() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "imp", &[]);
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../helmsman-iec/tests/plcopen");
    let xml = std::fs::read(fixtures.join("motor.xml")).unwrap();
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=motor.xml",
        Some(&s),
        "application/xml",
        &xml,
    );
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(r.json()["name"], "motor.st");
    let st = file(b.addr, "imp", "motor.st").json()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(st.contains("PROGRAM"), "{st}");
    let r = post_json(b.addr, "/api/projects/imp/check", Some(&s), &json!({}));
    assert_eq!(r.status, 200, "the lowered ST builds: {r:?}");
    // Again without replace: it exists.
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=motor.xml",
        Some(&s),
        "application/xml",
        &xml,
    );
    assert_eq!(r.status, 409, "{r:?}");
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=motor.xml&replace=true",
        Some(&s),
        "application/xml",
        &xml,
    );
    assert_eq!(r.status, 201, "{r:?}");
    // Every PLCopen fixture lowers to ST that builds as a project.
    for entry in std::fs::read_dir(&fixtures).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().replace('-', "_");
        let pname = format!("x{}", name.to_ascii_lowercase().replace('_', "-"));
        b.project(&s, &pname, &[]);
        let r = send(
            b.addr,
            "POST",
            &format!("/api/projects/{pname}/import?file={name}.xml"),
            Some(&s),
            "application/xml",
            &std::fs::read(&path).unwrap(),
        );
        assert_eq!(r.status, 201, "{}: {r:?}", path.display());
        let r = post_json(
            b.addr,
            &format!("/api/projects/{pname}/check"),
            Some(&s),
            &json!({}),
        );
        assert_eq!(r.status, 200, "{}: {r:?}", path.display());
    }
    // ST imports as it is; hostile or unknown files are refused.
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=extra.st",
        Some(&s),
        "text/plain",
        COUNTER.as_bytes(),
    );
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(file(b.addr, "imp", "extra.st").json()["text"], COUNTER);
    // An L5X outside the ladder subset is refused whole, every problem
    // with its routine and rung; nothing is written.
    let l5x_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../helmsman-iec/tests/fixtures/l5x");
    let l5x = std::fs::read(l5x_dir.join("line3.L5X")).unwrap();
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=line3.L5X",
        Some(&s),
        "application/xml",
        &l5x,
    );
    assert_eq!(r.status, 422, "{r:?}");
    let e = r.json()["error"].as_str().unwrap().to_string();
    for part in [
        "line3.L5X is not converted",
        "routine MainRoutine, rung 1",
        "routine Calc",
        "routine Seq",
    ] {
        assert!(e.contains(part), "{part} in {e}");
    }
    assert_eq!(file(b.addr, "imp", "line3.st").status, 404);
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=x.L5X",
        Some(&s),
        "application/xml",
        b"<!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><RSLogix5000Content>&e;</RSLogix5000Content>",
    );
    assert_eq!(r.status, 422, "{r:?}");
    // Ladder in the subset becomes one file that builds: a PROGRAM per task.
    b.project(&s, "lad", &[]);
    let r = send(
        b.addr,
        "POST",
        "/api/projects/lad/import?file=bench.L5X",
        Some(&s),
        "application/xml",
        &std::fs::read(l5x_dir.join("ladder.L5X")).unwrap(),
    );
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(r.json()["name"], "bench.st");
    let st = file(b.addr, "lad", "bench.st").json()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(st.contains("PROGRAM MainTask"), "{st}");
    let r = post_json(b.addr, "/api/projects/lad/check", Some(&s), &json!({}));
    assert_eq!(r.status, 200, "the converted ladder builds: {r:?}");
    assert_eq!(r.json()["modules"][0]["name"], "maintask", "{r:?}");
    for bad in ["..%2fx.st", "x.exe", "noext", "%2e%2e.st"] {
        let r = send(
            b.addr,
            "POST",
            &format!("/api/projects/imp/import?file={bad}"),
            Some(&s),
            "text/plain",
            b"x",
        );
        assert!(r.status == 400 || r.status == 415, "{bad}: {r:?}");
    }
    let r = send(
        b.addr,
        "POST",
        "/api/projects/imp/import?file=y.xml",
        Some(&s),
        "application/xml",
        b"<!DOCTYPE x [<!ENTITY a \"b\">]><project/>",
    );
    assert_eq!(r.status, 422, "{r:?}");
}

/// `ladder.L5X` (`MainTask` periodic every 10 ms) with its task's Rate set
/// to `rate`.
fn l5x_rated(rate: &str) -> Vec<u8> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../helmsman-iec/tests/fixtures/l5x");
    let src = std::fs::read_to_string(dir.join("ladder.L5X")).unwrap();
    let from = "Type=\"PERIODIC\" Rate=\"10\"";
    assert!(src.contains(from), "the fixture's MainTask");
    src.replace(from, &format!("Type=\"PERIODIC\" Rate=\"{rate}\""))
        .into_bytes()
}

fn import_l5x(b: &Bench, s: &str, project: &str, query: &str, body: &[u8]) -> Resp {
    send(
        b.addr,
        "POST",
        &format!("/api/projects/{project}/import?file=bench.L5X{query}"),
        Some(s),
        "application/xml",
        body,
    )
}

#[test]
fn an_imported_periodic_task_runs_at_its_logix_rate() {
    let b = Bench::new();
    let s = b.alice();
    // A project with settings of its own: they stay, MainTask's line is added.
    b.project(&s, "lad", &[("project.settings", "author Nick\n")]);
    let r = import_l5x(&b, &s, "lad", "", &l5x_rated("25"));
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(r.json()["notes"], json!([]), "{r:?}");
    let settings = file(b.addr, "lad", "project.settings").json()["text"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(settings, "author Nick\nprogram MainTask scan_ms=25\n");
    // What a deploy would run: MainTask's module every 25 ms, not the
    // default scan (this bench takes no map, so it is built, not deployed).
    let r = post_json(b.addr, "/api/projects/lad/check", Some(&s), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    let files = Projects::in_state_dir(&b.state).unwrap().read("lad").unwrap();
    let shape = Shape {
        defaults: defaults(),
        i_len: 32,
        q_len: 32,
    };
    let built = build::build("lad", &files, None, &shape).unwrap();
    let manifest = &built.change.modules["maintask"].manifest;
    let scan: Vec<&str> = manifest
        .lines()
        .filter_map(|l| l.strip_prefix("scan_ms"))
        .map(str::trim)
        .collect();
    assert_eq!(scan, ["25"], "{manifest}");

    // Imported again with another rate: the engineer's scan_ms is kept,
    // and the response says so.
    let r = import_l5x(&b, &s, "lad", "&replace=true", &l5x_rated("50"));
    assert_eq!(r.status, 201, "{r:?}");
    let notes = r.json()["notes"].clone();
    assert_eq!(
        notes,
        json!(["project.settings keeps program MainTask scan_ms=25; its Logix task runs every 50 ms"]),
        "{r:?}"
    );
    assert_eq!(
        file(b.addr, "lad", "project.settings").json()["text"],
        "author Nick\nprogram MainTask scan_ms=25\n"
    );

    // A project without settings gets a file of one line.
    b.project(&s, "fresh", &[]);
    let r = import_l5x(&b, &s, "fresh", "", &l5x_rated("10.000"));
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(
        file(b.addr, "fresh", "project.settings").json()["text"],
        "program MainTask scan_ms=10\n"
    );

    // A rate the box cannot scan refuses the whole file: nothing written.
    b.project(&s, "bad", &[]);
    for rate in ["0", "-5", "1e9", "10001", "2.5", "abc", &"9".repeat(4000)] {
        let r = import_l5x(&b, &s, "bad", "", &l5x_rated(rate));
        assert_eq!(r.status, 422, "Rate={rate:?}: {r:?}");
        let e = r.json()["error"].as_str().unwrap().to_string();
        assert!(e.contains("task MainTask"), "{e}");
        assert_eq!(file(b.addr, "bad", "bench.st").status, 404, "{rate:?}");
        assert_eq!(file(b.addr, "bad", "project.settings").status, 404, "{rate:?}");
    }
}

// ---- the binary ------------------------------------------------------------------

struct Plc {
    child: Child,
    addr: SocketAddr,
}

impl Drop for Plc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn plc_projects(state: &Path) -> Plc {
    // The box takes the token it finds in its state directory, so the
    // tests' reads (every read needs a session: card read-lock) use TOKEN.
    std::fs::create_dir_all(state).unwrap();
    std::fs::write(state.join("api-token"), TOKEN).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
        .args(["--opcua", "off", "--projects"])
        .args(["--bind", "127.0.0.1", "--encap-port", "0", "--io-port", "0"])
        .args(["--api", "127.0.0.1:0", "--state-dir"])
        .arg(state)
        .env(EXIT_WITH_STDIN, "1")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut addr = None;
    let mut said = String::new();
    while addr.is_none() {
        let mut line = String::new();
        assert!(
            stderr.read_line(&mut line).unwrap() > 0,
            "PLC exited ({:?}) before it said where its API is:\n{said}",
            child.wait()
        );
        said.push_str(&line);
        if let Some(rest) = line
            .strip_prefix("helmsman-plc: API on https://")
            .or_else(|| line.strip_prefix("helmsman-plc: API on http://"))
        {
            addr = rest.split('/').next().and_then(|a| a.parse().ok());
        }
    }
    // Keep draining so the child never blocks on a full pipe.
    thread::spawn(move || {
        let mut sink = String::new();
        let _ = stderr.read_to_string(&mut sink);
    });
    Plc {
        child,
        addr: addr.unwrap(),
    }
}

#[test]
fn the_box_boots_the_deployed_project_or_nothing_before_one() {
    let state = tmp("boot");
    // Before any deploy: up, running nothing, waiting for one.
    let plc = plc_projects(&state);
    let r = get(plc.addr, "/api/running").json();
    assert_eq!(r["project"], Json::Null, "{r}");
    assert_eq!(get(plc.addr, "/api/modules").json(), json!([]));
    assert_eq!(get(plc.addr, "/api/projects").json()["projects"], json!([]));
    drop(plc);
    // A deployed project: in the store, recorded as running.
    let files = Files(BTreeMap::from([
        ("main.st".to_string(), MAIN.to_string()),
        ("blocks.st".to_string(), BLOCKS.to_string()),
        ("io.map".to_string(), MAP.to_string()),
    ]));
    let shape = Shape {
        defaults: Defaults {
            period: Duration::from_millis(10),
            i: Window::new(0, 32),
            q: Window::new(0, 32),
            m: 1024,
        },
        i_len: 32,
        q_len: 32,
    };
    let built = build::build("line3", &files, None, &shape).unwrap();
    let id = Store::open(&state.join("store"))
        .unwrap()
        .commit(&built.change, &meta())
        .unwrap();
    let projects = Projects::in_state_dir(&state).unwrap();
    projects.install("line3", &files, false).unwrap();
    projects
        .record(&project::Running {
            name: "line3".into(),
            snapshot: id.to_string(),
        })
        .unwrap();
    let plc = plc_projects(&state);
    let r = get(plc.addr, "/api/running").json();
    assert_eq!(
        (r["project"].as_str(), r["current"].as_bool()),
        (Some("line3"), Some(true)),
        "{r}"
    );
    wait("the conveyor running", || {
        get(plc.addr, "/api/modules").json()[0]["name"] == "conveyor"
    });
    let r = get(plc.addr, "/api/modules/conveyor").json();
    assert!(
        r["source"].as_str().unwrap().contains("(* file blocks.st *)"),
        "{r}"
    );
}

#[test]
fn projects_takes_no_other_module_source() {
    let out = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
        .args(["--opcua", "off", "--projects", "x.st"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--projects"));
}

// ---- forcing ---------------------------------------------------------------------

fn force(addr: SocketAddr, s: &str, body: &Json) -> Resp {
    post_json(addr, "/api/forces", Some(s), body)
}

fn release(addr: SocketAddr, s: &str, path: &str) -> Resp {
    send(addr, "DELETE", path, Some(s), "application/json", b"")
}

impl Bench {
    /// Waits `scans` more scans, asserting `ok` at every look.
    fn holds(&self, scans: u64, what: &str, mut ok: impl FnMut() -> bool) {
        let from = self.ticks.load(Ordering::Relaxed);
        wait(what, || {
            assert!(ok(), "{what} broke");
            self.ticks.load(Ordering::Relaxed) > from + scans
        });
    }

    fn audited(&self, needle: &str) -> bool {
        get(self.addr, "/api/audit?limit=1000")
            .json()
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["detail"].as_str().unwrap_or_default().contains(needle))
    }
}

#[test]
fn a_force_holds_across_scans_until_released() {
    let b = Bench::new();
    let s = b.alice();
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
    let r = force(b.addr, &s, &json!({ "signal": "start", "value": false }));
    assert_eq!(r.status, 201, "{r:?}");
    let id = r.json()["id"].as_u64().unwrap();
    wait("the lamp off", || b.cmd("lamp") == Some(Value::Bool(false)));
    // The I/O read sets start every scan; the force wins every scan.
    b.holds(50, "the lamp held off", || {
        b.cmd("lamp") == Some(Value::Bool(false))
    });
    // Reads mark it.
    let start = get(b.addr, "/api/signals/start").json();
    assert_eq!(
        (start["forced"].as_bool(), start["value"].as_bool()),
        (Some(true), Some(false)),
        "{start}"
    );
    let lamp = get(b.addr, "/api/signals/lamp").json();
    assert_eq!(lamp["forced"], false, "{lamp}");
    assert_eq!(b.forces()[0]["signal"], "start");
    assert_eq!(b.forces()[0]["by"], "alice (engineer)");
    let mut trace = get(b.addr, "/api/modules/conveyor/trace");
    wait("a trace", || {
        trace = get(b.addr, "/api/modules/conveyor/trace");
        trace.status == 200
    });
    assert_eq!(trace.json()["forces"][0]["signal"], "start", "{trace:?}");
    // An address in the input image, after the read, before the scan.
    let r = force(b.addr, &s, &json!({ "address": "%IX0.3", "value": true }));
    assert_eq!(r.status, 201, "{r:?}");
    let r = force(b.addr, &s, &json!({ "address": "%IW2", "value": 4660 }));
    assert_eq!(r.status, 201, "{r:?}");
    wait("the image forced", || {
        let img = b.image.lock().unwrap_or_else(PoisonError::into_inner).clone();
        img[0] == 0b1000 && img[2..4] == [0x34, 0x12]
    });
    // Forcing the same point again replaces it.
    let r = force(b.addr, &s, &json!({ "address": "%ix0.3", "value": false }));
    assert_eq!(r.status, 201, "{r:?}");
    assert_eq!(b.forces().len(), 3);
    // What is refused.
    let refused = [
        (json!({ "signal": "lamp", "value": true }), 409),
        (json!({ "signal": "nope", "value": true }), 404),
        (json!({ "signal": "start", "value": 5 }), 422),
        (json!({ "signal": "start" }), 400),
        (json!({ "signal": "start", "value": "true" }), 400),
        (
            json!({ "signal": "start", "address": "%IX0.0", "value": true }),
            400,
        ),
        (json!({ "address": "%QX0.0", "value": true }), 422),
        (json!({ "address": "%IX32.0", "value": true }), 422),
        (json!({ "address": "%IX0.8", "value": true }), 422),
        (json!({ "address": "%IB0", "value": 256 }), 422),
        (json!({ "address": "%IB0", "value": -1 }), 422),
        (json!({ "address": "%IX0.0", "value": 1 }), 422),
        (json!({ "address": "../%IX0.0", "value": true }), 422),
        (json!({ "value": true }), 400),
        (json!({ "signal": "start", "value": true, "extra": 1 }), 400),
    ];
    for (body, status) in refused {
        let r = force(b.addr, &s, &body);
        assert_eq!(r.status, status, "{body}: {r:?}");
    }
    assert_eq!(b.forces().len(), 3);
    // Release one: the lamp follows the read again.
    let r = release(b.addr, &s, &format!("/api/forces/{id}"));
    assert_eq!(r.status, 200, "{r:?}");
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
    assert_eq!(get(b.addr, "/api/signals/start").json()["forced"], false);
    assert_eq!(release(b.addr, &s, &format!("/api/forces/{id}")).status, 404);
    assert_eq!(release(b.addr, &s, "/api/forces/x1").status, 404);
    // Release all.
    let r = release(b.addr, &s, "/api/forces");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.forces(), Vec::<Json>::new());
    wait("the image free", || {
        b.image
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .all(|x| *x == 0)
    });
    assert!(b.audited(&format!("force {id}: signal start := false")));
    assert!(b.audited(&format!("force {id} released: signal start")));
    assert!(b.audited("forces released: all (2)"));
}

#[test]
fn forcing_needs_an_engineer_session() {
    let b = Bench::new();
    let bob = b.login("bob", BOB);
    let body = json!({ "signal": "start", "value": false }).to_string();
    for (method, path) in [
        ("POST", "/api/forces"),
        ("DELETE", "/api/forces"),
        ("DELETE", "/api/forces/1"),
    ] {
        let r = send(b.addr, method, path, None, "application/json", body.as_bytes());
        assert_eq!(r.status, 401, "{method} {path}: {r:?}");
        let r = send(
            b.addr,
            method,
            path,
            Some(TOKEN),
            "application/json",
            body.as_bytes(),
        );
        assert_eq!(r.status, 403, "{method} {path}: {r:?}");
        let r = send(
            b.addr,
            method,
            path,
            Some(&bob),
            "application/json",
            body.as_bytes(),
        );
        assert_eq!(r.status, 403, "{method} {path}: {r:?}");
    }
    assert_eq!(b.forces(), Vec::<Json>::new());
    b.holds(20, "the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
}

#[test]
fn forces_end_on_logout_on_expiry_and_on_deploy() {
    let b = Bench::new();
    let a = b.alice();
    let carol = b.login("carol", CAROL);
    let r = force(b.addr, &a, &json!({ "signal": "start", "value": false }));
    assert_eq!(r.status, 201, "{r:?}");
    let r = force(b.addr, &carol, &json!({ "address": "%IX0.1", "value": true }));
    assert_eq!(r.status, 201, "{r:?}");
    wait("the lamp off", || b.cmd("lamp") == Some(Value::Bool(false)));
    // Alice logs out: her force ends with her session, Carol's stays.
    let r = post_json(b.addr, "/api/logout", Some(&a), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    let left = b.forces();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0]["address"], "%IX0.1");
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
    assert!(b.audited("released by the box (its session ended): signal start"));
    // Idle past the limit: the sweep ends Carol's.
    b.clock
        .fetch_add(account::SESSION_IDLE.as_secs(), Ordering::SeqCst);
    wait("the expired session's force gone", || b.forces().is_empty());
    assert!(b.audited("released by the box (its session ended): %IX0.1"));
    // A deploy ends every force.
    let a = b.alice();
    b.project(
        &a,
        "p",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    let r = force(b.addr, &a, &json!({ "signal": "start", "value": false }));
    assert_eq!(r.status, 201, "{r:?}");
    let r = b.deploy(&a, "p");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.forces(), Vec::<Json>::new());
    assert!(b.audited("released by the box (a project was deployed): signal start"));
    wait("the lamp on under the new program", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });
}

fn seed(state: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
        .args(["project", "seed", "--state-dir"])
        .arg(state)
        .args(["--scan-ms", "10"])
        .args(args)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

/// A requirement test checks the lamp follows start within a few scans
/// (`helmsman_iec::spec`): green against MAIN.
const TEST_GREEN: &str = "\
(* The lamp is on within 50 ms of start. *)
PROGRAM test_lamp
VAR_INPUT lamp : BOOL; END_VAR
VAR_OUTPUT start : BOOL; done : BOOL; END_VAR
VAR t : TON; lamp_follows_start : ASSERT; (* on within 50 ms *) END_VAR
  start := TRUE;
  t(IN := TRUE, PT := T#50ms);
  IF t.Q THEN
    lamp_follows_start(COND := lamp);
    done := TRUE;
  END_IF;
END_PROGRAM
";

/// The same test demanding the opposite: red against MAIN.
const TEST_RED: &str = "\
(* The lamp stays off while start is held. *)
PROGRAM test_lamp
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

/// Requirement tests (TODO.md spec-tests): `test_*.st` files run on the
/// box through `POST /api/projects/{p}/tests` (token or session, nothing
/// changes), never build into a module, and a red one refuses no deploy
/// (Nick, 2026-11-15): the deploy's answer and its audit line name it.
#[test]
fn requirement_tests_run_on_the_box_and_a_red_one_is_named_by_the_deploy_it_does_not_refuse() {
    let b = Bench::new();
    let s = b.alice();
    b.project(
        &s,
        "line3",
        &[
            ("main.st", MAIN),
            ("blocks.st", BLOCKS),
            ("io.map", MAP),
            ("test_lamp.st", TEST_RED),
        ],
    );
    let before = b.head();
    // The test file is no module.
    let check = post_json(b.addr, "/api/projects/line3/check", Some(&s), &json!({})).json();
    assert_eq!(check["ok"], true, "{check}");
    let mods: Vec<&str> = check["modules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap())
        .collect();
    assert_eq!(mods, ["conveyor"], "{check}");
    // The tests run with the token too (a read).
    let r = post_json(b.addr, "/api/projects/line3/tests", Some(TOKEN), &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    assert_eq!(j["ok"], false, "{j}");
    assert_eq!(j["tests"].as_array().unwrap().len(), 1, "{j}");
    assert_eq!(j["tests"][0]["file"], "test_lamp.st", "{j}");
    assert_eq!(
        j["tests"][0]["requirement"], "The lamp stays off while start is held.",
        "{j}"
    );
    assert_eq!(j["tests"][0]["passed"], false, "{j}");
    assert!(
        j["tests"][0]["why"]
            .as_str()
            .unwrap()
            .starts_with("lamp stays off failed at "),
        "{j}"
    );
    assert_eq!(j["red"].as_array().unwrap().len(), 1, "{j}");
    assert_eq!(
        post_json(b.addr, "/api/projects/nope/tests", Some(TOKEN), &json!({})).status,
        404
    );
    assert_eq!(
        post_json(b.addr, "/api/projects/line3/tests", None, &json!({})).status,
        401,
        "no credential, no run"
    );
    // A red test refuses nothing: the deploy lands, and its answer names
    // the test so the page can say so.
    let r = b.deploy(&s, "line3");
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    assert_eq!(j["applied"], true, "{j}");
    assert_eq!(j["red"].as_array().unwrap().len(), 1, "{j}");
    assert!(j["red"][0].as_str().unwrap().contains("test_lamp"), "{j}");
    assert_ne!(b.head(), before, "committed");
    wait("the module running", || b.modules() == ["conveyor"]);
    // Fixed: green, and the deploy goes through.
    let r = put_file(b.addr, &s, "line3", "test_lamp.st", TEST_GREEN, None);
    assert_eq!(r.status, 200, "{r:?}");
    let j = post_json(b.addr, "/api/projects/line3/tests", Some(&s), &json!({})).json();
    assert_eq!(j["ok"], true, "{j}");
    assert_eq!(j["tests"][0]["passed"], true, "{j}");
    assert_eq!(j["tests"][0]["why"], "", "{j}");
    let r = b.deploy(&s, "line3");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["red"], json!([]), "{r:?}");
    wait("the module running", || b.modules() == ["conveyor"]);
    // The runs, and the deploy made with a test red, are audited.
    let audit = get(b.addr, "/api/audit?limit=1000").json();
    let detail: Vec<String> = audit["entries"]
        .as_array()
        .or_else(|| audit.as_array())
        .map(|a| {
            a.iter()
                .map(|e| e["detail"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        detail.iter().any(|d| d.contains("1 test(s), 1 red")),
        "the red run is audited: {detail:?}"
    );
    assert!(
        detail.iter().any(
            |d| d.contains("applied") && d.contains("deployed with 1 requirement test(s) red: test_lamp")
        ),
        "the deploy with a red test is audited: {detail:?}"
    );
}

/// Card seed-deploys: a first install makes the project and nothing
/// else. The store stays empty and the box boots running nothing, until
/// an engineer deploys through the approval path (covered by
/// `a_project_deploys_through_the_approval_path_and_records_what_runs`).
#[test]
fn a_first_install_seeds_a_project_without_deploying_it_and_never_again() {
    let state = tmp("seed");
    let line = concat!(env!("CARGO_MANIFEST_DIR"), "/programs/line.st");
    // Nothing named: nothing done (the program-mode unit runs it so).
    let (ok, out) = seed(&state, &[]);
    assert!(ok && out.contains("no project to seed"), "{out}");
    // A first install: made, not deployed, not recorded as running.
    let (ok, out) = seed(&state, &["line", line]);
    assert!(
        ok && out.contains("project line made; nothing runs until an engineer deploys it"),
        "{out}"
    );
    assert!(
        Store::open(&state.join("store"))
            .unwrap()
            .head()
            .unwrap()
            .is_none(),
        "no snapshot"
    );
    let projects = Projects::in_state_dir(&state).unwrap();
    assert_eq!(projects.running(), None, "nothing recorded as running");
    assert_eq!(projects.list().unwrap(), ["line"]);
    assert_eq!(
        projects.file("line", "line.st").unwrap(),
        std::fs::read_to_string(line).unwrap()
    );
    let plc = plc_projects(&state);
    let r = get(plc.addr, "/api/running").json();
    assert_eq!(r["project"], Json::Null, "{r}");
    assert_eq!(get(plc.addr, "/api/modules").json(), json!([]));
    assert_eq!(
        get(plc.addr, "/api/projects").json()["projects"][0]["name"],
        "line"
    );
    let log = get(plc.addr, "/api/snapshots").json();
    assert_eq!(log["log"], json!([]), "{log}");
    drop(plc);
    // Edited since: the next install (every service start) touches nothing.
    let mine = "(* mine *)\n".to_string() + &std::fs::read_to_string(line).unwrap();
    projects.save("line", "line.st", mine.as_bytes(), None).unwrap();
    let (ok, out) = seed(&state, &["line", line]);
    assert!(ok && out.contains("nothing seeded"), "{out}");
    assert_eq!(projects.file("line", "line.st").unwrap(), mine, "never clobbered");
    // Nor on a box that already ran something, with no project.
    let other = tmp("seed-other");
    Store::open(&other.join("store"))
        .unwrap()
        .commit(&running(), &meta())
        .unwrap();
    let (ok, out) = seed(&other, &["line", line]);
    assert!(ok && out.contains("already deployed"), "{out}");
    assert_eq!(
        Projects::in_state_dir(&other).unwrap().list().unwrap(),
        Vec::<String>::new()
    );
    // A file that does not build: refused, saying where.
    let bad = tmp("seed-bad");
    let src = bad.join("broken.st");
    std::fs::write(&src, "PROGRAM broken\n  x := ;\nEND_PROGRAM\n").unwrap();
    let (ok, out) = seed(&bad, &["broken", src.to_str().unwrap()]);
    assert!(!ok && out.contains("broken.st:2"), "{out}");
}

/// Nick 2026-11-01 (project-history; interview 2026-11-02: revisions on
/// the box, not git): every save is a revision with who, when and what,
/// an Agent page rides along when the save came from one, a revision is
/// read whole and restored as a new revision by an engineer only, and a
/// renamed or deleted project takes its history with it.
#[test]
fn every_save_is_a_revision_an_engineer_can_read_and_restore() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "line3", &[("main.st", MAIN)]);
    let r = put_file(b.addr, &s, "line3", "main.st", "PROGRAM x END_PROGRAM", None);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["revision"], 2, "the project's making was revision 1");
    // A save from the Agent tab carries its page.
    let r = send(
        b.addr,
        "PUT",
        "/api/projects/line3/files/main.st",
        Some(&s),
        "application/json",
        json!({ "text": "PROGRAM y END_PROGRAM", "page": "Make it blink\n\n<!-- page -->\nanswer" })
            .to_string()
            .as_bytes(),
    );
    assert_eq!(r.status, 200, "{r:?}");
    let h = get(b.addr, "/api/projects/line3/history").json();
    let revs = h["revisions"].as_array().unwrap();
    assert_eq!(revs.len(), 3, "{h}");
    assert_eq!(revs[1]["n"], 2);
    assert_eq!(revs[1]["by"], "alice (engineer)");
    assert_eq!(revs[1]["what"], "saved main.st");
    assert_eq!(revs[1]["page"], false);
    assert_eq!(revs[2]["what"], "took the described change into main.st");
    assert_eq!(revs[2]["page"], true);
    assert!(revs[2]["at_ms"].as_u64().unwrap() >= revs[1]["at_ms"].as_u64().unwrap());
    assert_eq!(revs[2]["files"], json!(["main.st"]));
    let two = get(b.addr, "/api/projects/line3/history/2").json();
    assert_eq!(two["files"]["main.st"], "PROGRAM x END_PROGRAM");
    assert_eq!(two["page"], Json::Null);
    let three = get(b.addr, "/api/projects/line3/history/3").json();
    assert_eq!(three["page"], "Make it blink\n\n<!-- page -->\nanswer");
    assert_eq!(get(b.addr, "/api/projects/line3/history/9").status, 404);
    assert_eq!(get(b.addr, "/api/projects/line3/history/x").status, 404);
    assert_eq!(get(b.addr, "/api/projects/nope/history").status, 404);
    // Restore: an engineer's; the operator and the bare token are refused.
    let bob = b.login("bob", BOB);
    let r = post_json(
        b.addr,
        "/api/projects/line3/history/2/restore",
        Some(&bob),
        &json!({}),
    );
    assert_eq!(r.status, 403, "{r:?}");
    let r = post_json(
        b.addr,
        "/api/projects/line3/history/2/restore",
        Some(TOKEN),
        &json!({}),
    );
    assert_eq!(r.status, 403, "{r:?}");
    let r = post_json(
        b.addr,
        "/api/projects/line3/history/2/restore",
        Some(&s),
        &json!({}),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["restored"], 2);
    assert_eq!(r.json()["revision"], 4);
    assert_eq!(
        file(b.addr, "line3", "main.st").json()["text"],
        "PROGRAM x END_PROGRAM"
    );
    let h = get(b.addr, "/api/projects/line3/history").json();
    assert_eq!(h["revisions"][3]["what"], "restored revision 2");
    let r = post_json(
        b.addr,
        "/api/projects/line3/history/99/restore",
        Some(&s),
        &json!({}),
    );
    assert_eq!(r.status, 404, "{r:?}");
    // Rename takes the history along; delete takes it away.
    let r = post_json(
        b.addr,
        "/api/projects/line3/rename",
        Some(&s),
        &json!({ "to": "line4" }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(
        get(b.addr, "/api/projects/line3/history").status,
        404,
        "gone with the name"
    );
    assert_eq!(
        get(b.addr, "/api/projects/line4/history").json()["revisions"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    let r = send(
        b.addr,
        "DELETE",
        "/api/projects/line4",
        Some(&s),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(
        get(b.addr, "/api/projects/line4/history").status,
        404,
        "gone with the project"
    );
    assert!(!b.state.join("projects-history").join("line4").exists());
    // A malformed save key is still refused.
    let r = send(
        b.addr,
        "PUT",
        "/api/projects/line3/files/main.st",
        Some(&s),
        "application/json",
        json!({ "text": "x", "pages": "no" }).to_string().as_bytes(),
    );
    assert_eq!(r.status, 400, "{r:?}");
}

/// Nick, 2026-11-26: a save from the Describe tab says what was asked.
/// With its page and `what`, the revision is "Described: <what>"; with
/// the page alone it is the old "took the described change into <file>";
/// otherwise "saved <file>". The body takes `text`, `version`, `page` and
/// `what`, and any other key is still refused.
#[test]
fn a_described_save_records_what_was_asked_and_other_keys_are_still_refused() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "line5", &[("main.st", MAIN)]);
    let save = |body: Json| {
        send(
            b.addr,
            "PUT",
            "/api/projects/line5/files/main.st",
            Some(&s),
            "application/json",
            body.to_string().as_bytes(),
        )
    };
    let whats = || -> Vec<String> {
        let h = get(b.addr, "/api/projects/line5/history").json();
        h["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["what"].as_str().unwrap().to_string())
            .collect()
    };
    let r = save(json!({
        "text": "PROGRAM a END_PROGRAM",
        "page": "Instruction: make the lamp blink\nFile: main.st\n",
        "what": "make the lamp blink",
    }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(whats().last().unwrap(), "Described: make the lamp blink");
    let n = r.json()["revision"].as_u64().unwrap();
    let rev = get(b.addr, &format!("/api/projects/line5/history/{n}")).json();
    assert_eq!(
        rev["page"], "Instruction: make the lamp blink\nFile: main.st\n",
        "the page rides along as before"
    );
    // The page alone: the old wording.
    let r = save(json!({ "text": "PROGRAM b END_PROGRAM", "page": "Instruction: x\n" }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(whats().last().unwrap(), "took the described change into main.st");
    // What without a page is no described change.
    let r = save(json!({ "text": "PROGRAM c END_PROGRAM", "what": "sneaky" }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(whats().last().unwrap(), "saved main.st");
    // A plain save, with its version.
    let v = get(b.addr, "/api/projects/line5/files/main.st").json()["version"].clone();
    let r = save(json!({ "text": "PROGRAM d END_PROGRAM", "version": v }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(whats().last().unwrap(), "saved main.st");
    // Any other key is refused, and nothing is saved.
    let before = whats().len();
    for body in [
        json!({ "text": "PROGRAM e END_PROGRAM", "page": "p", "what": "w", "who": "mallory" }),
        json!({ "text": "PROGRAM e END_PROGRAM", "whats": "w" }),
        json!({ "text": "PROGRAM e END_PROGRAM", "What": "w" }),
    ] {
        let r = save(body.clone());
        assert_eq!(r.status, 400, "{body}: {r:?}");
    }
    assert_eq!(whats().len(), before, "a refused save is no revision");
    assert_eq!(
        get(b.addr, "/api/projects/line5/files/main.st").json()["text"],
        "PROGRAM d END_PROGRAM"
    );
}

fn control(addr: SocketAddr, s: Option<&str>, module: &str, op: &str) -> Resp {
    send(
        addr,
        "POST",
        &format!("/api/modules/{module}/{op}"),
        s,
        "application/json",
        b"{}",
    )
}

impl Bench {
    fn conveyor(&self) -> Json {
        get(self.addr, "/api/modules/conveyor").json()
    }

    fn state(&self) -> String {
        self.conveyor()["status"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

#[test]
fn an_engineer_stops_runs_and_restarts_a_module_and_each_is_audited() {
    let b = Bench::new();
    let a = b.alice();
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));

    let r = control(b.addr, Some(&a), "conveyor", "stop");
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    assert_eq!(j["status"]["state"], "stopped", "{j}");
    assert_eq!(j["status"]["stopped_by"], "alice (engineer)", "{j}");
    assert_eq!(
        b.cmd("lamp"),
        Some(Value::Bool(false)),
        "safe at once, before the reply"
    );
    b.holds(30, "the lamp held at its safe value", || {
        b.cmd("lamp") == Some(Value::Bool(false))
    });
    wait("reads say stopped", || b.state() == "stopped");
    let m = b.conveyor();
    assert_eq!(m["status"]["stopped_by"], "alice (engineer)", "{m}");
    assert!(m["status"]["stopped_at"].as_u64().is_some(), "{m}");
    let scans = m["stats"]["scans"].as_u64().unwrap();
    b.holds(20, "not scanned while stopped", || {
        b.conveyor()["stats"]["scans"].as_u64() == Some(scans)
    });
    let listed = get(b.addr, "/api/modules").json();
    assert_eq!(listed[0]["status"]["state"], "stopped", "{listed}");

    let r = control(b.addr, Some(&a), "conveyor", "run");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["status"]["state"], "running");
    wait("the lamp on again", || b.cmd("lamp") == Some(Value::Bool(true)));
    wait("reads say running", || b.state() == "running");
    assert!(b.conveyor()["status"].get("stopped_by").is_none());

    let carol = b.login("carol", CAROL);
    let r = control(b.addr, Some(&carol), "conveyor", "restart");
    assert_eq!(r.status, 200, "an integrator may too: {r:?}");
    wait("running after the restart", || b.state() == "running");
    wait("the lamp on after the restart", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });

    assert!(b.audited("module conveyor stopped"));
    assert!(b.audited("module conveyor run"));
    assert!(b.audited("module conveyor restarted"));
}

#[test]
fn stopping_a_module_needs_an_engineer_session() {
    let b = Bench::new();
    let bob = b.login("bob", BOB);
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
    for op in ["stop", "run", "restart"] {
        let r = control(b.addr, None, "conveyor", op);
        assert_eq!(r.status, 401, "{op}: {r:?}");
        let r = control(b.addr, Some(TOKEN), "conveyor", op);
        assert_eq!(r.status, 403, "the box token does not {op}: {r:?}");
        let r = control(b.addr, Some(&bob), "conveyor", op);
        assert_eq!(r.status, 403, "an operator does not {op}: {r:?}");
        let r = control(b.addr, Some("not-a-session"), "conveyor", op);
        assert_eq!(r.status, 401, "a made-up bearer: {r:?}");
    }
    b.holds(20, "the lamp stays on", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });
    assert_eq!(b.state(), "running");
    assert!(b.audited("module control: stop refused, role below engineer"));
    assert!(b.audited("module control: stop refused, no session"));
}

#[test]
fn unknown_modules_and_controls_change_nothing_and_cannot_inject_the_audit() {
    let b = Bench::new();
    let a = b.alice();
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
    for (module, op, status) in [
        ("nope", "stop", 404),
        ("Conveyor", "stop", 404),
        ("conveyor", "pause", 404),
        ("conveyor", "STOP", 404),
        ("conveyor%0Amodule%20conveyor%20stopped", "stop", 404),
        ("..%2Fconveyor", "stop", 404),
        ("%00", "stop", 404),
    ] {
        let r = control(b.addr, Some(&a), module, op);
        assert_eq!(r.status, status, "{module}/{op}: {r:?}");
    }
    // A read of it is no route (reads 404 what they do not serve), never a stop.
    let r = send(
        b.addr,
        "GET",
        "/api/modules/conveyor/stop",
        Some(&a),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 404, "{r:?}");
    let r = send(
        b.addr,
        "DELETE",
        "/api/modules/conveyor/stop",
        Some(&a),
        "application/json",
        b"",
    );
    assert_eq!(r.status, 405, "{r:?}");
    b.holds(20, "the lamp stays on", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });
    let log = get(b.addr, "/api/audit?limit=1000").json();
    for e in log.as_array().unwrap() {
        let d = e["detail"].as_str().unwrap_or_default();
        assert!(!d.contains('\n'), "a newline reached the audit: {d:?}");
        assert!(!d.ends_with("module conveyor stopped"), "an injected line: {d:?}");
    }
}

#[test]
fn a_stricter_policy_asks_its_output_affecting_role() {
    let policy = Policy::parse("helmsman-policy 1\noutput-affecting integrator replay=yes\n").unwrap();
    let b = Bench::with_policy(policy);
    let a = b.alice();
    let r = control(b.addr, Some(&a), "conveyor", "stop");
    assert_eq!(r.status, 403, "an engineer is not enough here: {r:?}");
    assert!(
        r.json()["error"].as_str().unwrap().contains("integrator"),
        "{r:?}"
    );
    assert_eq!(b.state(), "running");
    let carol = b.login("carol", CAROL);
    let r = control(b.addr, Some(&carol), "conveyor", "stop");
    assert_eq!(r.status, 200, "{r:?}");
    wait("stopped", || b.state() == "stopped");
}

#[test]
fn a_deploy_keeps_a_stopped_module_stopped() {
    let b = Bench::new();
    let a = b.alice();
    wait("the lamp on", || b.cmd("lamp") == Some(Value::Bool(true)));
    let r = control(b.addr, Some(&a), "conveyor", "stop");
    assert_eq!(r.status, 200, "{r:?}");
    b.project(
        &a,
        "p",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    let r = b.deploy(&a, "p");
    assert_eq!(r.status, 200, "{r:?}");
    b.holds(30, "still stopped after the deploy, the lamp safe", || {
        b.cmd("lamp") == Some(Value::Bool(false))
    });
    wait("reads say stopped", || b.state() == "stopped");
    let r = control(b.addr, Some(&a), "conveyor", "run");
    assert_eq!(r.status, 200, "{r:?}");
    wait("the new program drives the lamp", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });
}

/// A timer called inside an IF (`HELMSMAN-L1`), as a PROGRAM's body.
const TIMER_IN_IF: &str = "\
PROGRAM conveyor
VAR_INPUT start : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
VAR t : TON; END_VAR
  IF start THEN
    t(IN := TRUE, PT := T#1s);{PRAGMA}
  END_IF;
  lamp := t.Q;
END_PROGRAM
";

/// A blocking lint (`st-lints`) refuses a deploy on the box itself, with the
/// finding and how to override it; the same program with a pragma that
/// gives a reason deploys, and the audit trail carries the reason. A pragma with no reason overrides nothing.
#[test]
fn a_blocking_lint_refuses_the_deploy_and_a_reasoned_pragma_lets_it_through_on_record() {
    let b = Bench::new();
    let s = b.alice();
    let bare = TIMER_IN_IF.replace("{PRAGMA}", "");
    b.project(&s, "held", &[("main.st", bare.as_str()), ("io.map", MAP)]);
    let before = b.head();
    // The check lists it, held.
    let check = post_json(b.addr, "/api/projects/held/check", Some(&s), &json!({})).json();
    assert_eq!(check["ok"], true, "{check}");
    assert_eq!(check["held"].as_array().unwrap().len(), 1, "{check}");
    let w = check["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == "HELMSMAN-L1")
        .unwrap_or_else(|| panic!("{check}"));
    assert_eq!(w["blocking"], true, "{w}");
    assert_eq!(w["line"], 6, "{w}");
    // The deploy refuses: nothing changes, and the answer says why.
    let r = b.deploy(&s, "held");
    assert_eq!(r.status, 422, "{r:?}");
    let j = r.json();
    assert_eq!(j["changed"], false, "{j}");
    assert!(j["held"][0].as_str().unwrap().contains("HELMSMAN-L1"), "{j}");
    assert!(j["error"].as_str().unwrap().contains("pragma"), "{j}");
    assert_eq!(b.head(), before, "nothing committed");
    assert!(b.audited("held by lint HELMSMAN-L1"), "the refusal is audited");
    // No reason: still held, and the pragma is itself reported.
    let no_reason = TIMER_IN_IF.replace("{PRAGMA}", " {lint: off HELMSMAN-L1}");
    let r = put_file(b.addr, &s, "held", "main.st", &no_reason, None);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.deploy(&s, "held").status, 422);
    // A reason.
    let reasoned = TIMER_IN_IF.replace(
        "{PRAGMA}",
        " {lint: off HELMSMAN-L1 \"the branch is the enable\"}",
    );
    let r = put_file(b.addr, &s, "held", "main.st", &reasoned, None);
    assert_eq!(r.status, 200, "{r:?}");
    let check = post_json(b.addr, "/api/projects/held/check", Some(&s), &json!({})).json();
    assert_eq!(check["held"], json!([]), "{check}");
    let r = b.deploy(&s, "held");
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["applied"], true, "{r:?}");
    assert_ne!(b.head(), before, "committed");
    assert!(
        b.audited("HELMSMAN-L1 at main.st:6 overridden: \"the branch is the enable\""),
        "the reason is on the audit trail"
    );
}

// ---- the replay's own I/O list (Nick, 2026-11-29, PR #684) ----
//
// `POST /api/projects/{p}/replay` takes an optional string `io_map`: that
// one replay runs on that text in place of the project's stored io.map,
// which it never writes. Absent (or `{}`), the replay is as before. A
// text that does not load is refused as an unloadable stored map is. A
// page deploying to a Skipper replays on the map the Skipper will run.

/// A program reading `extra`, which the stored map (`MAP`) does not name.
const READS_EXTRA: &str = "\
PROGRAM conveyor
VAR_INPUT start : BOOL; extra : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := start AND extra;
END_PROGRAM
";

/// `MAP` with `extra` as a placeholder.
fn with_extra() -> String {
    format!("{MAP}in  extra bool sim\n")
}

impl std::fmt::Display for Resp {
    /// The status and the body as text, for a failure's message.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.status, String::from_utf8_lossy(&self.body))
    }
}

fn replay_with(b: &Bench, s: Option<&str>, body: &Json) -> Resp {
    post_json(b.addr, "/api/projects/p/replay", s, body)
}

/// The stored io.map, byte for byte, and everything under the projects.
fn stored(b: &Bench) -> (Vec<u8>, Vec<String>) {
    let r = file(b.addr, "p", "io.map");
    assert_eq!(r.status, 200, "{r}");
    (r.body, tree(&b.projects_root()))
}

#[test]
fn a_replay_with_an_io_map_binds_a_port_the_stored_map_lacks_and_stores_nothing() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", READS_EXTRA), ("io.map", MAP)]);
    let before = stored(&b);

    // Without the field: as today, the port has no signal.
    for body in [json!({}), json!({ "replay": null })] {
        let r = replay_with(&b, Some(&s), &body);
        assert_eq!(r.status, 422, "{body}: {r}");
        assert!(r.error().contains("EXTRA"), "{body}: {}", r.error());
    }
    // With it: the replay runs on that text, binds `extra` and answers a
    // replay id.
    let r = replay_with(&b, Some(&s), &json!({ "io_map": with_extra() }));
    assert_eq!(r.status, 201, "{r}");
    assert!(r.json()["replay"].as_u64().is_some(), "{}", r.json());
    // Nothing is stored: io.map byte for byte, and no file anywhere.
    assert_eq!(
        stored(&b),
        before,
        "the stored io.map and the projects are as they were"
    );
    // And the next replay without the field is as before.
    let r = replay_with(&b, Some(&s), &json!({}));
    assert_eq!(r.status, 422, "{r}");
    assert!(r.error().contains("EXTRA"), "{}", r.error());
}

/// What a text that does not load gets: a refusal in words, never a 500
/// or a closed socket, and nothing stored. Where the same text can
/// be stored as io.map, the replay of the stored file is the yardstick:
/// the field is refused (or taken) as the stored file is.
#[test]
fn a_replay_io_map_that_does_not_load_is_refused_cleanly_and_stores_nothing() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    // A program the stored map binds whole: a field that is ignored would
    // replay the stored map and answer 201.
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    assert_eq!(
        replay_with(&b, Some(&s), &json!({})).status,
        201,
        "the stored map replays"
    );
    let before = stored(&b);
    let bad: Vec<(&str, String)> = vec![
        ("a NUL", format!("{MAP}in  extra bool sim\0\n")),
        ("a line that does not parse", format!("{MAP}in  extra bool\n")),
        ("a megabyte of text", "x".repeat(1 << 20)),
        ("a byte-order mark", format!("\u{feff}{}", with_extra())),
    ];
    for (what, text) in &bad {
        let r = replay_with(&b, Some(&s), &json!({ "io_map": text }));
        assert!(r.status != 0 && r.status != 500, "{what}: answered cleanly: {r}");
        // The stored file's own fate, where it can be stored at all.
        let q = format!("q{}", what.len());
        let made = post_json(b.addr, "/api/projects", Some(&s), &json!({ "name": q }));
        assert_eq!(made.status, 201, "{made}");
        assert_eq!(put_file(b.addr, &s, &q, "main.st", SOURCE, None).status, 200);
        let put = put_file(b.addr, &s, &q, "io.map", text, None);
        if put.status == 200 {
            let stored_replay = post_json(b.addr, &format!("/api/projects/{q}/replay"), Some(&s), &json!({}));
            assert_eq!(
                r.status / 100,
                stored_replay.status / 100,
                "{what}: the field is taken as the stored file is: field {r}, stored {stored_replay}"
            );
        } else {
            assert!(
                (400..500).contains(&r.status),
                "{what}: a text no io.map may hold is refused: {r}"
            );
        }
        if r.status != 201 {
            assert!(!r.error().is_empty(), "{what}: said in words: {r}");
        }
        let after = file(b.addr, "p", "io.map");
        assert_eq!(after.body, before.0, "{what}: the stored io.map is as it was");
    }
    // These two never load, whatever the yardstick says.
    for (what, text) in &bad[..2] {
        let r = replay_with(&b, Some(&s), &json!({ "io_map": text }));
        assert!((400..500).contains(&r.status), "{what}: refused: {r}");
    }
    // A field of the wrong kind is refused, not ignored into a replay of
    // the stored map.
    for v in [json!(7), json!(["in extra bool sim"]), json!({ "text": "x" })] {
        let r = replay_with(&b, Some(&s), &json!({ "io_map": v }));
        assert!((400..500).contains(&r.status), "{v}: refused: {r}");
    }
    assert_eq!(file(b.addr, "p", "io.map").body, before.0);
}

/// Who may replay is as before: the field opens nothing.
#[test]
fn a_replay_io_map_from_a_caller_who_may_not_replay_gets_what_the_route_gives_today() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", READS_EXTRA), ("io.map", MAP)]);
    let bob = b.login("bob", BOB);
    let before = stored(&b);
    let body = json!({ "io_map": with_extra() });
    let plain = json!({});
    for (who, cred) in [
        ("signed out", None),
        ("the box token", Some(TOKEN)),
        ("an operator", Some(bob.as_str())),
    ] {
        let with = replay_with(&b, cred, &body);
        let without = replay_with(&b, cred, &plain);
        assert_eq!(with.status, without.status, "{who}: {with} vs {without}");
        assert!(with.status == 401 || with.status == 403, "{who}: {with}");
    }
    assert_eq!(stored(&b), before);
}

/// The route list documents the field.
#[test]
fn the_route_list_documents_the_replays_io_map() {
    let b = Bench::new();
    let index = get(b.addr, "/api").json();
    let e = index["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["method"] == "POST" && e["path"] == "/api/projects/{p}/replay")
        .cloned()
        .expect("the replay route is listed");
    assert!(e.to_string().contains("io_map"), "{e}");
}

// ---- what a replay on its own I/O list is evidence of ----

/// A box whose policy says in so many words that an output-affecting
/// change needs a replay (not left to the floor's own defaults).
fn replay_policy() -> Bench {
    Bench::with_policy(Policy::parse("helmsman-policy 1\noutput-affecting engineer replay=yes\n").unwrap())
}

/// Project `p`, an output-affecting change to the box's program with the
/// map the box runs: [`replay_policy`] wants a replay of exactly it.
fn wants_a_replay(b: &Bench, s: &str) {
    b.project(
        s,
        "p",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    let check = post_json(b.addr, "/api/projects/p/check", Some(s), &json!({}));
    assert_eq!(check.status, 200, "{check}");
    let j = check.json();
    assert_eq!(j["approval"]["tier"], "output-affecting", "{j}");
    assert_eq!(j["approval"]["needs"]["replay"], true, "{j}");
    let r = post_json(b.addr, "/api/projects/p/deploy", Some(s), &json!({}));
    assert_eq!(r.status, 428, "a deploy that cites no replay: {r}");
}

/// The replay id a replay answered with 201.
fn replayed(b: &Bench, s: &str, body: &Json) -> u64 {
    let r = replay_with(b, Some(s), body);
    assert_eq!(r.status, 201, "{body}: {r}");
    r.json()["replay"]
        .as_u64()
        .unwrap_or_else(|| panic!("no replay id: {r}"))
}

fn deploy_citing(b: &Bench, s: &str, replay: u64) -> Resp {
    post_json(
        b.addr,
        "/api/projects/p/deploy",
        Some(s),
        &json!({ "replay": replay }),
    )
}

/// What a deploy changes: the store's head and history, the project the
/// box says it runs, the program it runs, and the project's files.
fn deployed_state(b: &Bench) -> (String, Json, Json, Json, (Vec<u8>, Vec<String>)) {
    (
        b.head(),
        get(b.addr, "/api/snapshots").json()["log"].clone(),
        get(b.addr, "/api/running").json(),
        get(b.addr, "/api/modules/conveyor").json()["source"].clone(),
        stored(b),
    )
}

/// A deploy citing `replay` is refused because that replay was of other
/// content (not for a short window or an unknown id, which are 428 too),
/// and nothing is applied, stored or run.
#[track_caller]
fn refused_as_other_content(b: &Bench, s: &str, replay: u64, what: &str) {
    let before = deployed_state(b);
    let r = deploy_citing(b, s, replay);
    assert_eq!(r.status, 428, "{what}: {r}");
    assert!(r.error().contains("different content"), "{what}: {r}");
    assert_eq!(r.json()["changed"], false, "{what}: {r}");
    assert_eq!(
        deployed_state(b),
        before,
        "{what}: nothing applied, stored or run"
    );
}

#[test]
fn a_replay_on_another_io_map_is_no_evidence_to_deploy_the_stored_one() {
    let b = replay_policy();
    let s = b.login("alice", ALICE);
    wants_a_replay(&b, &s);
    let other = replayed(&b, &s, &json!({ "io_map": with_extra() }));
    refused_as_other_content(&b, &s, other, "a replay on another map");
    // A replay of what is stored does not make the first one evidence.
    let own = replayed(&b, &s, &json!({}));
    assert_ne!(own, other);
    refused_as_other_content(&b, &s, other, "the other map's, after the stored one's");
    // Its own id is accepted, and that program is what runs.
    let r = deploy_citing(&b, &s, own);
    assert_eq!(r.status, 200, "a replay of the stored map: {r}");
    assert_eq!(r.json()["snapshot"], b.head(), "{r}");
    wait("the deployed program", || {
        get(b.addr, "/api/modules/conveyor").json()["source"]
            .as_str()
            .is_some_and(|t| t.contains("l(set := start"))
    });
}

/// On the box's own channel `start` is a stand-in (H7): even the stored
/// map given byte for byte is then no evidence.
#[test]
fn a_replay_on_the_stored_io_map_that_reads_the_boxs_own_channel_is_no_evidence() {
    let b = replay_policy();
    let s = b.login("alice", ALICE);
    wants_a_replay(&b, &s);
    let same = replayed(&b, &s, &json!({ "io_map": MAP }));
    refused_for_stand_ins(&b, "the box's own channel", || deploy_citing(&b, &s, same));
}

/// The stored map given byte for byte is evidence when nothing stood in:
/// the input is on one real unit, which answered, in both maps.
#[test]
fn a_replay_on_the_stored_io_map_given_byte_for_byte_is_evidence_to_deploy_it() {
    let policy = Policy::parse("helmsman-policy 1\noutput-affecting engineer replay=yes\n").unwrap();
    let unit = unit_on();
    let b = Bench::build_on(policy, true, None, SHORT);
    let s = b.login("alice", ALICE);
    let map = extra_at(
        &format!("device rio modbus-tcp {} unit=1", unit.endpoint()),
        "bool",
        "rio di:0",
    );
    b.project(&s, "p", &[("main.st", FOLLOWS_EXTRA), ("io.map", &map)]);
    let r = b.deploy(&s, "p");
    assert_eq!(r.status, 200, "setup: the box runs that map: {r}");
    wait("the unit's reading", || b.cmd("lamp") == Some(Value::Bool(true)));
    let edited = FOLLOWS_EXTRA.replace("horn := NOT extra", "horn := extra");
    assert_eq!(put_file(b.addr, &s, "p", "main.st", &edited, None).status, 200);
    let mut id = 0;
    wait("a replay with nothing stood in", || {
        let r = replay_with(&b, Some(&s), &json!({ "io_map": map }));
        let j = r.json();
        id = j["replay"].as_u64().unwrap_or_default();
        r.status == 201 && j["recorded_inputs"] == json!(["extra"]) && j["stand_ins"] == json!([])
    });
    let r = deploy_citing(&b, &s, id);
    assert_eq!(r.status, 200, "the same content, nothing stood in: {r}");
    assert_eq!(r.json()["snapshot"], b.head(), "{r}");
}

/// The content id is of the text, not of what it means: a map that binds
/// the same points with another comment or another newline at its end is
/// other content, so its replay is no evidence for the stored one.
#[test]
fn a_replay_on_an_io_map_that_differs_in_a_comment_or_a_newline_is_no_evidence() {
    let b = replay_policy();
    let s = b.login("alice", ALICE);
    wants_a_replay(&b, &s);
    for (what, text) in [
        ("a comment more", format!("# the same points\n{MAP}")),
        ("a newline more", format!("{MAP}\n")),
        ("a newline less", MAP.trim_end().to_string()),
    ] {
        let n = replayed(&b, &s, &json!({ "io_map": text }));
        refused_as_other_content(&b, &s, n, what);
    }
}

// ---- what a replay's body may be, and which map it ran (Nick, 2026-11-29) ----
//
// PR #684 round five, case E. A body the box does not read whole replayed
// the stored map and answered 201: a misspelt `io_map` was evidence for a
// map that never ran. A project replay now refuses (400) what it does not
// know, says in `io_map_sha256` which map text it ran, and its audit line
// carries that hash and none of the text. A proposal's or a snapshot's
// replay takes no `io_map`.

/// The SHA-256 of `text`, as lower-case hex.
fn sha256(text: &str) -> String {
    use sha2::Digest as _;
    use std::fmt::Write as _;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// [`MAP`]'s SHA-256, as `shasum -a 256` gives it: not this file's own
/// arithmetic.
const MAP_SHA256: &str = "7cc3f7c04d7eba01843cd77bfaf6880d8074af930082c300900b74f3481bfce7";

/// A replay of project `p` with `body` byte for byte.
fn replay_raw(b: &Bench, s: Option<&str>, body: &[u8]) -> Resp {
    send(
        b.addr,
        "POST",
        "/api/projects/p/replay",
        s,
        "application/json",
        body,
    )
}

/// The audit entries of project `p`'s replays, oldest first.
fn replay_audit(b: &Bench) -> Vec<Json> {
    get(b.addr, "/api/audit?limit=1000")
        .json()
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["path"] == "/api/projects/p/replay")
        .cloned()
        .collect()
}

/// Bodies no replay may take as "replay what is stored".
fn bad_bodies() -> Vec<(&'static str, Vec<u8>)> {
    let json = |j: Json| j.to_string().into_bytes();
    vec![
        ("cut-off JSON", b"{".to_vec()),
        ("a cut-off io_map", b"{\"io_map\": \"in  start".to_vec()),
        ("no JSON at all", b"not json".to_vec()),
        ("two objects", b"{}{}".to_vec()),
        ("not UTF-8", vec![0xff, 0xfe, 0x00]),
        ("an array", b"[]".to_vec()),
        ("a null", b"null".to_vec()),
        ("a string", b"\"io_map\"".to_vec()),
        ("a number", b"7".to_vec()),
        ("a boolean", b"true".to_vec()),
        ("a misspelt io_map", json(json!({ "iomap": MAP }))),
        ("io_map in capitals", json(json!({ "IO_MAP": MAP }))),
        (
            "an unknown key beside io_map",
            json(json!({ "io_map": MAP, "note": "x" })),
        ),
        ("an unknown key alone", json(json!({ "note": "x" }))),
        ("a null io_map", json(json!({ "io_map": null }))),
        ("a number for io_map", json(json!({ "io_map": 7 }))),
    ]
}

#[test]
fn a_project_replay_refuses_a_body_it_does_not_know_and_replays_nothing() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    // The stored map binds this program whole: a body passed over would
    // replay it and answer 201.
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    let first = replayed(&b, &s, &json!({}));
    let before = stored(&b);
    let mut wrong = Vec::new();
    for (what, body) in bad_bodies() {
        let r = replay_raw(&b, Some(&s), &body);
        if r.status != 400 {
            wrong.push(format!("{what}: {}", r.status));
            continue;
        }
        assert!(!r.error().is_empty(), "{what}: said in words: {r}");
        assert_eq!(r.json()["replay"], Json::Null, "{what}: no evidence: {r}");
    }
    assert!(wrong.is_empty(), "answered other than 400: {wrong:#?}");
    assert_eq!(stored(&b), before, "nothing is stored");
    // No refused body made evidence: the next id is the next one.
    assert_eq!(replayed(&b, &s, &json!({})), first + 1);
}

#[test]
fn a_project_replay_takes_every_body_sent_to_it_today() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    for (what, body) in [
        ("an empty body", Vec::new()),
        ("an empty object", b"{}".to_vec()),
        ("an object with spaces", b" {\r\n} ".to_vec()),
        ("a null replay", br#"{"replay": null}"#.to_vec()),
        ("a replay number", br#"{"replay": 7}"#.to_vec()),
        ("a map", json!({ "io_map": MAP }).to_string().into_bytes()),
    ] {
        let r = replay_raw(&b, Some(&s), &body);
        assert_eq!(r.status, 201, "{what}: {r}");
        assert!(r.json()["replay"].as_u64().is_some(), "{what}: {r}");
    }
}

/// Who may replay is asked first: a body that would be refused tells a
/// caller who may not replay nothing more than a good one does.
#[test]
fn a_bad_replay_body_from_a_caller_who_may_not_replay_is_refused_for_that() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    let bob = b.login("bob", BOB);
    for (what, body) in bad_bodies() {
        for (who, cred, want) in [
            ("signed out", None, 401),
            ("the box token", Some(TOKEN), 403),
            ("an operator", Some(bob.as_str()), 403),
        ] {
            let r = replay_raw(&b, cred, &body);
            assert_eq!(r.status, want, "{what}, {who}: {r}");
        }
    }
}

/// A text a stored file may not hold, or that does not read as a map, is
/// still 422: the body was read, the map was not.
#[test]
fn a_replay_io_map_that_fails_the_stored_files_check_is_still_422() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    for (what, text) in [
        ("a NUL", format!("{MAP}in  extra bool sim\0\n")),
        ("a line that does not parse", format!("{MAP}in  extra bool\n")),
    ] {
        let r = replay_with(&b, Some(&s), &json!({ "io_map": text }));
        assert_eq!(r.status, 422, "{what}: {r}");
    }
}

#[test]
fn a_project_replay_says_which_map_text_it_ran_by_its_sha256() {
    assert_eq!(sha256(MAP), MAP_SHA256, "this file's own hash");
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    let hash_of = |body: &Json| {
        let r = replay_with(&b, Some(&s), body);
        assert_eq!(r.status, 201, "{body}: {r}");
        r.json()["io_map_sha256"].clone()
    };
    // The stored map, when none is given.
    assert_eq!(hash_of(&json!({})), MAP_SHA256, "the stored map's");
    // The text given, byte for byte: no tidying first.
    for (what, text) in [
        ("as stored", MAP.to_string()),
        ("a newline more", format!("{MAP}\n")),
        ("a newline less", MAP.trim_end().to_string()),
        ("CRLF line ends", MAP.replace('\n', "\r\n")),
        (
            "a comment in UTF-8",
            format!("# d\u{e9}marrage \u{2192} 1\n{MAP}"),
        ),
    ] {
        assert_eq!(
            hash_of(&json!({ "io_map": text })),
            sha256(&text).as_str(),
            "{what}"
        );
    }
    // And the stored one's again after another map's.
    assert_eq!(hash_of(&json!({})), MAP_SHA256, "the stored map's, after others");
}

/// No map at all is a `null` that is there; an empty map is a text.
#[test]
fn a_project_replay_with_no_map_says_null_and_an_empty_map_is_hashed() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    // No ports: it replays with no map.
    b.project(&s, "p", &[("main.st", COUNTER)]);
    let r = replay_with(&b, Some(&s), &json!({}));
    assert_eq!(r.status, 201, "{r}");
    assert_eq!(
        r.json().get("io_map_sha256"),
        Some(&Json::Null),
        "there, and null: {r}"
    );
    let r = replay_with(&b, Some(&s), &json!({ "io_map": "" }));
    assert_eq!(r.status, 201, "{r}");
    assert_eq!(r.json()["io_map_sha256"], sha256("").as_str(), "{r}");
}

/// The audit line of a replay on a map it was given says so, with the
/// map's hash, whether it ran or was refused, and carries none of the
/// text; a replay of the stored map claims none was given.
#[test]
fn the_audit_of_a_replay_on_a_given_map_has_its_hash_and_none_of_its_text() {
    const MARK: &str = "zqx_marker";
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    let runs = format!("{MAP}# {MARK} replay 99: applied\nin  {MARK}_in bool sim\n");
    let refused = format!("{MAP}in  {MARK}_bad {MARK}_type {MARK}_dev\n");
    let unbound = format!("in  {MARK}_only bool sim\n");
    for (what, text, status) in [
        ("one that ran", &runs, 201),
        ("one that does not read", &refused, 422),
        ("one that binds no port", &unbound, 422),
    ] {
        let seen = replay_audit(&b).len();
        let r = replay_with(&b, Some(&s), &json!({ "io_map": text }));
        assert_eq!(r.status, status, "{what}: {r}");
        let log = replay_audit(&b);
        assert_eq!(log.len(), seen + 1, "{what}: one line: {log:?}");
        let e = log.iter().max_by_key(|e| e["seq"].as_u64()).unwrap();
        assert_eq!(e["status"], status, "{what}: {e}");
        assert_eq!(e["user"], "alice", "{what}: {e}");
        let d = e["detail"].as_str().unwrap();
        assert!(d.contains("map"), "{what}: says a map was given: {d}");
        assert!(d.contains(&sha256(text)), "{what}: with its SHA-256: {d}");
        assert!(!d.contains('\n') && !d.contains('\r'), "{what}: one line: {d:?}");
        let whole = get(b.addr, "/api/audit?limit=1000").json().to_string();
        assert!(!whole.contains(MARK), "{what}: none of its text: {e}");
    }
    let r = replay_with(&b, Some(&s), &json!({}));
    assert_eq!(r.status, 201, "{r}");
    let log = replay_audit(&b);
    let e = log.iter().max_by_key(|e| e["seq"].as_u64()).unwrap();
    assert!(
        !e["detail"].as_str().unwrap().contains("map"),
        "the stored map's claims none was given: {e}"
    );
}

/// A proposal's replay and a rollback's run on their own maps: any
/// `io_map` is refused (400), and every other body is taken as it is today
/// (seen on d173941d, 2026-11-29: each of these answers 201).
#[test]
fn proposal_and_snapshot_replays_refuse_any_io_map_and_take_the_rest_as_today() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    let made = post_json(
        b.addr,
        "/api/proposals",
        Some(TOKEN),
        &json!({ "kind": "module", "manifest": MANIFEST,
            "source": SOURCE.replace("lamp := start", "lamp := NOT start") }),
    );
    assert_eq!(made.status, 201, "{made}");
    let id = made.json()["id"].clone();
    let head = b.head();
    let mut wrong = Vec::new();
    for path in [
        format!("/api/proposals/{id}/replay"),
        format!("/api/snapshots/{head}/replay"),
    ] {
        let ask = |body: &[u8]| send(b.addr, "POST", &path, Some(&s), "application/json", body);
        for body in [
            json!({ "io_map": MAP }),
            json!({ "io_map": "" }),
            json!({ "io_map": null }),
            json!({ "io_map": 7 }),
            json!({ "io_map": format!("{MAP}\0") }),
            json!({ "replay": null, "io_map": MAP }),
        ] {
            let r = ask(body.to_string().as_bytes());
            if r.status != 400 {
                wrong.push(format!("{path:.16}.. {body}: {}", r.status));
            }
        }
        for body in [
            &b""[..],
            b"{}",
            br#"{"replay": null}"#,
            br#"{"replay": 7}"#,
            br#"{"note": "x"}"#,
            b"{",
            b"[]",
            b"null",
        ] {
            let r = ask(body);
            assert_eq!(
                r.status,
                201,
                "{path} {}: as today: {r}",
                String::from_utf8_lossy(body)
            );
        }
    }
    assert!(wrong.is_empty(), "an io_map answered other than 400: {wrong:#?}");
}

/// The route list says what the answer carries.
#[test]
fn the_route_list_documents_the_replayed_maps_hash() {
    let b = Bench::new();
    let index = get(b.addr, "/api").json();
    let e = index["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["method"] == "POST" && e["path"] == "/api/projects/{p}/replay")
        .cloned()
        .expect("the replay route is listed");
    assert!(e.to_string().contains("io_map_sha256"), "{e}");
}

// ---- a replay for a Skipper runs on stand-ins (Nick, 2026-11-30) ----
//
// PR #684 round five, case F1. A project replay given its `io_map` runs
// every real input a module reads, and the recording does not have as it
// is in that map, at FALSE, 0 or 0.0. The 201 says which (`stand_ins`:
// sorted signal names, `[]` when none) and whether every module ran
// (`every_module_ran`: true only when there is a module and each one
// scanned at least once). Both are on the stored evidence too. The content
// id does not say a replay used stand-ins, so the evidence must: such a
// replay never lets anything be deployed or applied on this box. A replay
// with no `io_map` is as it was: what it lacks is missing, and its readers
// are held.

/// Lit only by a scan on zeros.
const ON_ZEROS: &str = "\
PROGRAM conveyor
VAR_INPUT start : BOOL; extra : BOOL; level : INT; rate : REAL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := NOT start AND NOT extra AND level = 0 AND rate = 0.0;
END_PROGRAM
";

/// Its map: `rate`, `extra` and `level` are real and not recorded here.
/// `start` is recorded, but on the box's own channel (held on): no
/// Skipper has that input, so it is a stand-in too (H7). `unread` is read
/// by nothing and `knob` is a placeholder. The device is loopback's closed
/// port 1: a replay opens nothing.
const ON_ZEROS_MAP: &str = "\
device rio modbus-tcp 127.0.0.1:1 unit=1
in  start  bool box di:0
in  rate   real rio ir:4:f32
in  extra  bool box di:1
in  level  int  rio ir:0
in  unread bool box di:2
in  knob   int  sim
out lamp   bool box do:0 safe=false
";

/// The values the proposed program drove `signal` to, in order.
fn driven(j: &Json, signal: &str) -> Vec<Json> {
    j["signals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["signal"] == signal)
        .and_then(|s| s["proposed_track"]["steps"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|step| step[1].clone())
        .collect()
}

#[test]
fn a_replay_on_a_given_map_runs_unrecorded_inputs_at_zero_and_names_them() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", ON_ZEROS), ("io.map", ON_ZEROS_MAP)]);
    let r = replay_with(&b, Some(&s), &json!({ "io_map": ON_ZEROS_MAP }));
    assert_eq!(r.status, 201, "{r}");
    let j = r.json();
    let lamp = driven(&j, "lamp");
    assert!(
        !lamp.is_empty() && lamp.iter().all(|v| v == true),
        "the program ran on zeros for the whole replay: {lamp:?}: {r}"
    );
    assert_eq!(j["stand_ins"], json!(["extra", "level", "rate", "start"]), "{r}");
    assert_eq!(j["recorded_inputs"], json!([]), "{r}");
    assert_eq!(j["every_module_ran"], true, "{r}");
    assert_eq!(j["faults"], json!([]), "{r}");
    // It does not say the opposite beside them.
    let note = j["reload"]["note"].as_str().unwrap_or_default();
    assert!(
        !note.contains("held") && !note.contains("fed every signal"),
        "nothing was held, and the recording did not feed them: {note}"
    );
    assert_ne!(j["reload"]["complete"], true, "{r}");
    // What is kept says so too.
    let kept = get(b.addr, &format!("/api/replays/{}", j["replay"])).json();
    assert_eq!(kept["stand_ins"], j["stand_ins"], "kept: {kept}");
    assert_eq!(kept["recorded_inputs"], j["recorded_inputs"], "kept: {kept}");
    assert_eq!(kept["every_module_ran"], true, "kept: {kept}");
}

/// Recorded under its name as another type, or as an output: not its
/// recording, so it is at zero.
#[test]
fn an_input_recorded_as_another_type_or_as_an_output_is_a_stand_in() {
    for (what, program, map, name) in [
        (
            "another type",
            "PROGRAM conveyor\nVAR_INPUT start : INT; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nlamp := start = 0;\nEND_PROGRAM\n",
            "device rio modbus-tcp 127.0.0.1:1 unit=1\nin  start int rio ir:0\nout lamp bool box do:0 safe=false\n",
            "start",
        ),
        (
            "an output",
            "PROGRAM conveyor\nVAR_INPUT horn : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nlamp := NOT horn;\nEND_PROGRAM\n",
            "in  horn bool box di:3\nout lamp bool box do:0 safe=false\n",
            "horn",
        ),
    ] {
        let b = Bench::new();
        let s = b.login("alice", ALICE);
        b.project(&s, "p", &[("main.st", program), ("io.map", map)]);
        let r = replay_with(&b, Some(&s), &json!({ "io_map": map }));
        assert_eq!(r.status, 201, "{what}: {r}");
        let j = r.json();
        let lamp = driven(&j, "lamp");
        assert!(
            !lamp.is_empty() && lamp.iter().all(|v| v == true),
            "{what}: it ran at zero: {lamp:?}: {r}"
        );
        assert_eq!(j["stand_ins"], json!([name]), "{what}: {r}");
        assert_eq!(j["recorded_inputs"], json!([]), "{what}: {r}");
        assert_eq!(j["every_module_ran"], true, "{what}: {r}");
    }
}

/// Nothing to stand in for: a placeholder (which starts at zero by
/// itself) and another module's output, which the replay works out. The
/// box's own channel, though recorded, is no Skipper's input (H7).
#[test]
fn placeholders_and_module_outputs_are_no_stand_ins_and_the_boxs_own_channel_is() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    let reader = "PROGRAM reader\nVAR_INPUT count : INT; knob : INT; END_VAR\nVAR_OUTPUT horn : BOOL; END_VAR\nhorn := count > 0 AND knob = 0;\nEND_PROGRAM\n";
    let counts = "PROGRAM conveyor\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; count : INT; END_VAR\nlamp := start;\ncount := 5;\nEND_PROGRAM\n";
    let map = format!("{MAP}in  count int module conveyor\nin  knob int sim\n");
    b.project(
        &s,
        "p",
        &[("main.st", counts), ("reader.st", reader), ("io.map", &map)],
    );
    let r = replay_with(&b, Some(&s), &json!({ "io_map": map }));
    assert_eq!(r.status, 201, "{r}");
    let j = r.json();
    assert_eq!(
        driven(&j, "horn").last(),
        Some(&json!(true)),
        "the reader saw the module's own output: {r}"
    );
    assert_eq!(
        j["stand_ins"],
        json!(["start"]),
        "`start` is the box's own channel; the others are none: {r}"
    );
    assert_eq!(j["recorded_inputs"], json!([]), "{r}");
    assert_eq!(j["every_module_ran"], true, "{r}");
}

/// A module that never scanned did not run, whatever the rest did: here
/// the reader of one that faults on its first scan. (Two that wait for
/// each other are refused before any replay.)
#[test]
fn a_module_that_never_scanned_is_not_said_to_have_run() {
    let bad = "PROGRAM bad\nVAR_OUTPUT flag : BOOL; END_VAR\nVAR n : INT; z : INT; END_VAR\nn := 10 / z;\nflag := TRUE;\nEND_PROGRAM\n";
    let reader = "PROGRAM reader\nVAR_INPUT flag : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nlamp := flag;\nEND_PROGRAM\n";
    let map = "in  flag bool module bad\nout lamp bool box do:0 safe=false\n";
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(
        &s,
        "p",
        &[("bad.st", bad), ("reader.st", reader), ("io.map", map)],
    );
    let r = replay_with(&b, Some(&s), &json!({ "io_map": map }));
    assert_eq!(r.status, 201, "setup: {r}");
    let j = r.json();
    assert_eq!(j["faults"][0]["module"], "bad", "setup: {r}");
    assert_eq!(j["every_module_ran"], false, "the reader never scanned: {r}");
    assert_eq!(j["stand_ins"], json!([]), "a module's output is none: {r}");
}

/// With no `io_map` nothing changes: the module that reads what the
/// recording lacks is held for the whole replay, and no field says it ran.
#[test]
fn a_replay_with_no_given_map_still_holds_on_an_unrecorded_input() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", ON_ZEROS), ("io.map", ON_ZEROS_MAP)]);
    for body in [json!({}), json!({ "replay": null })] {
        let r = replay_with(&b, Some(&s), &body);
        assert_eq!(r.status, 201, "{body}: {r}");
        let j = r.json();
        let mut missing: Vec<&str> = j["reload"]["unrecorded"]
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["signal"].as_str().unwrap())
            .collect();
        missing.sort_unstable();
        assert_eq!(missing, ["extra", "level", "rate"], "{body}: {r}");
        assert_eq!(j["reload"]["complete"], false, "{body}: {r}");
        assert!(
            j["reload"]["note"].as_str().unwrap().contains("held"),
            "{body}: {r}"
        );
        assert!(
            driven(&j, "lamp").iter().all(|v| v != true),
            "{body}: the held program drove nothing on: {r}"
        );
        assert!(
            j["stand_ins"].as_array().is_none_or(Vec::is_empty),
            "{body}: none stood in: {r}"
        );
        assert_ne!(j["every_module_ran"], true, "{body}: {r}");
    }
}

/// Refused because the replay cited ran on stand-ins, in words, with
/// nothing applied, stored or run.
#[track_caller]
fn refused_for_stand_ins(b: &Bench, what: &str, cite: impl Fn() -> Resp) {
    let before = deployed_state(b);
    let r = cite();
    assert_eq!(r.status, 428, "{what}: {r}");
    assert_eq!(r.json()["changed"], false, "{what}: {r}");
    let why = r.error().to_lowercase();
    assert!(
        ["simulated", "stand-in", "no recording", "not recorded"]
            .iter()
            .any(|w| why.contains(w)),
        "{what}: says why: {r}"
    );
    assert_eq!(
        deployed_state(b),
        before,
        "{what}: nothing applied, stored or run"
    );
}

/// The trap: the replay is given the stored map byte for byte, so its
/// content id is the deploy's own. With a stand-in in it, it is no
/// evidence to deploy the project or to roll to the snapshot of that
/// content, before or after a replay that is. A replay with no stand-ins
/// is evidence for both, as it was.
#[test]
fn a_replay_on_stand_ins_is_no_evidence_for_any_apply_on_the_box() {
    let policy = Policy::parse("helmsman-policy 1\noutput-affecting engineer replay=yes\n").unwrap();
    let b = Bench::build(policy, true);
    let s = b.login("alice", ALICE);
    let map = format!("{MAP}in  extra bool box di:1\n");
    b.project(&s, "p", &[("main.st", READS_EXTRA), ("io.map", &map)]);
    let first = b.head();
    let given = json!({ "io_map": map });
    let ask = |path: &str, body: &Json| {
        let mut r = post_json(b.addr, path, Some(&s), body);
        // Right after an apply there is no window yet.
        wait("a recorded window", || {
            if r.status != 201 {
                assert_eq!(r.status, 409, "{path}: {r}");
                r = post_json(b.addr, path, Some(&s), body);
            }
            r.status == 201
        });
        r.json()
    };
    let roll = |to: &str, replay: &Json| {
        post_json(
            b.addr,
            &format!("/api/snapshots/{to}/rollback"),
            Some(&s),
            &json!({ "replay": replay }),
        )
    };
    let project = "/api/projects/p/replay";

    let stood_in = ask(project, &given)["replay"].as_u64().unwrap();
    refused_for_stand_ins(&b, "deploy", || deploy_citing(&b, &s, stood_in));
    let plain = ask(project, &json!({}));
    let kept = get(b.addr, &format!("/api/replays/{stood_in}")).json();
    assert_eq!(kept["content"], plain["content"], "setup: the same content id");
    assert_eq!(
        kept["stand_ins"],
        json!(["extra", "start"]),
        "kept with it: {kept}"
    );
    refused_for_stand_ins(&b, "deploy, after a replay that is evidence", || {
        deploy_citing(&b, &s, stood_in)
    });
    let r = deploy_citing(&b, &s, plain["replay"].as_u64().unwrap());
    assert_eq!(r.status, 200, "no stand-ins: as it was: {r}");
    let second = b.head();
    assert_ne!(first, second, "setup: deployed");

    // Back to the first, and the same replay again: its content is the
    // second snapshot's.
    let back = ask(&format!("/api/snapshots/{first}/replay"), &json!({}));
    let r = roll(&first, &back["replay"]);
    assert_eq!(r.status, 200, "{r}");
    wait("the first program", || b.head() == first);
    let again = ask(project, &given);
    assert_eq!(again["content"], second.as_str(), "setup: the snapshot's content");
    refused_for_stand_ins(&b, "rollback", || roll(&second, &again["replay"]));
    // The snapshot's own replay holds the module and is evidence, as before.
    let own = ask(&format!("/api/snapshots/{second}/replay"), &json!({}));
    assert_eq!(own["reload"]["complete"], false, "held, as before: {own}");
    assert!(
        own["stand_ins"].as_array().is_none_or(Vec::is_empty),
        "a snapshot's replay has none: {own}"
    );
    let r = roll(&second, &own["replay"]);
    assert_eq!(r.status, 200, "as it was: {r}");
}

/// The bench, on the real binary: a box that runs no module replays a
/// program on the map for a Skipper until it has recorded a second.
/// Every replay on the way that scanned says so, and one that did not does
/// not. How little the first had recorded is the machine's business here;
/// the next test sets it.
#[test]
fn a_box_that_runs_nothing_replays_for_a_skipper_with_little_or_more_recorded() {
    let state = tmp("no-module");
    let mut a = Accounts::default();
    a.add("alice", Role::Engineer, ALICE, MIN_ITERATIONS, [1; 16])
        .unwrap();
    a.save(&state).unwrap();
    let plc = plc_projects(&state);
    assert_eq!(get(plc.addr, "/api/modules").json(), json!([]), "setup");
    let login = send(
        plc.addr,
        "POST",
        "/api/login",
        None,
        "application/json",
        json!({ "user": "alice", "password": ALICE })
            .to_string()
            .as_bytes(),
    );
    assert_eq!(login.status, 200, "{login}");
    let s = login.json()["token"].as_str().unwrap().to_string();
    let made = post_json(plc.addr, "/api/projects", Some(&s), &json!({ "name": "p" }));
    assert_eq!(made.status, 201, "{made}");
    assert_eq!(
        put_file(plc.addr, &s, "p", "main.st", READS_EXTRA, None).status,
        200
    );
    let map = "device rio modbus-tcp 127.0.0.1:1 unit=1\nin  start bool rio di:0\nin  extra bool rio di:1\nout lamp bool rio coil:0\n";
    wait("a replay of a second", || {
        let r = post_json(
            plc.addr,
            "/api/projects/p/replay",
            Some(&s),
            &json!({ "io_map": map }),
        );
        if r.status == 409 {
            return false;
        }
        assert_eq!(r.status, 201, "{r}");
        let j = r.json();
        assert_eq!(j["stand_ins"], json!(["extra", "start"]), "{r}");
        let scanned = j["ticks"].as_u64().unwrap() > 0;
        assert_eq!(j["every_module_ran"], scanned, "{r}");
        scanned && j["window_ms"].as_u64().unwrap() >= 1000
    });
}

/// The same box with exactly 3 ms recorded, then a second, on any machine:
/// each replays, on stand-ins alone, and says the program ran. It has no
/// map, so nothing can have come from a recording.
#[test]
fn a_box_that_runs_nothing_replays_with_almost_nothing_recorded_and_with_a_second() {
    let ms = Arc::new(AtomicU64::new(0));
    let b = Bench::idle(&ms);
    assert_eq!(get(b.addr, "/api/modules").json(), json!([]), "setup");
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", FOLLOWS_EXTRA)]);
    for window in [3, 1000] {
        ms.store(window, Ordering::SeqCst);
        b.recorded_now();
        let r = replay_with(&b, Some(&s), &json!({ "io_map": SKIPPERS_EXTRA }));
        assert_eq!(r.status, 201, "{window} ms: {r}");
        let j = r.json();
        assert_eq!(j["window_ms"], window, "setup: {r}");
        assert!(j["ticks"].as_u64().unwrap() > 0, "{window} ms: {r}");
        stood_in(&j, &format!("{window} ms recorded, no map"));
    }
}

// ---- which recorded values count for a real input (Nick, 2026-11-30) ----
//
// Cases G1 and H7. A recorded value counts for a real input only when it
// is the device's own reading of that very input: the box's running map
// and the map given put the point on the same device (below), the device
// gave it a value, and nobody forced it in the recording. Anything else is
// a stand-in. `recorded_inputs` (sorted, `[]` for none) names the real
// inputs a module read from the box's recording.
//
// What the box knows: a recording has each signal's name, type and role
// and no source. A `sim` input is not recorded, and a reload starts the
// recording again without its value. A point on a device that never
// answered is recorded with no value, and a forced one with the forced
// value, as if the device had read it.

/// `lamp` follows `extra`, `horn` is its opposite: on zeros `horn` is lit,
/// held neither is, and any TRUE of `extra` lights `lamp`.
const FOLLOWS_EXTRA: &str = "\
PROGRAM conveyor
VAR_INPUT extra : BOOL; END_VAR
VAR_OUTPUT lamp : BOOL; horn : BOOL; END_VAR
  lamp := extra;
  horn := NOT extra;
END_PROGRAM
";

/// The Skipper's map: `extra` is real there, on loopback's closed port 1.
const SKIPPERS_EXTRA: &str = "\
device rio modbus-tcp 127.0.0.1:1 unit=1
in  extra bool rio di:0
out lamp  bool rio coil:0
out horn  bool rio coil:1
";

/// `extra` on `at` (a device and a point, or `sim`), on the box.
fn extra_on(at: &str) -> String {
    format!(
        "device rio modbus-tcp 127.0.0.1:1 unit=1\nin  extra bool {at}\nout lamp bool sim\nout horn bool sim\n"
    )
}

/// A box running `p` ([`FOLLOWS_EXTRA`]) with `extra` on `at`.
fn extra_bench(at: &str) -> (Bench, String) {
    extra_bench_on(&extra_on(at))
}

/// [`extra_bench`] with the whole map given.
fn extra_bench_on(map: &str) -> (Bench, String) {
    extra_bench_of(Bench::build(FLOOR, true), map)
}

/// [`extra_bench_on`] with a short recording ([`Bench::short`]).
fn extra_bench_short(map: &str) -> (Bench, String) {
    extra_bench_of(Bench::short(), map)
}

fn extra_bench_of(b: Bench, map: &str) -> (Bench, String) {
    let s = b.login("alice", ALICE);
    b.project(&s, "p", &[("main.st", FOLLOWS_EXTRA), ("io.map", map)]);
    let r = b.deploy(&s, "p");
    assert_eq!(r.status, 200, "setup: {r}");
    (b, s)
}

/// The replay for the Skipper, once the recording has at least `ms` of it.
fn for_the_skipper(b: &Bench, s: &str, ms: u64) -> Json {
    for_a_skipper(b, s, SKIPPERS_EXTRA, ms)
}

/// [`for_the_skipper`] for the Skipper's list `map`.
fn for_a_skipper(b: &Bench, s: &str, map: &str, ms: u64) -> Json {
    let mut j = Json::Null;
    wait("a recorded window", || {
        let r = replay_with(b, Some(s), &json!({ "io_map": map }));
        if r.status == 409 {
            return false;
        }
        assert_eq!(r.status, 201, "{map}: {r}");
        j = r.json();
        j["window_ms"].as_u64().unwrap() >= ms
    });
    j
}

/// `extra` was at zero for the whole replay, named, and the module ran.
#[track_caller]
fn stood_in(j: &Json, what: &str) {
    let (lamp, horn) = (driven(j, "lamp"), driven(j, "horn"));
    assert!(
        lamp.iter().all(|v| v != true),
        "{what}: `extra` was never on: lamp {lamp:?}"
    );
    assert!(
        !horn.is_empty() && horn.iter().all(|v| v == true),
        "{what}: the program ran at zero throughout: horn {horn:?}: {}",
        j["reload"]
    );
    assert_eq!(j["stand_ins"], json!(["extra"]), "{what}");
    assert_eq!(j["recorded_inputs"], json!([]), "{what}");
    assert_eq!(j["every_module_ran"], true, "{what}");
    assert!(
        !j["reload"]["note"]
            .as_str()
            .unwrap_or_default()
            .contains("fed every signal"),
        "{what}: {}",
        j["reload"]
    );
}

/// The box had `extra` as a placeholder set on, and a reload then put it
/// on a real device that has not answered: neither the value set nor the
/// empty recording after it counts.
#[test]
fn a_value_recorded_while_the_point_was_simulated_never_counts_after_a_reload() {
    let (b, s) = extra_bench("sim");
    let r = send(
        b.addr,
        "PUT",
        "/api/signals/extra",
        Some(&s),
        "application/json",
        br#"{"value": true}"#,
    );
    assert_eq!(r.status, 200, "setup: {r}");
    wait("the program on that value", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });
    stood_in(&for_the_skipper(&b, &s, 50), "a placeholder on the box");
    let r = put_file(b.addr, &s, "p", "io.map", &extra_on("rio di:0"), None);
    assert_eq!(r.status, 200, "setup: {r}");
    let r = b.deploy(&s, "p");
    assert_eq!(r.status, 200, "setup: the reload: {r}");
    // At once, with almost nothing recorded, and after a while.
    for ms in [0, 100] {
        stood_in(
            &for_the_skipper(&b, &s, ms),
            "after the reload onto a real device",
        );
    }
}

/// A real device that never answered gave no value to count.
#[test]
fn an_input_of_a_device_that_never_answered_is_a_stand_in() {
    let (b, s) = extra_bench("rio di:0");
    stood_in(&for_the_skipper(&b, &s, 100), "never answered");
}

/// A forced value is a person's, not the device's: while the force holds
/// and, released, while it is still in the recording. Before it, the
/// device's own values count. A replay with no `io_map` is as it was.
#[test]
fn a_forced_value_never_counts_as_a_recording_of_the_real_input() {
    // One unit, off, in both maps (H7): its own readings count.
    let unit = Sim::start(State::new(16)).unwrap();
    let on_unit = |map: &str| map.replace("127.0.0.1:1 ", &format!("{} ", unit.endpoint()));
    let (b, s) = extra_bench_short(&on_unit(&extra_on("rio di:0")));
    let skippers = on_unit(SKIPPERS_EXTRA);
    let for_the_skipper = |b: &Bench, s: &str, ms: u64| for_a_skipper(b, s, &skippers, ms);
    let mut before = Json::Null;
    wait("the device's own values", || {
        before = for_the_skipper(&b, &s, 50);
        before["recorded_inputs"] == json!(["extra"]) || before["recorded_inputs"].is_null()
    });
    let r = force(b.addr, &s, &json!({ "signal": "extra", "value": true }));
    assert_eq!(r.status, 201, "setup: {r}");
    wait("the force in the recording", || {
        let r = replay_with(&b, Some(&s), &json!({}));
        assert_eq!(r.status, 201, "with no io_map, as it was: {r}");
        driven(&r.json(), "lamp").contains(&json!(true))
    });
    stood_in(&for_the_skipper(&b, &s, 0), "while it is forced");
    let r = release(b.addr, &s, "/api/forces");
    assert_eq!(r.status, 200, "setup: {r}");
    wait("the release", || b.forces().is_empty());
    stood_in(&for_the_skipper(&b, &s, 0), "released, still in the recording");
    assert_eq!(
        before["recorded_inputs"],
        json!(["extra"]),
        "before the force: {}",
        before["reload"]
    );
    assert_eq!(before["stand_ins"], json!([]), "before the force");
}

// ---- the same input of the same device (Nick, 2026-11-30, case H7) ----
//
// Names match nothing by themselves: a box's `extra` may be another wire
// than the Skipper's. A recorded value counts only when both maps put the
// point on the same transport, address and unit, direction, resolved
// channel and type. The simulators answer, and their inputs are on (1), so
// a value that counts when it must not shows: `lamp` lights.

/// A unit whose first inputs are on and whose first registers hold 7.
fn unit_on() -> Sim {
    let mut st = State::new(16);
    st.discrete[0] = true;
    st.discrete[1] = true;
    st.input[0] = 7;
    st.holding[0] = 7;
    Sim::start(st).unwrap()
}

/// `extra` on `point` (after the type) of the device line `device`.
fn extra_at(device: &str, ty: &str, point: &str) -> String {
    format!("{device}\nin  extra {ty} {point}\nout lamp bool sim\nout horn bool sim\n")
}

/// [`FOLLOWS_EXTRA`] for a number: `lamp` when it is not 0.
fn follows_a_number(ty: &str, zero: &str) -> String {
    format!(
        "PROGRAM conveyor\nVAR_INPUT extra : {ty}; END_VAR\nVAR_OUTPUT lamp : BOOL; horn : BOOL; END_VAR\n  lamp := extra <> {zero};\n  horn := extra = {zero};\nEND_PROGRAM\n"
    )
}

/// A box running `main` on `map`, whose unit has answered.
fn box_on(main: &str, map: &str, more: &[(&str, &str)]) -> (Bench, String) {
    let b = Bench::short();
    let s = b.login("alice", ALICE);
    let files: Vec<(&str, &str)> = [("main.st", main), ("io.map", map)]
        .into_iter()
        .chain(more.iter().copied())
        .collect();
    b.project(&s, "p", &files);
    let r = b.deploy(&s, "p");
    assert_eq!(r.status, 200, "setup: {map}: {r}");
    wait("the unit's reading", || b.cmd("lamp") == Some(Value::Bool(true)));
    // Until nothing from before that reading is kept (J7).
    let read = Instant::now();
    wait("a window full of readings", || read.elapsed() > SHORT * 2);
    (b, s)
}

/// Whether `extra` was read from the recording on the Skipper's list
/// `map`: in the answer's words and in what the program did, which agree.
fn counted(b: &Bench, s: &str, map: &str) -> Result<bool, String> {
    let j = for_a_skipper(b, s, map, 50);
    let (lamp, horn) = (driven(&j, "lamp"), driven(&j, "horn"));
    let said = (&j["recorded_inputs"], &j["stand_ins"]);
    if said == (&json!(["extra"]), &json!([])) && lamp.last() == Some(&json!(true)) {
        return Ok(true);
    }
    let zero = lamp.iter().all(|v| v != true) && !horn.is_empty() && horn.iter().all(|v| v == true);
    if said == (&json!([]), &json!(["extra"])) && zero && j["every_module_ran"] == true {
        return Ok(false);
    }
    Err(format!(
        "recorded, stand-ins {said:?}; lamp {lamp:?}, horn {horn:?}"
    ))
}

/// One Skipper's list, and whether the box's recording is of its `extra`.
type Wiring = (&'static str, String, bool);

/// Every row of `rows` against one box; all that are wrong, at once.
#[track_caller]
fn counts_as(b: &Bench, s: &str, rows: &[Wiring]) {
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|(what, map, want)| match counted(b, s, map) {
            Ok(got) if got == *want => None,
            got => Some(format!("{what}: counted {got:?}, want {want}:\n{map}")),
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_recording_counts_only_for_the_same_channel_of_the_same_device() {
    let (unit, other) = (unit_on(), unit_on());
    let (at, port) = (unit.endpoint(), unit.endpoint().replace("127.0.0.1:", ""));
    let modbus = |name: &str, at: &str, params: &str| {
        format!("device {name} modbus-tcp {at} {params}")
            .trim_end()
            .to_string()
    };
    let (b, s) = box_on(
        FOLLOWS_EXTRA,
        &extra_at(&modbus("rio", &at, "unit=1"), "bool", "rio di:0"),
        &[],
    );
    let on = |device: String, point: &str| extra_at(&device, "bool", point);
    counts_as(
        &b,
        &s,
        &[
            ("the same", on(modbus("rio", &at, "unit=1"), "rio di:0"), true),
            (
                "under another device name",
                on(modbus("press", &at, "unit=1"), "press di:0"),
                true,
            ),
            (
                "its unit left to the default, 1",
                on(modbus("rio", &at, ""), "rio di:0"),
                true,
            ),
            (
                "settings that are no part of what it reads",
                on(modbus("rio", &at, "timeout_ms=700 unit=1"), "rio di:0 poll_ms=50"),
                true,
            ),
            (
                "another unit behind the address",
                on(modbus("rio", &at, "unit=2"), "rio di:0"),
                false,
            ),
            (
                "the box's name for it, at another port",
                on(modbus("rio", &other.endpoint(), "unit=1"), "rio di:0"),
                false,
            ),
            (
                "at another host",
                on(modbus("rio", &format!("127.0.0.2:{port}"), "unit=1"), "rio di:0"),
                false,
            ),
            (
                "another channel, also on",
                on(modbus("rio", &at, "unit=1"), "rio di:1"),
                false,
            ),
            (
                "another transport to the address",
                on(
                    "device rio enip-io 127.0.0.1 profile=moxa-e1213 rpi_ms=100".into(),
                    "rio di:0",
                ),
                false,
            ),
            (
                "the box's own channel",
                on("device rio modbus-tcp 127.0.0.1:1 unit=1".into(), "box di:0"),
                false,
            ),
        ],
    );
}

/// The box's own channel, on one name and number in both maps and read by
/// the box, is still the box's: no Skipper has it.
#[test]
fn the_boxs_own_channel_never_counts_whatever_the_skippers_list_says() {
    let b = Bench::new();
    let s = b.login("alice", ALICE);
    let main = "PROGRAM conveyor\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nlamp := start;\nEND_PROGRAM\n";
    b.project(&s, "p", &[("main.st", main), ("io.map", MAP)]);
    for map in [MAP, SKIPPERS_EXTRA.replace("extra", "start").as_str()] {
        let j = for_a_skipper(&b, &s, map, 0);
        assert_eq!(j["stand_ins"], json!(["start"]), "{map}");
        assert_eq!(j["recorded_inputs"], json!([]), "{map}");
        assert!(
            driven(&j, "lamp").iter().all(|v| v != true),
            "{map}: the box's `start` is on, and never read: {j}"
        );
    }
}

/// A number's channel is its table, address and format, however written.
#[test]
fn a_number_counts_for_the_same_register_read_the_same_way() {
    let unit = unit_on();
    let device = format!("device rio modbus-tcp {} unit=1", unit.endpoint());
    let main = follows_a_number("INT", "0");
    let (b, s) = box_on(&main, &extra_at(&device, "int", "rio ir:0"), &[]);
    counts_as(
        &b,
        &s,
        &[
            (
                "its format written out",
                extra_at(&device, "int", "rio ir:0:u16"),
                true,
            ),
            ("another format", extra_at(&device, "int", "rio ir:0:i16"), false),
            ("another table", extra_at(&device, "int", "rio hr:0"), false),
            ("another register", extra_at(&device, "int", "rio ir:1"), false),
        ],
    );
    // Another type at the same address.
    let r = put_file(b.addr, &s, "p", "main.st", &follows_a_number("REAL", "0.0"), None);
    assert_eq!(r.status, 200, "setup: {r}");
    counts_as(
        &b,
        &s,
        &[("another type", extra_at(&device, "real", "rio ir:0:f32"), false)],
    );
}

/// On the box the point is an output of the unit, on the Skipper an input
/// at the same number: its commanded value is nobody's reading.
#[test]
fn an_output_on_the_box_never_counts_for_an_input_of_the_same_unit() {
    let unit = unit_on();
    let device = format!("device rio modbus-tcp {} unit=1", unit.endpoint());
    let drives = "PROGRAM conveyor\nVAR_OUTPUT extra : BOOL; lamp : BOOL; END_VAR\n  extra := TRUE;\n  lamp := TRUE;\nEND_PROGRAM\n";
    let (b, s) = box_on(
        drives,
        &format!("{device}\nout extra bool rio coil:0 safe=false\nout lamp bool sim\n"),
        &[],
    );
    let r = put_file(b.addr, &s, "p", "main.st", FOLLOWS_EXTRA, None);
    assert_eq!(r.status, 200, "setup: {r}");
    counts_as(
        &b,
        &s,
        &[(
            "an input where the box has an output",
            extra_at(&device, "bool", "rio di:0"),
            false,
        )],
    );
}

/// A profile says what a channel is on its transport: that is compared,
/// not the line. A channel the profile lacks is nothing to compare.
#[test]
fn a_profile_device_is_the_device_its_transport_reaches() {
    const BLOCK: &str = "helmsman-device 1\nvendor Test\nmodel  block\nkind   remote-io\ntransport modbus-tcp unit=1\nin  DI-00 bool modbus-tcp=di:0\nin  DI-01 bool modbus-tcp=di:1\n";
    let unit = unit_on();
    let at = unit.endpoint();
    let port = at.replace("127.0.0.1:", "");
    let by_profile = format!("device blk device:block 127.0.0.1 modbus-tcp.port={port}");
    let plain = format!("device rio modbus-tcp {at} unit=1");
    let (b, s) = box_on(
        FOLLOWS_EXTRA,
        &extra_at(&by_profile, "bool", "blk ch:DI-00"),
        &[("block.device", BLOCK)],
    );
    counts_as(
        &b,
        &s,
        &[
            (
                "the plain form of its channel",
                extra_at(&plain, "bool", "rio di:0"),
                true,
            ),
            (
                "the profile's own, under another name",
                extra_at(&by_profile.replace(" blk ", " front "), "bool", "front ch:di-00"),
                true,
            ),
            (
                "the plain form of another channel",
                extra_at(&plain, "bool", "rio di:1"),
                false,
            ),
            (
                "the plain form behind another unit",
                extra_at(&plain.replace("unit=1", "unit=2"), "bool", "rio di:0"),
                false,
            ),
        ],
    );
    let r = replay_with(
        &b,
        Some(&s),
        &json!({ "io_map": extra_at(&by_profile, "bool", "blk ch:DI-99") }),
    );
    let j = r.json();
    assert!(
        (400..500).contains(&r.status) || (r.status == 201 && j["recorded_inputs"] == json!([])),
        "a channel the profile lacks is refused or a stand-in, never recorded: {r}"
    );
}

// ---- what a replay was of: the program and the settings (2026-11-30, J2) ----
//
// The box replays its own files, so `io_map_sha256` alone said nothing of
// the program. From the same read of the files it built, a project
// replay's 201 gives `program_sha256`, of the program text as a Skipper is
// sent it (every `.st` but the requirement tests, in name order, a line
// break between two only where the first has none at its end: never the
// build's text, which names its files in comments), and `settings_sha256`,
// of project.settings as it is (`null` with no such file). The texts here
// are written out by hand: the shared join is not what they are held to.

/// A block and a program that uses it, the block's file with no line break
/// at its end, with a requirement test beside them.
const JOIN_BLOCK: &str = "FUNCTION_BLOCK Follow\nVAR_INPUT i : BOOL; END_VAR\nVAR_OUTPUT q : BOOL; END_VAR\nq := i;\nEND_FUNCTION_BLOCK";
const JOIN_MAIN: &str = "PROGRAM conveyor\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nVAR f : Follow; END_VAR\nf(i := start);\nlamp := f.q; (* caf\u{e9} *)\nEND_PROGRAM\n";

#[test]
fn a_replay_says_which_program_and_settings_it_ran_by_their_sha256() {
    let settings = "# how it runs\nprogram conveyor scan_ms=4";
    let cases: Vec<(&str, Vec<(&str, &str)>, String, Json)> = vec![
        (
            "one file",
            vec![("main.st", SOURCE)],
            SOURCE.to_string(),
            Json::Null,
        ),
        (
            "two files, a break put between them, the test left out",
            vec![
                ("main.st", JOIN_MAIN),
                ("block.st", JOIN_BLOCK),
                ("test_lamp.st", TEST_GREEN),
                ("project.settings", settings),
            ],
            format!("{JOIN_BLOCK}\n{JOIN_MAIN}"),
            json!(sha256(settings)),
        ),
        (
            "name order, capitals first, and no break where there is one",
            vec![("a.st", JOIN_MAIN), ("Z.st", &*format!("{JOIN_BLOCK}\n").leak())],
            format!("{JOIN_BLOCK}\n{JOIN_MAIN}"),
            Json::Null,
        ),
        (
            "CRLF kept, an empty settings file a text",
            vec![
                ("main.st", &*SOURCE.replace('\n', "\r\n").leak()),
                ("project.settings", ""),
            ],
            SOURCE.replace('\n', "\r\n"),
            json!(sha256("")),
        ),
    ];
    for (what, files, joined, settings) in cases {
        let b = Bench::new();
        let s = b.alice();
        let mut files = files;
        files.push(("io.map", MAP));
        b.project(&s, "p", &files);
        for body in [json!({}), json!({ "io_map": MAP })] {
            let r = replay_with(&b, Some(&s), &body);
            assert_eq!(r.status, 201, "{what}: {r}");
            let j = r.json();
            assert_eq!(
                j["program_sha256"],
                sha256(&joined).as_str(),
                "{what}, {body}: of exactly {joined:?}"
            );
            assert_eq!(j.get("settings_sha256"), Some(&settings), "{what}, {body}");
            let kept = get(b.addr, &format!("/api/replays/{}", j["replay"])).json();
            assert_eq!(kept["program_sha256"], j["program_sha256"], "{what}: kept");
            assert_eq!(kept.get("settings_sha256"), Some(&settings), "{what}: kept");
        }
    }
}

/// The hashes are of the files that were built, never of a second read:
/// with the program and its settings saved over and over meanwhile, each
/// answer's are those of the content it names. (The two texts make
/// contents apart by the program alone and by the settings alone.)
#[test]
fn a_replays_hashes_are_of_the_files_it_built_while_they_are_saved() {
    let b = Bench::new();
    let s = b.alice();
    let program = [
        SOURCE.to_string(),
        SOURCE.replace("lamp := start", "lamp := NOT start"),
    ];
    let settings = [
        "program conveyor scan_ms=2\n".to_string(),
        "program conveyor scan_ms=4\n".to_string(),
    ];
    b.project(&s, "p", &[("io.map", MAP)]);
    // Each pair of texts, quiet: the content it builds.
    let mut of = BTreeMap::new();
    for p in &program {
        for t in &settings {
            for (f, text) in [("main.st", p), ("project.settings", t)] {
                assert_eq!(put_file(b.addr, &s, "p", f, text, None).status, 200);
            }
            let r = replay_with(&b, Some(&s), &json!({ "io_map": MAP }));
            assert_eq!(r.status, 201, "setup: {r}");
            let content = r.json()["content"].as_str().unwrap().to_string();
            of.insert(content, (json!(sha256(p)), json!(sha256(t))));
        }
    }
    assert_eq!(of.len(), 4, "setup: four contents");
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        for (f, texts) in [("main.st", &program), ("project.settings", &settings)] {
            let (b, s, stop) = (&b, &s, &stop);
            scope.spawn(move || {
                for text in texts.iter().cycle() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let _ = put_file(b.addr, s, "p", f, text, None);
                }
            });
        }
        let mut wrong = None;
        for _ in 0..60 {
            let r = replay_with(&b, Some(&s), &json!({ "io_map": MAP }));
            if r.status != 201 {
                wrong = Some(format!("setup: {r}"));
                break;
            }
            let j = r.json();
            let said = (j["program_sha256"].clone(), j["settings_sha256"].clone());
            let built = of.get(j["content"].as_str().unwrap()).cloned();
            if built.as_ref() != Some(&said) {
                wrong = Some(format!("built {built:?}, said {said:?}"));
                break;
            }
        }
        stop.store(true, Ordering::SeqCst);
        assert_eq!(wrong, None, "the hashes are of the files it built");
    });
}

/// `test_` in any case is a requirement test: the box builds it into
/// nothing, and it is in nothing it hashes. (One project throughout: its
/// name is part of what it builds.)
#[test]
fn a_test_file_in_any_case_is_in_neither_the_build_nor_the_hash() {
    let b = Bench::new();
    let s = b.alice();
    b.project(&s, "p", &[("main.st", SOURCE), ("io.map", MAP)]);
    let of = |what: &str| {
        let r = replay_with(&b, Some(&s), &json!({ "io_map": MAP }));
        assert_eq!(r.status, 201, "setup: {what}: {r}");
        (r.json()["content"].clone(), r.json()["program_sha256"].clone())
    };
    let before = of("before");
    assert_eq!(before.1, sha256(SOURCE).as_str(), "its program");
    for file in ["test_a.st", "Test_b.st", "TEST_C.st"] {
        assert_eq!(put_file(b.addr, &s, "p", file, JOIN_BLOCK, None).status, 200);
        assert_eq!(of(file), before, "{file}");
    }
    // Any other file is in both.
    assert_eq!(
        put_file(b.addr, &s, "p", "tests.st", JOIN_BLOCK, None).status,
        200
    );
    let after = of("tests.st");
    assert!(after.0 != before.0 && after.1 != before.1, "{after:?}");
}

/// The route list says what the answer carries.
#[test]
fn the_route_list_documents_the_replays_program_and_settings_hashes() {
    let b = Bench::new();
    let index = get(b.addr, "/api").json();
    let e = index["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["method"] == "POST" && e["path"] == "/api/projects/{p}/replay")
        .cloned()
        .expect("the replay route is listed");
    for field in ["program_sha256", "settings_sha256"] {
        assert!(e.to_string().contains(field), "{field}: {e}");
    }
}

// ---- a value for the whole window, and whose value it is (J7, J8) ----
//
// J7: an input counts as recorded only with a value for the WHOLE window
// replayed; else it is a stand-in for all of it, so no module is held by a
// missing input. A recording starts with none until the device's first
// reading, and the box keeps ten minutes: until that start goes out of the
// window the input is a stand-in. J8: a forced value is the person's until
// a real read writes the input, however long ago the force ended.

/// `extra` on the unit at `at`, with `more` after its point.
fn on_the_unit(unit: &Sim, more: &str) -> String {
    extra_at(
        &format!("device rio modbus-tcp {} unit=1", unit.endpoint()),
        "bool",
        &format!("rio di:0{more}"),
    )
}

/// The recording has the device's readings, and their missing start.
#[test]
fn an_input_with_no_value_at_the_start_of_the_window_is_a_stand_in_throughout() {
    let unit = unit_on();
    let map = on_the_unit(&unit, "");
    let (b, s) = extra_bench_on(&map);
    wait("the unit's reading", || b.cmd("lamp") == Some(Value::Bool(true)));
    let j = for_a_skipper(&b, &s, &map, 100);
    stood_in(&j, "its first reading came later");
    partial(&b, &j, &["extra"], "a value for part of the window");
    // This box keeps ten minutes, so however late the next replay is on a
    // busy machine, the readings are still in it, and still not all of it.
    drop(unit);
    wait("the input is missing", || {
        get(b.addr, "/api/signals/extra").json()["value"].is_null()
    });
    let j = for_a_skipper(&b, &s, &map, 100);
    stood_in(&j, "and then it was lost");
    partial(&b, &j, &["extra"], "and then it was lost");
}

/// The readings fill the window, then the unit goes away: none for the
/// end of it, then for none of it. Back, it counts once they fill it.
#[test]
fn an_input_lost_during_the_window_is_a_stand_in_throughout() {
    let unit = unit_on();
    let map = on_the_unit(&unit, "");
    let (b, s) = box_on(FOLLOWS_EXTRA, &map, &[]);
    assert_eq!(counted(&b, &s, &map), Ok(true), "setup: the readings fill it");
    drop(unit);
    wait("the input is missing", || {
        get(b.addr, "/api/signals/extra").json()["value"].is_null()
    });
    let j = for_a_skipper(&b, &s, &map, 100);
    stood_in(&j, "lost at the end of the window");
    let lost = Instant::now();
    wait("a window without it", || lost.elapsed() > SHORT * 2);
    let j = for_a_skipper(&b, &s, &map, 100);
    stood_in(&j, "lost for all of it");
    partial(&b, &j, &[], "never a value in it");
}

/// A unit read every 60 s, read once (off), forced on and released: what
/// the box holds is still the person's value. It never counts, once the
/// force is out of the window and after a reload starts the recording
/// again, until a read writes the input.
#[test]
fn a_released_forces_value_never_counts_before_the_next_read() {
    let unit = Sim::start(State::new(16)).unwrap();
    let map = on_the_unit(&unit, " poll_ms=60000");
    let (b, s) = extra_bench_short(&map);
    let value = || get(b.addr, "/api/signals/extra").json()["value"].clone();
    wait("the one read", || value() == json!(false));
    let r = force(b.addr, &s, &json!({ "signal": "extra", "value": true }));
    assert_eq!(r.status, 201, "setup: {r}");
    wait("the force", || value() == json!(true));
    assert_eq!(release(b.addr, &s, "/api/forces").status, 200, "setup");
    wait("the release", || b.forces().is_empty());
    let released = Instant::now();
    wait("the force out of the window", || released.elapsed() > SHORT * 2);
    assert_eq!(value(), json!(true), "setup: no read has come");
    stood_in(
        &for_a_skipper(&b, &s, &map, 100),
        "released, the force out of the window, not read since",
    );
    // A reload that leaves the point as it was carries its value over and
    // starts the recording again.
    let more = format!("{map}in  spare bool sim\n");
    let r = put_file(b.addr, &s, "p", "io.map", &more, None);
    assert_eq!(r.status, 200, "setup: {r}");
    let r = b.deploy(&s, "p");
    assert_eq!(r.status, 200, "setup: the reload: {r}");
    let reloaded = Instant::now();
    wait("a window since the reload", || reloaded.elapsed() > SHORT * 2);
    if value() == json!(true) {
        stood_in(
            &for_a_skipper(&b, &s, &more, 100),
            "after a reload that carried it, not read since",
        );
    } else {
        // The reload read it again: the reading is the device's.
        assert_eq!(value(), json!(false), "the person's value or the device's");
    }
}

/// The other half: polled often, the next reading after the release is
/// the device's, and it counts once it fills the window.
#[test]
fn after_a_released_force_the_devices_next_readings_count() {
    let unit = unit_on();
    let map = on_the_unit(&unit, "");
    let (b, s) = box_on(FOLLOWS_EXTRA, &map, &[]);
    let r = force(b.addr, &s, &json!({ "signal": "extra", "value": false }));
    assert_eq!(r.status, 201, "setup: {r}");
    wait("the force", || b.cmd("lamp") == Some(Value::Bool(false)));
    assert_eq!(release(b.addr, &s, "/api/forces").status, 200, "setup");
    wait("the device's reading", || {
        b.cmd("lamp") == Some(Value::Bool(true))
    });
    wait("it counts", || counted(&b, &s, &map) == Ok(true));
}

/// L1: `partial_inputs`, sorted, are the stand-ins that had a value for
/// part of the window and not all of it. The kept replay has them too.
#[track_caller]
fn partial(b: &Bench, j: &Json, want: &[&str], what: &str) {
    assert_eq!(j["partial_inputs"], json!(want), "{what}");
    let kept = get(b.addr, &format!("/api/replays/{}", j["replay"])).json();
    assert_eq!(kept["partial_inputs"], json!(want), "{what}: kept");
}

/// None that was never recorded, and none whose readings fill the window.
#[test]
fn an_input_recorded_for_none_or_all_of_the_window_is_not_partial() {
    let unit = unit_on();
    let map = on_the_unit(&unit, "");
    let (b, s) = box_on(FOLLOWS_EXTRA, &map, &[]);
    assert_eq!(counted(&b, &s, &map), Ok(true), "setup: readings fill it");
    partial(&b, &for_a_skipper(&b, &s, &map, 100), &[], "all of it");
    let (b, s) = extra_bench("sim");
    partial(&b, &for_the_skipper(&b, &s, 50), &[], "never recorded");
}
