//! Configuring devices through the box API (`api/devconf.rs`) over real
//! sockets, real accounts and a simulated Moxa console
//! (`helmsman_devconf::moxa_e1200::sim`): every route's happy path, the
//! auth negatives, the interruption gate, the network option off by
//! default, the saved configuration as a project file, the console
//! password never leaving the box, and one operation per device at a time
//! with the rest of the API served meanwhile.
//!
//! Nothing here touches a real device: the console is the simulator on
//! `127.0.0.1`, reached because the test aims the box's console port at it.
#![allow(clippy::too_many_lines)] // each test walks one whole flow
#![allow(clippy::many_single_char_names)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use helmsman_devconf::moxa_e1200::Config as ConsoleConfig;
use helmsman_devconf::moxa_e1200::sim::{Options, Restart, Settings, Sim};
use helmsman_iec::{ImageSizes, compile};
use helmsman_plc::api::devconf::Setup;
use helmsman_plc::api::{
    Api, Approval, Catalog, Config, Devices, Extras, Limits, Live, MemAudit, MemProposals, ModuleInfo, More,
    Plant, Shared, swap,
};
use helmsman_plc::manifest::ModuleDir;
use helmsman_plc::policy::account::{Accounts, Logins};
use helmsman_plc::policy::pin::{Gate, Pins};
use helmsman_plc::policy::{FLOOR, Role};
use helmsman_plc::project::{Projects, Running};
use helmsman_plc::spec::Defaults;
use helmsman_plc::store::{ChangeSet, ModuleFiles};
use helmsman_plc::{Runtime, Window};
use serde_json::{Value as Json, json};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ALICE: &str = "alice-engineer-pw";
const BOB: &str = "bob-operator-pw";
/// A console password distinct enough to search every output for.
const SECRET: &str = "hunter-two-sec";
const NEW_SECRET: &str = "fresh-pw-77";

const E1213: &str = include_str!("../../../docs/devices/moxa-iologik-e1213.device");

const MANIFEST_USED: &str = "name reader\nauthor Test\nscan_ms 2\nreads moxa_di_00\ndrives lamp\n";
const SOURCE_USED: &str = "PROGRAM reader\nVAR_INPUT moxa_di_00 : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\n  lamp := moxa_di_00;\nEND_PROGRAM";
const MANIFEST_FREE: &str = "name reader\nauthor Test\nscan_ms 2\nreads start\ndrives lamp\n";
const SOURCE_FREE: &str = "PROGRAM reader\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\n  lamp := start;\nEND_PROGRAM";

/// A module reads a signal from the Moxa, or nothing depends on it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Used,
    Free,
}

fn map(u: Use, console_port: u16) -> String {
    let bound = match u {
        Use::Used => "in  moxa_di_00 bool moxa ch:DI-00\nin  start bool box di:0\n",
        Use::Free => "in  start bool box di:0\n",
    };
    format!(
        "device moxa device:moxa-e1200 127.0.0.1:{console_port}\n{bound}out lamp bool box do:0 safe=false\n"
    )
}

fn defaults() -> Defaults {
    Defaults {
        period: Duration::from_millis(2),
        i: Window::new(0, 0),
        q: Window::new(0, 0),
        m: 16,
    }
}

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "devconf-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every response body and log line, kept for the leak checks.
#[derive(Default)]
struct Seen {
    bodies: Mutex<Vec<String>>,
    log: Mutex<Vec<String>>,
}

struct Bench {
    api: Option<Api>,
    addr: SocketAddr,
    sim: Sim,
    state: PathBuf,
    clock: Arc<AtomicU64>,
    seen: Arc<Seen>,
}

impl Bench {
    fn new(u: Use) -> Self {
        Self::with(u, Options::default())
    }

    fn with(u: Use, opts: Options) -> Self {
        Self::with_wait(u, opts, Duration::from_secs(20))
    }

    /// `restart_up`: how long the box waits for a unit to come back.
    fn with_wait(u: Use, opts: Options, restart_up: Duration) -> Self {
        let sim = Sim::start_with(opts);
        let (manifest, source) = match u {
            Use::Used => (MANIFEST_USED, SOURCE_USED),
            Use::Free => (MANIFEST_FREE, SOURCE_FREE),
        };
        let io_map = map(u, 502);
        // The profiles the running map was loaded with: the E1213's (which
        // has `configure moxa-e1200`), one without the line, one with a name
        // no box has.
        let plain = E1213.replace("configure moxa-e1200\n", "");
        let drivers: BTreeMap<String, Vec<u8>> = BTreeMap::from([
            ("moxa-e1200.device".to_string(), E1213.as_bytes().to_vec()),
            ("plain.device".to_string(), plain.into_bytes()),
            (
                "bad.device".to_string(),
                E1213
                    .replace("configure moxa-e1200", "configure web-console")
                    .into_bytes(),
            ),
        ]);
        let d = defaults();
        let md = ModuleDir::from_text(Path::new("reader"), manifest, source.into(), &d).unwrap();
        let sizes = ImageSizes {
            i: md.spec.i.len,
            q: md.spec.q.len,
            m: md.spec.m,
        };
        let module = md.module(compile(source, sizes).unwrap()).unwrap();
        let layout = helmsman_plc::layout::Layout::build_with(Some(&io_map), None, &drivers).unwrap();
        let table = layout.table;
        let rt = Runtime::with_signals(32, 32, vec![module], &table).unwrap();
        let modules = vec![
            ModuleInfo::of(
                &rt,
                "reader",
                "reader".into(),
                source.into(),
                Some(md.manifest.clone()),
            )
            .unwrap(),
        ];
        let catalog = Catalog {
            signals: Catalog::signals(&table, layout.map.as_ref(), &modules),
            modules,
        };
        let state = tmp("state");
        let mut a = Accounts::default();
        a.add("alice", Role::Engineer, ALICE, 1, [1; 16]).unwrap();
        a.add("bob", Role::Operator, BOB, 1, [2; 16]).unwrap();
        a.save(&state).unwrap();
        let (handle, _swapper) = swap::channel(Duration::from_secs(5));
        let t0 = Instant::now();
        let clock = Arc::new(AtomicU64::new(0));
        let c = Arc::clone(&clock);
        let now: helmsman_plc::policy::pin::Clock =
            Arc::new(move || t0 + Duration::from_secs(c.load(Ordering::SeqCst)));
        let policy = FLOOR;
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
                record: None,
            },
            swap: handle,
        };
        let seen = Arc::new(Seen::default());
        let log_seen = Arc::clone(&seen);
        let cfg = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: TOKEN.into(),
            limits: Limits::default(),
            stream_every: Duration::from_millis(20),
            memory: 16,
            log: Arc::new(move |l: &str| {
                log_seen
                    .log
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(l.into());
            }),
        };
        let running = ChangeSet {
            modules: BTreeMap::from([("reader".to_string(), ModuleFiles::st(manifest, source))]),
            io_map: Some(io_map),
            calendar: None,
        };
        let running_map_with_others = running.io_map.clone().unwrap()
            + "device plain device:plain 127.0.0.1:502\ndevice bad device:bad 127.0.0.1:502\n";
        let running = ChangeSet {
            io_map: Some(running_map_with_others),
            ..running
        };
        let shared = Shared {
            catalog,
            live: Arc::new(Live::default()),
            devices: Arc::new(Devices::new(["box", "moxa", "plain", "bad"].map(String::from))),
            audit: Box::new(MemAudit::new(100_000)),
            proposals: Box::new(MemProposals::new(1000)),
            running: Some(running),
            snapshots: None,
            approval: Some(approval),
            chat: None,
        };
        let more = More {
            projects: Some(Projects::in_state_dir(&state).unwrap()),
            running_drivers: drivers,
            devconf: Some(Setup {
                dir: state.join("devconf"),
                http_port: sim_http_port(&sim),
                console: ConsoleConfig {
                    gap: Duration::ZERO,
                    retry_wait: Duration::ZERO,
                    poll: Duration::from_millis(5),
                    request: Duration::from_secs(5),
                    restart_down: Duration::from_secs(5),
                    restart_up,
                    modbus_port: sim.modbus_port(),
                    ..ConsoleConfig::default()
                },
            }),
            ..More::default()
        };
        let api = Api::start_box(cfg, shared, Extras::default(), None, more).unwrap();
        let addr = api.addr();
        Self {
            api: Some(api),
            addr,
            sim,
            state,
            clock,
            seen,
        }
    }

    fn call(&self, method: &str, path: &str, bearer: Option<&str>, body: &Json) -> Resp {
        let r = send(
            self.addr,
            method,
            path,
            bearer,
            "application/json",
            body.to_string().as_bytes(),
        );
        self.seen
            .bodies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(String::from_utf8_lossy(&r.body).into_owned());
        r
    }

    fn login(&self, user: &str, password: &str) -> String {
        let r = self.call(
            "POST",
            "/api/login",
            None,
            &json!({ "user": user, "password": password }),
        );
        assert_eq!(r.status, 200, "{r:?}");
        r.json()["token"].as_str().unwrap().to_string()
    }

    fn alice(&self) -> String {
        self.login("alice", ALICE)
    }

    fn read(&self, path: &str) -> Resp {
        self.call("GET", path, Some(TOKEN), &Json::Null)
    }

    fn cfg(&self, s: &str) -> Resp {
        self.read_as(s, "/api/devices/moxa/config")
    }

    fn read_as(&self, s: &str, path: &str) -> Resp {
        self.call("GET", path, Some(s), &Json::Null)
    }

    fn post(&self, s: &str, route: &str, body: &Json) -> Resp {
        self.call(
            "POST",
            &format!("/api/devices/moxa/config/{route}"),
            Some(s),
            body,
        )
    }

    /// Records project `name` as the running one.
    fn run_project(&self, s: &str, name: &str) {
        let r = self.call("POST", "/api/projects", Some(s), &json!({ "name": name }));
        assert_eq!(r.status, 201, "{r:?}");
        Projects::in_state_dir(&self.state)
            .unwrap()
            .record(&Running {
                name: name.into(),
                snapshot: "0".repeat(64),
            })
            .unwrap();
    }

    /// Everything the box said or logged, to look for what must not be there.
    fn everything(&self) -> String {
        let audit = self.read("/api/audit?limit=1000");
        let mut all = String::from_utf8_lossy(&audit.body).into_owned();
        for b in self
            .seen
            .bodies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            all.push_str(b);
        }
        for l in self
            .seen
            .log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            all.push_str(l);
        }
        all
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.api.take();
    }
}

/// The simulator's HTTP port: its address is `127.0.0.1:port`.
fn sim_http_port(sim: &Sim) -> u16 {
    sim.addr().rsplit(':').next().unwrap().parse().unwrap()
}

struct Resp {
    status: u16,
    body: Vec<u8>,
}

impl std::fmt::Debug for Resp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text: String = String::from_utf8_lossy(&self.body).chars().take(300).collect();
        write!(f, "{} {text}", self.status)
    }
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

    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or_default().to_string()
    }
}

fn send(addr: SocketAddr, method: &str, path: &str, bearer: Option<&str>, ctype: &str, body: &[u8]) -> Resp {
    let auth = bearer.map_or_else(String::new, |t| format!("Authorization: Bearer {t}\r\n"));
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: box\r\n{auth}Content-Type: {ctype}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(head.as_bytes()).unwrap();
    let _ = s.write_all(body);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(out.len());
    let head = String::from_utf8_lossy(&out[..split]).into_owned();
    Resp {
        status: head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0),
        body: out.get(split + 4..).unwrap_or_default().to_vec(),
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

// ---- reads ------------------------------------------------------------------

#[test]
fn a_read_gives_facts_the_export_and_no_password() {
    let b = Bench::new(Use::Free);
    let r = b.cfg(TOKEN);
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    assert_eq!(j["device"], "moxa");
    assert_eq!(j["configurator"], "moxa-e1200");
    assert_eq!(j["endpoint"], format!("127.0.0.1:{}", sim_http_port(&b.sim)));
    assert_eq!(j["password_stored"], false);
    assert_eq!(j["export"].as_str().unwrap(), Settings::default().export());
    assert!(j["snapshot"].is_null() && j["drift"].is_null());
    let f = &j["facts"];
    assert_eq!(f["firmware"], "V3.1", "{f}");
    assert_eq!(f["watchdog"]["enabled"], false);
    assert_eq!(f["watchdog"]["label"], "Disabled");
    assert_eq!(f["eip_enabled"], true);
    assert_eq!(f["rest_enabled"], true);
    let outs = f["outputs"].as_array().unwrap();
    assert_eq!(outs.len(), 8);
    assert_eq!(outs[0]["channel"], "DO-00");
    assert_eq!(outs[0]["safe"]["label"], "Off");
    // A read changes nothing on the unit.
    assert_eq!(b.sim.count("/set.htm"), 0);
    assert_eq!(b.sim.reboots(), 0);
}

#[test]
fn a_device_without_a_configurator_has_no_config_routes() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    for id in ["plain", "bad", "box", "nope"] {
        let g = b.read_as(&s, &format!("/api/devices/{id}/config"));
        assert_eq!(g.status, 404, "{id}: {g:?}");
        let p = b.call(
            "POST",
            &format!("/api/devices/{id}/config/restart"),
            Some(&s),
            &json!({}),
        );
        assert_eq!(p.status, 404, "{id}: {p:?}");
        let k = b.call(
            "PUT",
            &format!("/api/devices/{id}/config/password"),
            Some(&s),
            &json!({ "password": "x" }),
        );
        assert_eq!(k.status, 404, "{id}: {k:?}");
    }
    // The profile that names an unknown configurator does not read at all.
    let g = b.read_as(&s, "/api/devices/bad/config");
    assert_eq!(g.code(), "not_configurable");
    assert_eq!(b.sim.requests().len(), 0, "nothing reached a unit");
    assert!(!b.state.join("devconf").exists(), "nothing kept for them");
}

#[test]
fn a_map_naming_a_profile_with_an_unknown_configurator_is_a_listed_problem() {
    // The load-time check: the profile is held to Profile::parse when the
    // map loads, so a bad `configure` line is a problem naming the line.
    let dir = tmp("profiles");
    std::fs::write(
        dir.join("bad.device"),
        E1213.replace("configure moxa-e1200", "configure web-console"),
    )
    .unwrap();
    let sources = helmsman_plc::driver_dir::Sources {
        project: Some(("p".into(), dir)),
        boxed: None,
    };
    let found = sources.find_text(Some("device d device:bad 127.0.0.1:502\n"));
    let text = found.problems.join("\n");
    assert!(
        text.contains("bad.device:") && text.contains("configure web-console"),
        "{text}"
    );
}

// ---- auth -------------------------------------------------------------------

#[test]
fn every_route_checks_who_asks() {
    let b = Bench::new(Use::Free);
    let alice = b.alice();
    let bob = b.login("bob", BOB);
    let writes: Vec<(&str, &str, Json)> = vec![
        ("PUT", "password", json!({ "password": "x" })),
        ("DELETE", "password", json!({})),
        (
            "POST",
            "set",
            json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "x" } }),
        ),
        ("POST", "restart", json!({})),
        ("POST", "import", json!({ "text": Settings::default().export() })),
        ("POST", "password", json!({ "new": "y" })),
        ("POST", "snapshot", json!({})),
    ];
    for (m, route, body) in &writes {
        let path = format!("/api/devices/moxa/config/{route}");
        let none = b.call(m, &path, None, body);
        assert_eq!(none.status, 401, "{m} {route} without a credential: {none:?}");
        let token = b.call(m, &path, Some(TOKEN), body);
        assert_eq!(token.status, 403, "{m} {route} with the box token: {token:?}");
        let operator = b.call(m, &path, Some(&bob), body);
        assert_eq!(operator.status, 403, "{m} {route} as an operator: {operator:?}");
        let wrong = b.call(m, &path, Some("0".repeat(64).as_str()), body);
        assert_eq!(wrong.status, 401, "{m} {route} with a wrong token: {wrong:?}");
    }
    // Reads: a session or the token, never nothing.
    assert_eq!(
        b.call("GET", "/api/devices/moxa/config", None, &Json::Null)
            .status,
        401
    );
    assert_eq!(b.cfg(&bob).status, 200);
    assert_eq!(b.cfg(TOKEN).status, 200);
    // Nothing above reached the unit's writes.
    assert_eq!(
        b.sim.count("/set.htm") + b.sim.count("/set_ok.htm") + b.sim.count("/06_5_1.htm"),
        0
    );
    assert_eq!(b.sim.reboots(), 0);
    assert!(!b.state.join("devconf").exists());
    // An engineer can.
    assert_eq!(b.post(&alice, "set", &writes[2].2).status, 200);
    // A session past its life (an account's is 12 h since 2026-11-29) is
    // 401 again, on a read and on a write.
    b.clock.fetch_add(12 * 3600 + 1, Ordering::SeqCst);
    assert_eq!(b.cfg(&alice).status, 401);
    assert_eq!(b.post(&alice, "restart", &json!({})).status, 401);
    assert_eq!(b.sim.reboots(), 0);
}

#[test]
fn a_cookie_session_needs_the_same_origin_proof_on_a_write() {
    let b = Bench::new(Use::Free);
    let r = send(
        b.addr,
        "POST",
        "/api/devices/moxa/config/restart",
        None,
        "application/json",
        b"{}",
    );
    assert_eq!(r.status, 401);
    // (The cookie path is the same code as projects'; its proof is tested in tests/accounts.rs.)
    assert_eq!(b.sim.reboots(), 0);
}

// ---- set, restart, import -----------------------------------------------------

#[test]
fn set_stages_a_change_and_restart_applies_it() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    let r = b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "bench" } }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    let j = r.json();
    assert_eq!(j["staged"], true);
    assert_eq!(
        j["diff"]["changed"],
        json!([{ "before": "MOD_LOC=", "after": "MOD_LOC=bench" }])
    );
    assert_eq!(b.sim.staged().mod_loc, "bench");
    assert_eq!(b.sim.running().mod_loc, "", "staged, not running");
    assert!(
        b.cfg(&s).json()["export"]
            .as_str()
            .unwrap()
            .contains("MOD_LOC=bench")
    );

    let r = b.post(&s, "restart", &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["restarted"], true);
    assert!(r.json()["took_ms"].is_u64());
    assert_eq!(b.sim.running().mod_loc, "bench");
    assert!(b.sim.is_up());
    assert_eq!(
        b.sim.count("/set_ok.htm"),
        1,
        "one restart request, never repeated"
    );
}

#[test]
fn set_refuses_what_the_unit_must_not_get() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    let bad = [
        json!({ "page": "04_1.htm", "changes": { "nope": "1" } }),
        json!({ "page": "04_1.htm", "changes": { "token": "1" } }),
        json!({ "page": "08.htm", "changes": { "a": "1" } }),
        json!({ "page": "../04_1.htm", "changes": { "a": "1" } }),
        json!({ "page": "07.htm", "changes": { "OldPwd": "1" } }),
    ];
    for body in &bad {
        let r = b.post(&s, "set", body);
        assert_eq!(r.status, 422, "{body}: {r:?}");
        assert_eq!(r.code(), "refused");
    }
    for body in [
        json!({}),
        json!({ "page": "04_1.htm" }),
        json!({ "page": "04_1.htm", "changes": {} }),
        json!({ "page": "04_1.htm", "changes": { "MOD_LOC": 5 } }),
        json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "x" }, "extra": true }),
    ] {
        let r = b.post(&s, "set", &body);
        assert_eq!(r.status, 400, "{body}: {r:?}");
    }
    let r = send(
        b.addr,
        "POST",
        "/api/devices/moxa/config/set",
        Some(&s),
        "text/plain",
        b"{}",
    );
    assert_eq!(r.status, 400);
    assert_eq!(b.sim.count("/set.htm"), 0);
    assert_eq!(
        b.sim.count("/08.htm") + b.sim.count("/09.htm"),
        0,
        "no action page was fetched"
    );
    assert_eq!(b.sim.staged(), Settings::default());
}

#[test]
fn a_restart_that_would_interrupt_a_module_needs_interrupts_true() {
    let b = Bench::new(Use::Used);
    let s = b.alice();
    let r = b.post(&s, "restart", &json!({}));
    assert_eq!(r.status, 409, "{r:?}");
    assert_eq!(r.code(), "interrupts");
    assert_eq!(r.json()["modules"], json!(["reader"]));
    assert!(r.json()["error"].as_str().unwrap().contains("reader"));
    assert_eq!(b.sim.reboots(), 0, "refused before the unit was touched");
    assert_eq!(b.sim.requests().len(), 0);
    for bad in [json!({ "interrupts": "yes" }), json!({ "interrupts": 1 })] {
        assert_eq!(b.post(&s, "restart", &bad).status, 400, "{bad}");
    }
    assert_eq!(b.sim.reboots(), 0);
    let ok = b.post(&s, "restart", &json!({ "interrupts": true }));
    assert_eq!(ok.status, 200, "{ok:?}");
    assert_eq!(b.sim.reboots(), 1);
}

#[test]
fn a_restart_nothing_depends_on_needs_no_interrupts() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    assert_eq!(b.post(&s, "restart", &json!({})).status, 200);
    assert_eq!(b.sim.reboots(), 1);
}

#[test]
fn import_restores_without_the_network_unless_asked() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    let other = Settings {
        mod_loc: "restored".into(),
        ip_address: "192.0.2.99".into(),
        ..Settings::default()
    };
    let text = other.export();

    let r = b.post(&s, "import", &json!({ "text": text }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["imported"], true);
    assert_eq!(
        b.sim.running().mod_loc,
        "restored",
        "an import reboots the unit: it runs"
    );
    assert_eq!(
        b.sim.running().ip_address,
        "192.0.2.60",
        "the unit's own address survived"
    );
    assert_eq!(b.sim.reboots(), 1);
    assert_eq!(r.json()["diff"]["changed"].as_array().unwrap().len(), 1);

    let r = b.post(&s, "import", &json!({ "text": text, "overwrite_network": false }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.sim.running().ip_address, "192.0.2.60");

    let r = b.post(&s, "import", &json!({ "text": text, "overwrite_network": true }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.sim.running().ip_address, "192.0.2.99");
    assert_eq!(b.sim.reboots(), 3);
}

#[test]
fn an_import_is_held_to_the_same_gate_and_the_same_shape() {
    let b = Bench::new(Use::Used);
    let s = b.alice();
    let text = Settings::default().export();
    let r = b.post(&s, "import", &json!({ "text": text }));
    assert_eq!((r.status, r.code().as_str()), (409, "interrupts"), "{r:?}");
    assert_eq!(b.sim.reboots(), 0);
    for bad in [
        json!({}),
        json!({ "from": "snapshot", "text": text }),
        json!({ "from": "somewhere" }),
        json!({ "text": text, "overwrite_network": "yes", "interrupts": true }),
        json!({ "text": 5 }),
        json!({ "text": text, "interrupts": true, "whatever": 1 }),
    ] {
        let r = b.post(&s, "import", &bad);
        assert_eq!(r.status, 400, "{bad}: {r:?}");
    }
    // Not an export: refused by the configurator before anything is sent.
    let r = b.post(&s, "import", &json!({ "text": "hello", "interrupts": true }));
    assert_eq!((r.status, r.code().as_str()), (422, "refused"), "{r:?}");
    assert_eq!(b.sim.reboots(), 0);
    assert_eq!(b.sim.count("/06_5_1.htm"), 0);
    // No snapshot to restore from.
    let r = b.post(&s, "import", &json!({ "from": "snapshot", "interrupts": true }));
    assert_eq!((r.status, r.code().as_str()), (404, "no_snapshot"), "{r:?}");
}

// ---- the saved configuration, a project file --------------------------------

#[test]
fn a_snapshot_is_a_project_file_and_a_restore_uses_it() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    // No project runs: nowhere to save it.
    let r = b.post(&s, "snapshot", &json!({}));
    assert_eq!((r.status, r.code().as_str()), (409, "no_project"), "{r:?}");
    b.run_project(&s, "line1");

    let r = b.post(&s, "snapshot", &json!({ "version": null }));
    assert_eq!(r.status, 200, "{r:?}");
    let v1 = r.json()["version"].as_str().unwrap().to_string();
    assert_eq!(r.json()["file"], "moxa.devconf");
    assert!(r.json()["revision"].is_u64());
    // It is a project file, read like any: the export as the unit gave it.
    let f = b.read("/api/projects/line1/files/moxa.devconf");
    assert_eq!(f.status, 200, "{f:?}");
    assert_eq!(f.json()["text"].as_str().unwrap(), Settings::default().export());
    assert_eq!(f.json()["version"], v1);
    let files = b.read("/api/projects/line1").json();
    assert!(
        files["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "moxa.devconf"),
        "{files}"
    );
    // It shows in the read, with no drift yet.
    let c = b.cfg(&s).json();
    assert_eq!(c["snapshot"]["file"], "moxa.devconf");
    assert_eq!(c["snapshot"]["version"], v1);
    assert_eq!(c["drift"], json!({ "changed": [], "added": [], "removed": [] }));

    // The unit changes: the drift names the line.
    b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "drifted" } }),
    );
    let c = b.cfg(&s).json();
    assert_eq!(
        c["drift"]["changed"],
        json!([{ "before": "MOD_LOC=", "after": "MOD_LOC=drifted" }])
    );

    // A stale version is refused; the right one saves again.
    let stale = b.post(&s, "snapshot", &json!({ "version": "0".repeat(64) }));
    assert_eq!((stale.status, stale.code().as_str()), (409, "stale"), "{stale:?}");
    let new_only = b.post(&s, "snapshot", &json!({ "version": null }));
    assert_eq!(new_only.status, 409, "the file exists: {new_only:?}");
    let ok = b.post(&s, "snapshot", &json!({ "version": v1 }));
    assert_eq!(ok.status, 200, "{ok:?}");
    assert_ne!(ok.json()["version"].as_str().unwrap(), v1);

    // Restore from the snapshot: save a state worth coming back to, move
    // away from it, and import the saved file.
    let saved = ok.json()["version"].as_str().unwrap().to_string();
    b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "kept" } }),
    );
    let kept = b.post(&s, "snapshot", &json!({ "version": saved }));
    assert_eq!(kept.status, 200, "{kept:?}");
    b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "later" } }),
    );
    let r = b.post(&s, "import", &json!({ "from": "snapshot" }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(
        b.sim.running().mod_loc,
        "kept",
        "the saved configuration is what runs"
    );
    assert_eq!(
        r.json()["diff"]["changed"],
        json!([{ "before": "MOD_LOC=later", "after": "MOD_LOC=kept" }])
    );
}

#[test]
fn a_project_accepts_a_devconf_file_by_hand_but_only_a_well_named_one() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    b.run_project(&s, "line1");
    let put = |name: &str| {
        b.call(
            "PUT",
            &format!("/api/projects/line1/files/{name}"),
            Some(&s),
            &json!({ "text": "[A]\r\nK=1\r\n<END>\r\n" }),
        )
    };
    assert_eq!(put("rio.devconf").status, 200);
    assert_eq!(
        put("Rio.devconf").status,
        400,
        "a device file is a lower-case slug"
    );
    assert_eq!(put("..devconf").status, 400);
}

// ---- the console password -----------------------------------------------------

#[test]
fn the_password_is_kept_write_only_and_used_to_log_in() {
    let b = Bench::with(
        Use::Free,
        Options {
            password: Some(SECRET.into()),
            ..Options::default()
        },
    );
    let s = b.alice();
    // The console asks for a password and none is kept.
    let r = b.cfg(&s);
    assert_eq!((r.status, r.code().as_str()), (409, "password_required"), "{r:?}");
    assert_eq!(b.sim.count("/home.htm"), 0, "nothing posted without one");

    // A wrong one is refused by the console, once per call.
    let r = b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": "wrong-pw" }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json(), json!({ "password_stored": true }));
    let r = b.cfg(&s);
    assert_eq!((r.status, r.code().as_str()), (409, "login_refused"), "{r:?}");
    assert_eq!(b.sim.count("/home.htm"), 1);

    // The right one reads.
    b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": SECRET }),
    );
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["password_stored"], true);
    assert!(!r.json().to_string().contains(SECRET));
    // Writes log in too.
    let r = b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "locked" } }),
    );
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.sim.staged().mod_loc, "locked");

    // Forgotten: back to password_required.
    let r = b.call(
        "DELETE",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({}),
    );
    assert_eq!(r.json(), json!({ "password_stored": false }));
    assert_eq!(b.cfg(&s).code(), "password_required");
    assert!(!b.state.join("devconf").join("moxa.password").exists());
}

#[test]
fn the_kept_password_is_private_bounded_and_never_returned() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    for bad in [
        json!({}),
        json!({ "password": "" }),
        json!({ "password": "a".repeat(25) }),
        json!({ "password": "caf\u{e9}" }),
        json!({ "password": "tab\there" }),
        json!({ "password": SECRET, "extra": 1 }),
        json!({ "password": 5 }),
    ] {
        let r = b.call("PUT", "/api/devices/moxa/config/password", Some(&s), &bad);
        assert_eq!(r.status, 400, "{bad}: {r:?}");
    }
    assert!(
        !b.state.join("devconf").exists(),
        "nothing kept for a refused password"
    );
    let r = b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": SECRET }),
    );
    assert_eq!(r.status, 200);
    {
        let dir = b.state.join("devconf");
        // Windows has no mode bits: the directory takes the ACL of its parent.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(dir.join("moxa.password"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let file = dir.join("moxa.password");
        assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), SECRET);
    }
    // No route gives it back.
    for path in [
        "/api/devices/moxa/config",
        "/api/devices",
        "/api/audit?limit=1000",
        "/api",
        "/api/policy",
    ] {
        let r = b.read(path);
        assert!(!String::from_utf8_lossy(&r.body).contains(SECRET), "{path}");
    }
    for m in ["GET", "POST", "DELETE"] {
        let r = b.call(
            m,
            "/api/devices/moxa/config/password",
            Some(&s),
            &json!({ "new": "zz" }),
        );
        assert!(!String::from_utf8_lossy(&r.body).contains(SECRET), "{m}");
    }
}

#[test]
fn changing_the_password_through_the_box_updates_the_kept_one() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    // A unit with no password: the old one is empty.
    let r = b.post(&s, "password", &json!({ "new": SECRET }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json(), json!({ "changed": true }));
    assert_eq!(b.sim.password().as_deref(), Some(SECRET));
    // The box keeps what it set, so it can still read.
    assert_eq!(
        std::fs::read_to_string(b.state.join("devconf/moxa.password"))
            .unwrap()
            .trim_end(),
        SECRET
    );
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["password_stored"], true);
    // And change it again: the old one is the kept one. (The real unit
    // refused this once a password was set; the simulator accepts it. See
    // docs/ARCHITECTURE.md "Device configuration".)
    let r = b.post(&s, "password", &json!({ "new": NEW_SECRET }));
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.sim.password().as_deref(), Some(NEW_SECRET));
    assert_eq!(b.cfg(&s).status, 200);
    // A bad new password never leaves the box.
    for bad in [
        json!({}),
        json!({ "new": "" }),
        json!({ "new": "a".repeat(17) }),
        json!({ "new": "caf\u{e9}" }),
    ] {
        assert_eq!(b.post(&s, "password", &bad).status, 400, "{bad}");
    }
    assert_eq!(b.sim.password().as_deref(), Some(NEW_SECRET));
}

#[test]
fn a_password_change_the_unit_refuses_leaves_the_kept_one_alone() {
    let b = Bench::with(
        Use::Free,
        Options {
            password: Some("moxa".into()),
            ..Options::default()
        },
    );
    let s = b.alice();
    // The kept password is wrong, so the change cannot even log in.
    b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": "not-moxa" }),
    );
    let r = b.post(&s, "password", &json!({ "new": NEW_SECRET }));
    assert_eq!((r.status, r.code().as_str()), (409, "login_refused"), "{r:?}");
    assert_eq!(b.sim.password().as_deref(), Some("moxa"));
    assert_eq!(
        std::fs::read_to_string(b.state.join("devconf/moxa.password"))
            .unwrap()
            .trim_end(),
        "not-moxa"
    );
}

#[test]
fn no_password_appears_in_any_response_or_log_line() {
    let b = Bench::with(
        Use::Used,
        Options {
            password: Some(SECRET.into()),
            ..Options::default()
        },
    );
    let s = b.alice();
    b.run_project(&s, "line1");
    b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": SECRET }),
    );
    // Every route, success and refusal.
    b.cfg(&s);
    b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "x" } }),
    );
    b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "nope": "x" } }),
    );
    b.post(&s, "snapshot", &json!({}));
    b.post(&s, "restart", &json!({}));
    b.post(&s, "restart", &json!({ "interrupts": true }));
    b.post(&s, "import", &json!({ "from": "snapshot", "interrupts": true }));
    b.post(&s, "password", &json!({ "new": NEW_SECRET }));
    b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": "wrong-one" }),
    );
    b.cfg(&s);
    b.call(
        "DELETE",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({}),
    );
    b.cfg(&s);
    b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": SECRET }),
    );
    // A refusal on a bad request that carries a password.
    b.call(
        "PUT",
        "/api/devices/moxa/config/password",
        Some(&s),
        &json!({ "password": SECRET, "x": 1 }),
    );
    b.call(
        "POST",
        "/api/devices/moxa/config/password",
        None,
        &json!({ "new": NEW_SECRET }),
    );
    let all = b.everything();
    for secret in [SECRET, NEW_SECRET, "wrong-one"] {
        assert!(
            !all.contains(secret),
            "{secret} appeared in a response, the audit log or a log line"
        );
    }
    // The saved configuration is the export, which has no password in it.
    let f = b.read("/api/projects/line1/files/moxa.devconf");
    assert!(!String::from_utf8_lossy(&f.body).contains(SECRET));
    // The audit log did record the calls (it is not simply empty).
    let audit = b.read("/api/audit?limit=1000");
    let text = String::from_utf8_lossy(&audit.body);
    assert!(text.contains("/api/devices/moxa/config/password"), "{text}");
}

// ---- one operation at a time; the rest of the box served meanwhile ----------

#[test]
fn a_long_restart_completes_through_the_server_while_the_box_is_served() {
    let b = Arc::new(Bench::new(Use::Free));
    let s = b.alice();
    b.run_project(&s, "line1");
    // About 1.5 s of downtime at the 5 ms poll: long enough to overlap the
    // calls below, short enough for a test.
    b.sim.set_restart(Restart {
        down1: 100,
        up1: 3,
        down2: 100,
    });
    let runner = {
        let (b, s) = (Arc::clone(&b), s.clone());
        thread::spawn(move || b.post(&s, "restart", &json!({})))
    };
    wait("the unit to be rebooting", || {
        b.sim.reboots() == 1 && !b.sim.is_up()
    });
    // Other API requests are served meanwhile, and quickly.
    for _ in 0..3 {
        let t = Instant::now();
        assert_eq!(b.read("/api/health").status, 200);
        assert_eq!(b.read("/api/signals").status, 200);
        assert_eq!(b.read("/api/modules").status, 200);
        assert!(t.elapsed() < Duration::from_secs(2));
    }
    // The device is listed as restarting, not as a fault.
    let devices = b.read("/api/devices").json();
    let moxa = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "moxa")
        .unwrap()
        .clone();
    assert_eq!(moxa["restarting"], true, "{moxa}");
    assert_eq!(moxa["state"], "down");
    assert_eq!(moxa["health"], "lost");
    assert_eq!(moxa["error"], "restarting for its configuration");
    // One operation per device at a time: a second gets 409, reads included.
    for r in [
        b.post(
            &s,
            "set",
            &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "x" } }),
        ),
        b.post(&s, "restart", &json!({})),
        b.post(&s, "snapshot", &json!({})),
        b.cfg(&s),
    ] {
        assert_eq!((r.status, r.code().as_str()), (409, "busy"), "{r:?}");
        assert_eq!(r.json()["busy"], "restart");
    }
    assert_eq!(b.sim.count("/set.htm"), 0);
    // The restart completes, with the unit back.
    let r = runner.join().unwrap();
    assert_eq!(r.status, 200, "{r:?}");
    assert!(b.sim.is_up());
    assert_eq!(b.sim.count("/set_ok.htm"), 1);
    // And the device is no longer held.
    let devices = b.read("/api/devices").json();
    let moxa = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "moxa")
        .unwrap()
        .clone();
    assert!(moxa.get("restarting").is_none(), "{moxa}");
    // Free again.
    assert_eq!(b.cfg(&s).status, 200);
}

#[test]
fn a_restart_that_fails_frees_the_device_and_its_link() {
    let b = Bench::with_wait(Use::Free, Options::default(), Duration::from_millis(300));
    let s = b.alice();
    // The unit never comes back within the (short) bound.
    b.sim.set_restart(Restart {
        down1: 1,
        up1: 1,
        down2: u32::MAX,
    });
    let r = b.post(&s, "restart", &json!({}));
    assert_eq!(r.status, 502, "{r:?}");
    assert_eq!(r.code(), "restart_timeout");
    let devices = b.read("/api/devices").json();
    let moxa = devices
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "moxa")
        .unwrap()
        .clone();
    assert!(moxa.get("restarting").is_none(), "{moxa}");
    // Not busy any more: the next call reaches the (still down) unit and fails by itself.
    let r = b.cfg(&s);
    assert_eq!(r.status, 502, "{r:?}");
    assert_ne!(r.code(), "busy");
}

#[test]
fn a_unit_that_does_not_answer_is_a_502_with_a_code() {
    let b = Bench::with_wait(Use::Free, Options::default(), Duration::from_millis(300));
    let s = b.alice();
    b.sim.set_restart(Restart {
        down1: u32::MAX,
        up1: 0,
        down2: 0,
    });
    // Take the unit down by restarting it, then ask.
    let _ = b.post(&s, "restart", &json!({}));
    let r = b.cfg(&s);
    assert_eq!(r.status, 502, "{r:?}");
    assert_eq!(r.code(), "unreachable");
}

// ---- the audit trail ------------------------------------------------------------

#[test]
fn every_write_is_audited_with_the_person_and_reads_are_not() {
    let b = Bench::new(Use::Free);
    let s = b.alice();
    let before = b.read("/api/audit?limit=1000").json();
    let n = before.as_array().map_or(0, Vec::len);
    b.cfg(&s);
    b.cfg(&s);
    let after = b.read("/api/audit?limit=1000").json();
    assert_eq!(after.as_array().map_or(0, Vec::len), n, "reads are not audited");
    b.post(
        &s,
        "set",
        &json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "audited" } }),
    );
    b.post(&s, "restart", &json!({ "bogus": 1 }));
    let log = b.read("/api/audit?limit=1000").json();
    let entries: Vec<&Json> = log
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            e["path"]
                .as_str()
                .is_some_and(|p| p.starts_with("/api/devices/moxa/config"))
        })
        .collect();
    assert_eq!(entries.len(), 2, "{log}");
    assert_eq!(entries[0]["method"], "POST");
    assert_eq!(entries[0]["status"], 200);
    assert_eq!(entries[1]["status"], 400, "a refusal is audited too");
    assert!(
        entries[0]["user"].is_string() || entries[0]["person"].is_string() || entries[0]["by"].is_string(),
        "{}",
        entries[0]
    );
}

#[test]
fn the_device_list_names_each_configurator_without_touching_a_unit() {
    let b = Bench::new(Use::Free);
    let before = b.sim.requests().len();
    let list = b.read("/api/devices").json();
    let by = |n: &str| list.as_array().unwrap().iter().find(|d| d["name"] == n).cloned();
    assert_eq!(by("moxa").unwrap()["configurator"], "moxa-e1200");
    for none in ["box", "plain", "bad"] {
        assert!(by(none).unwrap()["configurator"].is_null(), "{none}");
    }
    assert_eq!(
        b.sim.requests().len(),
        before,
        "the list made no request to the unit"
    );
    assert_eq!(b.sim.requests().len(), before);
}

// ---- a box that deploys: the running map changes through the API -------------
//
// The box as `helmsman-plc --projects` runs it (a scan thread serving the swap
// channel, device links, a snapshot store, projects), with its console port
// aimed at the simulator. A project is deployed through the API, so the
// device list, the links and the running map change the way they do on a box.
// Hosts are loopback names only: `127.0.0.1` is where the simulator listens,
// `127.0.0.2` and `localhost` are other names for this machine.

const PROG: &str = "PROGRAM counter\nVAR_INPUT go : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\n  lamp := go;\nEND_PROGRAM\n";
const PROG_MANIFEST: &str = "name counter\nauthor Test\nscan_ms 2\nreads go\ndrives lamp\n";

/// A map with one device, `moxa`, from profile `profile`, at `endpoint`
/// (`host` or `host:port`). `channel`: a module input reads one of its
/// channels (so the box keeps a link to it).
fn dev_map(profile: &str, endpoint: &str, channel: Option<u16>) -> String {
    let input = if channel.is_some() {
        "in go bool moxa ch:DI-00\n"
    } else {
        "in go bool box di:0\n"
    };
    let modbus = channel.unwrap_or(1);
    format!(
        "device moxa device:{profile} {endpoint} enip-io.port=1 modbus-tcp.port={modbus}\n{input}out lamp bool box do:0 safe=false\n"
    )
}

/// A Modbus device on loopback for a link to read, and the port it is on.
fn modbus_unit() -> (helmsman_io::sim::Sim, u16) {
    let unit = helmsman_io::sim::Sim::start(helmsman_io::sim::State::new(16)).unwrap();
    let port = unit.addr.port();
    (unit, port)
}

/// The same with no device.
const NO_DEVICE_MAP: &str = "in go bool box di:0\nout lamp bool box do:0 safe=false\n";

struct Dep {
    api: Option<Api>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    scan: Option<thread::JoinHandle<()>>,
    links: Arc<Mutex<helmsman_plc::link::LinkSet>>,
    state: PathBuf,
    sim: Arc<Sim>,
    seen: Arc<Seen>,
    projects: AtomicUsize,
}

impl Dep {
    /// A box running `map`, whose profiles are the E1213's under `profiles`
    /// (names without `.device`), on a new state directory.
    fn boot(map: &str, profiles: &[&str], opts: Options) -> Self {
        Self::boot_with(tmp("state"), Arc::new(Sim::start_with(opts)), map, profiles)
    }

    /// The same on `state` (a box restarted) with `sim` as the console.
    fn boot_with(state: PathBuf, sim: Arc<Sim>, map: &str, profiles: &[&str]) -> Self {
        let port = sim_http_port(&sim);
        Self::boot_on(state, sim, port, map, profiles)
    }

    /// The same with the console reached on `http_port` (a relay in front of
    /// `sim`, say). An empty `map` is a box that starts with no map.
    fn boot_on(state: PathBuf, sim: Arc<Sim>, http_port: u16, map: &str, profiles: &[&str]) -> Self {
        use helmsman_plc::api::swap::Scene;
        use helmsman_plc::driver_dir::{self, DriverDir, Sources};
        use helmsman_plc::link::LinkSet;
        use helmsman_plc::project::Projects as P;
        use helmsman_plc::record::{RecordConfig, Recorder};
        use helmsman_plc::store::{Meta, Store};
        std::fs::create_dir_all(state.join("drivers")).unwrap();
        for p in profiles {
            std::fs::write(state.join("drivers").join(format!("{p}.device")), E1213).unwrap();
        }
        let d = defaults();
        let cs = ChangeSet {
            modules: if map.is_empty() {
                BTreeMap::new()
            } else {
                BTreeMap::from([("counter".to_string(), ModuleFiles::st(PROG_MANIFEST, PROG))])
            },
            io_map: (!map.is_empty()).then(|| map.to_string()),
            calendar: None,
        };
        let store = tmp("store");
        Store::open(&store)
            .unwrap()
            .commit(
                &cs,
                &Meta {
                    author: "Test".into(),
                    prompt: String::new(),
                    approver: None,
                    time_ms: 1,
                },
            )
            .unwrap();
        let mut a = Accounts::default();
        a.add("alice", Role::Engineer, ALICE, 1, [1; 16]).unwrap();
        a.save(&state).unwrap();
        let projects = P::in_state_dir(&state).unwrap();
        let sources = Sources {
            project: projects
                .running()
                .and_then(|r| projects.folder(&r.name).map(|dir| (r.name, dir))),
            boxed: Some(DriverDir::in_state_dir(&state).root().to_path_buf()),
        };
        let found = sources.find_text(cs.io_map.as_deref());
        let layout = driver_dir::layout(cs.io_map.as_deref(), None, &found).unwrap();
        let modules = swap::compile_set(&cs, &d).unwrap();
        let mut rt = Runtime::with_signals(32, 32, modules, &layout.table).unwrap();
        let catalog = swap::catalog_of(&rt, &layout.table, &cs);
        let recorder = Recorder::new(&layout.table, RecordConfig::default(), None);
        let table = Arc::new(Mutex::new(layout.table.clone()));
        let devices = Arc::new(Devices::new(Vec::new()));
        let dv = Arc::clone(&devices);
        let mut set = LinkSet::new(
            Arc::clone(&table),
            Arc::new(helmsman_io::open),
            Arc::new(|| Box::new(helmsman_io::local::Channels::new())),
            Arc::new(move |r: &helmsman_plc::link::LinkReport| {
                dv.set_found(&r.name, r.error.clone(), r.address.clone(), r.line.clone());
            }),
        );
        if let Some(m) = layout.map.as_ref() {
            let plan = set.plan_with(m, &found.drivers).unwrap();
            let stopped = set.stop(&plan);
            let started = set.finish(plan, stopped);
            for n in &started.added {
                devices.add(n);
            }
        }
        let links = Arc::new(Mutex::new(set));
        let (handle, swapper) = swap::channel(Duration::from_secs(5));
        let handle = handle.with_links(Arc::clone(&links));
        let t0 = Instant::now();
        let now: helmsman_plc::policy::pin::Clock = Arc::new(move || t0);
        let approval = Approval {
            policy: FLOOR,
            gate: Gate::new(Pins::default(), FLOOR.lockout, Arc::clone(&now)).with_logins(Logins::new(
                state.clone(),
                1,
                FLOOR.lockout,
                now,
            )),
            plant: Plant {
                table: layout.table.clone(),
                i_len: 32,
                q_len: 32,
                defaults: d,
                record: Some(recorder.tap()),
            },
            swap: handle,
        };
        let live = Arc::new(Live::default());
        let seen = Arc::new(Seen::default());
        let log_seen = Arc::clone(&seen);
        let cfg = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: TOKEN.into(),
            limits: Limits {
                deadline: Duration::from_secs(20),
                ..Limits::default()
            },
            stream_every: Duration::from_millis(20),
            memory: 16,
            log: Arc::new(move |l: &str| {
                log_seen
                    .log
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(l.into());
            }),
        };
        let shared = Shared {
            catalog,
            live: Arc::clone(&live),
            devices,
            audit: Box::new(MemAudit::new(100_000)),
            proposals: Box::new(MemProposals::new(10_000)),
            running: Some(cs),
            snapshots: Some(Mutex::new(Store::open(&store).unwrap())),
            approval: Some(approval),
            chat: None,
        };
        let more = More {
            projects: Some(projects),
            drivers: Some(DriverDir::in_state_dir(&state)),
            running_drivers: found.drivers,
            devconf: Some(Setup {
                dir: state.join("devconf"),
                http_port,
                console: ConsoleConfig {
                    gap: Duration::ZERO,
                    retry_wait: Duration::ZERO,
                    poll: Duration::from_millis(5),
                    connect: Duration::from_secs(1),
                    request: Duration::from_secs(5),
                    restart_down: Duration::from_secs(5),
                    restart_up: Duration::from_secs(20),
                    modbus_port: sim.modbus_port(),
                    ..ConsoleConfig::default()
                },
            }),
            ..More::default()
        };
        let api = Api::start_box(cfg, shared, Extras::default(), None, more).unwrap();
        let addr = api.addr();
        let stop = Arc::new(AtomicBool::new(false));
        let scan = {
            let stop = Arc::clone(&stop);
            let mut publisher = helmsman_plc::api::Publisher::new(live, Duration::from_millis(5));
            let mut scene = Scene {
                calendar: layout.calendar,
                recorder: Some(recorder),
                wall: None,
            };
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    {
                        let mut t = table.lock().unwrap_or_else(PoisonError::into_inner);
                        swapper.serve_scene(&mut rt, &mut t, Some(&mut scene));
                        let now = t0.elapsed();
                        if let Some(r) = &mut scene.recorder {
                            r.observe(now, &t);
                        }
                        rt.tick_with(now, &[], &mut t);
                        publisher.publish(now, &rt, &t);
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            })
        };
        Self {
            api: Some(api),
            addr,
            stop,
            scan: Some(scan),
            links,
            state,
            sim,
            seen,
            projects: AtomicUsize::new(0),
        }
    }

    fn call(&self, method: &str, path: &str, bearer: Option<&str>, body: &Json) -> Resp {
        let r = send(
            self.addr,
            method,
            path,
            bearer,
            "application/json",
            body.to_string().as_bytes(),
        );
        self.seen
            .bodies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(String::from_utf8_lossy(&r.body).into_owned());
        r
    }

    fn alice(&self) -> String {
        let r = self.call(
            "POST",
            "/api/login",
            None,
            &json!({ "user": "alice", "password": ALICE }),
        );
        assert_eq!(r.status, 200, "{r:?}");
        r.json()["token"].as_str().unwrap().to_string()
    }

    /// Deploys a new project holding `map` and `profiles` (file name, text)
    /// as engineer session `s`, through the API.
    fn deploy(&self, s: &str, map: &str, profiles: &[(&str, &str)]) -> Resp {
        let name = format!("p{}", self.projects.fetch_add(1, Ordering::Relaxed));
        let r = self.call("POST", "/api/projects", Some(s), &json!({ "name": name }));
        assert_eq!(r.status, 201, "{r:?}");
        self.deploy_into(s, &name, map, profiles)
    }

    /// Writes `map` and `profiles` into the existing project `name` and
    /// deploys it again.
    fn deploy_into(&self, s: &str, name: &str, map: &str, profiles: &[(&str, &str)]) -> Resp {
        let mut files = vec![("main.st", PROG), ("io.map", map)];
        files.extend_from_slice(profiles);
        for (f, text) in files {
            let r = self.call(
                "PUT",
                &format!("/api/projects/{name}/files/{f}"),
                Some(s),
                &json!({ "text": text }),
            );
            assert_eq!(r.status, 200, "{f}: {r:?}");
        }
        let r = self.call(
            "POST",
            &format!("/api/projects/{name}/replay"),
            Some(s),
            &json!({}),
        );
        assert_eq!(r.status, 201, "{r:?}");
        let n = r.json()["replay"].as_u64().unwrap();
        self.call(
            "POST",
            &format!("/api/projects/{name}/deploy"),
            Some(s),
            &json!({ "replay": n }),
        )
    }

    fn deploy_ok(&self, s: &str, map: &str, profiles: &[(&str, &str)]) {
        let r = self.deploy(s, map, profiles);
        assert_eq!(r.status, 200, "{r:?}");
    }

    fn cfg(&self, s: &str) -> Resp {
        self.call("GET", "/api/devices/moxa/config", Some(s), &Json::Null)
    }

    fn put_password(&self, s: &str, pw: &str) -> Resp {
        self.put_password_of("moxa", s, pw)
    }

    fn put_password_of(&self, id: &str, s: &str, pw: &str) -> Resp {
        self.call(
            "PUT",
            &format!("/api/devices/{id}/config/password"),
            Some(s),
            &json!({ "password": pw }),
        )
    }

    fn cfg_of(&self, id: &str, s: &str) -> Resp {
        self.call("GET", &format!("/api/devices/{id}/config"), Some(s), &Json::Null)
    }

    fn post(&self, s: &str, route: &str, body: &Json) -> Resp {
        self.call(
            "POST",
            &format!("/api/devices/moxa/config/{route}"),
            Some(s),
            body,
        )
    }

    /// How many requests the console has answered so far.
    fn mark(&self) -> usize {
        self.sim.requests().len()
    }

    /// Everything the box said or logged, and the audit log.
    fn everything(&self) -> String {
        let audit = self.call("GET", "/api/audit?limit=1000", Some(TOKEN), &Json::Null);
        let mut all = String::from_utf8_lossy(&audit.body).into_owned();
        for b in self
            .seen
            .bodies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            all.push_str(b);
        }
        for l in self
            .seen
            .log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
        {
            all.push_str(l);
        }
        all
    }

    /// The address the box has for device `moxa`, if its list shows one.
    fn address(&self) -> Option<String> {
        let list = self.call("GET", "/api/devices", Some(TOKEN), &Json::Null).json();
        list.as_array()?
            .iter()
            .find(|d| d["name"] == "moxa")
            .and_then(|d| d["address"].as_str().map(String::from))
    }
}

impl Drop for Dep {
    fn drop(&mut self) {
        self.api.take();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.scan.take() {
            let _ = t.join();
        }
        self.links
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown();
    }
}

/// The reply for a console the saved password was not entered for: 409
/// `password_required`, in words that say what was not done and why, and
/// what to do (CLAUDE.md, "Errors a user meets").
fn assert_asks_again(r: &Resp, what: &str) {
    assert_eq!(
        (r.status, r.code().as_str()),
        (409, "password_required"),
        "{what}: {r:?}"
    );
    let text = r.json()["error"].as_str().unwrap_or_default().to_lowercase();
    assert!(text.contains("password"), "{what}: names the password: {text}");
    assert!(
        ["nothing", "not sent", "unchanged", "not changed"]
            .iter()
            .any(|w| text.contains(w)),
        "{what}: says nothing was sent or changed: {text}"
    );
    assert!(
        [
            "different",
            "changed",
            "another",
            "moved",
            "no longer",
            "new console"
        ]
        .iter()
        .any(|w| text.contains(w)),
        "{what}: says why the saved password is not used: {text}"
    );
    assert!(
        ["enter", "set the", "again", "save"]
            .iter()
            .any(|w| text.contains(w)),
        "{what}: says what to do: {text}"
    );
}

/// The reply for a saved password the box cannot tie to any console: 409
/// `password_required`, saying it cannot tell which console it was entered for,
/// that nothing was sent, and to enter it again.
fn assert_untied(r: &Resp, what: &str) {
    assert_eq!(
        (r.status, r.code().as_str()),
        (409, "password_required"),
        "{what}: {r:?}"
    );
    let text = r.json()["error"].as_str().unwrap_or_default().to_lowercase();
    assert!(text.contains("password"), "{what}: names the password: {text}");
    assert!(
        ["nothing", "not sent"].iter().any(|w| text.contains(w)),
        "{what}: says nothing was sent: {text}"
    );
    assert!(
        ["cannot tell", "which console"].iter().any(|w| text.contains(w)),
        "{what}: says it cannot tell which console: {text}"
    );
    assert!(
        ["enter", "again"].iter().any(|w| text.contains(w)),
        "{what}: says what to do: {text}"
    );
}

/// A box whose console wants `SECRET`, running device `moxa` at `endpoint`
/// with the password entered for it and used once.
fn bound_box(endpoint: &str) -> (Dep, String) {
    let b = Dep::boot(
        &dev_map("moxa-e1200", endpoint, None),
        &["moxa-e1200"],
        Options {
            password: Some(SECRET.into()),
            ..Options::default()
        },
    );
    let s = b.alice();
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert!(b.sim.count("/home.htm") >= 1, "the first read logged in");
    (b, s)
}

const PLAIN: &str = "plain.device";

fn plain_profile() -> String {
    E1213.replace("configure moxa-e1200\n", "")
}

// ---- settings reach only the unit the running map names ----------------------

#[test]
fn a_device_removed_and_deployed_again_elsewhere_is_reached_only_where_the_map_says() {
    // The unit is read through a link at 127.0.0.1 (so the box has learned
    // where it is), the device leaves the map, and the same id comes back at
    // 127.0.0.2 with no channel mapped.
    let (_unit, mp) = modbus_unit();
    let b = Dep::boot(
        &dev_map("moxa-e1200", "127.0.0.1", Some(mp)),
        &["moxa-e1200"],
        Options::default(),
    );
    let s = b.alice();
    wait("the link to the unit", || b.address().is_some());
    assert_eq!(b.cfg(&s).status, 200);
    b.deploy_ok(&s, NO_DEVICE_MAP, &[]);
    let at = b.mark();
    let r = b.cfg(&s);
    assert_eq!((r.status, r.code().as_str()), (404, "no_device"), "{r:?}");
    assert_eq!(
        b.mark(),
        at,
        "a device that is not in the running map is not contacted"
    );
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.2", None), &[]);
    let r = b.cfg(&s);
    assert_eq!(
        (r.status, r.code().as_str()),
        (502, "unreachable"),
        "the console is looked for at 127.0.0.2: {r:?}"
    );
    assert_eq!(b.mark(), at, "nothing reached the unit the map no longer names");
}

#[test]
fn a_device_moved_to_another_host_with_a_channel_is_reached_only_where_the_map_says() {
    // As above, with a channel mapped at the new host, whose link cannot come
    // up: the box has no address for it from a link.
    let (_unit, mp) = modbus_unit();
    let b = Dep::boot(
        &dev_map("moxa-e1200", "127.0.0.1", Some(mp)),
        &["moxa-e1200"],
        Options::default(),
    );
    let s = b.alice();
    wait("the link to the unit", || b.address().is_some());
    assert_eq!(b.cfg(&s).status, 200);
    let at = b.mark();
    b.deploy_ok(&s, NO_DEVICE_MAP, &[]);
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.2", Some(mp)), &[]);
    let r = b.cfg(&s);
    assert_eq!(
        (r.status, r.code().as_str()),
        (502, "unreachable"),
        "the console is looked for at 127.0.0.2: {r:?}"
    );
    assert_eq!(b.mark(), at, "nothing reached the unit the map no longer names");
}

#[test]
fn a_device_moved_without_leaving_the_map_is_reached_only_where_the_map_says() {
    // The same id, replaced in one deploy (never absent from a running map).
    let (_unit, mp) = modbus_unit();
    let b = Dep::boot(
        &dev_map("moxa-e1200", "127.0.0.1", Some(mp)),
        &["moxa-e1200"],
        Options::default(),
    );
    let s = b.alice();
    wait("the link to the unit", || b.address().is_some());
    assert_eq!(b.cfg(&s).status, 200);
    let at = b.mark();
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.2", None), &[]);
    let r = b.cfg(&s);
    assert_eq!(
        (r.status, r.code().as_str()),
        (502, "unreachable"),
        "the console is looked for at 127.0.0.2: {r:?}"
    );
    assert_eq!(b.mark(), at, "nothing reached the unit the map no longer names");
}

// ---- a saved password is used only for the console it was entered for ---------

#[test]
fn a_saved_password_is_not_used_after_the_device_changes_host() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
    // Entered again for this console, it is used.
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert!(b.mark() > at);
}

#[test]
fn a_saved_password_is_not_used_after_the_endpoint_changes() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1:503", None), &[]);
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    assert_eq!(b.cfg(&s).status, 200);
}

#[test]
fn a_saved_password_is_not_used_after_the_device_takes_another_profile() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(
        &s,
        &dev_map("moxa-e1200b", "127.0.0.1", None),
        &[("moxa-e1200b.device", E1213)],
    );
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    assert_eq!(b.cfg(&s).status, 200);
}

#[test]
fn after_a_console_changes_no_settings_route_sends_anything_to_it() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    let at = b.mark();
    let staged = b.sim.staged();
    for (route, body) in [
        (
            "set",
            json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "x" } }),
        ),
        ("restart", json!({})),
        ("restart", json!({ "interrupts": true })),
        ("import", json!({ "from": "snapshot", "interrupts": true })),
        (
            "import",
            json!({ "text": "[System Information]\r\nMODEL=x\r\n<END>\r\n" }),
        ),
        ("password", json!({ "new": NEW_SECRET })),
        ("snapshot", json!({})),
    ] {
        let r = b.post(&s, route, &body);
        assert_asks_again(&r, route);
    }
    assert_eq!(b.mark(), at, "nothing was sent to the console");
    assert_eq!(
        b.sim.password().as_deref(),
        Some(SECRET),
        "its password is as it was"
    );
    assert_eq!(b.sim.staged(), staged);
    assert_eq!(b.sim.reboots(), 0);
}

#[test]
fn a_device_that_leaves_the_map_and_returns_to_the_same_console_keeps_its_password() {
    // The password was entered for this console; the console is the same
    // after the device was removed, so the box asks for nothing new. While the
    // device is out of the map nothing reaches it.
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, NO_DEVICE_MAP, &[]);
    let at = b.mark();
    assert_eq!(b.cfg(&s).status, 404);
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert!(b.mark() > at);
    // And a deploy that changes nothing about the device keeps it too.
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    assert_eq!(b.cfg(&s).status, 200);
}

#[test]
fn a_device_that_returns_at_another_endpoint_gets_no_password_it_was_not_entered_for() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, NO_DEVICE_MAP, &[]);
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
}

#[test]
fn a_device_without_a_configurator_for_a_while_keeps_its_password_for_the_console_it_returns_to() {
    let (b, s) = bound_box("127.0.0.1");
    let plain = plain_profile();
    b.deploy_ok(&s, &dev_map("plain", "127.0.0.1", None), &[(PLAIN, &plain)]);
    let at = b.mark();
    assert_eq!(b.cfg(&s).status, 404, "no configurator, no settings routes");
    assert_eq!(b.mark(), at);
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    assert_eq!(b.cfg(&s).status, 200);
}

// ---- a password kept before the box knew which console it belonged to ---------

/// What the box wrote for `SECRET` before a password was tied to a console:
/// the file `<state>/devconf/ID.password`, the password and a newline (the
/// bytes a `PUT /api/devices/ID/config/password` leaves there).
const LEGACY_FILE: &[u8] = b"hunter-two-sec\n";

fn legacy_state(ids: &[&str]) -> PathBuf {
    let state = tmp("state");
    let dir = state.join("devconf");
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for id in ids {
        let f = dir.join(format!("{id}.password"));
        std::fs::write(&f, LEGACY_FILE).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    state
}

fn console_wanting_secret() -> Arc<Sim> {
    Arc::new(Sim::start_with(Options {
        password: Some(SECRET.into()),
        ..Options::default()
    }))
}

#[test]
fn an_unchanged_device_keeps_the_password_saved_before_the_upgrade() {
    assert_eq!(LEGACY_FILE, format!("{SECRET}\n").as_bytes());
    let state = legacy_state(&["moxa"]);
    let b = Dep::boot_with(
        state,
        console_wanting_secret(),
        &dev_map("moxa-e1200", "127.0.0.1", None),
        &["moxa-e1200"],
    );
    let s = b.alice();
    // No new prompt: the saved password is used.
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(r.json()["password_stored"], true);
    assert!(
        b.sim.count("/home.htm") >= 1,
        "it logged in with the saved password"
    );
    // After that use it belongs to this console.
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read after a move");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
}

#[test]
fn a_password_saved_before_the_upgrade_is_tied_to_the_console_the_box_started_with() {
    // The device moves before the saved password was ever used: it was
    // entered for the console the box started with, not for this one.
    let state = legacy_state(&["moxa"]);
    let b = Dep::boot_with(
        state,
        console_wanting_secret(),
        &dev_map("moxa-e1200", "127.0.0.1", None),
        &["moxa-e1200"],
    );
    let s = b.alice();
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
}

// ---- ids that differ only in case ---------------------------------------------

const TWO_CASES: &str = "device Rio device:moxa-e1200 127.0.0.1\ndevice rio device:moxa-e1200 127.0.0.1\nin go bool box di:0\nout lamp bool box do:0 safe=false\n";

#[test]
fn ids_that_differ_only_in_case_keep_separate_passwords() {
    let b = Dep::boot(
        TWO_CASES,
        &["moxa-e1200"],
        Options {
            password: Some(SECRET.into()),
            ..Options::default()
        },
    );
    let s = b.alice();
    // Both ids are in the running map and have their routes.
    for id in ["Rio", "rio"] {
        assert_eq!(
            b.call("GET", &format!("/api/devices/{id}/config"), Some(&s), &Json::Null)
                .code(),
            "password_required",
            "{id}"
        );
    }
    assert_eq!(b.put_password_of("Rio", &s, SECRET).status, 200);
    // Nothing saved for Rio is used for rio.
    let at = b.mark();
    assert_eq!(b.cfg_of("rio", &s).code(), "password_required");
    assert_eq!(b.mark(), at);
    assert_eq!(b.put_password_of("rio", &s, "wrong-pw").status, 200);
    // Each id has its own: Rio logs in, rio is refused by the console.
    assert_eq!(b.cfg_of("Rio", &s).status, 200);
    let r = b.cfg_of("rio", &s);
    assert_eq!((r.status, r.code().as_str()), (409, "login_refused"), "{r:?}");
    // The two passwords are in two files whose names differ even where
    // upper and lower case are one letter.
    let mut names: Vec<String> = std::fs::read_dir(b.state.join("devconf"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_lowercase())
        .collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(
        names.len(),
        n,
        "no two saved files share a name when case is ignored: {names:?}"
    );
    let holding = |pw: &str| {
        std::fs::read_dir(b.state.join("devconf"))
            .unwrap()
            .filter(|e| std::fs::read_to_string(e.as_ref().unwrap().path()).is_ok_and(|t| t.contains(pw)))
            .count()
    };
    assert_eq!(holding(SECRET), 1);
    assert_eq!(holding("wrong-pw"), 1);
}

#[test]
fn a_password_saved_before_the_upgrade_is_asked_for_again_when_a_case_sibling_is_in_the_map() {
    // Two ids in the map that are one name when case is ignored: the old
    // file cannot be said to belong to either, so neither gets it.
    let state = legacy_state(&["Rio"]);
    let b = Dep::boot_with(state, console_wanting_secret(), TWO_CASES, &["moxa-e1200"]);
    let s = b.alice();
    let at = b.mark();
    assert_untied(&b.cfg_of("Rio", &s), "Rio");
    // The other id has no password of its own: it is asked for one, in words
    // that say nothing was sent and what to enter.
    let r = b.cfg_of("rio", &s);
    assert_eq!((r.status, r.code().as_str()), (409, "password_required"), "{r:?}");
    let text = r.json()["error"].as_str().unwrap_or_default().to_lowercase();
    assert!(
        text.contains("nothing") && text.contains("enter") && text.contains("password"),
        "{text}"
    );
    assert_eq!(b.mark(), at, "nothing was sent for either id");
    // Entered again for one id, it serves that id and never the other.
    assert_eq!(b.put_password_of("Rio", &s, SECRET).status, 200);
    assert_eq!(b.cfg_of("Rio", &s).status, 200);
    let at = b.mark();
    assert_eq!(b.cfg_of("rio", &s).code(), "password_required");
    assert_eq!(b.mark(), at, "nothing was sent for the other id");
}

#[test]
fn a_password_saved_before_the_upgrade_for_a_capitalised_id_with_no_sibling_keeps_working() {
    let state = legacy_state(&["Rio"]);
    let map =
        "device Rio device:moxa-e1200 127.0.0.1\nin go bool box di:0\nout lamp bool box do:0 safe=false\n";
    let b = Dep::boot_with(state, console_wanting_secret(), map, &["moxa-e1200"]);
    let s = b.alice();
    let r = b.cfg_of("Rio", &s);
    assert_eq!(r.status, 200, "{r:?}");
    assert!(
        b.sim.count("/home.htm") >= 1,
        "it logged in with the saved password"
    );
}

// ---- untied old files, restarts and lost records ---------------------------------

#[test]
fn an_untied_old_file_is_still_asked_for_after_a_restart_when_its_device_joins_the_map() {
    let state = legacy_state(&["moxa", "other"]);
    let sim = console_wanting_secret();
    let b = Dep::boot_with(state.clone(), Arc::clone(&sim), ONE_DEVICE, &["moxa-e1200"]);
    assert!(
        state.join("devconf.tied").exists(),
        "the first map with devices was recorded"
    );
    drop(b);
    let b = Dep::boot_with(state, sim, TWO_DEVICES, &["moxa-e1200"]);
    let s = b.alice();
    let at = b.mark();
    assert_untied(&b.cfg_of("other", &s), "other");
    assert_eq!(b.mark(), at, "nothing was sent for it");
    assert_eq!(b.cfg(&s).status, 200, "the tied one keeps working");
}

#[test]
fn a_device_whose_host_changed_is_asked_again_even_if_the_first_map_record_is_gone() {
    let (b, _s) = bound_box("127.0.0.1");
    let (state, sim) = (b.state.clone(), Arc::clone(&b.sim));
    drop(b);
    let _ = std::fs::remove_file(state.join("devconf.tied"));
    let b = Dep::boot_with(
        state,
        sim,
        &dev_map("moxa-e1200", "localhost", None),
        &["moxa-e1200"],
    );
    let s = b.alice();
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
}

#[test]
fn password_files_with_no_console_records_are_asked_for_again_after_a_restart() {
    let state = legacy_state(&["moxa"]);
    let sim = console_wanting_secret();
    let b = Dep::boot_with(state.clone(), Arc::clone(&sim), ONE_DEVICE, &["moxa-e1200"]);
    assert!(state.join("devconf.tied").exists());
    drop(b);
    for e in std::fs::read_dir(state.join("devconf")).unwrap().flatten() {
        if e.file_name().to_string_lossy().ends_with(".console") {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
    let b = Dep::boot_with(state, sim, ONE_DEVICE, &["moxa-e1200"]);
    let s = b.alice();
    let at = b.mark();
    assert_untied(&b.cfg(&s), "read");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
}

#[test]
fn a_binding_that_cannot_be_written_leaves_the_device_asking_for_its_password() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    // Whatever is where the binding goes cannot be replaced by a file.
    let dir = b.state.join("devconf");
    for (n, _) in kept(&b).iter().filter(|(n, _)| n.ends_with(".console")) {
        std::fs::remove_file(dir.join(n)).unwrap();
        std::fs::create_dir(dir.join(n)).unwrap();
    }
    let r = b.put_password(&s, SECRET);
    assert!(r.status >= 400, "the failed write is an error: {r:?}");
    let at = b.mark();
    let r = b.cfg(&s);
    assert_eq!((r.status, r.code().as_str()), (409, "password_required"), "{r:?}");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
    assert_eq!(b.sim.password().as_deref(), Some(SECRET));
}

// ---- a deploy while a settings request is under way ----------------------------

#[test]
fn a_deploy_while_a_restart_is_under_way_leaves_the_next_request_to_the_map_it_landed() {
    let (b, s) = bound_box("127.0.0.1");
    let b = Arc::new(b);
    b.sim.set_restart(Restart {
        down1: 100,
        up1: 3,
        down2: 100,
    });
    let runner = {
        let (b, s) = (Arc::clone(&b), s.clone());
        thread::spawn(move || b.post(&s, "restart", &json!({})))
    };
    wait("the unit to be rebooting", || {
        b.sim.reboots() == 1 && !b.sim.is_up()
    });
    // The deploy lands while the unit is down: the device is now at another
    // host. The device has no link, so nothing holds the deploy back.
    let r = b.deploy(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    assert_eq!(r.status, 200, "{r:?}");
    // The request that was under way finishes: the unit came back.
    let first = runner.join().unwrap();
    assert_eq!(first.status, 200, "{first:?}");
    assert_eq!(first.json()["restarted"], true, "{first:?}");
    wait("the unit to be up", || b.sim.is_up());
    // A request made now is the new console's: it asks for its password and
    // sends nothing, and the console's password is as it was.
    let at = b.mark();
    assert_asks_again(&b.cfg(&s), "read after the deploy");
    assert_eq!(b.mark(), at, "nothing was sent to the console");
    assert_eq!(b.sim.password().as_deref(), Some(SECRET));
}

// ---- no password in what the box says or keeps -----------------------------------

#[test]
fn no_password_appears_in_a_reply_a_log_line_or_the_audit_log_when_a_console_changes() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    assert_asks_again(&b.cfg(&s), "read");
    assert_asks_again(&b.post(&s, "password", &json!({ "new": NEW_SECRET })), "change");
    assert_asks_again(&b.post(&s, "restart", &json!({})), "restart");
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    assert_eq!(b.cfg(&s).status, 200);
    assert_eq!(b.post(&s, "password", &json!({ "new": NEW_SECRET })).status, 200);
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.2", None), &[]);
    assert_asks_again(&b.cfg(&s), "read after another move");
    let all = b.everything();
    for secret in [SECRET, NEW_SECRET] {
        assert!(
            !all.contains(secret),
            "{secret} appeared in a reply, the audit log or a log line"
        );
    }
    // The password is in the one file made for it and in no other.
    let mut keepers = 0;
    for dir in [b.state.clone(), b.state.join("devconf")] {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let path = e.path();
            if path.is_file() {
                let text = std::fs::read(&path).unwrap();
                let text = String::from_utf8_lossy(&text);
                if text.contains(SECRET) || text.contains(NEW_SECRET) {
                    keepers += 1;
                    assert_eq!(path.file_name().unwrap(), "moxa.password", "{path:?}");
                }
            }
        }
    }
    assert_eq!(keepers, 1, "one file holds the password");
}

// ---- the address a link found, stamped with the device line ----------------------

#[test]
fn an_address_a_link_found_is_not_used_after_the_device_line_changes() {
    // The links report through the box's own path (the address with the
    // device line it was found for). The line changes: the endpoint, and
    // then the profile; the unit's old address serves neither.
    for (what, endpoint, profile, files) in [
        ("endpoint", "127.0.0.2", "moxa-e1200", vec![]),
        (
            "profile",
            "127.0.0.2",
            "moxa-e1200b",
            vec![("moxa-e1200b.device", E1213)],
        ),
    ] {
        let (_unit, mp) = modbus_unit();
        let b = Dep::boot(
            &dev_map("moxa-e1200", "127.0.0.1", Some(mp)),
            &["moxa-e1200"],
            Options::default(),
        );
        let s = b.alice();
        wait("the link to the unit", || b.address().is_some());
        assert_eq!(b.cfg(&s).status, 200);
        let at = b.mark();
        b.deploy_ok(&s, &dev_map(profile, endpoint, None), &files);
        let r = b.cfg(&s);
        assert_eq!(
            (r.status, r.code().as_str()),
            (502, "unreachable"),
            "{what}: {r:?}"
        );
        assert_eq!(b.mark(), at, "{what}: nothing reached the old address");
    }
}

#[test]
fn a_device_whose_link_found_it_is_still_reached_while_its_line_is_unchanged() {
    let (_unit, mp) = modbus_unit();
    let (b, s) = {
        let b = Dep::boot(
            &dev_map("moxa-e1200", "127.0.0.1", Some(mp)),
            &["moxa-e1200"],
            Options::default(),
        );
        let s = b.alice();
        (b, s)
    };
    wait("the link to the unit", || b.address().is_some());
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    // A deploy that leaves the device's line alone changes nothing for it.
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", Some(mp)), &[]);
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
}

// ---- a password saved before the upgrade, on a box with no running map --------

const TWO_DEVICES: &str = "device moxa device:moxa-e1200 127.0.0.1\ndevice other device:moxa-e1200 127.0.0.1\nin go bool box di:0\nout lamp bool box do:0 safe=false\n";
const ONE_DEVICE: &str =
    "device moxa device:moxa-e1200 127.0.0.1\nin go bool box di:0\nout lamp bool box do:0 safe=false\n";

#[test]
fn an_old_password_is_tied_when_the_first_map_runs_and_only_for_a_device_in_it() {
    let state = legacy_state(&["moxa", "other"]);
    let b = Dep::boot_with(state, console_wanting_secret(), "", &["moxa-e1200"]);
    let s = b.alice();
    assert_eq!(b.cfg(&s).status, 404, "no map, no device");
    b.deploy_ok(&s, ONE_DEVICE, &[]);
    // The device the first map names keeps its password with no prompt.
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert!(
        b.sim.count("/home.htm") >= 1,
        "it logged in with the saved password"
    );
    // The id that was not in that map had no console to be tied to: when it
    // joins later, the password is asked for again and nothing is sent.
    b.deploy_ok(&s, TWO_DEVICES, &[]);
    let at = b.mark();
    let r = b.cfg_of("other", &s);
    assert_eq!((r.status, r.code().as_str()), (409, "password_required"), "{r:?}");
    assert_eq!(b.mark(), at, "nothing was sent for it");
    // And the first one still works.
    assert_eq!(b.cfg(&s).status, 200);
}

// ---- a snapshot taken while a deploy lands ------------------------------------

/// A relay in front of the simulator that can hold the answer to the
/// request for the unit's export until the test lets it go.
struct Relay {
    port: u16,
    armed: Arc<AtomicBool>,
    holding: Arc<AtomicBool>,
    release: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

fn relay(to: SocketAddr, hold_on: &'static str) -> Relay {
    use std::net::TcpListener;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    let r = Relay {
        port,
        armed: Arc::new(AtomicBool::new(true)),
        holding: Arc::new(AtomicBool::new(false)),
        release: Arc::new(AtomicBool::new(false)),
        stop: Arc::new(AtomicBool::new(false)),
    };
    let armed = Arc::clone(&r.armed);
    let (holding, release, stop) = (
        Arc::clone(&r.holding),
        Arc::clone(&r.release),
        Arc::clone(&r.stop),
    );
    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let Ok((client, _)) = l.accept() else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            client.set_nonblocking(false).unwrap();
            let up = TcpStream::connect(to).unwrap();
            let asked = Arc::new(AtomicBool::new(false));
            {
                let (mut from, mut into, asked, armed) = (
                    client.try_clone().unwrap(),
                    up.try_clone().unwrap(),
                    Arc::clone(&asked),
                    Arc::clone(&armed),
                );
                thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = from.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        if armed.load(Ordering::SeqCst)
                            && String::from_utf8_lossy(&buf[..n]).contains(hold_on)
                        {
                            asked.store(true, Ordering::SeqCst);
                        }
                        if into.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
            let (mut from, mut into) = (up, client);
            let (holding, release, stop) = (Arc::clone(&holding), Arc::clone(&release), Arc::clone(&stop));
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = from.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if asked.load(Ordering::SeqCst) {
                        holding.store(true, Ordering::SeqCst);
                        while !release.load(Ordering::SeqCst) && !stop.load(Ordering::Relaxed) {
                            thread::sleep(Duration::from_millis(2));
                        }
                    }
                    if into.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    r
}

#[test]
fn a_snapshot_is_refused_when_a_deploy_lands_while_the_unit_is_read() {
    let sim = console_wanting_secret();
    let rl = relay(sim.addr().parse().unwrap(), "ik1213");
    let b = Dep::boot_on(
        tmp("state"),
        sim,
        rl.port,
        &dev_map("moxa-e1200", "127.0.0.1", None),
        &["moxa-e1200"],
    );
    let s = b.alice();
    // A project must be running to hold the saved configuration.
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    let b = Arc::new(b);
    let runner = {
        let (b, s) = (Arc::clone(&b), s.clone());
        thread::spawn(move || b.post(&s, "snapshot", &json!({})))
    };
    wait("the export to be under way", || rl.holding.load(Ordering::SeqCst));
    b.deploy_ok(
        &s,
        &(dev_map("moxa-e1200", "127.0.0.1", None) + "# a later deploy\n"),
        &[],
    );
    rl.release.store(true, Ordering::SeqCst);
    let r = runner.join().unwrap();
    rl.stop.store(true, Ordering::Relaxed);
    assert_eq!((r.status, r.code().as_str()), (409, "stale"), "{r:?}");
    let text = r.json()["error"].as_str().unwrap_or_default().to_lowercase();
    assert!(
        text.contains("nothing") || text.contains("not saved"),
        "says nothing was saved: {text}"
    );
    // Nothing was saved to any project.
    for p in ["p0", "p1"] {
        let f = b.call("GET", &format!("/api/projects/{p}/files"), Some(&s), &Json::Null);
        assert!(
            !String::from_utf8_lossy(&f.body).contains(".devconf"),
            "{p}: {f:?}"
        );
    }
}

#[test]
fn a_snapshot_is_refused_when_the_same_project_is_deployed_again_with_the_device_moved() {
    let sim = console_wanting_secret();
    let rl = relay(sim.addr().parse().unwrap(), "ik1213");
    let b = Dep::boot_on(
        tmp("state"),
        sim,
        rl.port,
        &dev_map("moxa-e1200", "127.0.0.1", None),
        &["moxa-e1200"],
    );
    let s = b.alice();
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    let b = Arc::new(b);
    let runner = {
        let (b, s) = (Arc::clone(&b), s.clone());
        thread::spawn(move || b.post(&s, "snapshot", &json!({})))
    };
    wait("the export to be under way", || rl.holding.load(Ordering::SeqCst));
    let r = b.deploy_into(&s, "p0", &dev_map("moxa-e1200", "localhost", None), &[]);
    assert_eq!(r.status, 200, "{r:?}");
    rl.release.store(true, Ordering::SeqCst);
    let r = runner.join().unwrap();
    rl.stop.store(true, Ordering::Relaxed);
    assert_eq!((r.status, r.code().as_str()), (409, "stale"), "{r:?}");
    let f = b.call("GET", "/api/projects/p0/files", Some(&s), &Json::Null);
    assert!(
        !String::from_utf8_lossy(&f.body).contains(".devconf"),
        "nothing was saved: {f:?}"
    );
}

#[test]
fn an_import_from_the_saved_configuration_is_refused_when_a_deploy_lands_while_it_is_read() {
    let sim = console_wanting_secret();
    let rl = relay(sim.addr().parse().unwrap(), "GET / HTTP");
    rl.armed.store(false, Ordering::SeqCst);
    let b = Dep::boot_on(
        tmp("state"),
        Arc::clone(&sim),
        rl.port,
        &dev_map("moxa-e1200", "127.0.0.1", None),
        &["moxa-e1200"],
    );
    let s = b.alice();
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    let r = b.post(&s, "snapshot", &json!({}));
    assert_eq!(r.status, 200, "{r:?}");
    let (staged, running) = (sim.staged(), sim.running());
    rl.armed.store(true, Ordering::SeqCst);
    let b = Arc::new(b);
    let runner = {
        let (b, s) = (Arc::clone(&b), s.clone());
        thread::spawn(move || b.post(&s, "import", &json!({ "from": "snapshot", "interrupts": true })))
    };
    wait("the import to be under way", || rl.holding.load(Ordering::SeqCst));
    let r = b.deploy_into(&s, "p0", &dev_map("moxa-e1200", "localhost", None), &[]);
    assert_eq!(r.status, 200, "{r:?}");
    rl.release.store(true, Ordering::SeqCst);
    let r = runner.join().unwrap();
    rl.stop.store(true, Ordering::Relaxed);
    assert_eq!((r.status, r.code().as_str()), (409, "stale"), "{r:?}");
    assert_eq!(sim.staged(), staged, "nothing was imported");
    assert_eq!(sim.running(), running);
    assert_eq!(sim.reboots(), 0);
    assert_eq!(sim.count("/set.htm"), 0);
}

// ---- the files the box keeps ----------------------------------------------------

fn kept(b: &Dep) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = std::fs::read_dir(b.state.join("devconf"))
        .map(|d| {
            d.flatten()
                .map(|e| {
                    (
                        e.file_name().to_string_lossy().into_owned(),
                        String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn ids_with_capitals_get_their_own_files_that_survive_a_restart_and_go_on_delete() {
    let state = tmp("state");
    let sim = console_wanting_secret();
    let b = Dep::boot_with(state.clone(), Arc::clone(&sim), TWO_CASES, &["moxa-e1200"]);
    let s = b.alice();
    assert_eq!(b.put_password_of("Rio", &s, SECRET).status, 200);
    assert_eq!(b.put_password_of("rio", &s, "other-pw").status, 200);
    let files = kept(&b);
    let lower: Vec<String> = files.iter().map(|(n, _)| n.to_lowercase()).collect();
    let mut uniq = lower.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), lower.len(), "{lower:?}");
    assert_eq!(
        files.iter().filter(|(n, _)| n.ends_with(".password")).count(),
        2,
        "{lower:?}"
    );
    // A binding never holds a password.
    for (n, text) in files.iter().filter(|(n, _)| n.ends_with(".console")) {
        assert!(!text.contains(SECRET) && !text.contains("other-pw"), "{n}");
        let j: Json = serde_json::from_str(text).unwrap();
        assert!(j["device"] == "Rio" || j["device"] == "rio", "{j}");
    }
    assert_eq!(files.iter().filter(|(n, _)| n.ends_with(".console")).count(), 2);
    drop(b);
    // The box started again finds each one, with no prompt.
    let b = Dep::boot_with(state, sim, TWO_CASES, &["moxa-e1200"]);
    let s = b.alice();
    assert_eq!(b.cfg_of("Rio", &s).status, 200);
    assert_eq!(b.cfg_of("rio", &s).code(), "login_refused");
    // Forgetting one removes its files and leaves the other's.
    for id in ["Rio", "rio"] {
        let r = b.call(
            "DELETE",
            &format!("/api/devices/{id}/config/password"),
            Some(&s),
            &json!({}),
        );
        assert_eq!(r.json(), json!({ "password_stored": false }), "{id}");
        let left = kept(&b);
        assert!(
            left.iter()
                .all(|(_, t)| !t.contains(&format!("\"device\":\"{id}\""))),
            "{id}: its binding is gone: {left:?}"
        );
    }
    assert!(kept(&b).is_empty(), "{:?}", kept(&b));
    assert_eq!(b.cfg_of("Rio", &s).code(), "password_required");
}

#[test]
fn changing_the_password_keeps_the_binding_for_the_console_it_was_made_on() {
    let (b, s) = bound_box("127.0.0.1");
    b.deploy_ok(&s, &dev_map("moxa-e1200", "localhost", None), &[]);
    assert_eq!(b.put_password(&s, SECRET).status, 200);
    let r = b.post(&s, "password", &json!({ "new": NEW_SECRET }));
    assert_eq!(r.status, 200, "{r:?}");
    let files = kept(&b);
    let (_, binding) = files.iter().find(|(n, _)| n.ends_with(".console")).unwrap();
    let j: Json = serde_json::from_str(binding).unwrap();
    assert_eq!(j["endpoint"], "localhost", "{j}");
    assert!(!binding.contains(SECRET) && !binding.contains(NEW_SECRET));
    // The new password is the kept one and is used on this console.
    let r = b.cfg(&s);
    assert_eq!(r.status, 200, "{r:?}");
    assert_eq!(b.sim.password().as_deref(), Some(NEW_SECRET));
    // And it is not offered where the device was before.
    b.deploy_ok(&s, &dev_map("moxa-e1200", "127.0.0.1", None), &[]);
    assert_asks_again(&b.cfg(&s), "read");
}
