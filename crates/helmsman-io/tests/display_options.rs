//! Display options on an I/O map point line (docs/ARCHITECTURE.md, the
//! `text` bullet; crates/helmsman-io/src/text.rs module docs): `min=` `max=`
//! `warn=LO..HI` `alarm=LO..HI` `decimals=N`, in the signal's unit. Read
//! through the public `parse` and `render` only.
//!
//! Every refusal is paired with the same line made valid, so a parser that
//! refuses the keys outright (one that does not know them) cannot pass.

#![allow(clippy::format_push_string)] // the test builds a line a piece at a time

use helmsman_io::text::{parse, render};
use proptest::prelude::*;

const DEVICE: &str = "device rio modbus-tcp 192.168.3.50:502 unit=1\n";

/// A numeric point line on a device (`dev`), a device output, a sim input and
/// a sim output, each carrying `opts`.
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
        ("box channel", format!("in level int box i2c:1:72:0:i16 {opts}\n")),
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
        ("box channel", format!("out level bool box do:0 {opts}\n")),
    ]
}

/// The parse of `src` must fail, on a line that names the point.
fn refused(what: &str, src: &str) {
    match parse(src) {
        Ok(_) => panic!("{what}: accepted\n{src}"),
        Err(errs) => {
            assert!(
                errs.iter().any(|(_, why)| why.contains("level")),
                "{what}: the error does not name the point: {errs:?}\n{src}"
            );
            let last = src.lines().count();
            assert!(
                errs.iter().all(|(n, _)| (1..=last).contains(n)),
                "{what}: line number out of range: {errs:?}"
            );
        }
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
        "decimals=2 alarm=5..90 warn=10..80 max=100 min=0", // any order
        "warn=10..80 alarm=10..80",                         // equal is allowed
        "warn=10..10",
        "warn=..80 alarm=..80",
    ] {
        for (what, src) in numeric_lines(opts) {
            let f = parse(&src).unwrap_or_else(|e| panic!("{what} `{opts}`: {e:?}\n{src}"));
            f.map
                .validate()
                .unwrap_or_else(|e| panic!("{what} `{opts}`: {e:?}"));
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
    // A bool point still takes what it took before.
    for (what, src) in bool_lines("") {
        parse(&src).unwrap_or_else(|e| panic!("{what}: {e:?}"));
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
            parse(&src).unwrap_or_else(|e| panic!("{what} `{opts}`: {e:?}"));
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
        "warn=80..10",              // low warn above high warn
        "alarm=90..5",              // low alarm above high alarm
        "warn=10..80 alarm=11..90", // low alarm above low warn
        "warn=10..80 alarm=5..79",  // high alarm below high warn
        "warn=10..80 alarm=20..30", // alarm band inside the warn band
        "warn=..80 alarm=..70",     // one-sided sets still have to rise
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
            parse(&src).unwrap_or_else(|e| panic!("{what} `{opts}`: {e:?}"));
        }
    }
}

#[test]
fn a_key_given_twice_is_refused() {
    for opts in [
        "min=1 min=2",
        "min=1 max=5 min=1",
        "max=5 max=6",
        "warn=1..2 warn=1..2",
        "alarm=1..2 alarm=0..3",
        "decimals=1 decimals=1",
    ] {
        for (what, src) in numeric_lines(opts) {
            refused(&format!("{what} `{opts}`"), &src);
        }
    }
}

#[test]
fn a_map_without_options_parses_and_renders_as_it_did() {
    let src = "\
device rio modbus-tcp 192.168.3.50:502 poll_ms=50 timeout_ms=200 unit=1
in start bool rio di:1
in level int rio hr:5:i16 unit=mm poll_ms=500
out motor bool rio coil:0
out lamp bool box do:0 safe=true
out speed real rio hr:8:f32 safe=-1.5
in sw bool sim
out total int sim unit=mm
";
    let f = parse(src).unwrap();
    assert_eq!(render(&f), src);
    assert_eq!(parse(&render(&f)).unwrap(), f);
}

#[test]
fn the_options_are_written_back_out_and_read_the_same() {
    let src = "\
device rio modbus-tcp 192.168.3.50:502 unit=1
in level real rio hr:5:f32 unit=mm min=0 max=100 warn=10..80 alarm=5..90 decimals=1
in half int rio hr:7:i16 warn=..50
out cmd real sim alarm=5.. decimals=3
in plain real sim min=-2.5
";
    let f = parse(src).unwrap();
    let text = render(&f);
    for must in [
        "unit=mm",
        "min=0",
        "max=100",
        "warn=10..80",
        "alarm=5..90",
        "decimals=1",
        "warn=..50",
        "alarm=5..",
        "decimals=3",
        "min=-2.5",
    ] {
        assert!(text.contains(must), "`{must}` is missing from\n{text}");
    }
    let back = parse(&text).unwrap();
    assert_eq!(back, f, "{text}");
    assert_eq!(render(&back), text, "rendering is stable");
    // A line without options is still written without them.
    let plain = text.lines().find(|l| l.contains(" half ")).unwrap();
    assert!(!plain.contains("min=") && !plain.contains("decimals="), "{plain}");
    // Written options are the same text as read ones: the options of one
    // point are not smeared onto another.
    let l = text.lines().find(|l| l.starts_with("in plain")).unwrap();
    assert!(!l.contains("warn=") && !l.contains("alarm="), "{l}");
}

fn sorted_limits() -> impl Strategy<Value = [Option<f64>; 4]> {
    (
        prop::collection::vec(-1.0e9f64..1.0e9, 4),
        prop::collection::vec(any::<bool>(), 4),
    )
        .prop_map(|(mut v, keep)| {
            v.sort_by(f64::total_cmp);
            let mut out = [None; 4];
            for i in 0..4 {
                if keep[i] {
                    out[i] = Some(v[i]);
                }
            }
            out
        })
}

fn side(x: Option<f64>) -> String {
    x.map_or_else(String::new, |x| format!("{x}"))
}

proptest! {
    /// Any ordered set of options parses, renders and parses to the same
    /// map, and the rendering is a fixed point.
    #[test]
    fn options_survive_render_then_parse(
        l in sorted_limits(),
        lo in -1.0e9f64..1.0e9,
        span in 0.001f64..1.0e9,
        with_range in any::<bool>(),
        decimals in prop::option::of(0u8..=3),
        sim in any::<bool>(),
        real in any::<bool>(),
    ) {
        // alarm = (l0, l3), warn = (l1, l2): the order the contract wants.
        let mut opts = String::new();
        if with_range {
            opts += &format!(" min={lo} max={}", lo + span);
        }
        if l[1].is_some() || l[2].is_some() {
            opts += &format!(" warn={}..{}", side(l[1]), side(l[2]));
        }
        if l[0].is_some() || l[3].is_some() {
            opts += &format!(" alarm={}..{}", side(l[0]), side(l[3]));
        }
        if let Some(d) = decimals {
            opts += &format!(" decimals={d}");
        }
        let ty = if real { "real" } else { "int" };
        let src = if sim {
            format!("in p {ty} sim{opts}\n")
        } else {
            format!("{DEVICE}in p {ty} rio hr:5:i16{opts}\n")
        };
        let f = parse(&src).map_err(|e| TestCaseError::fail(format!("{e:?}\n{src}")))?;
        let text = render(&f);
        let back = parse(&text).map_err(|e| TestCaseError::fail(format!("{e:?}\n{text}")))?;
        prop_assert_eq!(&back, &f, "{}", text);
        prop_assert_eq!(render(&back), text);
    }
}
