//! Open control on the box (card `hmi-box-open-controls`, Nick 2026-12-13:
//! "open, per box, off by default"; docs/ARCHITECTURE.md, "Open control:
//! screens with no sign-in"), held from the outside: the real
//! `helmsman-plc` binary on its own state directory and snapshot store,
//! driven over real sockets the way a screen, a script, a hostile web page
//! and an engineer would. Nothing is mocked.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use helmsman_plc::store::{ChangeSet, Meta, ModuleFiles, Store};
use serde_json::{Value as Json, json};

/// Set to `1`, the box exits when its stdin closes: every box here gets it
/// with a piped stdin its `Child` keeps, so it dies with a killed test.
const EXIT_WITH_STDIN: &str = "HELMSMAN_EXIT_WITH_STDIN";

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ALICE: &str = "alice-engineer-pw";
const BOB: &str = "bob-operator-pw";
const CAROL: &str = "carol-integrator-pw";

/// Two params with ranges; the lamp follows `speed`, so a write that
/// reaches the running program shows on an output.
const CONVEYOR_MANIFEST: &str = "\
name     conveyor
author   Test
scan_ms  2
reads
drives   lamp
param    speed real 1.5 min=0 max=10
param    batch int 5 min=1 max=50
";

const CONVEYOR: &str = "
PROGRAM conveyor
VAR_INPUT speed : REAL; batch : INT; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := speed > 5.0;
END_PROGRAM";

const COUNTER_MANIFEST: &str = "\
name     counter
author   Test
scan_ms  5
reads
drives
";

const COUNTER: &str = "
PROGRAM counter
VAR n : UDINT; END_VAR
  n := n + 1;
END_PROGRAM";

const MAP: &str = "out lamp bool box do:0 safe=false\n";

fn running() -> ChangeSet {
    ChangeSet {
        modules: BTreeMap::from([
            (
                "conveyor".to_string(),
                ModuleFiles::st(CONVEYOR_MANIFEST, CONVEYOR),
            ),
            ("counter".to_string(), ModuleFiles::st(COUNTER_MANIFEST, COUNTER)),
        ]),
        io_map: Some(MAP.into()),
        calendar: None,
    }
}

/// A fresh directory of its own: the process id and a counter keep
/// parallel copies of this suite, and parallel tests, apart.
fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "open-hmi-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Waits for `ok` with a deadline; never a fixed sleep before an assertion.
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

/// `helmsman-plc account add USER ROLE --state-dir DIR`, the password on stdin.
fn account(dir: &Path, user: &str, role: &str, password: &str) {
    // A subcommand must be the first argument: a bare Command, not plc().
    let mut child = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
        .args(["account", "add", user, role, "--state-dir"])
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{password}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "account add {user}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// One box's files: its state directory (token, accounts, the setting)
/// and its store, kept across restarts of the binary.
struct Site {
    state: PathBuf,
    store: PathBuf,
    policy: Option<PathBuf>,
}

impl Site {
    fn new() -> Self {
        Self::with_policy(None)
    }

    fn with_policy(policy: Option<&str>) -> Self {
        let root = tmp("site");
        let state = root.join("state");
        let store = root.join("store");
        std::fs::create_dir_all(&state).unwrap();
        // The box takes the token it finds; the tests read with it.
        std::fs::write(state.join("api-token"), TOKEN).unwrap();
        account(&state, "alice", "engineer", ALICE);
        account(&state, "bob", "operator", BOB);
        account(&state, "carol", "integrator", CAROL);
        Store::open(&store)
            .unwrap()
            .commit(
                &running(),
                &Meta {
                    author: "Test".into(),
                    prompt: String::new(),
                    approver: None,
                    time_ms: 1,
                },
            )
            .unwrap();
        let policy = policy.map(|text| {
            let p = root.join("box.policy");
            std::fs::write(&p, text).unwrap();
            p
        });
        Self { state, store, policy }
    }

    fn start(&self) -> Bench {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"));
        cmd.args(["--opcua", "off", "--https", "off", "--store"])
            .arg(&self.store)
            .args(["--bind", "127.0.0.1", "--encap-port", "0", "--io-port", "0"])
            .args(["--api", "127.0.0.1:0", "--state-dir"])
            .arg(&self.state);
        if let Some(p) = &self.policy {
            cmd.arg("--policy").arg(p);
        }
        let mut child = cmd
            .env(EXIT_WITH_STDIN, "1")
            .env_remove("STATE_DIRECTORY")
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
                "the box exited ({:?}) before it said where its API is:\n{said}",
                child.wait()
            );
            said.push_str(&line);
            addr = line
                .strip_prefix("helmsman-plc: API on http://")
                .and_then(|r| r.split('/').next())
                .and_then(|a| a.parse::<SocketAddr>().ok());
        }
        // Keep draining so the box never blocks on a full pipe.
        let log = std::sync::Arc::new(std::sync::Mutex::new(said));
        let sink = std::sync::Arc::clone(&log);
        thread::spawn(move || {
            let mut line = String::new();
            while stderr.read_line(&mut line).unwrap_or(0) > 0 {
                sink.lock().unwrap().push_str(&line);
                line.clear();
            }
        });
        let b = Bench {
            child,
            addr: addr.unwrap(),
            store: self.store.clone(),
            log,
        };
        wait("both programs running", || {
            let m = b.get("/api/modules");
            m.status == 200
                && m.json()
                    .as_array()
                    .is_some_and(|a| a.len() == 2 && a.iter().all(|m| m["status"]["state"] == "running"))
        });
        b
    }
}

struct Bench {
    child: Child,
    addr: SocketAddr,
    store: PathBuf,
    log: std::sync::Arc<std::sync::Mutex<String>>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
struct Resp {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> Json {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {self}"))
    }

    fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_string()
    }

    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    }
}

impl std::fmt::Display for Resp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.head, String::from_utf8_lossy(&self.body))
    }
}

/// A header value [`raw`] leaves out: `("Host", OMIT)` sends no `Host`.
const OMIT: &str = "\0omit";

/// One request, raw. `Host` is the address the connection reaches unless
/// `headers` names one; a JSON `Content-Type` unless `headers` names one.
fn raw(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Resp {
    let mut head = format!("{method} {path} HTTP/1.1\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        let _ = write!(head, "Host: {addr}\r\n");
    }
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
    {
        head.push_str("Content-Type: application/json\r\n");
    }
    for (k, v) in headers.iter().filter(|(_, v)| *v != OMIT) {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    let _ = write!(
        head,
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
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

fn bearer(s: &str) -> String {
    format!("Bearer {s}")
}

impl Bench {
    /// A read with the box token.
    fn get(&self, path: &str) -> Resp {
        raw(self.addr, "GET", path, &[("Authorization", &bearer(TOKEN))], b"")
    }

    /// A request with no credential at all: a screen or a script.
    fn open(&self, method: &str, path: &str, body: &[u8]) -> Resp {
        raw(self.addr, method, path, &[], body)
    }

    fn hmi(&self) -> Resp {
        self.open("GET", "/api/hmi", b"")
    }

    fn write(&self, module: &str, param: &str, value: &Json) -> Resp {
        self.open(
            "PUT",
            &format!("/api/hmi/values/{module}/{param}"),
            json!({ "value": value }).to_string().as_bytes(),
        )
    }

    fn login(&self, user: &str, password: &str) -> String {
        let r = raw(
            self.addr,
            "POST",
            "/api/login",
            &[],
            json!({ "user": user, "password": password })
                .to_string()
                .as_bytes(),
        );
        assert_eq!(r.status, 200, "login {user}: {r}");
        r.json()["token"].as_str().unwrap().to_string()
    }

    /// `PUT /api/settings/open-hmi` with this `Authorization` (or none).
    fn set_open(&self, auth: Option<&str>, open: bool) -> Resp {
        let h = auth.map(|a| ("Authorization", a.to_string()));
        let headers: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
        raw(
            self.addr,
            "PUT",
            "/api/settings/open-hmi",
            &headers,
            json!({ "open": open }).to_string().as_bytes(),
        )
    }

    fn turn_on(&self) {
        let a = self.login("alice", ALICE);
        let r = self.set_open(Some(&bearer(&a)), true);
        assert_eq!(r.status, 200, "an engineer turns it on: {r}");
        wait("open control on", || self.hmi().status == 200);
    }

    fn module(&self, name: &str) -> Json {
        self.get(&format!("/api/modules/{name}")).json()
    }

    fn state(&self, name: &str) -> String {
        self.module(name)["status"]["state"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The value `GET /api/hmi` lists for `module.param`, as listed.
    fn listed(&self, module: &str, param: &str) -> Json {
        param_of(&self.hmi().json(), module, param)
            .unwrap_or_else(|| panic!("{module}.{param} not listed: {}", self.hmi()))["value"]
            .clone()
    }

    fn lamp(&self) -> Option<bool> {
        let r = self.get("/api/signals/lamp");
        let j = r.json();
        j["value"].as_bool().or_else(|| j["value"]["value"].as_bool())
    }

    fn audit(&self) -> Vec<Json> {
        self.get("/api/audit?limit=100000")
            .json()
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn audit_text(&self) -> String {
        self.audit()
            .iter()
            .map(Json::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn snapshots(&self) -> usize {
        Store::open(&self.store).unwrap().list().unwrap().len()
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }
}

/// The entry `GET /api/hmi` lists for `module.param`.
fn param_of(j: &Json, module: &str, param: &str) -> Option<Json> {
    j["values"]
        .as_array()?
        .iter()
        .find(|v| v["module"] == module && v["name"] == param)
        .cloned()
}

/// `ok` holds on every look for `ms` milliseconds (the reads lag a scan,
/// so "nothing changed" is watched, not read once).
fn holds(ms: u64, what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        assert!(ok(), "{what} stopped holding");
        thread::sleep(Duration::from_millis(5));
    }
}

impl Bench {
    fn wait_state(&self, name: &str, state: &str) {
        wait(&format!("{name} reads {state}"), || self.state(name) == state);
    }

    /// Nothing a refused request could have touched has moved: the
    /// store's entries, the head's speed and batch, and both programs
    /// running.
    fn unchanged(&self, snapshots: usize, why: &str) {
        assert_eq!(self.snapshots(), snapshots, "{why}: a snapshot was committed");
        let m = self.module("conveyor");
        let params = &m["manifest"]["params"];
        assert_eq!(params[0]["value"], json!(1.5), "{why}: speed moved: {m}");
        assert_eq!(params[1]["value"], json!(5), "{why}: batch moved: {m}");
        holds(100, why, || {
            self.state("conveyor") == "running" && self.state("counter") == "running"
        });
    }
}

/// The box's own page: its `Origin`, the proof header, and the address the
/// connection reached as `Host`.
fn own_page(addr: SocketAddr) -> (String, String) {
    (format!("http://{addr}"), addr.to_string())
}

const HMI_PATHS: &[(&str, &str)] = &[
    ("GET", "/api/hmi"),
    ("PUT", "/api/hmi/values/conveyor/speed"),
    ("POST", "/api/hmi/stop"),
    ("POST", "/api/hmi/modules/conveyor/stop"),
    ("POST", "/api/hmi/modules/conveyor/run"),
    ("POST", "/api/hmi/modules/conveyor/restart"),
    ("GET", "/api/hmi/anything/else"),
];

#[test]
fn open_control_is_off_on_a_fresh_box_and_off_refuses_every_hmi_path_changing_nothing() {
    let site = Site::new();
    let b = site.start();
    assert!(
        !site.state.join("open-hmi.json").exists(),
        "a fresh state directory holds no setting"
    );
    let s = b.get("/api/settings/open-hmi");
    assert_eq!(s.status, 200, "{s}");
    assert_eq!(s.json()["open"], false, "off by default: {s}");
    let before = b.snapshots();
    for (method, path) in HMI_PATHS {
        let r = b.open(method, path, json!({ "value": 9.0 }).to_string().as_bytes());
        assert_eq!(r.status, 403, "{method} {path} while off: {r}");
        let j = r.json();
        assert_eq!(j["open"], false, "{method} {path}: {j}");
        assert!(!r.error().is_empty(), "the refusal says why: {j}");
        let body = String::from_utf8_lossy(&r.body);
        assert!(
            !body.contains("speed") && !body.contains("1.5"),
            "nothing is read while off: {body}"
        );
    }
    // Even the box's own page, with a credential it does not need.
    let a = b.login("alice", ALICE);
    let (origin, host) = own_page(b.addr);
    let r = raw(
        b.addr,
        "POST",
        "/api/hmi/stop",
        &[
            ("Origin", &origin),
            ("Host", &host),
            ("X-Helmsman-Request", "1"),
            ("Authorization", &bearer(&a)),
        ],
        b"{}",
    );
    assert_eq!(r.status, 403, "off is off for a signed-in page too: {r}");
    b.unchanged(before, "requests while off");
    assert!(!b.lamp().unwrap_or(true), "the lamp still follows speed 1.5");
}

#[test]
fn turning_it_on_takes_the_policys_output_affecting_role_and_is_audited() {
    let site = Site::new();
    let b = site.start();
    // No credential, the box token, an operator, a made-up bearer: refused.
    let r = b.set_open(None, true);
    assert!(matches!(r.status, 401 | 403), "no session: {r}");
    let r = b.set_open(Some(&bearer(TOKEN)), true);
    assert_eq!(r.status, 403, "the box token: {r}");
    let bob = b.login("bob", BOB);
    let r = b.set_open(Some(&bearer(&bob)), true);
    assert_eq!(r.status, 403, "an operator: {r}");
    let r = b.set_open(Some(&bearer(&"f".repeat(64))), true);
    assert!(matches!(r.status, 401 | 403), "a made-up session: {r}");
    // Hostile bodies from the engineer change nothing either.
    let a = b.login("alice", ALICE);
    for body in [
        &b"{\"open\":\"yes\"}"[..],
        b"{\"open\":1}",
        b"{\"open\":null}",
        b"{}",
        b"true",
        b"not json",
        b"",
    ] {
        let r = raw(
            b.addr,
            "PUT",
            "/api/settings/open-hmi",
            &[("Authorization", &bearer(&a))],
            body,
        );
        assert!(
            (400..500).contains(&r.status),
            "{}: {r}",
            String::from_utf8_lossy(body)
        );
    }
    assert_eq!(b.hmi().status, 403, "still off after every refusal");
    assert_eq!(b.get("/api/settings/open-hmi").json()["open"], false);
    assert!(
        !site.state.join("open-hmi.json").exists() || {
            let t = std::fs::read_to_string(site.state.join("open-hmi.json")).unwrap();
            !t.contains("true")
        }
    );

    let r = b.set_open(Some(&bearer(&a)), true);
    assert_eq!(r.status, 200, "an engineer: {r}");
    wait("on", || b.hmi().status == 200);
    let s = b.get("/api/settings/open-hmi").json();
    assert_eq!(s["open"], true, "{s}");
    assert!(
        s["by"].as_str().unwrap_or_default().contains("alice"),
        "who set it: {s}"
    );
    let log = b.audit();
    assert!(
        log.iter().any(|e| e["path"] == "/api/settings/open-hmi"
            && e["user"] == "alice"
            && e["status"] == 200
            && e["detail"].as_str().unwrap_or_default().contains("on")),
        "turning it on is audited:\n{}",
        b.audit_text()
    );
    assert!(
        log.iter()
            .any(|e| e["path"] == "/api/settings/open-hmi" && e["user"] == "bob" && e["status"] == 403),
        "the operator's refusal is audited:\n{}",
        b.audit_text()
    );
    // GET of the setting is any session's, never nobody's.
    let r = b.open("GET", "/api/settings/open-hmi", b"");
    assert_eq!(r.status, 401, "{r}");
}

#[test]
fn a_stricter_policy_asks_its_output_affecting_role_to_turn_it_on() {
    let site = Site::with_policy(Some(
        "helmsman-policy 1\noutput-affecting integrator replay=yes\n",
    ));
    let b = site.start();
    let a = b.login("alice", ALICE);
    let r = b.set_open(Some(&bearer(&a)), true);
    assert_eq!(r.status, 403, "an engineer is not enough here: {r}");
    assert!(r.error().contains("integrator"), "names the role it takes: {r}");
    assert_eq!(b.hmi().status, 403, "still off");
    let carol = b.login("carol", CAROL);
    let r = b.set_open(Some(&bearer(&carol)), true);
    assert_eq!(r.status, 200, "the integrator: {r}");
    wait("on", || b.hmi().status == 200);
}

#[test]
fn on_a_screen_reads_and_writes_a_param_inside_its_range_and_the_program_runs_it() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let j = b.hmi().json();
    let speed = param_of(&j, "conveyor", "speed").unwrap_or_else(|| panic!("{j}"));
    assert_eq!(speed["value"], json!(1.5), "{j}");
    assert_eq!(speed["min"], json!(0.0), "{j}");
    assert_eq!(speed["max"], json!(10.0), "{j}");
    assert_eq!(speed["type"], "real", "{j}");
    assert_eq!(speed["write"], "open", "{j}");
    let batch = param_of(&j, "conveyor", "batch").unwrap_or_else(|| panic!("{j}"));
    assert_eq!(batch["value"], json!(5), "{j}");
    let names: Vec<&str> = j["modules"]
        .as_array()
        .unwrap_or_else(|| panic!("{j}"))
        .iter()
        .filter_map(|m| m["name"].as_str())
        .collect();
    assert_eq!(names, ["conveyor", "counter"], "{j}");
    assert!(
        j["modules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["status"]["state"] == "running"),
        "{j}"
    );
    // No signals: nothing marks which an open screen may read.
    assert!(!j.to_string().contains("\"lamp\""), "{j}");

    let before = b.snapshots();
    assert!(!b.lamp().unwrap_or(true));
    let r = b.write("conveyor", "speed", &json!(7.5));
    assert_eq!(r.status, 200, "{r}");
    assert_eq!(r.json()["written"], true, "{r}");
    wait("the program runs speed 7.5 (the lamp on)", || {
        b.lamp() == Some(true)
    });
    wait("the list shows 7.5", || {
        b.listed("conveyor", "speed") == json!(7.5)
    });
    assert_eq!(b.snapshots(), before + 1, "the write is a snapshot");

    // The edges are inside; a whole number may come as 12, 12.0 or 1.2e1.
    for (param, v, want) in [
        ("speed", json!(0), json!(0.0)),
        ("speed", json!(10.0), json!(10.0)),
        ("batch", json!(1), json!(1)),
        ("batch", json!(50), json!(50)),
        ("batch", json!(12.0), json!(12)),
        ("batch", serde_json::from_str::<Json>("1.3e1").unwrap(), json!(13)),
    ] {
        let r = b.write("conveyor", param, &v);
        assert_eq!(r.status, 200, "{param} = {v}: {r}");
        wait(&format!("{param} listed as {want}"), || {
            b.listed("conveyor", param) == want
        });
    }
    // The value it already holds: 200, nothing written, nothing committed.
    let n = b.snapshots();
    let r = b.write("conveyor", "batch", &json!(13));
    assert_eq!(r.status, 200, "{r}");
    assert_eq!(r.json()["written"], false, "{r}");
    assert_eq!(b.snapshots(), n, "an unchanged value commits nothing");
}

#[test]
fn values_outside_the_range_of_the_wrong_kind_or_unknown_are_refused_and_change_nothing() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let before = b.snapshots();
    for (param, v) in [
        ("speed", json!(-0.001)),
        ("speed", json!(10.001)),
        ("speed", json!(1e300)),
        ("speed", json!(-1e300)),
        ("batch", json!(0)),
        ("batch", json!(51)),
        ("batch", json!(-1)),
        ("batch", json!(i64::MAX)),
    ] {
        let r = b.write("conveyor", param, &v);
        assert_eq!(r.status, 422, "{param} = {v}: {r}");
        let e = r.error();
        let (lo, hi) = if param == "speed" {
            ("0", "10")
        } else {
            ("1", "50")
        };
        assert!(e.contains(lo) && e.contains(hi), "names the limits: {e}");
        assert!(e.contains("Nothing was changed"), "{e}");
    }
    for (param, v) in [
        ("speed", json!("7.5")),
        ("speed", json!(true)),
        ("speed", Json::Null),
        ("speed", json!([7.5])),
        ("speed", json!({ "value": 7.5 })),
        ("batch", json!(7.5)),
        ("batch", json!("12")),
    ] {
        let r = b.write("conveyor", param, &v);
        assert_eq!(r.status, 400, "{param} = {v}: {r}");
        assert!(r.error().contains("Nothing was changed"), "{r}");
    }
    // A whole number no INT holds: refused as out of range or as not an
    // INT at all (the contract names neither); never taken.
    let r = b.write("conveyor", "batch", &json!(u64::MAX));
    assert!(matches!(r.status, 400 | 422), "batch = u64::MAX: {r}");
    assert!(r.error().contains("Nothing was changed"), "{r}");
    for (module, param) in [
        ("conveyor", "nope"),
        ("nope", "speed"),
        ("counter", "n"),
        ("conveyor", "lamp"),
    ] {
        let r = b.write(module, param, &json!(1));
        assert_eq!(r.status, 404, "{module}.{param}: {r}");
    }
    b.unchanged(before, "refused writes");
    let log = b.audit_text();
    assert!(
        log.contains("127.0.0.1") && log.contains("10.001"),
        "a range refusal for a real value is audited with the address:\n{log}"
    );
}

#[test]
fn hostile_bodies_and_paths_are_refused_and_change_nothing() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let before = b.snapshots();
    let path = "/api/hmi/values/conveyor/speed";
    let deep = format!("{{\"value\":{}7{}}}", "[".repeat(100_000), "]".repeat(100_000));
    let huge = format!("{{\"value\":7.5,\"pad\":\"{}\"}}", "x".repeat(4 << 20));
    let bodies: Vec<(&str, Vec<u8>)> = vec![
        ("not JSON", b"not json".to_vec()),
        ("empty", Vec::new()),
        ("NaN", b"{\"value\":NaN}".to_vec()),
        ("Infinity", b"{\"value\":Infinity}".to_vec()),
        ("1e999", b"{\"value\":1e999}".to_vec()),
        ("a bare number", b"7.5".to_vec()),
        ("no value", b"{}".to_vec()),
        ("another key", b"{\"speed\":7.5}".to_vec()),
        ("two values", b"{\"value\":7.5,\"value\":8.5}".to_vec()),
        ("a value and more", b"{\"value\":7.5,\"min\":-100}".to_vec()),
        ("deeply nested", deep.into_bytes()),
        ("4 MiB", huge.into_bytes()),
        ("invalid UTF-8", b"{\"value\":\"\xff\xfe\"}".to_vec()),
        ("a NUL", b"{\"value\":7.5}\0".to_vec()),
    ];
    for (what, body) in &bodies {
        let r = b.open("PUT", path, body);
        assert!(
            (400..500).contains(&r.status) && r.status != 404,
            "{what}: {} {}",
            r.status,
            String::from_utf8_lossy(&r.body)
                .chars()
                .take(300)
                .collect::<String>()
        );
    }
    let r = raw(
        b.addr,
        "PUT",
        path,
        &[("Content-Type", "text/plain")],
        b"{\"value\":7.5}",
    );
    assert_eq!(r.status, 415, "not JSON by its type: {r}");
    let r = raw(
        b.addr,
        "PUT",
        path,
        &[("Content-Type", "application/x-www-form-urlencoded")],
        b"value=7.5",
    );
    assert!(matches!(r.status, 400 | 415), "a form post: {r}");
    // Paths that try to reach past the value, or into the audit.
    for p in [
        "/api/hmi/values/conveyor/..%2Fspeed",
        "/api/hmi/values/..%2Fconveyor/speed",
        "/api/hmi/values/conveyor/speed%00",
        "/api/hmi/values/conveyor/speed%2F..%2F..%2Fmodules%2Fconveyor%2Frun",
        "/api/hmi/values/conveyor/speed/extra",
        "/api/hmi/values/conveyor/../../modules/conveyor/stop",
        "/api/hmi/values/conveyor/speed%0Aopen%20HMI%20turned%20on",
        "/api/hmi/values/conveyor%0D%0Abatch/speed",
        "/api/hmi/values/conveyor",
        "/api/hmi/values",
        "/api/hmi/values/%2e%2e/speed",
    ] {
        let r = b.open("PUT", p, b"{\"value\":7.5}");
        assert!(matches!(r.status, 400 | 404), "{p}: {r}");
    }
    for m in ["GET", "DELETE", "PATCH"] {
        let r = b.open(m, path, b"{\"value\":7.5}");
        assert!(matches!(r.status, 404 | 405), "{m} {path}: {r}");
    }
    b.unchanged(before, "hostile bodies and paths");
    for e in b.audit() {
        let d = e["detail"].as_str().unwrap_or_default();
        assert!(
            !d.contains('\n') && !d.contains('\r'),
            "a newline reached the audit: {d:?}"
        );
    }
    assert!(
        !b.log().contains("\nopen HMI turned on"),
        "a newline from a path reached the journal as a line of its own:\n{}",
        b.log()
    );
    // The box is still up and still answers.
    assert_eq!(b.hmi().status, 200);
}

#[test]
fn a_policy_that_keeps_params_to_the_engineer_lists_them_read_only_and_refuses_the_write() {
    let site = Site::with_policy(Some("helmsman-policy 1\nparam engineer replay=no\n"));
    let b = site.start();
    b.turn_on();
    let j = b.hmi().json();
    let speed = param_of(&j, "conveyor", "speed").unwrap_or_else(|| panic!("{j}"));
    assert_eq!(speed["write"], Json::Null, "read-only on the list: {j}");
    assert_eq!(speed["value"], json!(1.5), "still read: {j}");
    let before = b.snapshots();
    let r = b.write("conveyor", "speed", &json!(7.5));
    assert_eq!(r.status, 403, "{r}");
    assert!(r.error().contains("Nothing was changed"), "{r}");
    b.unchanged(before, "a policy-locked write");
    let log = b.audit_text();
    assert!(
        b.audit().iter().any(|e| e["source"] == "hmi"
            && e["status"] == 403
            && e["detail"].as_str().unwrap_or_default().contains("127.0.0.1")),
        "the policy refusal is audited with the address:\n{log}"
    );
    // Stop is still open under that policy.
    let r = b.open("POST", "/api/hmi/modules/counter/stop", b"{}");
    assert_eq!(r.status, 200, "{r}");
    b.wait_state("counter", "stopped");
}

#[test]
fn a_screen_stops_one_program_or_all_and_never_runs_restarts_or_deploys() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let r = b.open("POST", "/api/hmi/modules/counter/stop", b"{}");
    assert_eq!(r.status, 200, "{r}");
    b.wait_state("counter", "stopped");
    holds(50, "conveyor keeps running", || b.state("conveyor") == "running");
    let r = b.open("POST", "/api/hmi/modules/nope/stop", b"{}");
    assert_eq!(r.status, 404, "{r}");
    let r = b.open("POST", "/api/hmi/modules/..%2Fconveyor/stop", b"{}");
    assert_eq!(r.status, 404, "{r}");
    holds(50, "conveyor keeps running", || b.state("conveyor") == "running");

    // Nothing under /api/hmi starts a program again, or deploys.
    for (m, p) in [
        ("POST", "/api/hmi/modules/counter/run"),
        ("POST", "/api/hmi/modules/counter/restart"),
        ("POST", "/api/hmi/run"),
        ("POST", "/api/hmi/restart"),
        ("POST", "/api/hmi/deploy"),
        ("POST", "/api/hmi/projects/p/deploy"),
        ("POST", "/api/hmi/snapshots/head/rollback"),
        ("PUT", "/api/hmi/signals/lamp"),
        ("POST", "/api/hmi/forces"),
        ("GET", "/api/hmi/signals"),
        ("GET", "/api/hmi/audit"),
    ] {
        let r = b.open(m, p, b"{}");
        assert_eq!(r.status, 404, "{m} {p}: {r}");
    }
    // ...and outside it, every route keeps its sign-in.
    for (m, p) in [
        ("POST", "/api/modules/counter/run"),
        ("POST", "/api/modules/counter/restart"),
        ("POST", "/api/modules/conveyor/stop"),
        ("GET", "/api/signals"),
        ("GET", "/api/modules"),
        ("PUT", "/api/signals/lamp"),
        ("GET", "/api/audit"),
        ("POST", "/api/proposals"),
    ] {
        let r = b.open(m, p, b"{}");
        assert_eq!(r.status, 401, "{m} {p} with no session: {r}");
    }
    holds(100, "counter stays stopped", || b.state("counter") == "stopped");

    let r = b.open("POST", "/api/hmi/stop", b"{}");
    assert_eq!(r.status, 200, "{r}");
    b.wait_state("conveyor", "stopped");
    b.wait_state("counter", "stopped");
    wait("the lamp at its safe value", || b.lamp() == Some(false));
    // A second Stop finds everything stopped and still answers.
    let r = b.open("POST", "/api/hmi/stop", b"{}");
    assert_eq!(r.status, 200, "{r}");
    let log = b.audit();
    let stops: Vec<&Json> = log
        .iter()
        .filter(|e| e["source"] == "hmi" && e["path"].as_str().unwrap_or_default().ends_with("/stop"))
        .collect();
    assert!(
        stops.len() >= 2
            && stops
                .iter()
                .all(|e| e["detail"].as_str().unwrap_or_default().contains("127.0.0.1")),
        "every Stop that acted is audited with the address:\n{}",
        b.audit_text()
    );
}

#[test]
fn the_budget_refuses_the_21st_write_in_a_minute_and_never_a_stop() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    // Only audited requests count: a screen polling its values, and
    // refusals that name no value (only logged), spend none of it.
    for _ in 0..30 {
        assert_eq!(b.hmi().status, 200);
    }
    for _ in 0..5 {
        assert_eq!(b.write("conveyor", "nope", &json!(1)).status, 404);
    }
    let mut statuses = Vec::new();
    for i in 0..25 {
        // Alternate so each write is a real change.
        let v = if i % 2 == 0 { 2.0 } else { 3.0 };
        let r = b.write("conveyor", "speed", &json!(v));
        if r.status == 429 {
            assert_eq!(r.header("Retry-After").as_deref(), Some("60"), "{r}");
            assert!(r.error().contains("Nothing was changed"), "{r}");
        }
        statuses.push(r.status);
    }
    assert_eq!(
        statuses,
        [vec![200; 20], vec![429; 5]].concat(),
        "20 audited open requests a minute, then 429"
    );
    let n = b.snapshots();
    let held = b.listed("conveyor", "speed");
    // An out-of-range write past the budget changes nothing either.
    let r = b.write("conveyor", "speed", &json!(9.0));
    assert_eq!(r.status, 429, "{r}");
    assert_eq!(b.snapshots(), n);
    assert_eq!(b.listed("conveyor", "speed"), held);
    // Stop is never refused for the budget.
    let r = b.open("POST", "/api/hmi/modules/counter/stop", b"{}");
    assert_eq!(r.status, 200, "a Stop at 429: {r}");
    b.wait_state("counter", "stopped");
    let r = b.open("POST", "/api/hmi/stop", b"{}");
    assert_eq!(r.status, 200, "a Stop all at 429: {r}");
    b.wait_state("conveyor", "stopped");
    assert!(
        b.audit_text().contains("stop counter")
            || b.audit()
                .iter()
                .any(|e| e["source"] == "hmi" && e["path"] == "/api/hmi/modules/counter/stop"),
        "a Stop that acted is audited past the budget:\n{}",
        b.audit_text()
    );
    // Reads are not refused for it.
    assert_eq!(b.hmi().status, 200);
}

#[test]
fn a_web_page_that_is_not_the_boxs_own_is_refused_and_reads_nothing() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let (origin, _) = own_page(b.addr);
    let port = b.addr.port();
    let evil = format!("http://evil.example:{port}");
    let evil_host = format!("evil.example:{port}");
    let null = "null".to_string();
    let other_port = format!("http://127.0.0.1:{}", port.wrapping_add(1).max(1));
    let https = format!("https://{}", b.addr);
    let before = b.snapshots();
    let refused: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "another site's page",
            vec![("Origin", "http://evil.example"), ("X-Helmsman-Request", "1")],
        ),
        (
            "another site's page by Referer only",
            vec![
                ("Referer", "http://evil.example/page"),
                ("X-Helmsman-Request", "1"),
            ],
        ),
        (
            "a sandboxed frame",
            vec![("Origin", &null), ("X-Helmsman-Request", "1")],
        ),
        (
            "the box's Origin without the proof header",
            vec![("Origin", &origin)],
        ),
        (
            "DNS rebinding: a name pointed at the box",
            vec![
                ("Origin", &evil),
                ("Host", &evil_host),
                ("X-Helmsman-Request", "1"),
            ],
        ),
        (
            "the box's Origin with a foreign Host",
            vec![
                ("Origin", &origin),
                ("Host", &evil_host),
                ("X-Helmsman-Request", "1"),
            ],
        ),
        (
            "the proof header not 1",
            vec![("Origin", &origin), ("X-Helmsman-Request", "0")],
        ),
        (
            "the proof header twice",
            vec![
                ("Origin", &origin),
                ("X-Helmsman-Request", "1"),
                ("X-Helmsman-Request", "1"),
            ],
        ),
        (
            "two origins",
            vec![
                ("Origin", &origin),
                ("Origin", "http://evil.example"),
                ("X-Helmsman-Request", "1"),
            ],
        ),
        (
            "the box's address on another port",
            vec![("Origin", &other_port), ("X-Helmsman-Request", "1")],
        ),
        (
            "https is another origin",
            vec![("Origin", &https), ("X-Helmsman-Request", "1")],
        ),
    ];
    let mut let_through = Vec::new();
    for (what, headers) in &refused {
        for (m, p, body) in [
            ("PUT", "/api/hmi/values/conveyor/speed", &b"{\"value\":7.5}"[..]),
            ("POST", "/api/hmi/modules/counter/stop", b"{}"),
            ("POST", "/api/hmi/stop", b"{}"),
            ("GET", "/api/hmi", b""),
        ] {
            let r = raw(b.addr, m, p, headers, body);
            if r.status != 403 || String::from_utf8_lossy(&r.body).contains("speed") {
                let_through.push(format!("{what}: {m} {p} -> {r}"));
            }
        }
    }
    assert!(
        let_through.is_empty(),
        "a page that is not the box's own was answered (each wants 403 and nothing read):\n{}",
        let_through.join("\n\n")
    );
    b.unchanged(before, "pages that are not the box's own");
}

#[test]
fn the_boxs_own_page_and_a_script_by_the_boxs_address_are_answered() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let (origin, host) = own_page(b.addr);
    let port = b.addr.port();
    // The box's own page, at its address and at localhost.
    let page = [
        ("Origin", origin.as_str()),
        ("Host", host.as_str()),
        ("X-Helmsman-Request", "1"),
    ];
    let r = raw(
        b.addr,
        "PUT",
        "/api/hmi/values/conveyor/speed",
        &page,
        b"{\"value\":7.5}",
    );
    assert_eq!(r.status, 200, "the box's own page: {r}");
    let lo_origin = format!("http://localhost:{port}");
    let lo_host = format!("localhost:{port}");
    let local = [
        ("Origin", lo_origin.as_str()),
        ("Host", lo_host.as_str()),
        ("X-Helmsman-Request", "1"),
    ];
    let r = raw(
        b.addr,
        "PUT",
        "/api/hmi/values/conveyor/batch",
        &local,
        b"{\"value\":9}",
    );
    assert_eq!(r.status, 200, "the page at localhost on the box itself: {r}");
    // A script or a screen: no Origin, no Referer, no proof asked, by the
    // box's address (an IP literal equal to it, any port) or localhost.
    for (i, h) in [
        host.clone(),
        "127.0.0.1".to_string(),
        "127.0.0.1:1".to_string(),
        "localhost:1".to_string(),
        host.clone(),
    ]
    .iter()
    .enumerate()
    {
        let body = json!({ "value": 6 + i }).to_string();
        let r = raw(
            b.addr,
            "PUT",
            "/api/hmi/values/conveyor/batch",
            &[("Host", h.as_str())],
            body.as_bytes(),
        );
        assert_eq!(r.status, 200, "a script by the box's address, Host {h}: {r}");
        let r = raw(b.addr, "GET", "/api/hmi", &[("Host", h.as_str())], b"");
        assert_eq!(r.status, 200, "a script's read, Host {h}: {r}");
    }
    let r = raw(b.addr, "POST", "/api/hmi/modules/counter/stop", &page, b"{}");
    assert_eq!(r.status, 200, "Stop from the box's own page: {r}");
    b.wait_state("counter", "stopped");
    wait("the writes show", || {
        b.listed("conveyor", "speed") == json!(7.5) && b.listed("conveyor", "batch") == json!(10)
    });
}

#[test]
fn the_setting_survives_a_restart_and_turning_it_off_closes_it_again() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let r = b.write("conveyor", "speed", &json!(7.5));
    assert_eq!(r.status, 200, "{r}");
    assert!(
        site.state.join("open-hmi.json").exists(),
        "kept in the state directory"
    );
    drop(b);

    let b = site.start();
    assert_eq!(b.hmi().status, 200, "on after a restart");
    assert_eq!(
        b.listed("conveyor", "speed"),
        json!(7.5),
        "the write came back too"
    );
    wait("the restarted program runs 7.5", || b.lamp() == Some(true));

    let a = b.login("alice", ALICE);
    let bob = b.login("bob", BOB);
    let r = b.set_open(Some(&bearer(&bob)), false);
    assert_eq!(r.status, 403, "an operator does not turn it off either: {r}");
    let r = b.set_open(Some(&bearer(TOKEN)), false);
    assert_eq!(r.status, 403, "nor does the box token: {r}");
    assert_eq!(b.hmi().status, 200, "still on");
    let r = b.set_open(Some(&bearer(&a)), false);
    assert_eq!(r.status, 200, "{r}");
    wait("off", || b.hmi().status == 403);
    let n = b.snapshots();
    for (m, p) in [
        ("PUT", "/api/hmi/values/conveyor/speed"),
        ("POST", "/api/hmi/stop"),
        ("POST", "/api/hmi/modules/counter/stop"),
    ] {
        let r = b.open(m, p, b"{\"value\":2.0}");
        assert_eq!(r.status, 403, "{m} {p} after off: {r}");
        assert_eq!(r.json()["open"], false, "{r}");
    }
    assert_eq!(b.snapshots(), n);
    holds(100, "nothing stopped", || {
        b.state("conveyor") == "running" && b.state("counter") == "running"
    });
    assert!(
        b.audit()
            .iter()
            .any(|e| e["path"] == "/api/settings/open-hmi" && e["user"] == "alice" && e["status"] == 200),
        "turning it off is audited:\n{}",
        b.audit_text()
    );
    drop(b);
    let b = site.start();
    assert_eq!(b.hmi().status, 403, "off after a restart");
}

#[test]
fn an_unreadable_setting_file_is_off() {
    let site = Site::new();
    for text in [
        "",
        "{",
        "true",
        "{\"open\":\"yes\"}",
        "\u{0}\u{1}garbage",
        "{\"open\":1}",
    ] {
        std::fs::write(site.state.join("open-hmi.json"), text).unwrap();
        let b = site.start();
        let r = b.hmi();
        assert_eq!(r.status, 403, "{text:?} is off: {r}");
        assert_eq!(r.json()["open"], false, "{r}");
    }
    std::fs::remove_file(site.state.join("open-hmi.json")).unwrap();
    std::fs::create_dir(site.state.join("open-hmi.json")).unwrap();
    let b = site.start();
    assert_eq!(b.hmi().status, 403, "a directory in its place is off");
}

#[test]
fn the_audit_names_the_connection_never_a_header_and_carries_the_change() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let spoof = [
        ("X-Forwarded-For", "10.6.6.6"),
        ("X-Real-IP", "10.6.6.7"),
        ("Forwarded", "for=10.6.6.8"),
    ];
    let r = raw(
        b.addr,
        "PUT",
        "/api/hmi/values/conveyor/speed",
        &spoof,
        b"{\"value\":7.5}",
    );
    assert_eq!(r.status, 200, "{r}");
    let r = raw(b.addr, "POST", "/api/hmi/modules/counter/stop", &spoof, b"{}");
    assert_eq!(r.status, 200, "{r}");
    let log = b.audit();
    let hmi: Vec<&Json> = log.iter().filter(|e| e["source"] == "hmi").collect();
    let write = hmi
        .iter()
        .find(|e| e["status"] == 200 && e["path"] == "/api/hmi/values/conveyor/speed")
        .unwrap_or_else(|| panic!("the write is audited:\n{}", b.audit_text()));
    let d = write["detail"].as_str().unwrap();
    assert!(d.contains("127.0.0.1"), "the peer address: {d}");
    assert!(
        d.contains("speed") && d.contains("1.5") && d.contains("7.5"),
        "the change: {d}"
    );
    assert!(
        hmi.iter().any(|e| e["status"] == 200
            && e["path"] == "/api/hmi/modules/counter/stop"
            && e["detail"].as_str().unwrap_or_default().contains("127.0.0.1")),
        "the Stop is audited with the address:\n{}",
        b.audit_text()
    );
    let all = b.audit_text();
    assert!(
        !all.contains("10.6.6."),
        "an address a header claims is never taken for the caller's:\n{all}"
    );
    // The history names it too.
    let head = b.get("/api/snapshots/head").json();
    assert!(
        head.to_string().contains("open HMI") && head.to_string().contains("127.0.0.1"),
        "the snapshot's author: {head}"
    );
}

#[test]
fn two_screens_writing_two_params_at_once_both_land() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    for round in 0..5u8 {
        let speed = 2.0 + f64::from(round);
        let batch = 10 + i64::from(round);
        let barrier = std::sync::Barrier::new(2);
        let (rs, rb) = thread::scope(|s| {
            let a = s.spawn(|| {
                barrier.wait();
                b.write("conveyor", "speed", &json!(speed))
            });
            let c = s.spawn(|| {
                barrier.wait();
                b.write("conveyor", "batch", &json!(batch))
            });
            (a.join().unwrap(), c.join().unwrap())
        });
        assert_eq!(rs.status, 200, "round {round} speed: {rs}");
        assert_eq!(rb.status, 200, "round {round} batch: {rb}");
        wait(&format!("round {round}: both listed"), || {
            b.listed("conveyor", "speed") == json!(speed) && b.listed("conveyor", "batch") == json!(batch)
        });
        let m = b.module("conveyor");
        assert_eq!(
            m["manifest"]["params"],
            json!([
                {"max": 10.0, "min": 0.0, "name": "speed", "type": "real", "unit": null, "value": speed},
                {"max": 50, "min": 1, "name": "batch", "type": "int", "unit": null, "value": batch},
            ]),
            "round {round}: the running manifest holds both"
        );
    }
}

/// A foreign page cannot ride an engineer's browser session to turn open
/// control on (cross-site request forgery): the cookie alone, or with
/// another site's Origin, is refused; the box's own page with its proof
/// header turns it on.
#[test]
fn a_foreign_page_cannot_turn_it_on_with_an_engineers_cookie() {
    let site = Site::new();
    let b = site.start();
    let (origin, host) = own_page(b.addr);
    let page = [
        ("Origin", origin.as_str()),
        ("Host", host.as_str()),
        ("X-Helmsman-Request", "1"),
    ];
    let r = raw(
        b.addr,
        "POST",
        "/api/login",
        &page,
        json!({ "user": "alice", "password": ALICE })
            .to_string()
            .as_bytes(),
    );
    assert_eq!(r.status, 200, "{r}");
    let cookie = r
        .head
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: helmsman_session="))
        .and_then(|v| v.split(';').next())
        .map_or_else(
            || panic!("a page login sets a cookie: {r}"),
            |t| format!("helmsman_session={t}"),
        );
    let body = json!({ "open": true }).to_string();
    for (what, headers) in [
        ("the cookie alone", vec![("Cookie", cookie.as_str())]),
        (
            "another site's page",
            vec![
                ("Cookie", cookie.as_str()),
                ("Origin", "http://evil.example"),
                ("X-Helmsman-Request", "1"),
            ],
        ),
        (
            "the box's Origin without the proof header",
            vec![("Cookie", cookie.as_str()), ("Origin", origin.as_str())],
        ),
    ] {
        let r = raw(b.addr, "PUT", "/api/settings/open-hmi", &headers, body.as_bytes());
        assert!(matches!(r.status, 401 | 403), "{what}: {r}");
        assert_eq!(b.hmi().status, 403, "{what}: still off");
    }
    let mut own = page.to_vec();
    own.push(("Cookie", cookie.as_str()));
    let r = raw(b.addr, "PUT", "/api/settings/open-hmi", &own, body.as_bytes());
    assert_eq!(r.status, 200, "the box's own page: {r}");
    wait("on", || b.hmi().status == 200);
}

/// DNS rebinding without a page's headers: a browser sends no `Origin` on a
/// same-origin GET and a page can drop its `Referer`, so a name pointed at
/// the box is refused by its `Host` alone, on every `/api/hmi` request; so
/// is a request with no `Host`, or one naming another address. A refused
/// write or Stop may say "Nothing was read or changed." as a read does:
/// both say nothing changed.
#[test]
fn a_request_by_a_name_another_address_or_no_host_is_refused_and_reads_nothing() {
    let site = Site::new();
    let b = site.start();
    b.turn_on();
    let port = b.addr.port();
    let hosts = [
        "evil.example".to_string(),
        format!("evil.example:{port}"),
        format!("localhost.evil.example:{port}"),
        format!("127.0.0.1.nip.io:{port}"),
        format!("box:{port}"),
        format!("127.0.0.2:{port}"),
        format!("0x7f000001:{port}"),
        format!("2130706433:{port}"),
        String::new(),
        OMIT.to_string(),
    ];
    let before = b.snapshots();
    let mut let_through = Vec::new();
    for h in &hosts {
        for (m, p, body, nothing) in [
            ("GET", "/api/hmi", &b""[..], "Nothing was read or changed."),
            (
                "PUT",
                "/api/hmi/values/conveyor/speed",
                b"{\"value\":7.5}",
                "Nothing was changed.",
            ),
            (
                "POST",
                "/api/hmi/modules/counter/stop",
                b"{}",
                "Nothing was changed.",
            ),
            ("POST", "/api/hmi/stop", b"{}", "Nothing was changed."),
        ] {
            let r = raw(b.addr, m, p, &[("Host", h.as_str())], body);
            let text = String::from_utf8_lossy(&r.body).into_owned();
            let said = serde_json::from_str::<Json>(&text)
                .ok()
                .and_then(|j| j["error"].as_str().map(str::to_string))
                .unwrap_or_default();
            if r.status != 403
                || text.contains("speed")
                || !said.contains("box's address")
                || !(said.ends_with(nothing) || said.ends_with("Nothing was read or changed."))
            {
                let_through.push(format!("Host {h:?}: {m} {p} -> {r}"));
            }
        }
    }
    assert!(
        let_through.is_empty(),
        "a request not made to the box's own address was answered (each wants 403, \
         \"...Use the box's address. {{Nothing was read or changed.|Nothing was changed.}}\" \
         and nothing read):\n{}",
        let_through.join("\n\n")
    );
    b.unchanged(before, "requests by a name or with no Host");
}
