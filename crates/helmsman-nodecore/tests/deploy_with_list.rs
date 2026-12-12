//! J0 (decided 2026-11-30): a program and its I/O list go to the Skipper
//! in ONE request, taken only if the Skipper's list is still the one the
//! caller last saw. After a list change the Skipper comes back stopped
//! until Run (`sequence.rs`). The page (#684) is built against this.
//!
//! `POST /api/deploy`, with the token, a JSON object of exactly:
//!
//! - `name`: the module name, by the rules of `PUT /api/modules/{name}`;
//! - `source`: the program;
//! - `io_map`: the list to run it on, the whole text;
//! - `base_io_map_sha256`: the SHA-256 of the list the caller last saw, 64
//!   lowercase hex digits. `GET /api/io_map` gives it as `sha256`, of
//!   exactly its `text`.
//!
//! Replies:
//!
//! - 400: not that object (not JSON, a field missing, of another type, or
//!   unknown; a base that is not 64 lowercase hex digits; a bad name).
//! - 412: the Skipper's list is not the one the caller saw. Nothing is
//!   changed. The body has `error` and the list's `io_map_sha256` now.
//! - The same list as the Skipper's: exactly `PUT /api/modules/{name}`
//!   with `source` (a deploy that runs, as before).
//! - Another list: refused as `PUT /api/io_map` would refuse that text
//!   (422 for a list that does not read or is not for this board, 409 for
//!   one not checked), 413 when program and list do not fit one record,
//!   else the step machine's `Ask::DeployMap`
//!   (`Effect::DeployMap { name, source, io_map }`), answered by
//!   `deployed_on_map`: 202, `restarting: true`, `status.state` "stopped",
//!   and the new list's `io_map_sha256`. A program that does not compile
//!   is the deploy's 422 (`deploy_refused`), with nothing changed.

use helmsman_nodecore::api::{ModuleView, NodeView, State};
use helmsman_nodecore::check::{Check, Verdict};
use helmsman_nodecore::http::{self, Read, Request, Response};
use helmsman_nodecore::iomap;
use helmsman_nodecore::program::{SLOT_LEN, encode};
use helmsman_nodecore::router::{Effect, Outcome, deployed_on_map, handle};
use helmsman_nodecore::settings::Settings;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

const ONE: &str = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n";
const NEW: &str = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\nout lamp bool rio coil:0\n";
const TWO: &str = "\
device rio modbus-tcp 192.168.3.60
device bench modbus-tcp 192.168.3.10:1502
in estop bool rio di:0
out lamp bool bench coil:0
";
const SRC: &str = "PROGRAM press\nEND_PROGRAM\n";
const TOKEN: &str = "Authorization: Bearer tok\r\n";

fn sha(text: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::new();
    for b in &Sha256::digest(text.as_bytes()) {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 15)]));
    }
    out
}

fn view(io_map: &str, state: Option<State>) -> NodeView {
    NodeView {
        module: state.map(|state| ModuleView {
            name: "press".into(),
            scan_ms: 10.0,
            state,
            scans: 1,
            overruns: 0,
            last_overrun_ms_ago: None,
            timing: None,
            source: SRC.into(),
        }),
        signals: Vec::new(),
        devices: Vec::new(),
        seq: 3,
        at_ms: 95_000,
        uptime_ms: 100_000,
        clock_offset_ms: None,
        heap_used: 0,
        heap_peak: 0,
        heap_size: 0,
        heap_external: None,
        mac: [0x02, 0, 0, 0, 0, 1],
        ip: Some([192, 168, 33, 56]),
        link_up: true,
        version: "test",
        board: "test",
        io_map: io_map.into(),
        shares: Vec::new(),
        one_block: false,
        check: None,
        firmware: None,
        keeps_stop: true,
        stopped: None,
        map_error: None,
    }
}

fn node() -> Settings {
    Settings {
        token: "tok".into(),
        ..Settings::default()
    }
}

fn request(method: &str, path: &str, auth: &str, body: &str) -> Request {
    let text = format!(
        "{method} {path} HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{path}: {other:?}"),
    }
}

fn deploy(v: &NodeView, auth: &str, body: &Json) -> Outcome {
    handle(
        &request("POST", "/api/deploy", auth, &body.to_string()),
        v,
        &node(),
    )
}

fn ask(name: &str, source: &str, io_map: &str, base: &str) -> Json {
    json!({ "name": name, "source": source, "io_map": io_map, "base_io_map_sha256": base })
}

fn reply(o: &Outcome) -> &Response {
    match o {
        Outcome::Reply(r) => r,
        other => panic!("not a reply: {other:?}"),
    }
}

fn body(r: &Response) -> Json {
    serde_json::from_slice(&r.body).unwrap()
}

#[test]
fn the_list_is_given_with_its_sha256() {
    for text in [ONE, TWO, "", "device\n"] {
        let r = handle(&request("GET", "/api/io_map", "", ""), &view(text, None), &node());
        let j = body(reply(&r));
        assert_eq!(j["text"], text);
        assert_eq!(j["sha256"], sha(text), "{j}");
    }
    assert_eq!(
        sha(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn a_new_list_with_the_list_last_seen_is_one_deploy_on_it() {
    for state in [
        Some(State::Running),
        Some(State::Stopped),
        Some(State::Faulted("x".into())),
        None,
    ] {
        let v = view(ONE, state.clone());
        let got = deploy(&v, TOKEN, &ask("press", SRC, NEW, &sha(ONE)));
        let want = Effect::DeployMap {
            name: "press".into(),
            source: SRC.into(),
            io_map: NEW.into(),
        };
        assert_eq!(got, Outcome::Effect(want), "{state:?}");
        // Another name than what is loaded: a deploy names what it loads.
        let got = deploy(&v, TOKEN, &ask("other", SRC, NEW, &sha(ONE)));
        assert!(matches!(got, Outcome::Effect(Effect::DeployMap { ref name, .. }) if name == "other"));
    }
}

/// The list changed since the caller saw it: refused, nothing changes,
/// and the reply says what the list is now. Also when the caller's new list
/// happens to be the Skipper's.
#[test]
fn a_list_changed_since_it_was_seen_is_refused_and_changes_nothing() {
    let v = view(ONE, Some(State::Running));
    let mut flipped = sha(ONE).into_bytes();
    flipped[63] = if flipped[63] == b'0' { b'1' } else { b'0' };
    let flipped = String::from_utf8(flipped).unwrap();
    for base in [sha(NEW), sha(""), flipped, "0".repeat(64)] {
        for list in [NEW, ONE, "device\n"] {
            let got = deploy(&v, TOKEN, &ask("press", SRC, list, &base));
            let r = reply(&got);
            assert_eq!(r.status, 412, "{base}, {list:?}");
            let j = body(r);
            assert!(j["error"].as_str().is_some_and(|e| !e.trim().is_empty()), "{j}");
            assert_eq!(j["io_map_sha256"], sha(ONE), "{j}");
        }
    }
}

/// With the same list it is the deploy there always was, refusals and all
/// (an unusable stored list among them).
#[test]
fn the_same_list_is_the_deploy_of_put_modules() {
    let mut bad = view("device\n", Some(State::Stopped));
    bad.map_error = Some("line 1: a device needs a name".into());
    for v in [
        view(ONE, Some(State::Running)),
        view(ONE, None),
        view("", None),
        bad,
    ] {
        for name in ["press", "PRESS", "a-b_c", "x", &"x".repeat(32)] {
            let via_put = handle(
                &request("PUT", &format!("/api/modules/{name}"), TOKEN, SRC),
                &v,
                &node(),
            );
            let got = deploy(&v, TOKEN, &ask(name, SRC, &v.io_map, &sha(&v.io_map)));
            match (&via_put, &got) {
                (Outcome::Reply(a), Outcome::Reply(b)) => assert_eq!(a.status, b.status, "{name}"),
                _ => assert_eq!(got, via_put, "{name}, {:?}", v.io_map),
            }
        }
    }
}

/// A new list is held to what `PUT /api/io_map` holds a list to: it reads,
/// it is for this board, and on a board that checks, it was checked.
#[test]
fn a_new_list_is_taken_only_where_put_io_map_would_take_it() {
    let checked = |text: &str, ok: bool, running: bool| {
        let mut c = Check::begin(&iomap::parse(text).unwrap());
        for k in 0..c.rows.len() {
            let verdict = if ok {
                Verdict::Answered { ms: 3 }
            } else {
                Verdict::Failed("no answer".into())
            };
            c.set(k, verdict);
        }
        if !running {
            c.finish(99_000);
        }
        c
    };
    let checks = [
        None,
        Some(Check::default()),
        Some(checked(NEW, true, false)),
        Some(checked(NEW, false, false)),
        Some(checked(NEW, true, true)),
        Some(checked(TWO, true, false)),
    ];
    for check in checks {
        for one_block in [false, true] {
            let mut v = view(ONE, Some(State::Running));
            (v.check, v.one_block) = (check.clone(), one_block);
            for list in [NEW, TWO, "device\n", "", "\0", "device rio nosuch 1.2.3.4\n"] {
                let put = handle(&request("PUT", "/api/io_map", TOKEN, list), &v, &node());
                let got = deploy(&v, TOKEN, &ask("press", SRC, list, &sha(ONE)));
                let what = format!("{list:?}, one block {one_block}, {check:?}");
                match put {
                    Outcome::Reply(r) => {
                        assert!(r.status >= 400, "{what}");
                        assert_eq!(reply(&got).status, r.status, "{what}");
                    }
                    Outcome::Effect(Effect::SaveIoMap { .. }) => {
                        assert!(
                            matches!(got, Outcome::Effect(Effect::DeployMap { .. })),
                            "{what}: {got:?}"
                        );
                    }
                    other => panic!("{what}: {other:?}"),
                }
            }
        }
    }
}

/// Program and list are one record; what does not fit is refused before
/// anything is touched.
#[test]
fn a_program_and_list_that_do_not_fit_one_record_are_413() {
    let v = view(ONE, Some(State::Running));
    let fits = |source: &str| encode("press", source, NEW, true, 1, &mut vec![0xFF; SLOT_LEN]).is_ok();
    let padded = |k: usize| format!("{SRC}{}", "x".repeat(k));
    // The longest program that fits beside NEW, and one byte more.
    let (mut lo, mut hi) = (0, SLOT_LEN);
    assert!(fits(&padded(lo)) && !fits(&padded(hi)));
    while hi - lo > 1 {
        let mid = usize::midpoint(lo, hi);
        if fits(&padded(mid)) { lo = mid } else { hi = mid }
    }
    let got = deploy(&v, TOKEN, &ask("press", &padded(lo), NEW, &sha(ONE)));
    assert!(
        matches!(got, Outcome::Effect(Effect::DeployMap { .. })),
        "it fits: {got:?}"
    );
    let source = padded(hi);
    let got = deploy(&v, TOKEN, &ask("press", &source, NEW, &sha(ONE)));
    assert_eq!(reply(&got).status, 413);
    assert!(
        body(reply(&got))["error"]
            .as_str()
            .is_some_and(|e| !e.trim().is_empty())
    );
}

#[test]
fn it_needs_the_token() {
    let v = view(ONE, Some(State::Running));
    let good = ask("press", SRC, NEW, &sha(ONE));
    for auth in ["", "Authorization: Bearer tok2\r\n", "Authorization: tok\r\n"] {
        assert_eq!(reply(&deploy(&v, auth, &good)).status, 401, "{auth:?}");
        assert_eq!(reply(&deploy(&v, auth, &json!("junk"))).status, 401, "{auth:?}");
    }
    let got = handle(
        &request("POST", "/api/deploy", TOKEN, &good.to_string()),
        &v,
        &Settings::default(),
    );
    assert_eq!(reply(&got).status, 403, "no token on the node");
}

/// Anything but that object is a 400, never a deploy, never a list saved
/// without its condition.
#[test]
fn anything_else_is_a_400() {
    let v = view(ONE, Some(State::Running));
    let base = sha(ONE);
    let mut bodies: Vec<String> = vec![
        String::new(),
        "{".into(),
        "null".into(),
        "[]".into(),
        r#""press""#.into(),
        json!({ "name": "press", "source": SRC, "io_map": NEW }).to_string(),
        json!({ "name": "press", "source": SRC, "base_io_map_sha256": base }).to_string(),
        json!({ "source": SRC, "io_map": NEW, "base_io_map_sha256": base }).to_string(),
        json!({ "name": "press", "io_map": NEW, "base_io_map_sha256": base }).to_string(),
        json!({ "name": "press", "source": SRC, "io_map": null, "base_io_map_sha256": base }).to_string(),
        json!({ "name": "press", "source": SRC, "io_map": NEW, "base_io_map_sha256": null }).to_string(),
        json!({ "name": "press", "source": 7, "io_map": NEW, "base_io_map_sha256": base }).to_string(),
        json!({ "name": "press", "source": SRC, "io_map": NEW, "base_io_map_sha256": base, "page": true })
            .to_string(),
        json!({ "name": "press", "source": SRC, "io_map": [NEW], "base_io_map_sha256": base }).to_string(),
    ];
    for bad_base in [
        base.to_uppercase(),
        base[..63].to_string(),
        format!("{base}0"),
        format!("{}g", &base[..63]),
        String::new(),
    ] {
        bodies.push(ask("press", SRC, NEW, &bad_base).to_string());
    }
    for name in [
        "",
        "..",
        "a b",
        "a/b",
        "press\n",
        "x\u{0}",
        "é",
        &"x".repeat(33),
        "<b>",
    ] {
        bodies.push(ask(name, SRC, NEW, &base).to_string());
    }
    for b in bodies {
        let got = handle(&request("POST", "/api/deploy", TOKEN, &b), &v, &node());
        assert_eq!(reply(&got).status, 400, "{b}");
        let j = body(reply(&got));
        assert!(
            j["error"].as_str().is_some_and(|e| !e.trim().is_empty()),
            "{b}: {j}"
        );
    }
}

#[test]
fn the_answer_says_it_restarts_into_a_stop_on_the_new_list() {
    for list in [NEW, TWO, ""] {
        let r = deployed_on_map("press", list);
        assert_eq!(r.status, 202);
        let j = body(&r);
        assert_eq!(j["module"], "press");
        assert_eq!(j["action"], "deploy");
        assert_eq!(j["restarting"], true);
        assert_eq!(j["status"], json!({ "state": "stopped" }));
        assert_eq!(j["io_map_sha256"], sha(list));
    }
}

/// The refusals come in the coder list's order: the token (401, 403)
/// before anything in the body is read; then 400 for the body's shape;
/// then 412 for a list changed since it was seen, "checked before the list
/// or program is looked at"; then what `PUT /api/io_map` would refuse;
/// then 413. A body that is wrong in two ways gets the earlier answer, so
/// a caller never learns of a later check from a request that fails an
/// earlier one, and nothing is taken.
#[test]
fn the_refusals_come_in_their_order() {
    let base = sha(ONE);
    let wrong = sha(NEW);
    let huge = format!("{SRC}{}", "x".repeat(SLOT_LEN));
    let mut stored_bad = view(ONE, Some(State::Stopped));
    stored_bad.map_error = Some("line 1: not for this board".into());
    let views = [
        view(ONE, Some(State::Running)),
        view(ONE, Some(State::Stopped)),
        view(ONE, None),
        stored_bad,
    ];
    let bad_shape = [
        json!({ "name": "a b", "source": SRC, "io_map": NEW, "base_io_map_sha256": wrong }).to_string(),
        json!({ "name": "press", "source": SRC, "io_map": NEW, "base_io_map_sha256": wrong, "x": 1 }).to_string(),
        json!({ "name": "press", "source": SRC, "io_map": "device\n", "base_io_map_sha256": wrong.to_uppercase() })
            .to_string(),
        json!({ "name": "press", "source": &huge, "io_map": NEW, "base_io_map_sha256": "" }).to_string(),
        "not json".into(),
    ];
    for v in &views {
        let what = format!(
            "{:?}, error {:?}",
            v.module.as_ref().map(|m| &m.state),
            v.map_error
        );
        // 401 and 403 first, whatever the body.
        let mut every = bad_shape.to_vec();
        every.push(ask("press", SRC, NEW, &wrong).to_string());
        every.push(ask("press", SRC, NEW, &base).to_string());
        for b in &every {
            for auth in ["", "Authorization: Bearer nope\r\n"] {
                let got = handle(&request("POST", "/api/deploy", auth, b), v, &node());
                assert_eq!(reply(&got).status, 401, "{what}: {b}");
            }
            let got = handle(&request("POST", "/api/deploy", TOKEN, b), v, &Settings::default());
            assert_eq!(reply(&got).status, 403, "{what}: {b}");
        }
        // 400 before 412.
        for b in &bad_shape {
            let got = handle(&request("POST", "/api/deploy", TOKEN, b), v, &node());
            assert_eq!(reply(&got).status, 400, "{what}: {b}");
        }
        // 412 before the list (unreadable, or the stored one unusable) and
        // the program (too big) are looked at.
        for (list, source) in [
            (NEW, SRC),
            ("device\n", SRC),
            ("\0", SRC),
            (NEW, huge.as_str()),
            ("device\n", huge.as_str()),
            (ONE, huge.as_str()),
        ] {
            let got = deploy(v, TOKEN, &ask("press", source, list, &wrong));
            let r = reply(&got);
            assert_eq!(r.status, 412, "{what}: {list:?}, {} bytes", source.len());
            assert_eq!(body(r)["io_map_sha256"], base, "{what}");
        }
    }
    // With the list last seen: a list PUT /api/io_map refuses is refused as
    // it refuses it, before the program's size is looked at.
    let v = view(ONE, Some(State::Running));
    for list in ["device\n", "\0", "device rio nosuch 1.2.3.4\n"] {
        let put = handle(&request("PUT", "/api/io_map", TOKEN, list), &v, &node());
        let want = reply(&put).status;
        assert!((400..500).contains(&want) && want != 413, "{list:?}: {want}");
        let got = deploy(&v, TOKEN, &ask("press", &huge, list, &base));
        assert_eq!(reply(&got).status, want, "{list:?} with a program too big");
    }
}

/// A body that names any top-level key twice is not "that object" (main
/// session, 2026-12-12): 400 with `error`, whatever the two values are,
/// before anything else in it is looked at (no 412, 413 or 422 leaks
/// through, and nothing is taken). A key spelt with escapes is the same
/// key. The token still comes first. JSON-like text inside a string value
/// is text, not a key.
///
/// One function on purpose: the cases share the field builders and read as
/// one table.
#[test]
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
fn a_body_that_names_a_key_twice_is_a_400() {
    let v = view(ONE, Some(State::Running));
    let (base, wrong) = (sha(ONE), sha(NEW));
    // Each field as JSON, so a body can be put together key by key.
    let s = |x: &str| Json::from(x).to_string();
    let field = |k: &str, val: &str| format!("{}:{}", s(k), s(val));
    let obj = |fields: &[String]| format!("{{{}}}", fields.join(","));
    let name = field("name", "press");
    let source = field("source", SRC);
    let new_list = field("io_map", NEW);
    let same_list = field("io_map", ONE);
    let right = field("base_io_map_sha256", &base);
    let wrong_base = field("base_io_map_sha256", &wrong);
    let huge = field("source", &format!("{SRC}{}", "x".repeat(SLOT_LEN)));
    let bad_list = field("io_map", "device\n");
    // A JSON escape of one character, the backslash made here so that no
    // tool on the way decodes it in this file.
    let u = |c: char| format!("{}u{:04x}", char::from(92), u32::from(c));
    let all = |k: &str| format!("\"{}\"", k.chars().map(u).collect::<String>());
    let twice: Vec<(&str, String)> = vec![
        (
            "wrong base, then the right one",
            obj(&[
                name.clone(),
                source.clone(),
                new_list.clone(),
                wrong_base.clone(),
                right.clone(),
            ]),
        ),
        (
            "right base, then a wrong one",
            obj(&[
                name.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
                wrong_base.clone(),
            ]),
        ),
        (
            "a bad name, then a good one",
            obj(&[
                field("name", "a b"),
                name.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "a good name, then a bad one",
            obj(&[
                name.clone(),
                field("name", "a b"),
                source.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "the same name twice",
            obj(&[
                name.clone(),
                name.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "the same base twice",
            obj(&[
                name.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
                right.clone(),
            ]),
        ),
        (
            "the same list twice, the one it has",
            obj(&[
                name.clone(),
                source.clone(),
                same_list.clone(),
                same_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "a list, then another",
            obj(&[
                name.clone(),
                source.clone(),
                same_list.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "a program too big, then one that fits",
            obj(&[
                name.clone(),
                huge.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "twice, and a wrong base",
            obj(&[
                name.clone(),
                name.clone(),
                source.clone(),
                new_list.clone(),
                wrong_base.clone(),
            ]),
        ),
        (
            "twice, and a program too big",
            obj(&[
                name.clone(),
                name.clone(),
                huge.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "twice, and a list that does not read",
            obj(&[
                name.clone(),
                source.clone(),
                bad_list.clone(),
                bad_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "an escaped name",
            obj(&[
                name.clone(),
                format!("\"n{}me\":{}", u('a'), s("press")),
                source.clone(),
                new_list.clone(),
                right.clone(),
            ]),
        ),
        (
            "an escaped base, wrong then right",
            obj(&[
                name.clone(),
                source.clone(),
                new_list.clone(),
                format!("\"base_io_map_sha{}{}{}\":{}", u('2'), u('5'), u('6'), s(&wrong)),
                right.clone(),
            ]),
        ),
        (
            "every key escaped once more",
            obj(&[
                name.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
                format!("{}:{}", all("name"), s("press")),
            ]),
        ),
        (
            "whitespace between",
            format!("{{ {name} ,\n\t{source} , {new_list} , {right} ,\r\n {name} }}"),
        ),
        (
            "an unknown key twice",
            obj(&[
                name.clone(),
                source.clone(),
                new_list.clone(),
                right.clone(),
                r#""x":1"#.into(),
                r#""x":1"#.into(),
            ]),
        ),
    ];
    let escaped = format!("{}u00", char::from(92));
    let with_escapes = twice.iter().filter(|(_, b)| b.contains(&escaped)).count();
    assert_eq!(with_escapes, 3, "the escaped keys are escaped in the body");
    for (what, body) in &twice {
        let got = handle(&request("POST", "/api/deploy", TOKEN, body), &v, &node());
        let r = reply(&got);
        assert_eq!(r.status, 400, "{what}: {body}");
        let j = body_json(r);
        assert!(
            j["error"].as_str().is_some_and(|e| !e.trim().is_empty()),
            "{what}: {j}"
        );
        // The token first.
        for auth in ["", "Authorization: Bearer nope\r\n"] {
            let got = handle(&request("POST", "/api/deploy", auth, body), &v, &node());
            assert_eq!(reply(&got).status, 401, "{what}");
        }
        let got = handle(
            &request("POST", "/api/deploy", TOKEN, body),
            &v,
            &Settings::default(),
        );
        assert_eq!(reply(&got).status, 403, "{what}");
    }

    // Keys inside string values are text: a program and a list that hold
    // what looks like a key twice, or a whole JSON body, still deploy.
    let tricky =
        "PROGRAM press\n(* {\"name\":\"a\",\"name\":\"b\"} \"source\": \"io_map\": *)\nEND_PROGRAM\n";
    let list = format!("{NEW}# \"io_map\": \"io_map\": {{\"base_io_map_sha256\":1}}\n");
    let body = obj(&[
        name.clone(),
        field("source", tricky),
        field("io_map", &list),
        right.clone(),
    ]);
    let got = handle(&request("POST", "/api/deploy", TOKEN, &body), &v, &node());
    let want = Effect::DeployMap {
        name: "press".into(),
        source: tricky.into(),
        io_map: list.clone(),
    };
    assert_eq!(got, Outcome::Effect(want), "{body}");
    // Keys that differ only in case, or by a space, are other keys: a key
    // this route does not take, not the same one twice.
    for other in [r#""Name":"press""#, r#""name ":"press""#] {
        let body = obj(&[
            name.clone(),
            source.clone(),
            new_list.clone(),
            right.clone(),
            other.into(),
        ]);
        let got = handle(&request("POST", "/api/deploy", TOKEN, &body), &v, &node());
        assert_eq!(reply(&got).status, 400, "{body}");
    }
    // Deep nesting in a value does not bring the node down.
    let deep = format!("{}{}", "[".repeat(5_000), "]".repeat(5_000));
    let body = format!("{{{name},\"source\":{deep},{new_list},{right}}}");
    let got = handle(&request("POST", "/api/deploy", TOKEN, &body), &v, &node());
    assert_eq!(reply(&got).status, 400);
}

fn body_json(r: &Response) -> Json {
    body(r)
}

/// An empty program on a new list is a 400 (kept as it is, main session
/// 2026-12-12), after the token and the 412, and nothing is taken.
#[test]
fn an_empty_program_on_a_new_list_is_a_400_after_the_412() {
    let v = view(ONE, Some(State::Running));
    let got = deploy(&v, TOKEN, &ask("press", "", NEW, &sha(ONE)));
    let r = reply(&got);
    assert_eq!(r.status, 400);
    assert!(body(r)["error"].as_str().is_some_and(|e| !e.trim().is_empty()));
    let got = deploy(&v, TOKEN, &ask("press", "", NEW, &sha(NEW)));
    assert_eq!(reply(&got).status, 412);
    assert_eq!(
        reply(&deploy(&v, "", &ask("press", "", NEW, &sha(ONE)))).status,
        401
    );
}
