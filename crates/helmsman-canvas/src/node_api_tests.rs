//! The node contract: what `helmsman-nodecore` renders is read by
//! [`crate::remote`] exactly as a box's API is, so a node on the LAN is a
//! box to this canvas. If a field name drifts on either side, this is
//! where it shows.

use helmsman_nodecore::api::{
    self, DeviceView, ModuleView, NodeView, SignalValue, SignalView, Spread, State, Timing,
};
use helmsman_nodecore::settings::Settings;

use crate::remote::{BoxState, Fetch, Msg, Stream};

/// Card canvas-node-token: the header the canvas sends for the token the
/// person typed is the one a node's router takes for a write, and a
/// write without it is refused.
#[test]
fn the_canvas_token_header_opens_a_nodes_writes() {
    use helmsman_nodecore::http::parse;
    use helmsman_nodecore::router::{Effect, Outcome, handle};
    let v = view();
    let settings = Settings {
        token: "bench-token-2026".into(),
        ..Settings::default()
    };
    let body = "PROGRAM p END_PROGRAM";
    let request = |auth: &str| {
        let raw = format!(
            "PUT /api/modules/p HTTP/1.1\r\nHost: node\r\n{auth}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        match parse(raw.as_bytes()).expect("a whole request") {
            helmsman_nodecore::http::Read::Done(r, _) => r,
            helmsman_nodecore::http::Read::Incomplete => panic!("incomplete"),
        }
    };
    let (name, value) = crate::node_token::header(&crate::node_token::clean(" bench-token-2026 ").unwrap());
    let with = request(&format!("{name}: {value}\r\n"));
    assert!(
        matches!(
            handle(&with, &v, &settings),
            Outcome::Effect(Effect::Deploy { .. })
        ),
        "the node takes the canvas's header as its token"
    );
    let without = request("");
    let Outcome::Reply(r) = handle(&without, &v, &settings) else {
        panic!("a write without the token is refused")
    };
    assert_eq!(r.status, 401);
    let wrong = request("Authorization: Bearer bench-token-2025\r\n");
    let Outcome::Reply(r) = handle(&wrong, &v, &settings) else {
        panic!("a wrong token is refused")
    };
    assert_eq!(r.status, 401);
}

pub(crate) fn view() -> NodeView {
    NodeView {
        module: Some(ModuleView {
            name: "chase".into(),
            scan_ms: 10.0,
            state: State::Running,
            scans: 500,
            overruns: 1,
            last_overrun_ms_ago: Some(2500),
            timing: Some(Timing {
                window: 500,
                exec: Spread {
                    min: 90.0,
                    mean: 120.0,
                    max: 300.0,
                    p99: 250.0,
                },
                late: Spread {
                    min: 0.0,
                    mean: 5.0,
                    max: 40.0,
                    p99: 30.0,
                },
            }),
            source: "PROGRAM chase\nVAR x : BOOL; END_VAR\nEND_PROGRAM\n".into(),
        }),
        signals: vec![
            SignalView {
                name: "di0".into(),
                dir: "in",
                value: Some(SignalValue::Bool(true)),
                quality: "good",
                point_error: None,
                sim: false,
            },
            SignalView {
                name: "counter".into(),
                dir: "in",
                value: Some(SignalValue::Int(42)),
                quality: "stale",
                point_error: Some("link down".into()),
                sim: false,
            },
        ],
        devices: vec![DeviceView {
            name: "rio".into(),
            state: "down",
            error: Some("connect timed out".into()),
            address: Some("192.168.3.60:502".into()),
        }],
        seq: 7,
        at_ms: 70_000,
        uptime_ms: 90_000,
        clock_offset_ms: None,
        heap_used: 1,
        heap_peak: 2,
        heap_size: 3,
        heap_external: None,
        mac: [1, 2, 3, 4, 5, 6],
        ip: Some([10, 0, 0, 50]),
        link_up: true,
        version: helmsman_nodecore::VERSION,
        board: "test",
        io_map: "device rio modbus-tcp 192.168.3.60\n".into(),
        shares: Vec::new(),
        one_block: false,
        check: None,
        firmware: None,
        keeps_stop: false,
        stopped: None,
        map_error: None,
    }
}

#[test]
fn the_canvas_reads_a_node_as_it_reads_a_box() {
    let v = view();
    let mut s = BoxState::new();
    s.apply(Msg::Got(Fetch::Modules, Ok(api::modules(&v).to_string())), 1.0);
    assert_eq!(s.modules.len(), 1);
    let m = &s.modules[0];
    assert_eq!(m.name, "chase");
    assert_eq!(m.state, "running");
    assert_eq!(m.scans, 500);
    assert_eq!(m.scan_ms, Some(10.0));
    assert_eq!(m.overruns, 1);
    assert_eq!(m.overrun_ago, Some(2.5));
    let t = m.timing.expect("timing parsed");
    assert_eq!(t.window, 500);
    assert_eq!(t.exec.p99, 250.0);
    assert_eq!(t.late.max, 40.0);

    s.apply(Msg::Opened(Stream::Values), 1.1);
    s.apply(
        Msg::Event(Stream::Values, "values".into(), api::values_event(&v).to_string()),
        1.2,
    );
    assert_eq!(s.seq, Some(7));
    assert_eq!(s.values_at_ms, Some(70_000));
    assert_eq!(s.signals.len(), 2);
    assert_eq!(s.signals[0].name, "di0");
    assert_eq!(s.signals[0].dir, "in");
    assert_eq!(s.signals[0].quality, "good");
    assert_eq!(s.signals[1].quality, "stale");
    assert_eq!(s.signals[1].point_error.as_deref(), Some("link down"));
    assert_eq!(s.modules[0].name, "chase", "the event's modules replace the list");

    s.apply(Msg::Got(Fetch::Devices, Ok(api::devices(&v).to_string())), 1.3);
    assert_eq!(s.devices.len(), 1);
    assert_eq!(s.devices[0].state, "down");
    assert_eq!(s.devices[0].error.as_deref(), Some("connect timed out"));
    assert_eq!(s.devices[0].address.as_deref(), Some("192.168.3.60:502"));

    s.apply(Msg::Got(Fetch::IoMap, Ok(api::io_map(&v).to_string())), 1.4);
    assert_eq!(s.io_map.as_deref(), Some("device rio modbus-tcp 192.168.3.60\n"));

    let detail = api::module_detail(v.module.as_ref().unwrap());
    s.apply(
        Msg::Got(Fetch::Source("chase".into()), Ok(detail.to_string())),
        1.5,
    );
    // The Monitor's source fetch lands in the watched programs; a node
    // has no traces, so it stays source-only. Parsing it must not fail.
    assert!(s.problem.is_none());
}

#[test]
fn a_faulted_node_module_shows_its_fault() {
    let mut v = view();
    v.module.as_mut().unwrap().state = State::Faulted("division by zero".into());
    let mut s = BoxState::new();
    s.apply(Msg::Got(Fetch::Modules, Ok(api::modules(&v).to_string())), 1.0);
    assert_eq!(s.modules[0].state, "faulted");
    assert_eq!(s.modules[0].fault.as_deref(), Some("division by zero"));
}

#[test]
fn the_beacon_parses_as_the_box_reads_beacons() {
    // The box's parser is in helmsman-plc; its contract test (tests/site.rs)
    // holds the format. Here: six lines, the names in order.
    let settings = Settings {
        name: "press-4".into(),
        site: "line-a".into(),
        ..Settings::default()
    };
    let b = api::beacon(&view(), &settings);
    let keys: Vec<&str> = b.lines().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(keys, ["helmsman-site", "site", "id", "name", "api", "version"]);
    assert!(b.len() <= 512);
}

/// A node that drives several devices lists each with its own state and
/// its points with their own types: the canvas reads that as it reads a
/// box's devices and signals (card node-multi-device).
#[test]
fn several_devices_in_mixed_states_and_numeric_points_read_as_a_boxs_do() {
    use helmsman_iec::Value;
    let mut v = view();
    v.io_map = helmsman_nodecore::iomap::IoMap::factory([192, 168, 3, 60], "rio").text;
    v.devices = vec![
        DeviceView {
            name: "rio".into(),
            state: "up",
            error: None,
            address: Some("192.168.3.60:502".into()),
        },
        DeviceView {
            name: "drive".into(),
            state: "down",
            error: Some("refused: 0x0106 ownership conflict".into()),
            address: Some("192.168.33.1:44818".into()),
        },
        DeviceView {
            name: "press".into(),
            state: "unknown",
            error: None,
            address: Some("192.168.3.71:502".into()),
        },
    ];
    v.signals = vec![
        SignalView {
            name: "estop".into(),
            dir: "in",
            value: Some(SignalValue::Bool(true)),
            quality: "good",
            point_error: None,
            sim: false,
        },
        SignalView {
            name: "pos".into(),
            dir: "in",
            value: Some(SignalValue::Int(-70_000)),
            quality: "stale",
            point_error: Some("refused: 0x0106 ownership conflict".into()),
            sim: false,
        },
        SignalView {
            name: "level".into(),
            dir: "in",
            value: Some(SignalValue::Real(12.25)),
            quality: "good",
            point_error: None,
            sim: false,
        },
        SignalView {
            name: "whole".into(),
            dir: "out",
            value: Some(SignalValue::Real(3.0)),
            quality: "good",
            point_error: None,
            sim: false,
        },
        SignalView {
            name: "nan".into(),
            dir: "in",
            value: Some(SignalValue::Real(f64::NAN)),
            quality: "good",
            point_error: None,
            sim: false,
        },
    ];
    let mut s = BoxState::new();
    s.apply(Msg::Got(Fetch::Devices, Ok(api::devices(&v).to_string())), 1.0);
    let seen: Vec<(&str, &str, Option<&str>)> = s
        .devices
        .iter()
        .map(|d| (d.name.as_str(), d.state.as_str(), d.error.as_deref()))
        .collect();
    assert_eq!(
        seen,
        [
            ("rio", "up", None),
            ("drive", "down", Some("refused: 0x0106 ownership conflict")),
            ("press", "unknown", None)
        ]
    );
    assert_eq!(s.devices[1].address.as_deref(), Some("192.168.33.1:44818"));

    s.apply(Msg::Opened(Stream::Values), 1.1);
    s.apply(
        Msg::Event(Stream::Values, "values".into(), api::values_event(&v).to_string()),
        1.2,
    );
    assert_eq!(s.signals.len(), 5);
    assert_eq!(s.signals[0].value, Some(Value::Bool(true)));
    assert_eq!(s.signals[1].value, Some(Value::Int(-70_000)));
    assert_eq!(s.signals[1].quality, "stale");
    assert_eq!(s.signals[2].value, Some(Value::Real(12.25)));
    assert_eq!(
        s.signals[3].value,
        Some(Value::Real(3.0)),
        "a whole real stays a real"
    );
    assert_eq!(
        s.signals[4].value, None,
        "a real that is not a number is no value"
    );

    // The map reply carries the points' addresses beside the text; a
    // reader that does not know the field takes the text as before.
    let reply = api::io_map(&v);
    assert_eq!(reply["image"][0]["address"], "%IX0.0");
    s.apply(Msg::Got(Fetch::IoMap, Ok(reply.to_string())), 1.3);
    assert_eq!(s.io_map.as_deref(), Some(v.io_map.as_str()));
    assert!(s.problem.is_none());
}

/// What the page sends for an edited module, as the node's router reads it.
pub(crate) fn routed(q: &crate::box_projects::PReq, token: &str) -> helmsman_nodecore::router::Outcome {
    use helmsman_nodecore::http::{Read, parse};
    let settings = Settings {
        token: "bench-token-2026".into(),
        ..Settings::default()
    };
    let body = q.body.clone().unwrap_or_default();
    let (name, value) = crate::node_token::header(&crate::node_token::clean(token).unwrap());
    let mut raw = format!(
        "{} {} HTTP/1.1\r\nHost: node\r\n{name}: {value}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\r\n",
        q.method,
        q.url,
        q.ctype,
        body.len()
    )
    .into_bytes();
    raw.extend_from_slice(&body);
    match parse(&raw).expect("a whole request") {
        Read::Done(r, _) => {
            // A P4 Skipper: it checks a map's devices before saving it.
            let mut v = view();
            v.check = Some(helmsman_nodecore::check::Check::default());
            helmsman_nodecore::router::handle(&r, &v, &settings)
        }
        Read::Incomplete => panic!("incomplete"),
    }
}

const OLD: &str = "PROGRAM drive\nVAR slew : DINT; END_VAR\nslew := 0;\nEND_PROGRAM\n";
const NEW: &str = "PROGRAM drive\nVAR slew : DINT; END_VAR\nslew := 5000;\nEND_PROGRAM\n";

/// Nick 2026-11-24 ("It's running but I can't make any changes"): a module
/// edited on a Skipper's page reaches the Skipper's own router as exactly
/// that program, under the token, and a 201 makes it what runs here too.
#[test]
fn an_edited_module_reaches_the_skippers_router_and_becomes_what_runs() {
    use crate::box_projects::{Answer, BoxProjects, Deploy, PCall};
    use helmsman_nodecore::router::{Effect, Outcome, deployed};
    let mut p = BoxProjects::default();
    p.available = Some(false);
    p.track_module("drive", OLD);
    p.module.as_mut().unwrap().text = NEW.into();
    assert!(p.module.as_ref().unwrap().dirty());
    p.deploy_module();
    assert_eq!(p.deploy, Deploy::Deploying);
    let reqs = p.poll();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    let q = &reqs[0];
    assert_eq!((q.method, q.url.as_str()), ("PUT", "/api/modules/drive"));
    match routed(q, "bench-token-2026") {
        Outcome::Effect(Effect::Deploy { name, source }) => {
            assert_eq!(name, "drive");
            assert_eq!(source, NEW, "the node compiles the edited text, byte for byte");
        }
        other => panic!("not a deploy: {other:?}"),
    }
    let Outcome::Reply(r) = routed(q, "bench-token-2025") else {
        panic!("a wrong token is refused")
    };
    assert_eq!(r.status, 401);
    // Pressing again while one is on its way sends nothing more.
    p.deploy_module();
    assert_eq!(p.poll().len(), 0);

    let ok = deployed("drive", NEW.len());
    p.answer(
        PCall::DeployModule("drive".into()),
        &Answer {
            status: ok.status,
            retry_after: None,
            body: String::from_utf8(ok.body.clone()).unwrap(),
        },
    );
    assert!(matches!(p.deploy, Deploy::Done(_)), "{:?}", p.deploy);
    assert!(p.deployed, "the module list is read again");
    let m = p.module.as_ref().unwrap();
    assert!(!m.dirty(), "what was deployed is what runs");
    // The node has no traces, so the page may re-read the old source it
    // already had: that never puts the old program back in the editor.
    p.track_module("drive", OLD);
    assert_eq!(p.module.as_ref().unwrap().text, NEW);
}

/// A program that will not compile is refused with its lines, and the
/// edits stay in the editor to fix. The module editor's deploy is a
/// `PUT /api/modules/{name}`, a route only a Skipper has (a box's route
/// list has no module PUT), so this page with no projects is a Skipper's
/// own, and its refusal is the firmware's plain one: "for a node that was
/// stopped already: its program stays stopped" (helmsman-nodecore,
/// `deploy_refused`). The page says that, never that the old version
/// keeps running. A box's answer to the same PUT is below.
#[test]
fn a_refused_module_keeps_the_edits_and_says_why() {
    use crate::box_projects::{Answer, BoxProjects, Deploy, PCall};
    use helmsman_nodecore::router::deploy_refused;
    let mut p = BoxProjects::default();
    p.available = Some(false);
    p.track_module("drive", OLD);
    p.module.as_mut().unwrap().text = "PROGRAM drive\nslew := ;\nEND_PROGRAM\n".into();
    p.deploy_module();
    let _ = p.poll();
    let no = deploy_refused(&["2:9: expected an expression".into()]);
    p.answer(
        PCall::DeployModule("drive".into()),
        &Answer {
            status: no.status,
            retry_after: None,
            body: String::from_utf8(no.body.clone()).unwrap(),
        },
    );
    let Deploy::Failed(why) = &p.deploy else {
        panic!("{:?}", p.deploy)
    };
    let low = why.to_lowercase();
    assert!(low.contains("stays stopped"), "{why}");
    assert!(!low.contains("keeps running"), "{why}");
    assert!(why.contains("2:9: expected an expression"), "{why}");
    let m = p.module.as_ref().unwrap();
    assert!(m.dirty(), "the edits stay");
    assert_eq!(m.base, OLD);
    // An empty program is not sent at all.
    p.module.as_mut().unwrap().text = "  \n".into();
    p.deploy = Deploy::Idle;
    p.deploy_module();
    assert_eq!(p.poll().len(), 0);
    assert!(matches!(p.deploy, Deploy::Failed(_)));
}

/// Edits survive a change on the box; another module replaces them.
#[test]
fn the_module_editor_follows_the_box_without_losing_edits() {
    use crate::box_projects::BoxProjects;
    let mut p = BoxProjects::default();
    p.track_module("drive", OLD);
    // Unedited: a new source on the box shows.
    p.track_module("drive", NEW);
    assert_eq!(p.module.as_ref().unwrap().text, NEW);
    // Edited: a new source on the box does not overwrite the edits.
    p.module.as_mut().unwrap().text = "PROGRAM drive\nEND_PROGRAM\n".into();
    p.track_module("drive", OLD);
    let m = p.module.as_ref().unwrap();
    assert_eq!(m.text, "PROGRAM drive\nEND_PROGRAM\n");
    assert_eq!(m.base, OLD);
    // Another module is another file.
    p.track_module("chase", "PROGRAM chase\nEND_PROGRAM\n");
    let m = p.module.as_ref().unwrap();
    assert_eq!(
        (m.name.as_str(), m.text.as_str()),
        ("chase", "PROGRAM chase\nEND_PROGRAM\n")
    );
}

/// A project open on a box, as `BoxProjects` holds it after opening.
fn opened(files: &[(&str, &str)]) -> crate::box_projects::OpenProject {
    crate::box_projects::OpenProject {
        name: "skipper_drive".into(),
        bufs: files
            .iter()
            .map(|(n, t)| {
                (
                    (*n).to_string(),
                    crate::box_projects::Buf {
                        text: (*t).into(),
                        base: (*t).into(),
                        loaded: true,
                        ..crate::box_projects::Buf::default()
                    },
                )
            })
            .collect(),
        current: Some("main.st".into()),
        runs: None,
    }
}

fn check_answer(body: &serde_json::Value) -> crate::box_projects::Answer {
    crate::box_projects::Answer {
        status: 200,
        retry_after: None,
        body: body.to_string(),
    }
}

/// The SHA-256 of `text` as lower-case hex (FIPS 180-4), for the canvas's
/// tests, which have no crate for it.
pub(crate) fn sha256(text: &str) -> String {
    use std::fmt::Write as _;
    // The fractional parts of the first 64 primes' cube roots and the
    // first eight's square roots, worked out with integers.
    fn root(p: u128, cube: bool) -> u32 {
        let (mut lo, mut hi) = (0u128, 1u128 << 36);
        let target = if cube { p << 96 } else { p << 64 };
        while hi - lo > 1 {
            let mid = u128::midpoint(lo, hi);
            let power = if cube { mid * mid * mid } else { mid * mid };
            if power <= target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        u32::try_from(lo & 0xffff_ffff).unwrap()
    }
    let primes: Vec<u128> = (2..312).filter(|n| (2..*n).all(|d| n % d != 0)).collect();
    let k: Vec<u32> = primes.iter().take(64).map(|p| root(*p, true)).collect();
    let mut h: Vec<u32> = primes.iter().take(8).map(|p| root(*p, false)).collect();
    let mut data = text.as_bytes().to_vec();
    let bits = u64::try_from(data.len()).unwrap() * 8;
    data.push(0x80);
    while data.len() % 64 != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bits.to_be_bytes());
    for block in data.chunks(64) {
        let mut w: Vec<u32> = block
            .chunks(4)
            .map(|c| u32::from_be_bytes(c.try_into().unwrap()))
            .collect();
        for t in 16..64 {
            let (x, y) = (w[t - 15], w[t - 2]);
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            w.push(w[t - 16].wrapping_add(s0).wrapping_add(w[t - 7]).wrapping_add(s1));
        }
        let mut v = h.clone();
        for t in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(k[t])
                .wrapping_add(w[t]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            v.rotate_right(1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(s0.wrapping_add(maj));
        }
        for (a, b) in h.iter_mut().zip(v) {
            *a = a.wrapping_add(b);
        }
    }
    h.iter().fold(String::new(), |mut out, x| {
        let _ = write!(out, "{x:08x}");
        out
    })
}

#[test]
fn the_tests_sha256_is_fips_180_4s() {
    for (text, want) in [
        (
            "",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            "abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
    ] {
        assert_eq!(sha256(text), want, "{text:?}");
    }
}

/// A project on the page that deploys to the Skipper whose list is `list`.
fn to_skipper(files: &[(&str, &str)], list: &str) -> crate::box_projects::BoxProjects {
    let mut p = crate::box_projects::BoxProjects::default();
    p.available = Some(true);
    p.open = Some(opened(files));
    p.to_node = true;
    p.node_map = Some(list.into());
    p
}

/// A box's 201 to the replay `q`: of the list it was given, on recorded
/// values, every module run and no fault.
fn replayed(q: &crate::box_projects::PReq) -> crate::box_projects::Answer {
    let body: serde_json::Value = serde_json::from_slice(q.body.as_deref().unwrap()).unwrap();
    let hash = body["io_map"].as_str().map(sha256);
    answer(
        201,
        &serde_json::json!({"replay": 7, "io_map_sha256": hash, "stand_ins": [],
            "recorded_inputs": [],
            "every_module_ran": true, "faults": []}),
    )
}

/// `p`'s deploy from its start, the box answering as it does (`check` to
/// its check, `replay` to its replay) and each read of the Skipper's list
/// (`GET /api/io_map`, before each write) answered as a Skipper with the
/// list `list` answers it, until the page asks the Skipper for anything
/// else or nothing more: what it asks the Skipper, and how many replays it
/// asked for. The box's calls are the box's.
fn deployed(
    p: &mut crate::box_projects::BoxProjects,
    list: &str,
    check: &serde_json::Value,
    replay: impl Fn(&crate::box_projects::PReq) -> crate::box_projects::Answer,
) -> (Vec<crate::box_projects::PReq>, usize) {
    let mut v = view();
    v.io_map = list.into();
    let read = api::io_map(&v);
    let mut replays = 0;
    let first = press_deploy(p);
    p.answer(first.call, &check_answer(check));
    for _ in 0..40 {
        let (node, own): (Vec<_>, Vec<_>) = p.poll().into_iter().partition(|q| q.call.on_node());
        let (reads, node): (Vec<_>, Vec<_>) = node
            .into_iter()
            .partition(|q| q.method == "GET" && q.url == "/api/io_map");
        let read_any = !reads.is_empty();
        for q in reads {
            p.answer(q.call, &answer(200, &read));
        }
        if !node.is_empty() || (own.is_empty() && !read_any) {
            assert!(own.is_empty(), "the box is asked with the Skipper: {own:?}");
            return (node, replays);
        }
        for q in own {
            let a = match q.url.rsplit('/').next() {
                Some("check") => check_answer(check),
                Some("replay") => {
                    replays += 1;
                    replay(&q)
                }
                Some(file) if q.method == "PUT" => {
                    check_answer(&serde_json::json!({"name": file, "version": "v2", "bytes": 1}))
                }
                _ => answer(404, &serde_json::json!({"error": "not here"})),
            };
            p.answer(q.call, &a);
        }
    }
    panic!("the deploy never stopped: {:?}", p.deploy);
}

/// Deploy pressed on `p` (round 2, R1: a deploy writes to a Skipper only
/// after comparing the Skipper's list itself, so no test enters a deploy
/// part-way): the box's check of the project is what it asks first, and
/// alone. That request, for its answer.
fn press_deploy(p: &mut crate::box_projects::BoxProjects) -> crate::box_projects::PReq {
    p.deploy();
    let mut reqs = p.poll();
    assert_eq!(reqs.len(), 1, "the box's check first: {reqs:?}");
    assert!(
        matches!(&reqs[0].call, crate::box_projects::PCall::Check(n, ..) if n == "skipper_drive"),
        "the box's check first: {reqs:?}"
    );
    reqs.remove(0)
}

/// What `p` asks now, with each read of the Skipper's list (`GET
/// /api/io_map`, before each write) answered as a Skipper with the list
/// `list` answers it: the calls that are not such a read.
fn reads_answered(p: &mut crate::box_projects::BoxProjects, list: &str) -> Vec<crate::box_projects::PReq> {
    let mut v = view();
    v.io_map = list.into();
    let body = api::io_map(&v).to_string();
    let mut rest = Vec::new();
    for _ in 0..8 {
        let reqs = p.poll();
        if reqs.is_empty() {
            break;
        }
        for q in reqs {
            if q.call.on_node() && q.method == "GET" && q.url == "/api/io_map" {
                p.answer(
                    q.call.clone(),
                    &crate::box_projects::Answer {
                        status: 200,
                        retry_after: None,
                        body: body.clone(),
                    },
                );
            } else {
                rest.push(q);
            }
        }
        if !rest.is_empty() {
            break;
        }
    }
    rest
}

const FB: &str = "FUNCTION_BLOCK ramp\nVAR_INPUT x : DINT; END_VAR\nEND_FUNCTION_BLOCK\n";
const TEST: &str = "PROGRAM test_drive\nEND_PROGRAM\n";

/// Nick 2026-11-24 (the agent on a Skipper page): a page a box served
/// deploys the checked project to the Skipper it watches: the program and
/// its function blocks as one source, never the requirement tests or the
/// map, under the program's name, which the Skipper's router takes. It is
/// replayed on the box first, whether or not the box's policy asks for
/// one (2026-11-29).
#[test]
fn a_checked_project_goes_to_the_watched_skipper_as_one_program() {
    use helmsman_nodecore::router::{Effect, Outcome};
    for wants in [true, false] {
        let mut p = to_skipper(
            &[
                ("main.st", NEW),
                ("ramp.st", FB),
                ("test_drive.st", TEST),
                ("io.map", MAP_NOW),
            ],
            MAP_NOW,
        );
        // The Skipper runs this I/O list already: only the program goes.
        let (reqs, replays) = deployed(
            &mut p,
            MAP_NOW,
            &serde_json::json!({
                "ok": true, "held": [], "diagnostics": [], "warnings": [],
                "modules": [{"name": "drive", "file": "main.st"}],
                "approval": {"needs": {"replay": wants}}
            }),
            replayed,
        );
        assert_eq!(replays, 1, "replayed first; the policy asks: {wants}");
        assert_eq!(reqs.len(), 1, "the program, and no box deploy: {reqs:?}");
        let q = &reqs[0];
        assert_eq!((q.method, q.url.as_str()), ("PUT", "/api/modules/drive"));
        let Outcome::Effect(Effect::Deploy { name, source }) = routed(q, "bench-token-2026") else {
            panic!("the Skipper's router did not take it")
        };
        assert_eq!(name, "drive");
        assert!(
            source.contains("slew := 5000;") && source.contains("FUNCTION_BLOCK ramp"),
            "{source}"
        );
        assert!(
            !source.contains("test_drive"),
            "requirement tests stay on the box: {source}"
        );
        assert!(
            !source.contains("enip-io"),
            "the map is not program text: {source}"
        );
    }
}

/// What the box's lint holds is not sent; nor is a project of two programs
/// (a Skipper runs one); nothing reaches the Skipper either way.
#[test]
fn a_held_or_two_program_project_is_not_sent_to_a_skipper() {
    use crate::box_projects::Deploy;
    for (body, says) in [
        (
            serde_json::json!({"ok": true, "held": ["main.st:3:5: tick (TON) is called inside an IF"],
                "modules": [{"name": "drive"}], "approval": {"needs": {}}}),
            "called inside an IF",
        ),
        (
            serde_json::json!({"ok": true, "held": [],
                "modules": [{"name": "drive"}, {"name": "other"}], "approval": {"needs": {}}}),
            "runs one program",
        ),
    ] {
        let mut p = to_skipper(&[("main.st", NEW), ("io.map", MAP_NOW)], MAP_NOW);
        let (sent, _) = deployed(&mut p, MAP_NOW, &body, replayed);
        assert_eq!(sent.len(), 0, "{sent:?}");
        let Deploy::Failed(why) = &p.deploy else {
            panic!("{:?}", p.deploy)
        };
        assert!(why.contains(says), "{why}");
    }
}

/// A Skipper that refuses the token is the token's fault: the box's own
/// session is not ended, and the page says where the token goes.
#[test]
fn a_skipper_refusing_the_token_leaves_the_box_session_alone() {
    use crate::box_projects::{Answer, BoxProjects, Deploy, PCall};
    let mut p = BoxProjects::default();
    p.available = Some(false);
    p.track_module("drive", OLD);
    p.module.as_mut().unwrap().text = NEW.into();
    p.deploy_module();
    let _ = p.poll();
    p.answer(
        PCall::DeployModule("drive".into()),
        &Answer {
            status: 401,
            retry_after: None,
            body: r#"{"error":"a token is needed"}"#.into(),
        },
    );
    assert!(!p.ended, "the box's session is not the Skipper's token");
    let Deploy::Failed(why) = &p.deploy else {
        panic!("{:?}", p.deploy)
    };
    assert!(why.contains("token"), "{why}");
    assert!(p.module.as_ref().unwrap().dirty(), "the edits stay");
    // Only the watched node's calls go there; the box's stay at home.
    assert!(PCall::DeployModule("x".into()).on_node());
    assert!(!PCall::List.on_node());
}

/// A replay the box could not run stops a Skipper deploy: nothing is sent.
#[test]
fn a_replay_that_did_not_run_sends_nothing_to_the_skipper() {
    use crate::box_projects::Deploy;
    let mut p = to_skipper(&[("main.st", NEW), ("io.map", MAP_NOW)], MAP_NOW);
    let (sent, replays) = deployed(
        &mut p,
        MAP_NOW,
        &serde_json::json!({"ok": true, "held": [],
            "modules": [{"name": "drive"}], "approval": {"needs": {"replay": true}}}),
        |_| answer(422, &serde_json::json!({"error": "the replay faulted"})),
    );
    assert_eq!((sent.len(), replays), (0, 1), "{sent:?}");
    let Deploy::Failed(why) = &p.deploy else {
        panic!("{:?}", p.deploy)
    };
    assert!(why.contains("replay"), "{why}");
}

/// Nick 2026-11-24: "I'm also still not seeing the output visual diagram
/// of the program anywhere". A node serves no traced scans (its trace
/// stream answers 404): once that is known the program is drawn from its
/// source, compiled here for the statement table; a box that traces is
/// still waited for.
#[test]
fn a_node_without_traces_still_draws_its_program() {
    use crate::remote::Stream;
    let v = view();
    let mut s = BoxState::new();
    s.apply(Msg::Got(Fetch::Modules, Ok(api::modules(&v).to_string())), 1.0);
    let detail = api::module_detail(v.module.as_ref().unwrap());
    s.apply(
        Msg::Got(Fetch::Module("chase".into()), Ok(detail.to_string())),
        1.1,
    );
    assert!(s.lowered.is_none(), "a box may still trace: wait for it");
    s.apply(Msg::Failed(Stream::Trace), 1.2);
    let l = s.lowered.as_ref().expect("drawn from the source");
    assert_eq!(l.src, v.module.as_ref().unwrap().source);
    assert!(s.problem.is_none(), "{:?}", s.problem);
    // A source that does not compile says why and draws nothing.
    let mut s = BoxState::new();
    s.apply(Msg::Got(Fetch::Modules, Ok(api::modules(&v).to_string())), 1.0);
    let bad = serde_json::json!({ "name": "chase", "source": "PROGRAM chase\nx := ;\nEND_PROGRAM\n" });
    s.apply(Msg::Got(Fetch::Module("chase".into()), Ok(bad.to_string())), 1.1);
    s.apply(Msg::Failed(Stream::Trace), 1.2);
    assert!(s.lowered.is_none());
    assert!(
        s.problem
            .as_deref()
            .is_some_and(|p| p.starts_with("cannot draw chase")),
        "{:?}",
        s.problem
    );
}

const MAP_NOW: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin moving bool drive in:0.1\n";
const MAP_NEW: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin moving bool drive in:0.1\ndevice moxa modbus-tcp 192.168.33.60 unit=1\nin  di0 bool moxa di:0\n";

fn answer(status: u16, body: &serde_json::Value) -> crate::box_projects::Answer {
    crate::box_projects::Answer {
        status,
        retry_after: None,
        body: body.to_string(),
    }
}

/// A project whose I/O list differs from the Skipper's, checked and
/// replayed on the box at page time 10 s; what it then asks the Skipper.
fn checked_with_new_map() -> (crate::box_projects::BoxProjects, Vec<crate::box_projects::PReq>) {
    let mut p = to_skipper(&[("main.st", NEW), ("io.map", MAP_NEW)], MAP_NOW);
    p.tick(10.0);
    let (reqs, replays) = deployed(
        &mut p,
        MAP_NOW,
        &serde_json::json!({"ok": true, "held": [],
            "modules": [{"name": "drive"}], "approval": {"needs": {"replay": true}}}),
        replayed,
    );
    assert_eq!(replays, 1, "{:?}", p.deploy);
    (p, reqs)
}

/// Nick 2026-11-24: the Agent's change to the I/O list never reached the
/// Skipper. Deploy now sends it first: the Skipper checks every device of
/// it, the page saves it once the check passed, waits for the Skipper to
/// restart on it, then sends the program (again, if the Skipper is still
/// restarting).
#[test]
fn a_changed_io_list_is_checked_and_saved_on_the_skipper_before_the_program() {
    use crate::box_projects::Deploy;
    use helmsman_nodecore::router::{Effect, Outcome};
    // Each answer is given to the call the page made.
    let (mut p, reqs) = checked_with_new_map();
    assert_eq!(reqs.len(), 1, "the map first, no program yet: {reqs:?}");
    assert_eq!(
        (reqs[0].method, reqs[0].url.as_str()),
        ("POST", "/api/io_map/check")
    );
    assert!(reqs[0].call.on_node());
    match routed(&reqs[0], "bench-token-2026") {
        Outcome::Effect(Effect::CheckIoMap { text, .. }) => assert_eq!(text, MAP_NEW),
        other => panic!("the Skipper's router did not take the check: {other:?}"),
    }
    assert!(p.deploy.busy());
    p.answer(
        reqs[0].call.clone(),
        &answer(202, &serde_json::json!({"checking": true})),
    );
    p.tick(10.5);
    assert!(p.poll().is_empty(), "read a second later, not at once");
    p.tick(11.1);
    let reqs = p.poll();
    assert_eq!(
        (reqs[0].method, reqs[0].url.as_str()),
        ("GET", "/api/io_map/check")
    );
    p.answer(
        reqs[0].call.clone(),
        &answer(200, &serde_json::json!({"state": "running", "text": MAP_NEW})),
    );
    p.tick(12.2);
    let reqs = p.poll();
    p.answer(
        reqs[0].call.clone(),
        &answer(200, &serde_json::json!({"state": "done", "may_save": true, "passed": true, "text": MAP_NEW,
            "devices": [{"name": "moxa", "address": "192.168.33.60:502", "state": "answered", "error": null}]})),
    );
    let reqs = reads_answered(&mut p, MAP_NOW);
    assert_eq!(reqs.len(), 1);
    assert_eq!((reqs[0].method, reqs[0].url.as_str()), ("PUT", "/api/io_map"));
    let body: serde_json::Value = serde_json::from_slice(reqs[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["text"], MAP_NEW);
    p.answer(
        reqs[0].call.clone(),
        &answer(200, &serde_json::json!({"saved": true, "restarting": true})),
    );
    p.tick(15.0);
    assert!(p.poll().is_empty(), "the Skipper is restarting");
    p.tick(20.3);
    let reqs = reads_answered(&mut p, MAP_NEW);
    assert_eq!(
        (reqs[0].method, reqs[0].url.as_str()),
        ("PUT", "/api/modules/drive")
    );
    // Not up yet: tried again shortly.
    p.answer(reqs[0].call.clone(), &answer(0, &serde_json::json!(null)));
    assert!(p.deploy.busy());
    p.tick(22.4);
    let reqs = reads_answered(&mut p, MAP_NEW);
    assert_eq!(
        (reqs[0].method, reqs[0].url.as_str()),
        ("PUT", "/api/modules/drive")
    );
    let ok = helmsman_nodecore::router::deployed("drive", NEW.len());
    p.answer(
        reqs[0].call.clone(),
        &answer(ok.status, &serde_json::from_slice(&ok.body).unwrap()),
    );
    assert!(matches!(p.deploy, Deploy::Done(_)), "{:?}", p.deploy);
}

/// A device the Skipper cannot reach stops the deploy: the I/O list is not
/// saved, no program is sent, and the page names the device and why.
#[test]
fn a_device_that_does_not_answer_stops_the_deploy_and_is_named() {
    use crate::box_projects::Deploy;
    let (mut p, reqs) = checked_with_new_map();
    p.answer(reqs[0].call.clone(), &answer(202, &serde_json::json!({})));
    p.tick(11.1);
    let reqs = p.poll();
    p.answer(
        reqs[0].call.clone(),
        &answer(200, &serde_json::json!({"state": "done", "may_save": false, "passed": false, "text": MAP_NEW,
            "devices": [
                {"name": "drive", "address": "192.168.33.1:44818", "state": "answered", "error": null},
                {"name": "moxa", "address": "192.168.33.60:502", "state": "error", "error": "connect timed out"}]})),
    );
    let Deploy::Failed(why) = &p.deploy else {
        panic!("{:?}", p.deploy)
    };
    assert!(
        why.contains("moxa (192.168.33.60:502): connect timed out"),
        "{why}"
    );
    assert!(!why.contains("drive ("), "{why}");
    for t in [12.0, 20.0, 40.0] {
        p.tick(t);
        assert!(p.poll().is_empty(), "nothing more is sent");
    }
}

/// The Skipper already runs the project's I/O list: only the program goes.
#[test]
fn an_unchanged_io_list_is_not_sent_again() {
    let mut p = to_skipper(&[("main.st", NEW), ("io.map", MAP_NOW)], &format!("{MAP_NOW}\n"));
    let (reqs, replays) = deployed(
        &mut p,
        &format!("{MAP_NOW}\n"),
        &serde_json::json!({"ok": true, "held": [],
            "modules": [{"name": "drive"}], "approval": {"needs": {"replay": true}}}),
        replayed,
    );
    assert_eq!(replays, 1, "{:?}", p.deploy);
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(
        (reqs[0].method, reqs[0].url.as_str()),
        ("PUT", "/api/modules/drive")
    );
}

/// Nick 2026-11-24, at 0:54 of his recording: "the replay cannot run:
/// modules do not fit together: drive: port SEEN: no signal of that name".
/// For a Skipper the page says it in plain words and sends nothing.
#[test]
fn a_replay_refused_for_a_port_without_a_signal_says_so_plainly() {
    use crate::box_projects::Deploy;
    let mut p = to_skipper(&[("main.st", NEW), ("io.map", MAP_NOW)], MAP_NOW);
    let (sent, _) = deployed(
        &mut p,
        MAP_NOW,
        &serde_json::json!({"ok": true, "held": [],
            "modules": [{"name": "drive"}], "approval": {"needs": {"replay": true}}}),
        |_| {
            answer(
                422,
                &serde_json::json!({"changed": false,
                    "error": "the replay cannot run: modules do not fit together: drive: port SEEN: no signal of that name"}),
            )
        },
    );
    assert_eq!(sent.len(), 0, "{sent:?}");
    let Deploy::Failed(why) = &p.deploy else {
        panic!("{:?}", p.deploy)
    };
    assert_eq!(
        why,
        "Not deployed: seen is not in the I/O list. Add it to the I/O list, or declare it under VAR in the program."
    );
    p.tick(100.0);
    assert_eq!(p.poll().len(), 0);
}

/// Whether a Skipper keeps a stop over a restart is what its `GET
/// /api/node` says, and no unless that is `true`: older firmware has no
/// such field, and another Skipper may answer at the same address next.
#[test]
fn a_skipper_keeps_a_stop_only_if_it_says_so() {
    use crate::box_projects::Answer;
    use crate::skipper_clock::SkipperClock;

    let says = |clock: &mut SkipperClock, body: String| {
        let a = Answer {
            status: 200,
            retry_after: None,
            body,
        };
        clock.node_info(&a, 0.0, 1_795_701_807_000, false);
        clock.keeps_stop()
    };
    let node = |keeps_stop| {
        let v = NodeView { keeps_stop, ..view() };
        api::node(&v, &Settings::default())
    };
    let mut clock = SkipperClock::default();
    assert!(!clock.keeps_stop(), "not read yet");
    assert!(says(&mut clock, node(true).to_string()));
    assert!(!says(&mut clock, node(false).to_string()));

    let mut older = node(true);
    older.as_object_mut().unwrap().remove("keeps_stop");
    let mut others = vec![older.to_string(), "{}".to_string()];
    for odd in ["null", "1", "\"true\"", "[true]", "{\"keeps_stop\": true}"] {
        let mut j = node(true);
        j["keeps_stop"] = serde_json::from_str(odd).unwrap();
        others.push(j.to_string());
    }
    for body in others {
        assert!(says(&mut clock, node(true).to_string()));
        assert!(!says(&mut clock, body.clone()), "{body}");
    }

    // The page stops watching: what the last Skipper said is gone.
    assert!(says(&mut clock, node(true).to_string()));
    let _ = clock.step(1.0, false);
    assert!(!clock.keeps_stop());
}

/// Only a valid node info is believed (v2 brief: true "only when the latest
/// valid 200 had JSON true"). Every `GET /api/node` carries `uptime_ms`; a
/// 200 without it, or with one that is not a count, is not a node info
/// (something else at that address, a proxy's page) and must not tell the
/// page a Stop is kept. Saying so when it is not is the unsafe way round.
#[test]
fn a_skipper_keeps_a_stop_only_if_a_whole_node_info_says_so() {
    use crate::box_projects::Answer;
    use crate::skipper_clock::SkipperClock;

    let says = |clock: &mut SkipperClock, body: String| {
        let a = Answer {
            status: 200,
            retry_after: None,
            body,
        };
        clock.node_info(&a, 0.0, 1_795_701_807_000, false);
        clock.keeps_stop()
    };
    let whole = || {
        api::node(
            &NodeView {
                keeps_stop: true,
                ..view()
            },
            &Settings::default(),
        )
    };
    let mut clock = SkipperClock::default();
    assert!(says(&mut clock, whole().to_string()));
    let mut no_uptime = whole();
    no_uptime.as_object_mut().unwrap().remove("uptime_ms");
    let mut bodies = vec![no_uptime.to_string(), r#"{"keeps_stop": true}"#.to_string()];
    for odd in ["null", "\"100000\"", "-1", "1.5", "[1]"] {
        let mut j = whole();
        j["uptime_ms"] = serde_json::from_str(odd).unwrap();
        bodies.push(j.to_string());
    }
    for body in bodies {
        let mut fresh = SkipperClock::default();
        assert!(!says(&mut fresh, body.clone()), "a fresh page believed {body}");
        assert!(says(&mut clock, whole().to_string()));
        assert!(!says(&mut clock, body.clone()), "after a whole one: {body}");
    }
}

/// An answer that is not a 200 says nothing about the Skipper: the flag is
/// what "the latest valid 200" said (v2 brief), true or false, and false
/// before any. Stopping the watch still clears it.
#[test]
fn an_answer_that_is_not_a_200_leaves_keeps_stop_as_it_was() {
    use crate::box_projects::Answer;
    use crate::skipper_clock::SkipperClock;

    let answer = |clock: &mut SkipperClock, status: u16, body: String| {
        let a = Answer {
            status,
            retry_after: None,
            body,
        };
        clock.node_info(&a, 0.0, 1_795_701_807_000, false);
        clock.keeps_stop()
    };
    let node = |keeps_stop| api::node(&NodeView { keeps_stop, ..view() }, &Settings::default()).to_string();
    let others = [500, 503, 502, 404, 401, 204, 0];
    for status in others {
        let mut clock = SkipperClock::default();
        assert!(!answer(&mut clock, status, node(true)), "{status} before any 200");
        assert!(answer(&mut clock, 200, node(true)));
        assert!(answer(&mut clock, status, node(false)), "{status} after true");
        assert!(
            answer(&mut clock, status, String::new()),
            "{status} after true, no body"
        );
        assert!(!answer(&mut clock, 200, node(false)));
        assert!(!answer(&mut clock, status, node(true)), "{status} after false");
    }
    let mut clock = SkipperClock::default();
    assert!(answer(&mut clock, 200, node(true)));
    assert!(answer(&mut clock, 503, String::new()));
    let _ = clock.step(1.0, false);
    assert!(!clock.keeps_stop(), "the watch ended");
}

/// What the page says when a module deploy is refused with `reply`, on a
/// page that deploys to a Skipper (`to_node`) or not, and whether the edits
/// stayed in the editor.
fn refused_module(to_node: bool, reply: &helmsman_nodecore::http::Response) -> (String, bool) {
    use crate::box_projects::{Answer, BoxProjects, Deploy, PCall};
    let mut p = BoxProjects::default();
    p.available = Some(false);
    p.to_node = to_node;
    p.track_module("drive", OLD);
    p.module.as_mut().unwrap().text = "PROGRAM drive\nslew := ;\nEND_PROGRAM\n".into();
    p.deploy_module();
    let _ = p.poll();
    p.answer(
        PCall::DeployModule("drive".into()),
        &Answer {
            status: reply.status,
            retry_after: None,
            body: String::from_utf8(reply.body.clone()).unwrap(),
        },
    );
    let Deploy::Failed(why) = &p.deploy else {
        panic!("refused: {:?}", p.deploy)
    };
    (why.clone(), p.module.as_ref().unwrap().dirty())
}

/// K2 after #761 (docs/EDGE.md, "A program that does not compile"): a
/// Skipper that refuses a program says what became of the one it had, and
/// the page says that, never that the old version keeps running. A
/// stopped Skipper's program stays stopped; a running one's was stopped
/// for a new list, or started again from its beginning; one that could
/// not be loaded again leaves no program.
#[test]
fn a_skipper_refusing_a_module_is_reported_as_the_skipper_says() {
    use helmsman_nodecore::router::{deploy_refused, deploy_refused_after, deploy_refused_unloaded};
    let errs = vec!["2:9: expected an expression".to_string()];
    for (what, reply, words) in [
        ("a stopped Skipper", deploy_refused(&errs), &["stopped"][..]),
        (
            "stopped for a new list",
            deploy_refused_after("drive", &errs, "stopped"),
            &["stopped"][..],
        ),
        (
            "started again",
            deploy_refused_after("drive", &errs, "running"),
            &["running", "beginning"][..],
        ),
        (
            "nothing loaded again",
            deploy_refused_unloaded(&errs),
            &["not deployed (no program is loaded on the skipper now"][..],
        ),
    ] {
        let (why, dirty) = refused_module(true, &reply);
        let low = why.to_lowercase();
        assert!(!low.contains("keeps running"), "{what}: {why}");
        for w in words {
            assert!(low.contains(w), "{what}: says {w}: {why}");
        }
        assert!(why.contains("2:9: expected an expression"), "{what}: {why}");
        assert!(dirty, "{what}: the edits stay");
        if what == "nothing loaded again" {
            assert!(!low.contains("program is stopped"), "{what}: {why}");
        }
    }
}

/// R-4 (review of the salvage, round 3). The module editor's deploy only
/// ever reaches a Skipper (a box has no module PUT), so every failure of
/// it is a Skipper's, and none says the old version keeps running: each
/// says what the Skipper's router means by it (helmsman-nodecore
/// router.rs, `refusal`, `deploy_source`, `not_finished`, `cancelled`).
/// A 503: nothing was changed, try again when it is back or done. The
/// 409 for an unusable list: nothing was changed and the stored list
/// cannot run, so nothing starts. A 400: nothing was changed. A 504: it
/// may still happen. A Stop that came first: the program is stopped.
#[test]
fn every_module_refusal_a_skipper_gives_says_what_the_skipper_means() {
    use helmsman_nodecore::http::Response;
    use helmsman_nodecore::router::{cancelled, not_finished, refused};
    use helmsman_nodecore::sequence::Refused;
    let cases: Vec<(&str, Response, &[&str])> = vec![
        (
            "busy",
            refused(Refused::Busy),
            &["nothing was changed", "try again"],
        ),
        (
            "restarting",
            refused(Refused::Restarting),
            &["nothing was changed", "try again"],
        ),
        (
            "updating",
            refused(Refused::Updating),
            &["nothing was changed", "try again"],
        ),
        (
            "list unusable",
            refused(Refused::MapUnusable),
            &["nothing was changed", "nothing starts"],
        ),
        (
            "not JSON",
            Response::error(400, "body is not JSON"),
            &["nothing was changed"],
        ),
        (
            "bad name",
            Response::error(400, "module name: letters, digits, '_' and '-', up to 32"),
            &["nothing was changed"],
        ),
        ("not in time", not_finished("deploy"), &["may still happen"]),
        ("a Stop first", cancelled("deploy"), &["stopped"]),
    ];
    for (what, reply, words) in &cases {
        for to_node in [false, true] {
            let (why, dirty) = refused_module(to_node, reply);
            let low = why.to_lowercase();
            assert!(
                !low.contains("keeps running"),
                "{what} ({}), to_node {to_node}: {why}",
                reply.status
            );
            for w in *words {
                assert!(
                    low.contains(w),
                    "{what} ({}), to_node {to_node}: says {w:?}: {why}",
                    reply.status
                );
            }
            assert!(dirty, "{what}: the edits stay");
        }
    }
}

/// N4 (review round 2). A 503 to a module deploy whose words are not the
/// busy refusal's, nor restarting nor updating (older firmware: "the scan
/// loop did not take the program in time", after which the program may
/// still run later), shows the Skipper's own words and never claims that
/// nothing was changed.
#[test]
fn an_unknown_503_to_a_module_deploy_shows_the_skippers_words_and_claims_nothing() {
    let words = "the scan loop did not take the program in time";
    let reply = helmsman_nodecore::http::Response::error(503, words);
    for to_node in [false, true] {
        let (why, dirty) = refused_module(to_node, &reply);
        let low = why.to_lowercase();
        assert!(
            why.contains(words),
            "to_node {to_node}: the Skipper's words: {why}"
        );
        assert!(!low.contains("nothing was changed"), "to_node {to_node}: {why}");
        assert!(
            !low.contains("busy"),
            "to_node {to_node}: not the busy refusal: {why}"
        );
        assert!(!low.contains("keeps running"), "to_node {to_node}: {why}");
        assert!(dirty, "to_node {to_node}: the edits stay");
    }
}

/// A box has no module PUT: it answers the editor's deploy with its own
/// error (`{"error": "method not allowed"}`, 405, as its router answers
/// any method a path does not take). Nothing was changed on the box, so
/// the page says the deploy did not happen with the box's words, and
/// never speaks of a Skipper or of a program stopped.
#[test]
fn a_box_answering_the_module_deploy_is_never_taken_for_a_skipper() {
    for (status, words) in [(405, "method not allowed"), (404, "no such resource")] {
        let reply = helmsman_nodecore::http::Response::json(status, &serde_json::json!({ "error": words }));
        for to_node in [false, true] {
            let (why, dirty) = refused_module(to_node, &reply);
            let low = why.to_lowercase();
            if !to_node {
                assert!(!low.contains("skipper"), "{status}: a box's page: {why}");
            }
            assert!(!low.contains("stopped"), "{status}, to_node {to_node}: {why}");
            assert!(
                why.contains(words),
                "{status}, to_node {to_node}: the box's words: {why}"
            );
            assert!(low.contains("not deployed"), "{status}, to_node {to_node}: {why}");
            assert!(dirty, "{status}: the edits stay");
        }
    }
}

/// Whatever the page takes itself to be, a refusal whose reply says the
/// program is stopped is never reported as the old version running: on a
/// Skipper's own page (the module editor, no projects) the page set no
/// `to_node`, and "the old version keeps running" beside the Skipper's
/// "stays stopped" tells the engineer the opposite of what happened.
#[test]
fn a_refusal_whose_reply_says_stopped_is_never_called_running() {
    use helmsman_nodecore::router::{deploy_refused_after, deploy_refused_unloaded};
    let errs = vec!["2:9: expected an expression".to_string()];
    for (what, reply) in [
        (
            "stopped for a new list",
            deploy_refused_after("drive", &errs, "stopped"),
        ),
        ("nothing loaded again", deploy_refused_unloaded(&errs)),
    ] {
        for to_node in [false, true] {
            let (why, _) = refused_module(to_node, &reply);
            assert!(
                !why.to_lowercase().contains("keeps running"),
                "{what}, to_node {to_node}: {why}"
            );
        }
    }
}
