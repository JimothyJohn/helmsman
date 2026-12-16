//! Display options on the box (docs/FEATURES.md, "Tag display options"):
//! `unit=`, `min=`, `max=`, `warn=`, `alarm=` and `decimals=` on a point
//! line, read back from `GET /api/signals` of the real binary on real
//! sockets, and refused at start-up with the point named when wrong.
//! Nothing is mocked. Boxes listen on free ports and keep their state in
//! directories of their own, so copies of this suite can run side by side.
#![allow(clippy::too_many_lines)] // each test walks one whole flow

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use helmsman_io::sim::{Sim, State};
use helmsman_plc::Window;
use helmsman_plc::policy::Role;
use helmsman_plc::policy::account::Accounts;
use helmsman_plc::policy::pin::MIN_ITERATIONS;
use helmsman_plc::project::build::{self, Shape};
use helmsman_plc::project::{self, Files, Projects};
use helmsman_plc::spec::Defaults;
use helmsman_plc::store::{Meta, Store};
use serde_json::Value as Json;

const ALICE: &str = "alice-engineer-pw";
const EXIT_WITH_STDIN: &str = "HELMSMAN_EXIT_WITH_STDIN";
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

const PROGRAM: &str = "\
PROGRAM line
VAR_INPUT sw : BOOL; level : REAL; END_VAR
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := sw;
END_PROGRAM
";

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "display-options-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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
    let _ = s.write_all(body);
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(out.len());
    Resp {
        status: String::from_utf8_lossy(&out[..split])
            .get(9..12)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        body: out.get(split + 4..).unwrap_or_default().to_vec(),
    }
}

fn get(addr: SocketAddr, path: &str) -> Resp {
    send(addr, "GET", path, Some(TOKEN), "application/json", b"")
}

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

fn shape() -> Shape {
    Shape {
        defaults: Defaults {
            period: Duration::from_millis(10),
            i: Window::new(0, 32),
            q: Window::new(0, 32),
            m: 1024,
        },
        i_len: 32,
        q_len: 32,
    }
}

fn files(program: &str, map: &str) -> Files {
    Files(BTreeMap::from([
        ("main.st".to_string(), program.to_string()),
        ("io.map".to_string(), map.to_string()),
    ]))
}

/// A box on `--projects` with alice (engineer), already running project
/// `sim` built from `PROGRAM` and `map`.
fn start(map: &str) -> Plc {
    let state = tmp("state");
    std::fs::write(state.join("api-token"), TOKEN).unwrap();
    let mut accounts = Accounts::default();
    accounts
        .add("alice", Role::Engineer, ALICE, MIN_ITERATIONS, [1; 16])
        .unwrap();
    accounts.save(&state).unwrap();
    let f = files(PROGRAM, map);
    let built = build::build("sim", &f, None, &shape()).unwrap();
    let meta = Meta {
        author: "Test".into(),
        prompt: String::new(),
        approver: None,
        time_ms: 1,
    };
    let id = Store::open(&state.join("store"))
        .unwrap()
        .commit(&built.change, &meta)
        .unwrap();
    let projects = Projects::in_state_dir(&state).unwrap();
    projects.install("sim", &f, false).unwrap();
    projects
        .record(&project::Running {
            name: "sim".into(),
            snapshot: id.to_string(),
        })
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
        .args(["--opcua", "off", "--projects", "--https", "off"])
        .args(["--bind", "127.0.0.1", "--encap-port", "0", "--io-port", "0"])
        .args(["--api", "127.0.0.1:0", "--scan-ms", "2", "--state-dir"])
        .arg(&state)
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
        addr = line
            .strip_prefix("helmsman-plc: API on http://")
            .and_then(|r| r.split('/').next())
            .and_then(|a| a.parse().ok());
    }
    thread::spawn(move || {
        let mut sink = String::new();
        let _ = stderr.read_to_string(&mut sink);
    });
    let plc = Plc {
        child,
        addr: addr.unwrap(),
    };
    wait("the module running", || {
        get(plc.addr, "/api/modules").json()[0]["status"]["state"] == "running"
    });
    plc
}

fn signals(plc: &Plc) -> Json {
    let r = get(plc.addr, "/api/signals");
    assert_eq!(r.status, 200, "{r:?}");
    r.json()
}

fn by_name<'a>(all: &'a Json, name: &str) -> &'a Json {
    all.as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no signal {name} in {all}"))
}

const KEYS: [&str; 8] = [
    "unit", "min", "max", "lo_warn", "hi_warn", "lo_alarm", "hi_alarm", "decimals",
];

/// A device nothing listens on (the refusal tests never reach it).
const DEVICE: &str = "device rio modbus-tcp 127.0.0.1:1 unit=1 timeout_ms=100\n";

fn device(endpoint: &str) -> String {
    format!("device rio modbus-tcp {endpoint} unit=1 timeout_ms=300\n")
}

#[test]
fn signals_carry_the_unit_and_every_display_option_and_null_where_none() {
    let sim = Sim::start(State::new(16)).unwrap();
    let map = format!(
        "{}\
in  sw    bool sim
in  level real rio hr:5:f32 unit=mm min=0 max=100 warn=10..80 alarm=5..90 decimals=1
in  rate  int  sim unit=rpm warn=..3000 decimals=0
in  plain real sim
out lamp  bool sim
out sp    real sim min=-2.5 max=2.5 alarm=-2..2 decimals=3
in  ext   bool box di:0
",
        device(&sim.endpoint())
    );
    let plc = start(&map);
    let all = signals(&plc);

    let level = by_name(&all, "level");
    for (k, want) in [
        ("unit", "\"mm\""),
        ("min", "0.0"),
        ("max", "100.0"),
        ("lo_warn", "10.0"),
        ("hi_warn", "80.0"),
        ("lo_alarm", "5.0"),
        ("hi_alarm", "90.0"),
        ("decimals", "1"),
    ] {
        assert_eq!(level[k].to_string(), want, "level.{k}: {level}");
    }
    // The fields the API always had are all still there.
    for k in ["name", "type", "dir", "binding", "sim", "writer", "quality"] {
        assert!(level.get(k).is_some(), "level.{k} is gone: {level}");
    }
    assert_eq!(level["type"], "real");
    assert_eq!(level["dir"], "in");
    assert_eq!(level["sim"], false);

    let rate = by_name(&all, "rate");
    assert_eq!(rate["unit"], "rpm");
    assert_eq!(rate["hi_warn"].to_string(), "3000.0");
    assert_eq!(rate["decimals"].to_string(), "0");
    for k in ["min", "max", "lo_warn", "lo_alarm", "hi_alarm"] {
        assert_eq!(rate[k], Json::Null, "rate.{k}: {rate}");
    }
    assert_eq!(rate["sim"], true);

    let sp = by_name(&all, "sp");
    assert_eq!(sp["min"].to_string(), "-2.5");
    assert_eq!(sp["max"].to_string(), "2.5");
    assert_eq!(sp["lo_alarm"].to_string(), "-2.0");
    assert_eq!(sp["hi_alarm"].to_string(), "2.0");
    assert_eq!(sp["decimals"].to_string(), "3");
    assert_eq!(sp["unit"], Json::Null);
    assert_eq!(sp["lo_warn"], Json::Null);

    // Without any, every key is there and null.
    for n in ["sw", "plain", "lamp", "ext"] {
        let s = by_name(&all, n);
        for k in KEYS {
            assert_eq!(s.get(k), Some(&Json::Null), "{n}.{k}: {s}");
        }
    }
    // The single-signal read still works and agrees on the unit.
    let one = get(plc.addr, "/api/signals/level").json();
    assert_eq!(one["unit"], "mm", "{one}");
}

#[test]
fn a_map_with_no_options_serves_the_same_signals_with_nulls() {
    let plc = start("in sw bool sim\nin level real sim unit=mm\nout lamp bool sim\n");
    let all = signals(&plc);
    assert_eq!(all.as_array().unwrap().len(), 3, "{all}");
    assert_eq!(by_name(&all, "level")["unit"], "mm");
    for n in ["sw", "level", "lamp"] {
        let s = by_name(&all, n);
        for k in &KEYS[1..] {
            assert_eq!(s.get(*k), Some(&Json::Null), "{n}.{k}: {s}");
        }
    }
}

#[test]
fn a_box_refuses_to_start_on_a_bad_option_and_names_the_point() {
    let prog = tmp("prog").join("p.st");
    std::fs::write(
        &prog,
        "PROGRAM p VAR_INPUT start : BOOL; END_VAR VAR_OUTPUT lamp : BOOL; END_VAR lamp := start; END_PROGRAM",
    )
    .unwrap();
    // The same refusal on a device point and on a sim point.
    let lines = [
        ("bool", "in level bool {at} min=0"),
        ("range", "in level real {at} min=5 max=5"),
        ("nan", "in level real {at} max=nan"),
        ("decimals", "in level real {at} decimals=4"),
        ("empty limits", "in level real {at} warn=.."),
        ("order", "in level real {at} warn=10..80 alarm=20..30"),
        ("twice", "in level real {at} min=1 min=2"),
    ];
    for (what, line) in lines {
        for (kind, at, pre) in [("device", "rio hr:5:f32", DEVICE), ("sim", "sim", "")] {
            let text = format!(
                "{pre}{}\nout lamp bool sim\nin start bool sim\n",
                line.replace("{at}", at)
            );
            let line_no = pre.lines().count() + 1;
            let map = tmp("map").join("opts.map");
            std::fs::write(&map, &text).unwrap();
            let out = Command::new(env!("CARGO_BIN_EXE_helmsman-plc"))
                .args(["--opcua", "off", "--api", "127.0.0.1:0"])
                .arg(&prog)
                .arg("--io-map")
                .arg(&map)
                .args(["--encap-port", "0", "--io-port", "0"])
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{what} {kind}: {text}\n{err}");
            assert!(
                err.contains(&format!("opts.map:{line_no}")),
                "{what} {kind}: wanted the line in {err}"
            );
            assert!(
                err.contains("level"),
                "{what} {kind}: wanted the point named in {err}"
            );
            assert!(
                !err.contains("CIP on"),
                "refused before going on the network: {err}"
            );
        }
    }
}
