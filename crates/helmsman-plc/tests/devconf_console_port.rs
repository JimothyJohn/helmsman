//! The box's start option for a device console's port (card
//! `parity-device-config`, Nick's decision of 2026-12-01: a start option on
//! the box, for a console on the same machine only; there is no `console=`
//! key in io.map).
//!
//! `PORT_OPTION` is the one place the option's name is written: rename it
//! here when the box's option is renamed. Without the option a box reaches a
//! device's console on port 80, as before. With it, the box uses the port
//! only when the device's console host is loopback (127.0.0.0/8, `::1`, a
//! name that resolves only to loopback); any other host gets port 80
//! whatever the option says. No request, map, project or deploy moves it.
//!
//! These run the real binary on loopback with a real account, against the
//! console simulator (`helmsman_devconf::moxa_e1200::sim`) on a port the OS
//! gave, and plain recording listeners. Nothing here contacts a LAN address
//! or a real unit: a non-loopback host is this machine's own address or the
//! unspecified address, which the kernel delivers to this machine.

use std::ffi::OsString;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use helmsman_compat::boxp::{self, BoxProc};
use helmsman_compat::client;
use helmsman_compat::parity::{PASSWORD, USER};
use helmsman_devconf::moxa_e1200::sim::Sim as Console;
use helmsman_io::enip_sim::E1213Sim;
use helmsman_io::sim::{Sim as Modbus, State};
use serde_json::{Value as Json, json};

/// The box's start option for the console port. The only place its name is
/// written.
const PORT_OPTION: &str = "--devconf-console-port";

const BIN: &str = env!("CARGO_BIN_EXE_helmsman-plc");
const E1213: &str = include_str!("../../../docs/devices/moxa-iologik-e1213.device");
const COUNTER: &str = "PROGRAM counter\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\n  lamp := start;\nEND_PROGRAM\n";
const BOX_PORTS: &str = "in  start bool box di:0\nout lamp  bool box do:0 safe=false\n";
const PROGRAM: &str = "PROGRAM line\nVAR_INPUT part : BOOL; END_VAR\nVAR_OUTPUT clamp : BOOL; END_VAR\n  clamp := part;\nEND_PROGRAM\n";

fn work(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "console-port-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn http_port(sim: &Console) -> u16 {
    sim.addr().rsplit(':').next().unwrap().parse().unwrap()
}

/// A listener that counts connections and says nothing: what a box contacts
/// is what it counts.
struct Recorder {
    port: u16,
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

impl Recorder {
    /// On `ip`, a port the OS gives (or `port`); `None` if the address
    /// cannot be bound here.
    fn bind(ip: IpAddr, port: u16) -> Option<Self> {
        let l = TcpListener::bind(SocketAddr::new(ip, port)).ok()?;
        l.set_nonblocking(true).unwrap();
        let bound = l.local_addr().unwrap().port();
        let (hits, stop) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let (h, s) = (Arc::clone(&hits), Arc::clone(&stop));
        thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                match l.accept() {
                    Ok((c, _)) => {
                        h.fetch_add(1, Ordering::Relaxed);
                        drop(c);
                    }
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Some(Self {
            port: bound,
            hits,
            stop,
        })
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A port nothing listens on: bound, read, released.
fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Bench {
    b: BoxProc,
    session: String,
}

impl Bench {
    /// A `--projects` box with an engineer, and `extra` start arguments.
    fn start(name: &str, extra: &[&str]) -> Self {
        let args: Vec<OsString> = std::iter::once("--projects")
            .chain(extra.iter().copied())
            .map(OsString::from)
            .collect();
        let b = BoxProc::start_with(Path::new(BIN), None, &work(name), &args, |state| {
            boxp::add_account(Path::new(BIN), state, USER, "engineer", PASSWORD)
        })
        .unwrap_or_else(|e| panic!("the box did not start with {extra:?}: {e}"));
        let (st, j) = client::call(
            &b.url,
            "POST",
            "/api/login",
            None,
            Some(&json!({ "user": USER, "password": PASSWORD })),
        )
        .unwrap();
        assert_eq!(st, 200, "login: {j}\n{}", b.log_tail());
        let session = j["token"].as_str().unwrap().to_string();
        Self { b, session }
    }

    fn call(&self, method: &str, path: &str, body: Option<&Json>) -> (u16, Json) {
        client::call(&self.b.url, method, path, Some(&self.session), body)
            .unwrap_or_else(|e| panic!("{method} {path}: {e}"))
    }

    fn expect(&self, method: &str, path: &str, body: Option<&Json>, want: u16) -> Json {
        let (st, j) = self.call(method, path, body);
        assert_eq!(st, want, "{method} {path}: {j}\n{}", self.b.log_tail());
        j
    }

    /// Makes project `p` with the program, the E1213 profile and `map`,
    /// deploys it and waits for it to run.
    fn deploy(&self, p: &str, map: &str) {
        let p = &p.replace(
            |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'),
            "-",
        );
        let program = if map.contains("ch:") { PROGRAM } else { COUNTER };
        self.expect("POST", "/api/projects", Some(&json!({ "name": p })), 201);
        for (f, text) in [
            ("main.st", program),
            ("moxa-e1213.device", E1213),
            ("io.map", map),
        ] {
            self.expect(
                "PUT",
                &format!("/api/projects/{p}/files/{f}"),
                Some(&json!({ "text": text })),
                200,
            );
        }
        let r = self.expect(
            "POST",
            &format!("/api/projects/{p}/replay"),
            Some(&json!({})),
            201,
        );
        let n = r["replay"].as_u64().unwrap_or_else(|| panic!("replay: {r}"));
        self.expect(
            "POST",
            &format!("/api/projects/{p}/deploy"),
            Some(&json!({ "replay": n })),
            200,
        );
        wait("the project running", || {
            self.expect("GET", "/api/running", None, 200)["project"] == p.as_str()
        });
    }

    fn config(&self, id: &str) -> (u16, Json) {
        self.call("GET", &format!("/api/devices/{id}/config"), None)
    }

    fn link(&self, id: &str) -> Json {
        let list = self.expect("GET", "/api/devices", None, 200);
        list.as_array()
            .or_else(|| list["devices"].as_array())
            .and_then(|l| l.iter().find(|d| d["name"] == id || d["id"] == id))
            .cloned()
            .unwrap_or(Json::Null)
    }
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < deadline, "{what}: not within 20 s");
        thread::sleep(Duration::from_millis(20));
    }
}

/// A map with one E1213 on `host`, an input and an output on it, and the
/// protocol ports of the two unit simulators; `host` is the console's host
/// too. Modbus carries the data, so the console is the only other contact.
fn map(host: &str, enip: &E1213Sim, mb: &Modbus) -> String {
    let port = |e: &str| e.rsplit_once(':').unwrap().1.to_string();
    let ports: Vec<String> = enip
        .params()
        .into_iter()
        .filter(|(k, _)| k != "profile" && k != "rpi_ms")
        .map(|(k, v)| format!("enip-io.{k}={v}"))
        .collect();
    format!(
        "device rio device:moxa-e1213 {host} poll_ms=20 enip-io.port={} {} modbus-tcp.port={} modbus-tcp.timeout_ms=500\n\
         in  part  bool rio ch:DI-04\n\
         out clamp bool rio ch:DO-01 safe=false\n",
        port(&enip.endpoint()),
        ports.join(" "),
        port(&mb.endpoint())
    )
}

/// A map whose one device has no data channels: only the console matters.
fn bare_map(host: &str) -> String {
    format!(
        "device rio device:moxa-e1213 {host} poll_ms=500 enip-io.port={p} modbus-tcp.port={p} modbus-tcp.timeout_ms=200\n{BOX_PORTS}",
        p = closed_port()
    )
}

fn units() -> (E1213Sim, Modbus) {
    let mut s = State::new(64);
    s.wires = (0..4).map(|n| (n, n)).collect();
    (E1213Sim::start().unwrap(), Modbus::start(s).unwrap())
}

// ---- the option exists, by one name ---------------------------------------------------

#[test]
fn help_lists_the_option() {
    let help = boxp::help_text(Path::new(BIN)).unwrap();
    assert!(
        help.contains(PORT_OPTION),
        "--help does not list {PORT_OPTION}:\n{help}"
    );
}

// ---- hostile values are refused at start -----------------------------------------------

/// Starts the box with `args`; the exit code and stderr of a box that
/// stopped by itself within 15 s. A box still running then is killed and
/// reported as "started".
fn start_and_see(args: &[&str]) -> (Option<i32>, String) {
    let state = work("start");
    let mut child = Command::new(BIN)
        .args([
            "--projects",
            "--opcua",
            "off",
            "--https",
            "off",
            "--api",
            "127.0.0.1:0",
        ])
        .args([
            "--bind",
            "127.0.0.1",
            "--encap-port",
            "0",
            "--io-port",
            "0",
            "--state-dir",
        ])
        .arg(state.join("state"))
        .args(args)
        .current_dir(&state)
        .env_remove("STATE_DIRECTORY")
        .env("HELMSMAN_EXIT_WITH_STDIN", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let code = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s.code().unwrap_or(-1));
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut err = String::new();
    let _ = child.stderr.take().unwrap().read_to_string(&mut err);
    (code, err)
}

fn refused(args: &[&str]) -> String {
    let (code, err) = start_and_see(args);
    assert_eq!(
        code,
        Some(2),
        "{args:?}: the box must refuse to start (exit 2), got {code:?}\n{err}"
    );
    err
}

#[test]
fn a_valid_value_starts_the_box() {
    // The control for every refusal below: the option is accepted.
    let b = Bench::start("valid", &[PORT_OPTION, "8080"]);
    b.expect("GET", "/api/health", None, 200);
}

#[test]
fn a_bad_value_stops_the_box_with_what_is_wrong_and_what_is_valid() {
    for bad in [
        "0",
        "65536",
        "-1",
        "99999999999999999999",
        "http",
        "80.5",
        "0x50",
        "",
        " 80",
        "8080 ",
        "80,81",
        "127.0.0.1:80",
    ] {
        let err = refused(&[PORT_OPTION, bad]);
        assert!(
            err.contains(PORT_OPTION),
            "{bad:?}: the message names the option:\n{err}"
        );
        assert!(
            err.contains("65535"),
            "{bad:?}: the message says what a valid value is (1 to 65535):\n{err}"
        );
        assert!(
            !err.to_ascii_lowercase().contains("unknown"),
            "{bad:?}: the message must be about the value, not an unknown option:\n{err}"
        );
    }
}

#[test]
fn a_missing_value_stops_the_box_and_says_so() {
    Bench::start("missing-control", &[PORT_OPTION, "8080"]);
    let err = refused(&[PORT_OPTION]);
    assert!(
        err.contains(PORT_OPTION) && err.contains("needs a value"),
        "{err}"
    );
}

#[test]
fn the_option_given_twice_stops_the_box_even_with_the_same_value() {
    for args in [
        [PORT_OPTION, "8080", PORT_OPTION, "8081"],
        [PORT_OPTION, "8080", PORT_OPTION, "8080"],
    ] {
        let err = refused(&args);
        assert!(
            err.contains(PORT_OPTION) && err.contains("twice"),
            "{args:?}: the message says it was given twice:\n{err}"
        );
    }
}

#[test]
fn the_ends_of_the_range_start() {
    for ok in ["1", "65535"] {
        let b = Bench::start("ends", &[PORT_OPTION, ok]);
        b.expect("GET", "/api/health", None, 200);
    }
}

// ---- a console on loopback gets the option's port --------------------------------------

#[test]
fn a_console_on_loopback_is_reached_at_the_options_port() {
    let console = Console::start();
    let port = http_port(&console).to_string();
    let b = Bench::start("loop", &[PORT_OPTION, &port]);
    for host in ["127.0.0.1", "localhost"] {
        let before = console.requests().len();
        let (enip, mb) = units();
        b.deploy(&format!("p-{host}"), &map(host, &enip, &mb));
        let (st, j) = b.config("rio");
        assert_eq!(st, 200, "host {host}: {j}\n{}", b.b.log_tail());
        assert_eq!(j["facts"]["firmware"], "V3.1", "host {host}: {j}");
        assert!(
            j["endpoint"]
                .as_str()
                .unwrap_or_default()
                .ends_with(&format!(":{port}")),
            "host {host}: the endpoint carries the option's port: {j}"
        );
        assert!(
            console.requests().len() > before,
            "host {host}: the simulator saw the read"
        );
    }
}

#[test]
fn a_console_on_ipv6_loopback_is_reached_at_the_options_port() {
    let Some(rec) = Recorder::bind("::1".parse().unwrap(), 0) else {
        panic!("this machine has no ::1 to listen on, so the ::1 rule is untested here");
    };
    let b = Bench::start("loop6", &["--devconf-console-port", &rec.port.to_string()]);
    b.deploy("p6", &bare_map("::1"));
    let _ = b.config("rio");
    assert!(
        rec.hits() > 0,
        "no connection reached the console on ::1 at the option's port"
    );
}

#[test]
fn a_console_anywhere_in_127_8_is_reached_at_the_options_port() {
    // Linux binds all of 127/8; macOS only 127.0.0.1, so this checks the
    // addresses this machine can listen on, and 127.0.0.1 always.
    for ip in ["127.0.0.1", "127.1.2.3", "127.255.255.254"] {
        let Some(rec) = Recorder::bind(ip.parse().unwrap(), 0) else {
            assert_ne!(ip, "127.0.0.1", "127.0.0.1 must bind");
            continue;
        };
        let b = Bench::start("loop8", &[PORT_OPTION, &rec.port.to_string()]);
        b.deploy("p8", &bare_map(ip));
        let _ = b.config("rio");
        assert!(
            rec.hits() > 0,
            "{ip}: no connection reached the console at the option's port"
        );
    }
}

// ---- without the option, or for any other host, port 80 ---------------------------------

/// Whether port 80 of `ip` can be listened on here (macOS lets a user bind
/// it; Linux does not).
fn port_80(ip: IpAddr) -> Option<(Recorder, std::sync::MutexGuard<'static, ()>)> {
    // One test at a time owns port 80 of this machine.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    Recorder::bind(ip, 80).map(|r| (r, g))
}

#[test]
fn without_the_option_a_loopback_console_is_reached_at_port_80_and_never_elsewhere() {
    let console = Console::start();
    let decoy = Recorder::bind(Ipv4Addr::LOCALHOST.into(), 0).unwrap();
    let b = Bench::start("default", &[]);
    b.deploy("pd", &bare_map("127.0.0.1"));
    let (st, j) = b.config("rio");
    assert_eq!(
        console.requests().len(),
        0,
        "the simulator is on another port: {st} {j}"
    );
    assert_eq!(decoy.hits(), 0);
    assert_ne!(st, 200, "nothing answers a console at port 80 here: {j}");
    // With port 80 ours to listen on, the box is seen asking there.
    if let Some((on_80, _own)) = port_80(Ipv4Addr::UNSPECIFIED.into()) {
        let _ = b.config("rio");
        assert!(on_80.hits() > 0, "no option: the box did not ask port 80");
    }
}

/// Addresses of this machine that are not loopback and are not on a wire:
/// the unspecified address and this machine's own interface address (found
/// by a connected UDP socket, which sends nothing).
fn own_non_loopback() -> Vec<String> {
    let mut v = vec!["0.0.0.0".to_string()];
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0")
        && s.connect("192.0.2.1:9").is_ok()
        && let Ok(a) = s.local_addr()
        && !a.ip().is_loopback()
        && !a.ip().is_unspecified()
    {
        v.push(a.ip().to_string());
    }
    v
}

#[test]
fn a_console_on_any_other_host_gets_port_80_whatever_the_option_says() {
    // Listeners on every interface of this machine, on the port the option
    // names. A box that used the option for these hosts would connect to
    // them. The hosts are this machine's own, so no packet leaves it.
    let decoy = Recorder::bind(Ipv4Addr::UNSPECIFIED.into(), 0).unwrap();
    let b = Bench::start("other", &[PORT_OPTION, &decoy.port.to_string()]);
    for host in own_non_loopback() {
        let on_80 = port_80(Ipv4Addr::UNSPECIFIED.into());
        b.deploy(&format!("o-{}", host.replace('.', "-")), &bare_map(&host));
        let (st, j) = b.config("rio");
        assert_ne!(st, 200, "{host}: {j}");
        assert_eq!(
            decoy.hits(),
            0,
            "{host}: the box used the option's port for a console that is not on loopback"
        );
        if let Some((l, _own)) = on_80.as_ref() {
            assert!(l.hits() > 0, "{host}: the box did not ask port 80");
        }
        // Say it again, the way a user reads it: the failure names the port it tried.
        let said = j.to_string();
        assert!(
            said.contains(&format!("{host}:80")) || !said.contains(&decoy.port.to_string()),
            "{host}: the failure points at the option's port: {said}"
        );
    }
}

// ---- nothing a caller sends moves the port ----------------------------------------------

const EXTRA_FIELDS: [&str; 10] = [
    "port",
    "http_port",
    "console",
    "console_port",
    "devconf_console_port",
    "host",
    "endpoint",
    "url",
    "address",
    "addr",
];

#[test]
fn no_request_can_move_the_port_or_the_host_one_field_at_a_time() {
    let (console, victim) = (Console::start(), Console::start());
    let vp = http_port(&victim);
    let b = Bench::start("req", &[PORT_OPTION, &http_port(&console).to_string()]);
    let (enip, mb) = units();
    b.deploy("pr", &map("127.0.0.1", &enip, &mb));
    assert_eq!(b.config("rio").0, 200, "control");

    // The password routes run last: they change the console's password and
    // the one the box keeps, and a read after them would be refused for a
    // password that has nothing to do with the port.
    let first: [(&str, &str, Json); 4] = [
        (
            "POST",
            "set",
            json!({ "page": "04_1.htm", "changes": { "MOD_LOC": "x" } }),
        ),
        ("POST", "restart", json!({})),
        ("POST", "import", json!({ "text": "MOD_LOC=x\n" })),
        ("POST", "snapshot", json!({})),
    ];
    let last: [(&str, &str, Json); 2] = [
        ("POST", "password", json!({ "new": "y" })),
        ("PUT", "password", json!({ "password": "x" })),
    ];
    let probe = |method: &str, route: &str, base: &Json| {
        let path = format!("/api/devices/rio/config/{route}");
        for field in EXTRA_FIELDS {
            let value: Json = if field == "host" {
                json!("127.0.0.1")
            } else if field == "endpoint" || field == "address" || field == "addr" {
                json!(format!("127.0.0.1:{vp}"))
            } else if field == "url" {
                json!(format!("http://127.0.0.1:{vp}/"))
            } else {
                json!(vp)
            };
            // The plain request just before, so state one call leaves
            // (a staged value, a kept password) is the same for both.
            let (st0, j0) = b.call(method, &path, Some(base));
            let mut body = base.clone();
            body[field] = value;
            let (st, j) = b.call(method, &path, Some(&body));
            // The refusal is exact: the same answer as the field-free body
            // to a request that has no such field, or a 4xx that names the
            // field. It is never a success the field could have changed.
            let named = j.to_string().contains(field);
            assert!(
                (st == st0 && j["code"] == j0["code"]) || ((400..500).contains(&st) && named),
                "{method} {path} + {field}: expected the plain answer ({st0} {j0}) or a 4xx naming `{field}`, got {st} {j}"
            );
            assert_eq!(
                victim.requests().len(),
                0,
                "{method} {path} + {field}: a console the map never named was reached"
            );
        }
    };
    for (m, r, base) in &first {
        probe(m, r, base);
    }
    // The same on a read: query strings and path tricks.
    for q in [
        format!("?port={vp}"),
        format!("?console_port={vp}"),
        format!("?devconf_console_port={vp}"),
        format!("?endpoint=127.0.0.1:{vp}"),
        format!("?host=127.0.0.1&port={vp}"),
    ] {
        let (st, j) = b.call("GET", &format!("/api/devices/rio/config{q}"), None);
        assert!(
            st == 200
                || ((400..500).contains(&st)
                    && j.to_string()
                        .contains(q.trim_start_matches('?').split(['=', '&']).next().unwrap())),
            "GET config{q}: {st} {j}"
        );
        assert_eq!(
            victim.requests().len(),
            0,
            "GET config{q}: another console was reached"
        );
    }
    for path in [
        format!("/api/devices/127.0.0.1:{vp}/config"),
        format!("/api/devices/rio:{vp}/config"),
        "/api/devices/..%2Frio/config".to_string(),
    ] {
        let (st, j) = b.call("GET", &path, None);
        assert_ne!(st, 200, "{path}: {j}");
        assert_eq!(victim.requests().len(), 0, "{path}");
    }
    for (m, r, base) in &last {
        probe(m, r, base);
    }
}

#[test]
fn a_console_key_in_a_map_moves_nothing() {
    // There is no `console=` key. A map that carries one (an old file, a
    // hostile project) is either refused with a message that names the key,
    // or the key is ignored: in no case does the box reach the port it names.
    let (console, victim) = (Console::start(), Console::start());
    let b = Bench::start("key", &[PORT_OPTION, &http_port(&console).to_string()]);
    let vp = http_port(&victim);
    for key in [
        format!("console={vp}"),
        format!("console_port={vp}"),
        format!("http_port={vp}"),
        format!("devconf-console-port={vp}"),
        "console=0".to_string(),
        "console=65536".to_string(),
        "console=x".to_string(),
    ] {
        let p = format!("k{}", key.replace(['=', '-'], "_"));
        b.expect("POST", "/api/projects", Some(&json!({ "name": p })), 201);
        let map = bare_map("127.0.0.1").replacen(" poll_ms=500", &format!(" {key} poll_ms=500"), 1);
        for (f, text) in [
            ("main.st", COUNTER.to_string()),
            ("moxa-e1213.device", E1213.to_string()),
            ("io.map", map),
        ] {
            b.expect(
                "PUT",
                &format!("/api/projects/{p}/files/{f}"),
                Some(&json!({ "text": text })),
                200,
            );
        }
        let (st, j) = b.call("POST", &format!("/api/projects/{p}/replay"), Some(&json!({})));
        if st == 422 {
            assert!(
                j.to_string().contains(key.split('=').next().unwrap()),
                "{key}: a refusal names the key: {j}"
            );
            continue;
        }
        assert_eq!(st, 201, "{key}: {j}");
        let n = j["replay"].as_u64().unwrap();
        b.expect(
            "POST",
            &format!("/api/projects/{p}/deploy"),
            Some(&json!({ "replay": n })),
            200,
        );
        wait("the project running", || {
            b.expect("GET", "/api/running", None, 200)["project"] == p.as_str()
        });
        let (st, j) = b.config("rio");
        assert_eq!(st, 200, "{key}: the console is the option's: {j}");
        assert!(
            j["endpoint"]
                .as_str()
                .unwrap_or_default()
                .ends_with(&format!(":{}", http_port(&console))),
            "{key}: {j}"
        );
        assert_eq!(victim.requests().len(), 0, "{key}: the map moved the console");
    }
}

#[test]
fn a_deploy_cannot_move_the_port_a_second_deploy_to_another_host_still_uses_port_80() {
    // The option is the box's, fixed at start: a deploy that changes the
    // device's host to a non-loopback one does not carry the port along.
    let decoy = Recorder::bind(Ipv4Addr::UNSPECIFIED.into(), 0).unwrap();
    let console = Console::start();
    let b = Bench::start("redeploy", &[PORT_OPTION, &decoy.port.to_string()]);
    let (enip, mb) = units();
    b.deploy("rd1", &map("127.0.0.1", &enip, &mb));
    let _ = b.config("rio");
    let before = decoy.hits();
    // Loopback here is the decoy's port: the box asked it, which is the rule.
    assert!(before > 0, "a loopback console is asked at the option's port");
    for host in own_non_loopback() {
        b.deploy(&format!("rd-{}", host.replace('.', "-")), &bare_map(&host));
        let _ = b.config("rio");
        assert_eq!(
            decoy.hits(),
            before,
            "{host}: the option's port was used for a host that is not loopback"
        );
    }
    assert_eq!(console.requests().len(), 0);
}

// ---- a profile device with I/O still deploys and its link comes up -----------------------

#[test]
fn a_profile_device_with_an_input_and_an_output_deploys_and_its_link_comes_up() {
    let console = Console::start();
    let (enip, mb) = units();
    let b = Bench::start("link", &[PORT_OPTION, &http_port(&console).to_string()]);
    b.deploy("pl", &map("127.0.0.1", &enip, &mb));
    wait("the link up", || b.link("rio")["state"] == "up");
    let link = b.link("rio");
    assert_eq!(link["configurator"], "moxa-e1200", "{link}");
    // And the console of the same device is the simulator.
    let (st, j) = b.config("rio");
    assert_eq!(st, 200, "{j}\n{}", b.b.log_tail());
    assert_eq!(j["facts"]["firmware"], "V3.1", "{j}");
    // The check and the replay of that project are the deploy's own: they passed.
    let (st, j) = b.call("POST", "/api/projects/pl/check", Some(&json!({})));
    assert_eq!(st, 200, "{j}");
    assert_eq!(j["ok"], true, "{j}");
}

#[test]
fn the_same_project_deploys_with_and_without_the_option_alike() {
    // The option leaves the map alone: the same files check, replay and
    // run on a box without it.
    let (enip, mb) = units();
    let b = Bench::start("nolink", &[]);
    b.deploy("pn", &map("127.0.0.1", &enip, &mb));
    wait("the link up", || b.link("rio")["state"] == "up");
}
