//! A write to a shared value over the Skipper's own API, and what came of
//! it: docs/EDGE.md, "Guarding what an HMI may change, and the register
//! list", the paragraphs "The register list", "A write over the Skipper's
//! own API" and "The write log". Driven as a page or an HMI drives it,
//! over loopback: `PUT /api/registers/{name}`, read back through
//! `GET /api/registers` (what each value holds now), the program's own
//! outputs a scan later, and `GET /api/writes`.
//!
//! Also the rule beside it: a Stop needs no token, Run and Restart do
//! (Nick, 2026-12-13: Stop open, Run guarded).

use std::thread;

use helmsman_iec::{ImageSizes, compile};
use helmsman_nodecore::iomap;
use serde_json::{Value, json};

use crate::harness::{Reply, Sim, Start, TOKEN, request, try_raw, wait, when};

/// The doc's example lines, a value of each integer format, outputs the
/// program derives from the inputs (so a write is seen a scan later), a
/// locked output, and a share the program does not have at all.
const MAP: &str = "\
in  go bool sim
share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1
share run_cmd     bool coil:0
share recipe      int  hr:30 locked
share level       real ir:4:f32
share speed       int  hr:0
share shown       int  hr:31 locked
share s16         int  hr:40:i16 min=-100 max=100
share u32v        int  hr:42:u32
share i32v        int  hr:44:i32 min=-70000 max=70000
share i32sw       int  hr:46:i32sw
share tenth       real hr:48:f32 max=0.1
share s16out      int  hr:52:i16
share i32out      int  hr:54:i32
share s16free     int  hr:56:i16
share u16free     int  hr:57
share runout      bool coil:1
share notused     int  hr:60
";

/// Takes `fill_weight`, `run_cmd`, `recipe` and the format values as
/// inputs; `level`, `speed`, `shown` and the `*out` values are what it
/// makes of them.
const FILL: &str = "\
PROGRAM fill
VAR_INPUT
  go : BOOL;
  fill_weight : REAL;
  run_cmd : BOOL;
  recipe : INT;
  s16 : INT;
  u32v : UDINT;
  i32v : DINT;
  i32sw : DINT;
  s16free : INT;
  u16free : UINT;
  tenth : REAL;
END_VAR
VAR_OUTPUT
  level : REAL;
  speed : INT;
  shown : INT;
  s16out : INT;
  i32out : DINT;
  runout : BOOL;
END_VAR
  level := fill_weight * 2.0;
  speed := recipe + 1;
  shown := 7;
  s16out := s16;
  i32out := i32sw;
  runout := run_cmd;
END_PROGRAM
";

/// The same map, a program that takes none of the shared values.
const BARE: &str = "\
PROGRAM bare
VAR_INPUT go : BOOL; END_VAR
VAR_OUTPUT level : REAL; END_VAR
  level := 1.0;
END_PROGRAM
";

const END: &str = "Nothing was changed.";

#[test]
fn the_fixture_is_what_a_node_takes() {
    let sizes = ImageSizes {
        i: iomap::IMAGE_BYTES,
        q: iomap::IMAGE_BYTES,
        m: 64,
    };
    for (name, src) in [("FILL", FILL), ("BARE", BARE)] {
        if let Err(e) = compile(src, sizes) {
            panic!("{name}: {e:?}");
        }
    }
    if let Err(e) = iomap::parse(MAP) {
        panic!("{e}");
    }
}

fn fill() -> Start<'static> {
    Start::with(MAP, ("fill", FILL))
}

/// `PUT /api/registers/{name}` with `body`, the token as a bearer.
#[track_caller]
fn put(sim: &Sim, name: &str, body: &str, token: Option<&str>) -> Reply {
    sim.ask(
        "PUT",
        &format!("/api/registers/{name}"),
        token,
        Some("application/json"),
        body,
    )
}

/// The same, with an `Authorization` header as written (or none).
#[track_caller]
fn put_auth(sim: &Sim, name: &str, body: &str, auth: &str) -> Reply {
    send(sim, "PUT", &format!("/api/registers/{name}"), auth, body)
}

/// A request with `head` (whole header lines, each ending CRLF) as
/// written, and a JSON body.
#[track_caller]
fn send(sim: &Sim, method: &str, path: &str, head: &str, body: &str) -> Reply {
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: skipper\r\n{head}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    try_raw(sim.api, raw.as_bytes()).unwrap_or_else(|| {
        panic!(
            "no reply to {method} {path} with {head:?}; it said:\n{}",
            sim.said()
        )
    })
}

/// `{"value": v}`.
fn value(v: impl Into<Value>) -> String {
    json!({ "value": v.into() }).to_string()
}

/// Asserts a 200 that names the share as the map does.
#[track_caller]
fn written(r: &Reply, name: &str) {
    assert_eq!(r.status, 200, "{name}: {}", r.text());
    assert_eq!(r.json(), json!({ "name": name, "written": true }), "{name}");
}

/// Asserts the refusal's status, and that its message ends "Nothing was
/// changed.". Gives the message.
#[track_caller]
fn refused(r: &Reply, status: u16, what: &str) -> String {
    assert_eq!(r.status, status, "{what}: {}", r.text());
    let j = r.json();
    let e = j["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{what}: no error text in {j}"))
        .to_string();
    assert!(e.trim_end().ends_with(END), "{what}: {e:?}");
    assert!(!e.contains(TOKEN), "{what}: {e:?}");
    e
}

/// The register list's row for `name`.
#[track_caller]
fn row(sim: &Sim, name: &str) -> Value {
    let j = sim.get("/api/registers");
    j["registers"]
        .as_array()
        .unwrap_or_else(|| panic!("no registers in {j}"))
        .iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {j}"))
        .clone()
}

/// What `name` holds now, as the register list says.
#[track_caller]
fn held(sim: &Sim, name: &str) -> Value {
    row(sim, name)["value"].clone()
}

/// Waits for the register list to say `name` holds `want`.
#[track_caller]
fn wait_held(sim: &Sim, name: &str, want: impl Into<Value>) {
    let want = want.into();
    wait(&format!("{name} to hold {want}"), || {
        let r = row(sim, name);
        when(same(&r["value"], &want), r)
    });
}

/// Equal, a real compared as the f32 it is.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() || y.is_f64() => {
            f32s(x.as_f64()) == f32s(y.as_f64())
        }
        _ => a == b,
    }
}

/// The f32 nearest `v`'s shortest decimal text: the f32 a share holds.
fn f32s(v: Option<f64>) -> Option<f32> {
    v.and_then(|v| v.to_string().parse().ok())
}

/// The write log's entries, newest first.
#[track_caller]
fn log(sim: &Sim) -> Vec<Value> {
    let j = sim.get("/api/writes");
    j["writes"]
        .as_array()
        .unwrap_or_else(|| panic!("no writes in {j}"))
        .clone()
}

/// The entries without what moves on its own (`uptime_ms`).
fn still(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .map(|e| {
            let mut e = e.clone();
            e.as_object_mut().map(|o| o.remove("uptime_ms"));
            e
        })
        .collect()
}

/// A real's two words, high first.
fn f32_words(v: f32) -> [u16; 2] {
    let b = v.to_bits().to_be_bytes();
    [u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]])]
}

/// What a running [`fill`] holds after a first write of each open value.
fn set_up(sim: &Sim) {
    written(&put(sim, "fill_weight", &value(120.5), None), "fill_weight");
    written(&put(sim, "recipe", &value(5), Some(TOKEN)), "recipe");
    wait_held(sim, "level", 241.0);
    wait_held(sim, "speed", 6);
}

/// The values [`set_up`] left, after scans enough for a late write to
/// have shown.
#[track_caller]
fn as_set_up(sim: &Sim, what: &str) {
    sim.wait_scans(5);
    for (name, want) in [
        ("fill_weight", json!(120.5)),
        ("level", json!(241.0)),
        ("recipe", json!(5)),
        ("speed", json!(6)),
        ("run_cmd", json!(false)),
        ("runout", json!(false)),
        ("notused", json!(0)),
    ] {
        let got = held(sim, name);
        assert!(same(&got, &json!(want)), "{what}: {name} holds {got}, not {want}");
    }
}

/// 200 `{"name", "written": true}`; the list holds it at once and the
/// program reads it on its next scan.
#[test]
fn an_open_value_is_written_and_the_program_reads_it_a_scan_later() {
    let sim = fill().start_running();
    assert_eq!(
        held(&sim, "fill_weight"),
        json!(0.0),
        "an input reads 0 until written"
    );
    written(&put(&sim, "fill_weight", &value(120.5), None), "fill_weight");
    wait_held(&sim, "fill_weight", 120.5);
    wait_held(&sim, "level", 241.0);
    written(&put(&sim, "run_cmd", &value(true), None), "run_cmd");
    wait_held(&sim, "runout", true);
    written(&put(&sim, "run_cmd", &value(false), None), "run_cmd");
    wait_held(&sim, "runout", false);
    assert_eq!(held(&sim, "run_cmd"), json!(false));
}

/// "A value written while the program is stopped is held and read when it
/// runs."
#[test]
fn a_value_written_while_stopped_is_held_and_read_at_run() {
    let sim = fill().start();
    assert_eq!(sim.state()["run"], "stopped");
    written(&put(&sim, "fill_weight", &value(200), None), "fill_weight");
    written(&put(&sim, "recipe", &value(41), Some(TOKEN)), "recipe");
    wait_held(&sim, "fill_weight", 200.0);
    sim.run("fill");
    wait_held(&sim, "level", 400.0);
    wait_held(&sim, "speed", 42);
}

/// Each answer of the table, its message ending "Nothing was changed.",
/// and nothing changed: not the value, not what the program makes of it.
#[test]
fn each_refusal_has_its_code_and_changes_nothing() {
    let sim = fill().start_running();
    set_up(&sim);
    let e = refused(&put(&sim, "fill_weight", &value(999), None), 422, "999 g");
    assert!(
        e.contains("50") && e.contains("500"),
        "a 422 names the limits: {e:?}"
    );
    refused(&put(&sim, "fill_weight", &value(49.9), None), 422, "49.9 g");
    refused(&put(&sim, "recipe", &value(9), None), 401, "locked, no token");
    refused(
        &put(&sim, "recipe", &value(9), Some("tok-7f3a91c3")),
        401,
        "locked, wrong token",
    );
    refused(&put(&sim, "level", &value(9), None), 409, "an ir");
    refused(
        &put(&sim, "speed", &value(9), None),
        409,
        "an hr the program writes",
    );
    refused(
        &put(&sim, "shown", &value(9), Some(TOKEN)),
        409,
        "a locked hr the program writes",
    );
    refused(
        &put(&sim, "notused", &value(9), None),
        409,
        "an hr the program does not have",
    );
    refused(&put(&sim, "nothing", &value(9), None), 404, "no such share");
    refused(
        &put(&sim, "fill_weight", &value("120"), None),
        400,
        "a string for a real",
    );
    refused(&put(&sim, "fill_weight", "", None), 400, "no body");
    as_set_up(&sim, "after every refusal");
}

/// The locked tier: no token, a wrong one in each way it can be wrong,
/// and the right one.
#[test]
fn a_locked_value_takes_the_skippers_token_and_nothing_else() {
    let sim = fill().start_running();
    set_up(&sim);
    for auth in [
        String::new(),
        "Authorization: Bearer \r\n".into(),
        "Authorization: Bearer tok-7f3a91c3\r\n".into(),
        format!("Authorization: Bearer {}\r\n", &TOKEN[..TOKEN.len() - 1]),
        format!("Authorization: Bearer {TOKEN}x\r\n"),
        format!("Authorization: Bearer {}\r\n", TOKEN.to_uppercase()),
        format!("Authorization: Basic {TOKEN}\r\n"),
        format!("Authorization: {TOKEN}\r\n"),
        format!("Cookie: token={TOKEN}\r\n"),
    ] {
        refused(&put_auth(&sim, "recipe", &value(77), &auth), 401, &auth);
    }
    as_set_up(&sim, "after the wrong tokens");
    let r = put_auth(
        &sim,
        "recipe",
        &value(77),
        &format!("Authorization: Bearer {TOKEN}\r\n"),
    );
    written(&r, "recipe");
    wait_held(&sim, "recipe", 77);
    wait_held(&sim, "speed", 78);
    // An open value does not mind a token, right or wrong.
    written(
        &put(&sim, "fill_weight", &value(130), Some("wrong")),
        "fill_weight",
    );
    written(&put(&sim, "fill_weight", &value(131), Some(TOKEN)), "fill_weight");
    wait_held(&sim, "level", 262.0);
}

/// 403: a locked value on a Skipper with no token set, whatever the
/// request carries. It is logged, as every answer but a 404 and a 400 is.
/// The open values and a Stop still work there.
#[test]
fn a_locked_value_on_a_skipper_with_no_token_is_403() {
    let sim = Start {
        map: Some(MAP),
        program: Some(("fill", FILL)),
        ..Start::default()
    }
    .start();
    for token in [None, Some(""), Some(TOKEN)] {
        refused(&put(&sim, "recipe", &value(3), token), 403, &format!("{token:?}"));
    }
    assert_eq!(held(&sim, "recipe"), json!(0));
    let l = log(&sim);
    assert!(!l.is_empty(), "a 403 is logged: {l:?}");
    for e in &l {
        assert_eq!(
            (
                &e["names"],
                &e["result"],
                &e["by"],
                &e["function"],
                &e["exception"]
            ),
            (
                &json!(["recipe"]),
                &json!("refused"),
                &json!("api"),
                &json!(0),
                &Value::Null
            ),
            "{e}"
        );
        assert!(e["why"].as_str().is_some_and(|w| !w.is_empty()), "{e}");
    }
    written(&put(&sim, "fill_weight", &value(60), None), "fill_weight");
    wait_held(&sim, "fill_weight", 60.0);
    assert_eq!(sim.control("fill", "stop").status, 200);
    let r = sim.ask("POST", "/api/modules/fill/stop", None, None, "");
    assert_eq!(r.status, 200, "{}", r.text());
}

/// One value's write, and what it should come to.
struct Case {
    name: &'static str,
    /// The JSON text of the value, as a client sends it.
    sent: &'static str,
    /// 200, 400 or 422.
    status: u16,
}

const fn case(name: &'static str, sent: &'static str, status: u16) -> Case {
    Case { name, sent, status }
}

/// The limits at their edges in each format, and a value that does not
/// fit its format a 400 (never wrapped). A real is judged as the f32 it
/// is: `max=0.1` takes 0.1, and a decimal that rounds to the same f32 as
/// a limit is that limit.
#[test]
fn limits_hold_at_their_edges_in_each_format() {
    let sim = fill().start_running();
    let cases = [
        case("fill_weight", "50", 200),
        case("fill_weight", "500", 200),
        case("fill_weight", "500.0", 200),
        case("fill_weight", "500.0000001", 200),
        case("fill_weight", "49.99999", 422),
        case("fill_weight", "500.0001", 422),
        case("fill_weight", "-0.0", 422),
        case("fill_weight", "1e60", 400),
        case("fill_weight", "-1e60", 400),
        case("fill_weight", "3.5e38", 400),
        case("tenth", "0.1", 200),
        case("tenth", "0.100000002", 200),
        case("tenth", "0.10000001", 422),
        case("tenth", "0.2", 422),
        case("tenth", "-3.4e38", 200),
        case("tenth", "-3.5e38", 400),
        case("s16", "-100", 200),
        case("s16", "100", 200),
        case("s16", "-1", 200),
        case("s16", "-101", 422),
        case("s16", "101", 422),
        case("s16", "65535", 400),
        case("s16", "-32769", 400),
        case("s16", "1.5", 400),
        case("u32v", "4294967295", 200),
        case("u32v", "0", 200),
        case("u32v", "4294967296", 400),
        case("u32v", "-1", 400),
        case("i32v", "-70000", 200),
        case("i32v", "70000", 200),
        case("i32v", "-70001", 422),
        case("i32v", "70001", 422),
        case("i32v", "2147483648", 400),
        case("i32v", "-2147483649", 400),
        case("i32sw", "-2147483648", 200),
        case("i32sw", "2147483647", 200),
        case("i32sw", "2147483648", 400),
        case("run_cmd", "true", 200),
        case("run_cmd", "1", 400),
        case("run_cmd", "0", 400),
        case("run_cmd", "\"true\"", 400),
    ];
    for c in &cases {
        let before = held(&sim, c.name);
        let body = format!("{{\"value\":{}}}", c.sent);
        let r = put(&sim, c.name, &body, None);
        let what = format!("{} = {}", c.name, c.sent);
        if c.status == 200 {
            written(&r, c.name);
            let want: Value = serde_json::from_str(c.sent).unwrap();
            wait_held(&sim, c.name, want);
        } else {
            refused(&r, c.status, &what);
            let now = held(&sim, c.name);
            assert!(same(&now, &before), "{what}: {before} became {now}");
        }
    }
    // u16, behind the token: 65536 is a 400, not a 0.
    for (sent, status) in [
        ("0", 200),
        ("65535", 200),
        ("65536", 400),
        ("-1", 400),
        ("1.5", 400),
    ] {
        let r = put(&sim, "recipe", &format!("{{\"value\":{sent}}}"), Some(TOKEN));
        if status == 200 {
            written(&r, "recipe");
        } else {
            refused(&r, status, &format!("recipe = {sent}"));
        }
    }
    wait_held(&sim, "recipe", 65535);
    sim.wait_scans(3);
    assert_eq!(held(&sim, "recipe"), json!(65535), "not wrapped to 0");
}

/// The word order of a 32-bit value: high word first, low first for an
/// `sw` format. The program reads the value whole either way, and the log
/// shows the words as they sit in the table.
#[test]
fn a_32_bit_value_has_its_formats_word_order() {
    let sim = fill().start_running();
    written(&put(&sim, "i32sw", &value(65538), None), "i32sw");
    written(&put(&sim, "i32v", &value(65538), None), "i32v");
    written(&put(&sim, "s16", &value(-2), None), "s16");
    wait_held(&sim, "i32out", 65538);
    wait_held(&sim, "s16out", -2);
    let l = log(&sim);
    let data = |name: &str| {
        l.iter()
            .find(|e| e["names"] == json!([name]))
            .unwrap_or_else(|| panic!("no {name} in {l:?}"))["data"]
            .clone()
    };
    assert_eq!(data("i32sw"), json!([2, 1]), "low word first");
    assert_eq!(data("i32v"), json!([1, 2]), "high word first");
    assert_eq!(data("s16"), json!([0xFFFE]), "-2 as its word");
}

/// Bodies that are not `{"value": ...}` of the share's kind: 400, with
/// the message, and neither written nor logged. None ends the stand-in.
#[test]
fn a_hostile_body_is_400_and_neither_written_nor_logged() {
    let sim = fill().start_running();
    set_up(&sim);
    let before = still(&log(&sim));
    let bodies: &[(&str, &str)] = &[
        ("fill_weight", ""),
        ("fill_weight", " "),
        ("fill_weight", "x"),
        ("fill_weight", "{"),
        ("fill_weight", "{}"),
        ("fill_weight", "null"),
        ("fill_weight", "100"),
        ("fill_weight", "[100]"),
        ("fill_weight", "\"value\""),
        ("fill_weight", r#"{"value":1,"x":2}"#),
        ("fill_weight", r#"{"x":2,"value":100}"#),
        ("fill_weight", r#"{"Value":100}"#),
        ("fill_weight", r#"{"value":null}"#),
        ("fill_weight", r#"{"value":"100"}"#),
        ("fill_weight", r#"{"value":true}"#),
        ("fill_weight", r#"{"value":[100]}"#),
        ("fill_weight", r#"{"value":{"value":100}}"#),
        ("fill_weight", r#"{"value":100} trailing"#),
        ("fill_weight", "{\"value\":100}\u{0}"),
        ("fill_weight", r#"{"value":NaN}"#),
        ("fill_weight", r#"{"value":Infinity}"#),
        ("fill_weight", r#"{"value":-Infinity}"#),
        ("fill_weight", r#"{"value":0x64}"#),
        ("fill_weight", r#"{"value":1e999}"#),
        ("fill_weight", "{\"value\":\"\u{1b}[31m\\n100\"}"),
        ("run_cmd", r#"{"value":1}"#),
        ("run_cmd", r#"{"value":"on"}"#),
        ("recipe", r#"{"value":1.5}"#),
        ("recipe", r#"{"value":true}"#),
        ("s16", r#"{"value":"-1"}"#),
    ];
    for (name, body) in bodies {
        let token = (*name == "recipe").then_some(TOKEN);
        refused(&put(&sim, name, body, token), 400, &format!("{name} {body:?}"));
    }
    // What the engineer is told: the shape the body must have.
    let e = refused(&put(&sim, "fill_weight", "{}", None), 400, "{}");
    assert!(
        e.contains(r#"{"value": ...}"#) && e.contains("true, false or a number"),
        "{e:?}"
    );
    // Not UTF-8.
    let raw = request(
        "PUT",
        "/api/registers/fill_weight",
        None,
        Some("application/json"),
        b"{\"value\":\xff\xfe}",
    );
    let r = try_raw(sim.api, &raw).expect("a reply to a body that is not UTF-8");
    refused(&r, 400, "not UTF-8");
    // Longer than the Skipper reads: 413, before it looks at the name
    // (docs/EDGE.md), and not logged.
    let big = format!("{{\"value\":{}}}", "1".repeat(100_000));
    for name in ["fill_weight", "nothing"] {
        let r = try_raw(
            sim.api,
            &request(
                "PUT",
                &format!("/api/registers/{name}"),
                None,
                Some("application/json"),
                big.as_bytes(),
            ),
        )
        .unwrap_or_else(|| panic!("no reply to a 100 kB body to {name}"));
        assert_eq!(r.status, 413, "a 100 kB body to {name}: {}", r.text());
    }
    assert_eq!(still(&log(&sim)), before, "a 400 and a 413 are not logged");
    as_set_up(&sim, "after the hostile bodies");
}

/// A name that is not one the map shares, spelled oddly: answered, never
/// written, never logged (a 404 names nothing to change). docs/EDGE.md:
/// the name is matched without regard to case and is not percent-decoded.
#[test]
fn an_odd_name_is_answered_and_writes_nothing() {
    let sim = fill().start_running();
    set_up(&sim);
    let before = still(&log(&sim));
    let long = "a".repeat(2000);
    for name in [
        "fill%5Fweight",
        "fill_weight%00",
        "fill_weight%20",
        "%20fill_weight",
        "..%2Ffill_weight",
        "%2e%2e",
        "%FF%FE",
        "%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "fill_weight;recipe",
        "recipe%0d%0aAuthorization:%20Bearer%20x",
        "fill_weight%0a",
        "level%2Ffill_weight",
        "%",
        "%zz",
        long.as_str(),
    ] {
        let r = sim.attempt(
            "PUT",
            &format!("/api/registers/{name}"),
            Some(TOKEN),
            Some("application/json"),
            &value(321),
        );
        let Some(r) = r else { continue };
        assert!(
            (400..500).contains(&r.status),
            "{name}: {} {}",
            r.status,
            r.text()
        );
    }
    assert_eq!(
        still(&log(&sim)),
        before,
        "nothing logged for names that are none"
    );
    as_set_up(&sim, "after the odd names");

    // Not percent-decoded (docs/EDGE.md): a 404, even for a name that
    // decodes to a share's.
    for name in ["fill%5Fweight", "%66ill_weight", "recipe%5F"] {
        refused(&put(&sim, name, &value(140), Some(TOKEN)), 404, name);
    }
    as_set_up(&sim, "after the percent-encoded names");
    assert_eq!(still(&log(&sim)), before);

    // Matched without regard to case, as the map binds it.
    for (name, v, level) in [("FILL_WEIGHT", 140, 280.0), ("Fill_Weight", 150, 300.0)] {
        let r = put(&sim, name, &value(v), None);
        assert_eq!(r.status, 200, "{name}: {}", r.text());
        let j = r.json();
        assert!(
            j["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case("fill_weight")),
            "{name}: {j}"
        );
        assert_eq!(j["written"], true, "{name}: {j}");
        wait_held(&sim, "fill_weight", f64::from(v));
        wait_held(&sim, "level", level);
    }
    refused(
        &put(&sim, "RECIPE", &value(9), None),
        401,
        "RECIPE, no token: still locked",
    );
    let r = put(&sim, "ReCiPe", &value(9), Some(TOKEN));
    assert_eq!(r.status, 200, "ReCiPe: {}", r.text());
    wait_held(&sim, "speed", 10);
}

/// A write and a refusal over the API in the log: `function` 0, `by`
/// `"api"`, the caller's IPv4 address, the value asked for in the share's
/// format, no `exception`, and `why` only on the refusal. The page says
/// `web` under Function. The token is in neither.
#[test]
fn the_log_lists_api_writes_by_api_with_the_peer() {
    let sim = fill().start_running();
    written(&put(&sim, "fill_weight", &value(120.5), None), "fill_weight");
    refused(&put(&sim, "fill_weight", &value(999), None), 422, "999");
    written(&put(&sim, "run_cmd", &value(true), None), "run_cmd");
    written(&put(&sim, "recipe", &value(12), Some(TOKEN)), "recipe");
    let l = log(&sim);
    assert_eq!(l.len(), 4, "{l:?}");
    let [hi, lo] = f32_words(120.5);
    let [bhi, blo] = f32_words(999.0);
    let want = [
        ("recipe", "hr", 30, 1, json!([12]), json!([12]), "written"),
        ("run_cmd", "coil", 0, 1, json!([true]), Value::Null, "written"),
        (
            "fill_weight",
            "hr",
            20,
            2,
            json!([999.0]),
            json!([bhi, blo]),
            "refused",
        ),
        (
            "fill_weight",
            "hr",
            20,
            2,
            json!([120.5]),
            json!([hi, lo]),
            "written",
        ),
    ];
    for (e, (name, table, address, count, values, data, result)) in l.iter().zip(want) {
        assert_eq!(
            (
                &e["function"],
                &e["by"],
                &e["peer"],
                &e["names"],
                &e["table"],
                &e["address"],
                &e["count"],
                &e["result"],
                &e["exception"],
                &e["times"],
                &e["more"],
            ),
            (
                &json!(0),
                &json!("api"),
                &json!("127.0.0.1"),
                &json!([name]),
                &json!(table),
                &json!(address),
                &json!(count),
                &json!(result),
                &Value::Null,
                &json!(1),
                &json!(0),
            ),
            "{e}"
        );
        assert!(same(&e["values"][0], &values[0]), "{e}");
        if !data.is_null() {
            assert_eq!(e["data"], data, "{e}");
        }
        if result == "written" {
            assert_eq!(e["why"], Value::Null, "{e}");
        } else {
            assert!(e["why"].as_str().is_some_and(|w| !w.trim().is_empty()), "{e}");
        }
    }
    let seqs: Vec<_> = l.iter().filter_map(|e| e["seq"].as_u64()).collect();
    assert!(seqs.windows(2).all(|w| w[0] > w[1]), "newest first: {seqs:?}");
    let all = sim.get("/api/writes").to_string();
    assert!(!all.contains(TOKEN), "{all}");
    let page = sim.ask("GET", "/writes", None, None, "");
    assert_eq!(page.status, 200);
    let text = page.text();
    assert!(text.contains("<td>web</td>"), "web under Function: {text}");
    assert!(text.contains("127.0.0.1"), "{text}");
    assert!(text.contains("fill_weight"), "{text}");
    assert!(!text.contains(TOKEN), "{text}");
}

/// The same locked value asked for without the token, again and again,
/// with no token or a wrong one: one row, `times` counting.
#[test]
fn a_repeated_locked_attempt_is_one_row() {
    let sim = fill().start_running();
    for _ in 0..5 {
        refused(&put(&sim, "recipe", &value(7), None), 401, "no token");
    }
    refused(
        &put(&sim, "recipe", &value(7), Some("wrong")),
        401,
        "a wrong token",
    );
    let l = log(&sim);
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!(
        (&l[0]["names"], &l[0]["result"], &l[0]["times"], &l[0]["values"]),
        (&json!(["recipe"]), &json!("refused"), &json!(6), &json!([7])),
        "{l:?}"
    );
    assert_eq!(held(&sim, "recipe"), json!(0));

    // docs/EDGE.md: one row for an address and a value; a different
    // value is a different row, and a repeat counts on its own row and
    // becomes the newest. These come within a millisecond or two of each
    // other, which write_log.rs's
    // `a_repeat_in_the_same_millisecond_still_becomes_the_newest` holds
    // without the timing.
    for v in [8, 9, 8, 7] {
        refused(&put(&sim, "recipe", &value(v), None), 401, &v.to_string());
    }
    let l = log(&sim);
    let rows: Vec<_> = l
        .iter()
        .map(|e| (e["values"][0].as_i64(), e["times"].as_u64()))
        .collect();
    assert_eq!(
        rows,
        [(Some(7), Some(7)), (Some(8), Some(2)), (Some(9), Some(1))],
        "newest first, a repeat the newest even within one millisecond: {l:?}"
    );
}

/// docs/EDGE.md: a body that repeats `value` is read as its last, for
/// what is written, what is refused and what the log shows.
#[test]
fn a_repeated_value_key_is_read_as_its_last() {
    let sim = fill().start_running();
    let r = put(&sim, "fill_weight", r#"{"value":100,"value":200}"#, None);
    written(&r, "fill_weight");
    wait_held(&sim, "fill_weight", 200.0);
    wait_held(&sim, "level", 400.0);
    let r = put(&sim, "fill_weight", r#"{"value":"x","value":300}"#, None);
    written(&r, "fill_weight");
    wait_held(&sim, "fill_weight", 300.0);
    refused(
        &put(&sim, "fill_weight", r#"{"value":300,"value":"x"}"#, None),
        400,
        "last is a string",
    );
    refused(
        &put(&sim, "fill_weight", r#"{"value":250,"value":999}"#, None),
        422,
        "last is outside",
    );
    refused(
        &put(&sim, "fill_weight", r#"{"value":999,"value":250,"x":1}"#, None),
        400,
        "an extra key",
    );
    sim.wait_scans(3);
    assert_eq!(held(&sim, "fill_weight"), json!(300.0));
    let l = log(&sim);
    let values: Vec<_> = l
        .iter()
        .map(|e| (e["values"][0].clone(), e["result"].clone()))
        .collect();
    assert_eq!(
        values,
        [
            (json!(999.0), json!("refused")),
            (json!(300.0), json!("written")),
            (json!(200.0), json!("written")),
        ],
        "{l:?}"
    );
}

/// For [`a_whole_number_may_be_sent_as_a_float_in_each_int_format`]:
/// (share, sent, `Ok(held after)` for a 200, else `Err(status)`).
fn whole_float_cases() -> &'static [(&'static str, &'static str, Result<i64, u16>)] {
    &[
        ("u16free", "7.0", Ok(7)),
        ("u16free", "7e0", Ok(7)),
        ("u16free", "0.7e1", Ok(7)),
        ("u16free", "65535.0", Ok(65535)),
        ("u16free", "6.5535e4", Ok(65535)),
        ("u16free", "-0.0", Ok(0)),
        ("u16free", "0.0", Ok(0)),
        ("u16free", "65536.0", Err(400)),
        ("u16free", "-1.0", Err(400)),
        ("u16free", "7.5", Err(400)),
        ("u16free", "1e300", Err(400)),
        ("u16free", "0.5", Err(400)),
        ("u16free", "65535.5", Err(400)),
        ("s16free", "-32768.0", Ok(-32768)),
        ("s16free", "32767.0", Ok(32767)),
        ("s16free", "-3.2768e4", Ok(-32768)),
        ("s16free", "-1.0", Ok(-1)),
        ("s16free", "-0.0", Ok(0)),
        ("s16free", "-32769.0", Err(400)),
        ("s16free", "32768.0", Err(400)),
        ("s16free", "-1.5", Err(400)),
        ("s16free", "-1e300", Err(400)),
        ("s16", "-100.0", Ok(-100)),
        ("s16", "1e2", Ok(100)),
        ("s16", "101.0", Err(422)),
        ("s16", "-101.0", Err(422)),
        ("i32sw", "-2147483648.0", Ok(-2_147_483_648)),
        ("i32sw", "2147483647.0", Ok(2_147_483_647)),
        ("i32sw", "65538.0", Ok(65538)),
        ("i32sw", "-0.0", Ok(0)),
        ("i32sw", "2147483648.0", Err(400)),
        ("i32sw", "-2147483649.0", Err(400)),
        ("i32sw", "0.1", Err(400)),
        ("i32v", "-70000.0", Ok(-70000)),
        ("i32v", "7e4", Ok(70000)),
        ("i32v", "70001.0", Err(422)),
        ("i32v", "-7.0001e4", Err(422)),
        ("i32v", "69999.5", Err(400)),
        ("u32v", "4294967295.0", Ok(4_294_967_295)),
        ("u32v", "4.294967295e9", Ok(4_294_967_295)),
        ("u32v", "-0.0", Ok(0)),
        ("u32v", "4294967296.0", Err(400)),
        ("u32v", "-1.0", Err(400)),
        ("u32v", "1e300", Err(400)),
    ]
}

/// docs/EDGE.md: a whole number may be sent as `12`, `12.0` or `1.2e1`.
/// In each integer format, a whole float at the format's edges is the
/// whole number; one that is not whole or does not fit is a 400 naming
/// the format's range, never rounded or wrapped; one outside `min=` and
/// `max=` is a 422 as its integer would be.
#[test]
fn a_whole_number_may_be_sent_as_a_float_in_each_int_format() {
    let sim = fill().start_running();
    let cases = whole_float_cases();
    for (name, sent, want) in cases {
        let before = held(&sim, name);
        let body = format!("{{\"value\":{sent}}}");
        let r = put(&sim, name, &body, None);
        let what = format!("{name} = {sent}");
        match want {
            Ok(v) => {
                written(&r, name);
                wait_held(&sim, name, *v);
                let now = held(&sim, name);
                assert!(
                    now.is_i64() || now.is_u64(),
                    "{what}: held as a whole number: {now}"
                );
            }
            Err(status) => {
                let e = refused(&r, *status, &what);
                if *status == 400 {
                    assert!(e.contains("whole number"), "{what}: {e:?}");
                }
                sim.wait_scans(2);
                assert_eq!(held(&sim, name), before, "{what}: changed");
            }
        }
    }
    // A refusal gives the share's name and its format's range.
    for (name, sent, range) in [
        ("u16free", "7.5", "0 to 65535"),
        ("s16free", "-1.5", "-32768 to 32767"),
        ("i32sw", "0.5", "-2147483648 to 2147483647"),
        ("u32v", "-1.0", "0 to 4294967295"),
    ] {
        let e = refused(
            &put(&sim, name, &format!("{{\"value\":{sent}}}"), None),
            400,
            name,
        );
        let want = format!("{name} takes a whole number from {range}");
        assert!(e.contains(&want), "{e:?} lacks {want:?}");
    }
    // The program reads the whole number: i32sw drives i32out, s16
    // drives s16out.
    written(&put(&sim, "i32sw", r#"{"value":-1.0}"#, None), "i32sw");
    written(&put(&sim, "s16", r#"{"value":-2.0}"#, None), "s16");
    wait_held(&sim, "i32out", -1);
    wait_held(&sim, "s16out", -2);
    // The log shows a whole number, and the words a client would send.
    let l = log(&sim);
    let e = l
        .iter()
        .find(|e| e["names"] == json!(["i32sw"]) && e["result"] == "written")
        .unwrap_or_else(|| panic!("{l:?}"));
    assert_eq!(
        (&e["values"], &e["data"]),
        (&json!([-1]), &json!([65535, 65535])),
        "{e}"
    );
    // A bool and a real are as before.
    refused(
        &put(&sim, "run_cmd", r#"{"value":1.0}"#, None),
        400,
        "1.0 for a bool",
    );
    written(
        &put(&sim, "fill_weight", r#"{"value":7.5e1}"#, None),
        "fill_weight",
    );
    wait_held(&sim, "fill_weight", 75.0);
}

/// A 404 and a 400 name no value to change: the log is as it was. Every
/// other answer is logged.
#[test]
fn a_404_and_a_400_leave_the_log_and_the_rest_are_logged() {
    let sim = fill().start_running();
    assert_eq!(log(&sim), Vec::<Value>::new());
    refused(&put(&sim, "nothing", &value(1), None), 404, "404");
    refused(&put(&sim, "fill_weight", "{}", None), 400, "400");
    refused(&put(&sim, "recipe", "{}", None), 400, "400 on a locked value");
    refused(&put(&sim, "level", "x", None), 400, "400 on a read-only value");
    assert_eq!(log(&sim), Vec::<Value>::new(), "a 404 and a 400 are not logged");
    let answers = [
        put(&sim, "fill_weight", &value(100), None),
        put(&sim, "fill_weight", &value(1000), None),
        put(&sim, "recipe", &value(2), None),
        put(&sim, "level", &value(2), None),
        put(&sim, "speed", &value(2), None),
        put(&sim, "notused", &value(2), None),
    ];
    let statuses: Vec<_> = answers.iter().map(|r| r.status).collect();
    assert_eq!(statuses, [200, 422, 401, 409, 409, 409]);
    let l = log(&sim);
    let mut names: Vec<_> = l.iter().map(|e| e["names"][0].as_str().unwrap_or("?")).collect();
    names.reverse();
    assert_eq!(
        names,
        [
            "fill_weight",
            "fill_weight",
            "recipe",
            "level",
            "speed",
            "notused"
        ],
        "{l:?}"
    );
}

/// Written and refused are kept apart: no number of refusals over the API
/// pushes out a write that went through. `dropped` counts what went.
#[test]
fn api_refusals_cannot_push_out_written_entries() {
    let sim = fill().start_running();
    for v in 100..105 {
        written(&put(&sim, "fill_weight", &value(v), None), "fill_weight");
    }
    for v in 501..541 {
        refused(&put(&sim, "fill_weight", &value(v), None), 422, &v.to_string());
    }
    let j = sim.get("/api/writes");
    let l = j["writes"].as_array().unwrap();
    let kept: Vec<_> = l
        .iter()
        .filter(|e| e["result"] == "written")
        .filter_map(|e| e["values"][0].as_f64())
        .collect();
    assert_eq!(kept, [104.0, 103.0, 102.0, 101.0, 100.0], "{j}");
    let refusals = l.iter().filter(|e| e["result"] == "refused").count();
    assert_eq!(refusals, 32, "{j}");
    assert_eq!(j["dropped"], 8, "{j}");
    let oldest = l
        .iter()
        .filter(|e| e["result"] == "refused")
        .filter_map(|e| e["values"][0].as_f64())
        .fold(f64::INFINITY, f64::min);
    assert!(
        (oldest - 509.0).abs() < f64::EPSILON,
        "the oldest refusals went: {j}"
    );
}

/// Two writers at once, each its own values: every write answered 200,
/// every one listed, none lost, and the value is one of them. Two, not
/// more: the Skipper serves four connections at a time and gives a fifth
/// no reply (`hostile.rs`), and a writer's last connection may still hold
/// its place for a moment after its reply.
#[test]
fn writers_at_once_lose_no_write_and_no_row() {
    let sim = fill().start_running();
    let sim = &sim;
    thread::scope(|s| {
        for t in 0..2_u32 {
            s.spawn(move || {
                for k in 0..20_u32 {
                    let v = 100 + t * 50 + k;
                    written(&put(sim, "fill_weight", &value(v), None), "fill_weight");
                }
            });
        }
    });
    let j = sim.get("/api/writes");
    let mut got: Vec<_> = j["writes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["values"][0].as_f64())
        .collect();
    got.sort_by(f64::total_cmp);
    let want: Vec<f64> = (0..2_u32)
        .flat_map(|t| (0..20_u32).map(move |k| f64::from(100 + t * 50 + k)))
        .collect();
    let mut want = want;
    want.sort_by(f64::total_cmp);
    assert_eq!(got, want, "{j}");
    assert_eq!(j["dropped"], 0, "{j}");
    let now = held(sim, "fill_weight").as_f64().unwrap();
    assert!(want.contains(&now), "{now}");
}

/// `value` and `write` in the register list for each kind of share, and
/// `write` null for a value the loaded program does not take as an input.
#[test]
fn the_register_list_says_what_each_value_holds_and_how_it_is_written() {
    let sim = fill().start();
    for (name, write, access, value) in [
        ("fill_weight", json!("open"), "read/write", json!(0.0)),
        ("run_cmd", json!("open"), "read/write", json!(false)),
        ("recipe", json!("token"), "locked", json!(0)),
        ("level", Value::Null, "read", json!(0.0)),
        ("speed", Value::Null, "read", json!(0)),
        ("shown", Value::Null, "locked", json!(0)),
        ("s16", json!("open"), "read/write", json!(0)),
        ("i32sw", json!("open"), "read/write", json!(0)),
        ("notused", Value::Null, "read", json!(0)),
    ] {
        let r = row(&sim, name);
        assert_eq!(r["write"], write, "{name}: {r}");
        assert_eq!(r["access"], access, "{name}: {r}");
        assert!(same(&r["value"], &value), "{name}: {r}");
        let kind_ok = match r["type"].as_str() {
            Some("bool") => r["value"].is_boolean(),
            Some("int") => r["value"].is_i64() || r["value"].is_u64(),
            Some("real") => r["value"].is_number(),
            other => panic!("{name}: type {other:?}"),
        };
        assert!(kind_ok, "{name}: value of its kind: {r}");
    }
    sim.run("fill");
    wait_held(&sim, "shown", 7);
    assert_eq!(row(&sim, "shown")["write"], Value::Null);
    written(&put(&sim, "run_cmd", &value(true), None), "run_cmd");
    wait_held(&sim, "run_cmd", true);
    written(&put(&sim, "recipe", &value(65535), Some(TOKEN)), "recipe");
    wait_held(&sim, "recipe", 65535);
    // A real reads as the shortest text of its f32, as the write log
    // shows it: 60.1 reads 60.1, not the f32 widened (60.099998474121094).
    for (name, v) in [
        ("fill_weight", 60.1),
        ("tenth", 0.1),
        ("tenth", -3.4e38),
        ("fill_weight", 123.456),
    ] {
        written(&put(&sim, name, &value(v), None), name);
        wait_held(&sim, name, v);
        assert_eq!(held(&sim, name), json!(v), "{name}: the shortest text");
        let l = log(&sim);
        assert_eq!(l[0]["values"], json!([v]), "{name}: as the log shows it");
    }

    // A program that takes none of them: nothing is written any more.
    let r = sim.deploy("bare", BARE);
    assert!(matches!(r.status, 200 | 201), "{}", r.text());
    wait("the register list to follow the new program", || {
        let r = row(&sim, "fill_weight");
        when(r["write"].is_null(), r)
    });
    for (name, v) in [
        ("fill_weight", json!(60)),
        ("run_cmd", json!(false)),
        ("recipe", json!(60)),
        ("s16", json!(60)),
    ] {
        let r = row(&sim, name);
        assert_eq!(r["write"], Value::Null, "{name}: {r}");
        let token = (name == "recipe").then_some(TOKEN);
        refused(&put(&sim, name, &value(v), token), 409, name);
    }
    let l = log(&sim);
    assert_eq!(
        l.iter().take(4).filter(|e| e["result"] == "refused").count(),
        4,
        "the 409s are logged: {l:?}"
    );
}

/// Stop needs no token (no token, a wrong one, any name) and stops what
/// runs; Run and Restart without the right token are 401 and start
/// nothing. A Stop is not a write to a shared value: the log has none.
#[test]
fn a_stop_needs_no_token_and_run_and_restart_still_do() {
    let sim = fill().start_running();
    for (action, token) in [
        ("run", None),
        ("restart", None),
        ("restart", Some("tok-7f3a91c3")),
    ] {
        let r = sim.ask("POST", &format!("/api/modules/fill/{action}"), token, None, "");
        assert_eq!(r.status, 401, "{action} {token:?}: {}", r.text());
    }
    let before = sim.boots();
    sim.wait_scans(3);
    assert_eq!(sim.state()["run"], "running");

    let r = sim.ask("POST", "/api/modules/fill/stop", None, None, "");
    assert_eq!(r.status, 200, "{}", r.text());
    sim.wait_run("stopped");
    for (action, token) in [("run", None), ("run", Some("tok-7f3a91c3")), ("restart", None)] {
        let r = sim.ask("POST", &format!("/api/modules/fill/{action}"), token, None, "");
        assert_eq!(r.status, 401, "{action} {token:?}: {}", r.text());
    }
    assert_eq!(sim.state()["run"], "stopped");

    for (name, token) in [("fill", Some("wrong")), ("nobody", None), ("FILL", Some(""))] {
        sim.run("fill");
        let r = sim.ask("POST", &format!("/api/modules/{name}/stop"), token, None, "");
        assert_eq!(r.status, 200, "{name} {token:?}: {}", r.text());
        sim.wait_run("stopped");
    }
    assert_eq!(sim.boots(), before, "no restart");
    assert_eq!(log(&sim), Vec::<Value>::new());
}

// ------------------------------------------------- a request from a page

/// What a browser adds to a request a page on another site sends: its
/// `Origin`, in each way it can be written. None carries the header
/// Helmsman's own page sends, nor a valid token.
const FOREIGN: [&str; 8] = [
    "Origin: http://evil.example\r\n",
    "Origin: null\r\n",
    "Origin: \r\n",
    "origin: http://evil.example\r\n",
    "ORIGIN: http://evil.example\r\n",
    "Origin: http://evil.example\r\nX-Helmsman: 1\r\n",
    "Origin: http://evil.example\r\nX-Helmsman-Requests: 1\r\n",
    "Origin: http://evil.example\r\nAuthorization: Bearer tok-7f3a91c3\r\n",
];

/// docs/EDGE.md (after the open Stop): a request with no token that names
/// a page's `Origin` is acted on only with `X-Helmsman-Request: 1`; else
/// 403 and nothing is changed. Asserts the 403.
#[track_caller]
fn turned_away(r: &Reply, what: &str) {
    refused(r, 403, what);
}

/// The page that may control the Skipper in these tests, as its list
/// holds it (docs/EDGE.md, "Pages that may control the Skipper without
/// sign-in").
const OURS: &str = "http://helmsman.example:8081";

/// Pages with Helmsman's header that are not [`OURS`]: another site, a
/// file or a sandbox (`null`), and one that also carries a token that is
/// not the Skipper's.
const OTHER_PAGES: [&str; 4] = [
    "Origin: http://evil.example\r\nX-Helmsman-Request: 1\r\n",
    "Origin: null\r\nx-helmsman-request: 1\r\n",
    "ORIGIN: http://evil.example\r\nX-HELMSMAN-REQUEST: 1\r\n",
    "Origin: http://evil.example\r\nAuthorization: Bearer wrong\r\nX-Helmsman-Request: 1\r\n",
];

/// docs/EDGE.md, the refusals for a page the list does not let through:
/// 403, says nothing was changed, never shows the token.
#[track_caller]
fn not_let_through(r: &Reply, what: &str) -> String {
    assert_eq!(r.status, 403, "{what}: {}", r.text());
    let e = r.json()["error"]
        .as_str()
        .unwrap_or_else(|| panic!("{what}: no error text in {}", r.text()))
        .to_string();
    assert!(e.contains(END), "{what}: {e:?}");
    assert!(!e.contains(TOKEN), "{what}: {e:?}");
    e
}

/// A Stop from another page with no token and no header is 403 and the
/// program runs on. With Helmsman's header it stops the program from any
/// page, listed or not, and with an empty list or [`OURS`] listed alike
/// (docs/EDGE.md: the Stop is open, the list guards the value writes);
/// the token, or no `Origin`, stops it either way.
#[test]
fn a_tokenless_stop_from_another_page_is_turned_away_and_the_program_runs_on() {
    let sim = fill().start_running();
    assert_eq!(
        sim.get("/api/settings")["pages"],
        json!([]),
        "a fresh list is empty"
    );
    let runs_on = |what: &str| {
        let before = sim.scans();
        sim.wait_scans(10);
        let s = sim.state();
        assert_eq!(s["run"], "running", "{what}: {s}");
        assert!(sim.scans() >= before + 10, "{what}: it scans on");
        assert_eq!(sim.stopped(), Value::Null, "{what}: no stop recorded");
    };
    let stops = |head: &str| {
        let r = send(&sim, "POST", "/api/modules/fill/stop", head, "");
        assert_eq!(r.status, 200, "{head:?}: {}", r.text());
        sim.wait_run("stopped");
        sim.run("fill");
    };
    for head in FOREIGN {
        for name in ["fill", "nobody"] {
            let r = send(&sim, "POST", &format!("/api/modules/{name}/stop"), head, "");
            turned_away(&r, &format!("stop {name} with {head:?}"));
        }
    }
    runs_on("without the header");
    let ours = format!("Origin: {OURS}\r\nX-Helmsman-Request: 1\r\n");
    let with_header = |when: &str| {
        // Whatever name is sent, as an open Stop already is.
        for head in OTHER_PAGES.iter().copied().chain([ours.as_str()]) {
            for name in ["fill", "nobody"] {
                let r = send(&sim, "POST", &format!("/api/modules/{name}/stop"), head, "");
                assert_eq!(r.status, 200, "{when}: {name} with {head:?}: {}", r.text());
                sim.wait_run("stopped");
                sim.run("fill");
                sim.wait_run("running");
            }
        }
    };
    with_header("empty list");
    for head in [
        "Origin: http://evil.example\r\nAuthorization: Bearer tok-7f3a91c2\r\n",
        "",
        "Authorization: Bearer wrong\r\n",
    ] {
        stops(head);
    }

    assert_eq!(sim.list_pages(&[OURS]), json!([OURS]));
    sim.run("fill");
    for head in FOREIGN
        .iter()
        .chain(["Origin: http://helmsman.example:8081\r\n"].iter())
    {
        if head.contains("Authorization") {
            continue;
        }
        let r = send(&sim, "POST", "/api/modules/fill/stop", head, "");
        assert_eq!(r.status, 403, "listed {OURS}: {head:?}: {}", r.text());
    }
    runs_on("no header, with our page listed");
    with_header("our page listed");
    for head in [
        "ORIGIN: HTTP://HELMSMAN.EXAMPLE:8081\r\nX-HELMSMAN-REQUEST: 1\r\n",
        "Origin: http://helmsman.example:8081\r\nAuthorization: Bearer wrong\r\nX-Helmsman-Request: 1\r\n",
        "Origin: http://evil.example\r\nAuthorization: Bearer tok-7f3a91c2\r\n",
        "",
        "Authorization: Bearer wrong\r\n",
    ] {
        stops(head);
    }
}

/// Run and Restart are as they were: the token, whatever the `Origin`.
#[test]
fn run_and_restart_from_a_page_still_take_the_token() {
    let sim = fill().start();
    for action in ["run", "restart"] {
        for head in [
            "Origin: http://evil.example\r\n",
            "Origin: http://evil.example\r\nX-Helmsman-Request: 1\r\n",
        ] {
            let r = send(&sim, "POST", &format!("/api/modules/fill/{action}"), head, "");
            assert_eq!(r.status, 401, "{action} {head:?}: {}", r.text());
        }
    }
    assert_eq!(sim.state()["run"], "stopped");
    let tok = format!("Origin: http://evil.example\r\nAuthorization: Bearer {TOKEN}\r\n");
    for action in ["run", "restart"] {
        let r = send(&sim, "POST", &format!("/api/modules/fill/{action}"), &tok, "");
        assert_eq!(r.status, 200, "{action}: {}", r.text());
        sim.wait_run("running");
    }
}

/// A write from another page with no token is 403 and writes nothing,
/// to an open value or a locked one, with a body that would be taken or
/// not, to a name that is shared or not; so is one with Helmsman's header
/// while the list is empty, or from a page not on it. Helmsman's header
/// from a listed page, or the token from any page, lets it through to the
/// guards a write always meets.
#[test]
fn a_tokenless_write_from_another_page_is_turned_away() {
    let sim = fill().start_running();
    set_up(&sim);
    for head in FOREIGN {
        for (name, body) in [
            ("fill_weight", value(130)),
            ("run_cmd", value(true)),
            ("recipe", value(9)),
            ("fill_weight", value(999)),
        ] {
            turned_away(
                &put_auth(&sim, name, &body, head),
                &format!("{name} {body} {head:?}"),
            );
        }
        for (name, body) in [("fill_weight", "x"), ("nothing", r#"{"value":1}"#)] {
            let r = put_auth(&sim, name, body, head);
            assert!(
                matches!(r.status, 400 | 403 | 404),
                "{name} {body} {head:?}: {} {}",
                r.status,
                r.text()
            );
        }
    }
    as_set_up(&sim, "after the writes from another page");
    let ours = format!("Origin: {OURS}\r\nX-Helmsman-Request: 1\r\n");
    let other_pages = || OTHER_PAGES.iter().copied().chain([ours.as_str()]);
    for head in other_pages() {
        for (name, body) in [
            ("fill_weight", value(130)),
            ("run_cmd", value(true)),
            ("recipe", value(9)),
        ] {
            not_let_through(
                &put_auth(&sim, name, &body, head),
                &format!("empty list: {name} {body} {head:?}"),
            );
        }
    }
    as_set_up(&sim, "after the writes with an empty list");

    assert_eq!(sim.list_pages(&[OURS]), json!([OURS]));
    sim.run("fill");
    set_up(&sim);
    for head in OTHER_PAGES {
        for (name, body) in [("fill_weight", value(130)), ("run_cmd", value(true))] {
            not_let_through(
                &put_auth(&sim, name, &body, head),
                &format!("listed {OURS}: {name} {body} {head:?}"),
            );
        }
    }
    turned_away(
        &put_auth(&sim, "fill_weight", &value(130), &format!("Origin: {OURS}\r\n")),
        "our page without the header",
    );
    as_set_up(&sim, "after the writes from pages not listed");

    let page = ours.as_str();
    written(&put_auth(&sim, "fill_weight", &value(130), page), "fill_weight");
    wait_held(&sim, "level", 260.0);
    refused(
        &put_auth(&sim, "fill_weight", &value(999), page),
        422,
        "outside, with the header",
    );
    refused(
        &put_auth(&sim, "recipe", &value(9), page),
        401,
        "locked, with the header and no token",
    );
    let tok = format!("Origin: http://evil.example\r\nAuthorization: Bearer {TOKEN}\r\n");
    written(&put_auth(&sim, "fill_weight", &value(140), &tok), "fill_weight");
    written(&put_auth(&sim, "recipe", &value(9), &tok), "recipe");
    wait_held(&sim, "speed", 10);
    wait_held(&sim, "level", 280.0);
}

/// The guard is for what changes something: the reads stay open from any
/// page, and every origin's preflight is answered, `X-Helmsman-Request`
/// among the headers it allows (docs/EDGE.md).
#[test]
fn reads_and_preflights_from_a_page_are_answered() {
    let sim = fill().start_running();
    for path in [
        "/api/registers",
        "/api/writes",
        "/registers",
        "/writes",
        "/api/node",
    ] {
        let r = send(&sim, "GET", path, "Origin: http://evil.example\r\n", "");
        assert_eq!(r.status, 200, "{path}: {}", r.text());
    }
    for path in ["/api/registers/fill_weight", "/api/modules/fill/stop"] {
        let r = send(
            &sim,
            "OPTIONS",
            path,
            "Origin: http://evil.example\r\nAccess-Control-Request-Method: PUT\r\nAccess-Control-Request-Headers: x-helmsman-request\r\n",
            "",
        );
        assert_eq!(r.status, 204, "{path}: {}", r.text());
        assert_eq!(r.header("access-control-allow-origin"), Some("*"), "{}", r.head);
        let allowed = r
            .header("access-control-allow-headers")
            .unwrap_or("")
            .to_lowercase();
        assert!(allowed.contains("x-helmsman-request"), "{}", r.head);
    }
}

// ------------------------------------- the pages that may control it

/// `PUT /api/settings` with `body` and `auth` as written.
#[track_caller]
fn put_settings(sim: &Sim, auth: &str, body: &str) -> Reply {
    send(sim, "PUT", "/api/settings", auth, body)
}

/// The page's form, `fields` as a browser encodes them.
#[track_caller]
fn post_form(sim: &Sim, fields: &str) -> Reply {
    sim.ask(
        "POST",
        "/settings",
        None,
        Some("application/x-www-form-urlencoded"),
        fields,
    )
}

/// The list as `GET /api/settings` reads it.
#[track_caller]
fn pages(sim: &Sim) -> Value {
    sim.get("/api/settings")["pages"].clone()
}

fn refused_list_saves(sim: &Sim, auth: &str) {
    for (head, body, status) in [
        ("", json!({ "pages": ["https://evil.example"] }), 401),
        (
            "Authorization: Bearer wrong\r\n",
            json!({ "pages": ["https://evil.example"] }),
            401,
        ),
        (
            "Origin: https://evil.example\r\nX-Helmsman-Request: 1\r\n",
            json!({ "pages": ["https://evil.example"] }),
            401,
        ),
        (
            auth,
            json!({ "pages": ["http://a", "http://b", "http://c", "http://d", "http://e"] }),
            422,
        ),
        (auth, json!({ "pages": ["null"] }), 422),
        (auth, json!({ "pages": ["file:///hmi.html"] }), 422),
        (auth, json!({ "pages": ["http://user@hmi.example"] }), 422),
        (auth, json!({ "pages": ["http://hmi.example:65536"] }), 422),
        (
            auth,
            json!({ "pages": [format!("https://{}", "a".repeat(80))] }),
            422,
        ),
    ] {
        let r = put_settings(sim, head, &body.to_string());
        assert_eq!(r.status, status, "{head:?} {body}: {}", r.text());
        if status == 422 {
            let e = r.json()["error"].as_str().unwrap_or_default().to_string();
            assert!(e.starts_with("pages: "), "{body}: {e:?}");
        }
    }
}

/// docs/EDGE.md: the list is set with `PUT /api/settings` and the token,
/// or on the Skipper's own page, one address a line; each address is kept
/// as the browser names it in `Origin`; what it cannot hold is 422 and
/// saves nothing; without the token nothing is saved; a save restarts the
/// Skipper, and the list survives a power cut.
#[test]
fn the_list_is_set_with_the_token_read_back_as_a_browser_names_each_page_and_kept() {
    let sim = fill().start();
    assert_eq!(pages(&sim), json!([]));
    let auth = format!("Authorization: Bearer {TOKEN}\r\n");
    let boots = sim.boots();
    refused_list_saves(&sim, &auth);
    assert_eq!(sim.boots(), boots, "nothing refused restarted it");
    assert_eq!(pages(&sim), json!([]), "nothing refused was saved");

    let listed = sim.list_pages(&[
        "HTTPS://HMI.Example:443/monitor/?x=1#y",
        "http://192.168.3.10:8081/",
        "https://hmi.example",
        "http://[::1]:80",
    ]);
    assert_eq!(
        listed,
        json!(["https://hmi.example", "http://192.168.3.10:8081", "http://[::1]"])
    );
    assert_eq!(sim.boots(), boots + 1, "one save, one restart");
    sim.power_cycle();
    assert_eq!(pages(&sim), listed, "kept through a power cut");

    // The page's form: one a line, CRLF as a browser sends a textarea,
    // blank lines and space ignored; without the current token, nothing.
    let lines = "pages=%0D%0Ahttp%3A%2F%2FHelmsman.Example%3A8081%2Fhmi%0D%0A%0D%0A++https%3A%2F%2Fhmi.example%3A443++%0D%0A";
    let boots = sim.boots();
    for fields in [
        lines.to_string(),
        format!("{lines}&auth=wrong"),
        format!("{lines}&auth="),
    ] {
        let r = post_form(&sim, &fields);
        assert_eq!(r.status, 401, "{fields}: {}", r.text());
    }
    let r = post_form(&sim, &format!("{lines}&auth={TOKEN}%0D%0Anull"));
    assert_eq!(r.status, 401, "a token with more after it is not the token");
    let r = post_form(&sim, &format!("pages=https%3A%2F%2Fa%0D%0Anull&auth={TOKEN}"));
    assert_eq!(r.status, 422, "{}", r.text());
    assert!(
        r.text().contains("&quot;null&quot;"),
        "names the line: {}",
        r.text()
    );
    assert_eq!(sim.boots(), boots, "nothing refused restarted it");
    assert_eq!(pages(&sim), listed, "nothing refused was saved");

    let r = post_form(&sim, &format!("{lines}&auth={TOKEN}"));
    assert_eq!(r.status, 303, "{}", r.text());
    sim.wait_boot(boots + 1);
    assert_eq!(pages(&sim), json!([OURS, "https://hmi.example"]));
    let page = sim.ask("GET", "/settings", None, None, "").text();
    assert!(
        page.contains(&format!("{OURS}\nhttps://hmi.example"))
            || page.contains(&format!("{OURS}\r\nhttps://hmi.example")),
        "the page shows the list, one a line: {page}"
    );
    assert!(!page.contains(TOKEN), "{page}");

    // A save that leaves the list out keeps it; an empty field empties it.
    let r = put_settings(&sim, &auth, r#"{"name":"press-5"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    sim.wait_boot(boots + 2);
    assert_eq!(pages(&sim), json!([OURS, "https://hmi.example"]));
    let r = post_form(&sim, &format!("pages=&auth={TOKEN}"));
    assert_eq!(r.status, 303, "{}", r.text());
    sim.wait_boot(boots + 3);
    assert_eq!(pages(&sim), json!([]));
    assert_eq!(sim.boots(), boots + 3, "one restart a save, none for a refusal");
}

/// With pages listed, no value write a page that is not on the list
/// sends with no token changes anything: the program runs on, every
/// value holds, and the write log has no entry for it. A page on the
/// list, its address written as a browser might (case, the scheme's own
/// port), may. The Stop is open: one from a page not on the list, with
/// Helmsman's header, stops the program (docs/EDGE.md).
#[test]
fn a_page_not_on_the_list_changes_nothing_and_a_listed_one_may() {
    let sim = fill().start();
    assert_eq!(
        sim.list_pages(&[OURS, "https://hmi.example"]),
        json!([OURS, "https://hmi.example"])
    );
    sim.run("fill");
    set_up(&sim);
    let logged = log(&sim).len();
    for origin in [
        // The other scheme of a listed page, both ways.
        "https://helmsman.example:8081",
        "http://hmi.example",
        // Another port, none, the scheme's own of the other scheme.
        "http://helmsman.example",
        "http://helmsman.example:8082",
        "https://hmi.example:80",
        // Names that start or end like a listed one.
        "http://helmsman.example.evil.example:8081",
        "https://hmi.example.evil.example",
        "https://evilhmi.example",
        "https://hmi.exampl",
        // Not a page's address.
        "null",
        "",
        "file://",
        "https://user@hmi.example",
        "https://hmi.example:0",
    ] {
        for auth in ["", "Authorization: Bearer junk\r\n", "Authorization: Bearer \r\n"] {
            let head = format!("Origin: {origin}\r\n{auth}X-Helmsman-Request: 1\r\n");
            for (name, body) in [("fill_weight", value(130)), ("run_cmd", value(true))] {
                not_let_through(&put_auth(&sim, name, &body, &head), &format!("{name} {head:?}"));
            }
        }
    }
    as_set_up(&sim, "after the requests from pages not on the list");
    let s = sim.state();
    assert_eq!(s["run"], "running", "{s}");
    assert_eq!(sim.stopped(), Value::Null, "no stop recorded");
    assert_eq!(log(&sim).len(), logged, "none of them is in the write log");

    // The listed pages, as a browser or a person might write them.
    for (origin, v, level) in [
        ("HTTPS://HMI.EXAMPLE:443", 130, 260.0),
        ("https://Hmi.Example", 135, 270.0),
        ("HTTP://HELMSMAN.EXAMPLE:8081", 140, 280.0),
    ] {
        let head = format!("Origin: {origin}\r\nX-Helmsman-Request: 1\r\n");
        written(&put_auth(&sim, "fill_weight", &value(v), &head), "fill_weight");
        wait_held(&sim, "level", level);
    }
    assert_eq!(log(&sim).len(), logged + 3, "each write is logged");
    for origin in ["HTTPS://hmi.example:443", "http://evil.example", "null"] {
        let head = format!("Origin: {origin}\r\nX-Helmsman-Request: 1\r\n");
        let r = send(&sim, "POST", "/api/modules/fill/stop", &head, "");
        assert_eq!(r.status, 200, "{origin}: {}", r.text());
        sim.wait_run("stopped");
        sim.run("fill");
    }
}

/// A Skipper whose saved I/O list does not read shares nothing: a write
/// is refused with what to check, "Nothing was changed.", and not a fault
/// of the Skipper's (no 5xx).
#[test]
fn a_write_to_a_skipper_whose_list_does_not_read_is_refused() {
    let sim = Start::with(crate::fixtures::MAP_BAD, ("fill", FILL)).start();
    for (name, body) in [
        ("guard", value(true)),
        ("fill_weight", value(100)),
        ("x", "x".into()),
    ] {
        let e = refused(&put(&sim, name, &body, Some(TOKEN)), 409, name);
        assert!(e.to_lowercase().contains("list"), "says what to check: {e:?}");
    }
    assert_eq!(sim.get("/api/registers")["registers"], json!([]));
}
