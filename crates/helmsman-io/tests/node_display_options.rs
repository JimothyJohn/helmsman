//! Display options on a node's I/O map (`unit=`, `min=`, `max=`, `warn=`,
//! `alarm=`, `decimals=`; here beside `node_map.rs`, which also holds the node
//! to the box's parser), read through the public parser and through
//! `GET /api/signals` the way a canvas reads them. The same refusals as the
//! box's parser (crates/helmsman-io), and a unit the box would refuse stays
//! ignored on the node: maps written before this still load.
//!
//! Every refusal is paired with the same line made valid, so a parser that
//! refuses the keys outright cannot pass.

use helmsman_nodecore::api::{NodeView, SignalView, signals};
use helmsman_nodecore::http::{self, Read};
use helmsman_nodecore::iomap::parse;
use helmsman_nodecore::router::{Outcome, handle};
use helmsman_nodecore::settings::Settings;
use serde_json::{Value as Json, json};

const DEVICE: &str = "device rio modbus-tcp 192.168.3.50:502 unit=1\n";

fn numeric_lines(opts: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "device in",
            format!("{DEVICE}in level real rio hr:5:f32 unit=mm {opts}\n"),
        ),
        (
            "device out",
            format!("{DEVICE}out level int rio hr:8:i16 {opts}\n"),
        ),
        ("sim in", format!("in level real sim unit=mm {opts}\n")),
        ("sim out", format!("out level int sim {opts}\n")),
    ]
}

fn bool_lines(opts: &str) -> Vec<(&'static str, String)> {
    vec![
        ("device in", format!("{DEVICE}in level bool rio di:1 {opts}\n")),
        (
            "device out",
            format!("{DEVICE}out level bool rio coil:0 {opts}\n"),
        ),
        ("sim in", format!("in level bool sim {opts}\n")),
        ("sim out", format!("out level bool sim {opts}\n")),
    ]
}

fn refused(what: &str, src: &str) {
    match parse(src) {
        Ok(_) => panic!("{what}: accepted\n{src}"),
        Err(bad) => {
            assert!(
                bad.why.contains("level"),
                "{what}: the error does not name the point: {bad}\n{src}"
            );
            assert!(
                (1..=src.lines().count()).contains(&bad.line),
                "{what}: line number out of range: {bad}"
            );
        }
    }
}

fn accepted(what: &str, src: &str) {
    if let Err(bad) = parse(src) {
        panic!("{what}: refused: {bad}\n{src}");
    }
}

#[test]
fn every_good_option_is_accepted_on_every_kind_of_numeric_point() {
    for opts in [
        "min=0 max=100",
        "min=-5.5 max=1e3",
        "min=0",
        "max=100",
        "warn=10..80",
        "warn=..80",
        "warn=10..",
        "alarm=5..90",
        "alarm=..90",
        "alarm=5..",
        "decimals=0",
        "decimals=3",
        "min=0 max=100 warn=10..80 alarm=5..90 decimals=1",
        "decimals=2 alarm=5..90 warn=10..80 max=100 min=0",
        "warn=10..80 alarm=10..80",
        "warn=10..10",
    ] {
        for (what, src) in numeric_lines(opts) {
            accepted(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn a_bool_point_takes_none_of_them() {
    for opts in [
        "min=0",
        "max=1",
        "min=0 max=1",
        "warn=0..1",
        "warn=..1",
        "alarm=0..1",
        "decimals=1",
    ] {
        for (what, src) in bool_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
    for (what, src) in bool_lines("") {
        accepted(what, &src);
    }
}

#[test]
fn a_range_that_is_not_a_range_is_refused() {
    for opts in ["min=5 max=5", "min=6 max=5", "min=0 max=-1", "max=3 min=3"] {
        for (what, src) in numeric_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
    for opts in ["min=4 max=5", "min=-1 max=0"] {
        for (what, src) in numeric_lines(opts) {
            accepted(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn a_value_that_is_not_a_number_is_refused() {
    for opts in [
        "min=abc",
        "min=nan",
        "min=NaN",
        "max=nan",
        "min=",
        "max=1,5",
        "warn=nan..5",
        "warn=1..nan",
        "warn=a..b",
        "alarm=x..5",
        "alarm=1..y",
        "warn=5",
        "decimals=x",
        "decimals=",
        "decimals=1.5",
        "decimals=-1",
    ] {
        for (what, src) in numeric_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn decimals_outside_zero_to_three_are_refused() {
    for opts in [
        "decimals=4",
        "decimals=10",
        "decimals=256",
        "decimals=99999999999999999999",
    ] {
        for (what, src) in numeric_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn limits_with_no_side_are_refused() {
    for opts in ["warn=..", "alarm=..", "warn=.. alarm=1..2"] {
        for (what, src) in numeric_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn limits_out_of_order_are_refused() {
    for opts in [
        "warn=80..10",
        "alarm=90..5",
        "warn=10..80 alarm=11..90",
        "warn=10..80 alarm=5..79",
        "warn=10..80 alarm=20..30",
        "warn=..80 alarm=..70",
        "warn=10.. alarm=20..",
    ] {
        for (what, src) in numeric_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
    for opts in [
        "warn=..80 alarm=..90",
        "warn=10.. alarm=5..",
        "warn=10..80 alarm=5..90",
    ] {
        for (what, src) in numeric_lines(opts) {
            accepted(&format!("{what} `{opts}`"), &src);
        }
    }
}

const TWICE: [&str; 6] = [
    "min=1 min=2",
    "min=1 max=5 min=1",
    "max=5 max=6",
    "warn=1..2 warn=1..2",
    "alarm=1..2 alarm=0..3",
    "decimals=1 decimals=1",
];

#[test]
fn a_key_given_twice_on_a_device_point_is_refused() {
    for opts in TWICE {
        for (what, src) in numeric_lines(opts)
            .into_iter()
            .filter(|(w, _)| w.starts_with("device"))
        {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn a_key_given_twice_on_a_sim_point_is_refused() {
    for opts in TWICE {
        for (what, src) in numeric_lines(opts)
            .into_iter()
            .filter(|(w, _)| w.starts_with("sim"))
        {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
}

// ---- GET /api/signals -------------------------------------------------

fn view(io_map: &str, names: &[(&str, &'static str, bool)]) -> NodeView {
    NodeView {
        module: None,
        signals: names
            .iter()
            .map(|(name, dir, sim)| SignalView {
                name: (*name).to_string(),
                dir,
                value: None,
                quality: "good",
                point_error: None,
                sim: *sim,
            })
            .collect(),
        devices: Vec::new(),
        seq: 0,
        at_ms: 0,
        uptime_ms: 0,
        clock_offset_ms: None,
        heap_used: 0,
        heap_peak: 0,
        heap_size: 0,
        heap_external: None,
        mac: [0x02, 0, 0, 0, 0, 1],
        ip: Some([192, 168, 127, 250]),
        link_up: true,
        version: "test",
        board: "test",
        io_map: io_map.to_string(),
        shares: Vec::new(),
        one_block: false,
        check: None,
        firmware: None,
        keeps_stop: false,
        stopped: None,
        map_error: None,
    }
}

/// `GET /api/signals` through the router a node runs.
fn get_signals(v: &NodeView) -> Json {
    let raw = "GET /api/signals HTTP/1.1\r\nHost: node\r\n\r\n";
    let Ok(Read::Done(req, _)) = http::parse(raw.as_bytes()) else {
        panic!("request did not parse")
    };
    let Outcome::Reply(r) = handle(&req, v, &Settings::factory()) else {
        panic!("GET /api/signals was not a plain reply")
    };
    assert_eq!(r.status, 200);
    let j: Json = serde_json::from_slice(&r.body).unwrap();
    // The route and the helper the values stream uses say the same.
    assert_eq!(j, signals(v));
    j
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

#[test]
fn signals_carry_the_unit_and_every_display_option() {
    let map = format!(
        "{DEVICE}in level real rio hr:5:f32 unit=mm min=0 max=100 warn=10..80 alarm=5..90 decimals=1\n\
         out speed int sim unit=rpm warn=..3000 decimals=0\n"
    );
    let v = view(&map, &[("level", "in", false), ("speed", "out", true)]);
    let all = get_signals(&v);
    let level = by_name(&all, "level");
    assert_eq!(level["unit"], json!("mm"));
    assert_eq!(level["min"], json!(0.0));
    assert_eq!(level["max"], json!(100.0));
    assert_eq!(level["lo_warn"], json!(10.0));
    assert_eq!(level["hi_warn"], json!(80.0));
    assert_eq!(level["lo_alarm"], json!(5.0));
    assert_eq!(level["hi_alarm"], json!(90.0));
    assert_eq!(level["decimals"], json!(1));
    // Existing fields are unchanged.
    assert_eq!(level["name"], json!("level"));
    assert_eq!(level["dir"], json!("in"));
    assert_eq!(level["quality"], json!("good"));
    assert_eq!(level["sim"], json!(false));
    assert!(
        level.get("value").is_some() && level.get("point_error").is_some(),
        "{level}"
    );

    let speed = by_name(&all, "speed");
    assert_eq!(speed["unit"], json!("rpm"));
    assert_eq!(speed["hi_warn"], json!(3000.0));
    assert_eq!(speed["decimals"], json!(0));
    for k in ["min", "max", "lo_warn", "lo_alarm", "hi_alarm"] {
        assert_eq!(speed[k], Json::Null, "{k}: {speed}");
    }
    assert_eq!(speed["sim"], json!(true));
}

#[test]
fn a_signal_without_options_has_every_key_and_all_are_null() {
    let map = format!("{DEVICE}in level real rio hr:5:f32\nin flag bool rio di:1\nout lamp bool sim\n");
    let v = view(
        &map,
        &[
            ("level", "in", false),
            ("flag", "in", false),
            ("lamp", "out", true),
        ],
    );
    let all = get_signals(&v);
    for n in ["level", "flag", "lamp"] {
        let s = by_name(&all, n);
        for k in KEYS {
            assert_eq!(s.get(k), Some(&Json::Null), "{n}.{k}: {s}");
        }
    }
}

#[test]
fn options_belong_to_their_own_signal_only() {
    let map = format!(
        "{DEVICE}in a real rio hr:1:f32 unit=mm min=0 max=1\nin b real rio hr:3:f32\nin c real rio hr:5:f32 decimals=2\n"
    );
    let v = view(
        &map,
        &[("a", "in", false), ("b", "in", false), ("c", "in", false)],
    );
    let all = get_signals(&v);
    assert_eq!(by_name(&all, "a")["max"], json!(1.0));
    for k in KEYS {
        assert_eq!(by_name(&all, "b")[k], Json::Null, "b.{k}");
    }
    assert_eq!(by_name(&all, "c")["decimals"], json!(2));
    assert_eq!(by_name(&all, "c")["unit"], Json::Null);
    assert_eq!(by_name(&all, "c")["min"], Json::Null);
}

// ---- the lenient unit --------------------------------------------------

/// What the box refuses as a unit, written as tokens on a point line.
const BOX_REFUSED_UNITS: [&str; 4] = [
    "unit=",                  // empty
    "unit=abcdefghijklmnopq", // 17 characters
    "unit=a\u{7}b",           // unprintable
    "unit=#mm",               // `#` starts a comment, so the unit is empty
];

/// The unit `GET /api/signals` serves for `name` once `src` is the node's map.
fn unit_of(src: &str, name: &str) -> Option<String> {
    parse(src).unwrap_or_else(|e| panic!("{e}\n{src}"));
    let sim = src
        .lines()
        .any(|l| l.contains(&format!(" {name} ")) && l.trim_end().contains(" sim"));
    let v = view(src, &[(name, "in", sim)]);
    by_name(&get_signals(&v), name)["unit"]
        .as_str()
        .map(str::to_string)
}

#[test]
fn a_unit_the_box_would_refuse_is_ignored_on_the_node_and_the_map_loads() {
    for unit in BOX_REFUSED_UNITS {
        for (what, line) in [
            ("device", format!("{DEVICE}in level real rio hr:5:f32 {unit}\n")),
            (
                "device with options",
                format!("{DEVICE}in level real rio hr:5:f32 min=0 max=9 {unit}\n"),
            ),
            ("sim", format!("in level real sim {unit}\n")),
        ] {
            // The box really does refuse it (the premise of the guarantee).
            assert!(
                helmsman_io::text::parse(&line).is_err(),
                "{what} {unit:?}: the box accepts it, so this proves nothing"
            );
            assert_eq!(unit_of(&line, "level"), None, "{what} {unit:?}");
            let v = view(&line, &[("level", "in", what == "sim")]);
            assert_eq!(
                by_name(&get_signals(&v), "level")["unit"],
                Json::Null,
                "{what} {unit:?}"
            );
        }
    }
}

#[test]
fn a_good_unit_is_served_and_a_sixteen_character_one_too() {
    let sixteen = "abcdefghijklmnop";
    assert_eq!(
        unit_of(&format!("{DEVICE}in level real rio hr:5:f32 unit=mm\n"), "level").as_deref(),
        Some("mm")
    );
    assert_eq!(
        unit_of(
            &format!("{DEVICE}in level real rio hr:5:f32 unit={sixteen}\n"),
            "level"
        )
        .as_deref(),
        Some(sixteen)
    );
    let map = format!("{DEVICE}in level real rio hr:5:f32 unit=m/s\n");
    let v = view(&map, &[("level", "in", false)]);
    assert_eq!(by_name(&get_signals(&v), "level")["unit"], json!("m/s"));
    // Bool points have a unit too (it was never refused there).
    assert_eq!(
        unit_of(&format!("{DEVICE}in flag bool rio di:1 unit=on\n"), "flag").as_deref(),
        Some("on")
    );
}

#[test]
fn a_repeated_unit_on_a_device_point_loads_and_the_first_valid_one_is_kept() {
    let line = |units: &str| format!("{DEVICE}in level real rio hr:5:f32 {units}\n");
    assert_eq!(unit_of(&line("unit=mm unit=cm"), "level").as_deref(), Some("mm"));
    assert_eq!(unit_of(&line("unit=mm unit=mm"), "level").as_deref(), Some("mm"));
    assert_eq!(unit_of(&line("unit= unit=cm"), "level").as_deref(), Some("cm"));
    assert_eq!(
        unit_of(&line("unit=abcdefghijklmnopq unit=cm"), "level").as_deref(),
        Some("cm")
    );
    assert_eq!(unit_of(&line("unit=mm unit="), "level").as_deref(), Some("mm"));
    // ...and it does not switch off the display options beside it.
    accepted(
        "repeat beside options",
        &line("unit=mm unit=cm min=0 max=10 warn=..8"),
    );
    // The box refuses the same line: the node's leniency is its own.
    assert!(helmsman_io::text::parse(&line("unit=mm unit=cm")).is_err());
}
