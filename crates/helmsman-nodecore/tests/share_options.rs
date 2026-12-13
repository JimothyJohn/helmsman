//! The options a `share` line takes after its address (docs/EDGE.md,
//! "Guarding what an HMI may change, and the register list", 2026-12-13):
//! `locked` on a `coil` or `hr` only, `unit=`, and for an `int` or a `real`
//! the `min=`, `max=`, `warn=`, `alarm=` and `decimals=` an `in`/`out` point
//! takes, by the same rules. A map written before the options reads as it
//! did; a bad option is refused with its line number and names what is
//! wrong.

use helmsman_nodecore::iomap::{self, Share, Show, Table};

fn shares(text: &str) -> Vec<Share> {
    iomap::parse(text)
        .unwrap_or_else(|e| panic!("{text:?}: {e}"))
        .shares
}

fn one(line: &str) -> Share {
    let mut s = shares(&format!("{line}\n"));
    assert_eq!(s.len(), 1, "{line:?}: {s:?}");
    s.remove(0)
}

/// The map the "Sharing values" section documents, written before any
/// option existed.
const OLD: &str = "\
# shared with other controllers
share speed   int  hr:0        # they read
share run_cmd bool coil:0      # they write
share at_home bool di:0
share level   real ir:4:f32
share pos     int  hr:10:i32sw
";

/// The same values, every one with options after its address.
const WITH_OPTIONS: &str = "\
# shared with other controllers
share speed   int  hr:0 unit=rpm min=0 max=3000 decimals=0 locked  # they read
share run_cmd bool coil:0 locked unit=on/off
share at_home bool di:0 unit=x
share level   real ir:4:f32 unit=mm min=0 max=1200 warn=..1000 alarm=..1150
share pos     int  hr:10:i32sw min=-100000 max=100000 warn=-90000..90000 alarm=-95000..95000 decimals=3
";

#[test]
fn a_map_written_before_the_options_reads_as_it_did() {
    let s = shares(OLD);
    let names: Vec<&str> = s.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["speed", "run_cmd", "at_home", "level", "pos"]);
    for share in &s {
        assert!(!share.locked, "{share:?}");
        assert_eq!(share.unit, None, "{share:?}");
        assert_eq!(share.show, Show::default(), "{share:?}");
    }
    assert_eq!(
        s.iter()
            .map(|s| (s.table, s.addr, s.fmt, s.swapped, s.words()))
            .collect::<Vec<_>>(),
        [
            (Table::Holding, 0, Some(iomap::Fmt::U16), false, 1),
            (Table::Coil, 0, None, false, 1),
            (Table::Discrete, 0, None, false, 1),
            (Table::Input, 4, Some(iomap::Fmt::F32), false, 2),
            (Table::Holding, 10, Some(iomap::Fmt::I32), true, 2),
        ]
    );
}

#[test]
fn options_move_no_share_and_change_nothing_but_what_they_say() {
    let old = shares(OLD);
    let new = shares(WITH_OPTIONS);
    assert_eq!(old.len(), new.len());
    for (a, b) in old.iter().zip(&new) {
        assert_eq!(
            (&a.name, a.ty, a.table, a.addr, a.fmt, a.swapped, a.at, a.words()),
            (&b.name, b.ty, b.table, b.addr, b.fmt, b.swapped, b.at, b.words()),
            "an option moved {}",
            a.name
        );
        assert_eq!(a.token(), b.token());
    }
    // And they say what they were given.
    let speed = &new[0];
    assert!(speed.locked);
    assert_eq!(speed.unit.as_deref(), Some("rpm"));
    assert_eq!(
        (speed.show.min, speed.show.max, speed.show.decimals),
        (Some(0.0), Some(3000.0), Some(0))
    );
    let run = &new[1];
    assert!(run.locked);
    assert_eq!(run.unit.as_deref(), Some("on/off"));
    assert_eq!(run.show, Show::default());
    assert!(!new[2].locked);
    assert_eq!(new[2].unit.as_deref(), Some("x"));
    let level = &new[3];
    assert!(!level.locked);
    assert_eq!(
        level.show,
        Show {
            min: Some(0.0),
            max: Some(1200.0),
            lo_warn: None,
            hi_warn: Some(1000.0),
            lo_alarm: None,
            hi_alarm: Some(1150.0),
            decimals: None,
        }
    );
    let pos = &new[4];
    assert_eq!(
        pos.show,
        Show {
            min: Some(-100_000.0),
            max: Some(100_000.0),
            lo_warn: Some(-90_000.0),
            hi_warn: Some(90_000.0),
            lo_alarm: Some(-95_000.0),
            hi_alarm: Some(95_000.0),
            decimals: Some(3),
        }
    );
}

#[test]
fn the_documented_example_parses() {
    let s = shares(
        "share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1\n\
         share run_cmd     bool coil:0\n\
         share recipe      int  hr:30 locked\n\
         share level       real ir:4:f32 unit=mm min=0 max=1200 warn=..1000 alarm=..1150\n",
    );
    assert_eq!(s.len(), 4);
    assert!(s[2].locked && !s[0].locked && !s[1].locked && !s[3].locked);
    assert_eq!(s[0].unit.as_deref(), Some("g"));
    assert_eq!(
        (s[0].show.min, s[0].show.max, s[0].show.decimals),
        (Some(50.0), Some(500.0), Some(1))
    );
}

#[test]
fn options_are_taken_in_any_order_and_a_min_or_max_alone() {
    let a = one("share v int hr:0 locked max=10 unit=bar min=-3");
    let b = one("share v int hr:0 min=-3 unit=bar max=10 locked");
    assert_eq!(a, b);
    let lo = one("share v int hr:0 min=5");
    assert_eq!((lo.show.min, lo.show.max), (Some(5.0), None));
    let hi = one("share v real hr:0:f32sw max=2.5");
    assert_eq!((hi.show.min, hi.show.max), (None, Some(2.5)));
    // Locked on each table that can be written, and every int format.
    assert!(one("share v bool coil:7 locked").locked);
    for fmt in ["u16", "i16", "u32", "u32sw", "i32", "i32sw"] {
        assert!(
            one(&format!("share v int hr:0:{fmt} locked min=0 max=1")).locked,
            "{fmt}"
        );
    }
    for fmt in ["f32", "f32sw"] {
        assert!(
            one(&format!("share v real hr:0:{fmt} locked min=0 max=1")).locked,
            "{fmt}"
        );
    }
    // Limits on a value only read are kept (they are what it is shown at).
    assert_eq!(one("share v int ir:0:i16 min=-5 max=5").show.min, Some(-5.0));
    // A unit on a bool is what a point allows too.
    assert_eq!(one("share v bool di:0 unit=state").unit.as_deref(), Some("state"));
}

/// Why `line` was not refused as it should be (its number, and a reason
/// that names `needle`), or `None` if it was.
fn not_refused(line: &str, needle: &str) -> Option<String> {
    let text = format!("# first\nshare ok int hr:100\n{line}\n");
    match iomap::parse(&text) {
        Ok(m) => Some(format!("{line:?} was taken: {:?}", m.shares.last())),
        Err(e) if e.line != 3 => Some(format!("{line:?}: line {} ({e})", e.line)),
        Err(e) if !e.why.to_lowercase().contains(&needle.to_lowercase()) => {
            Some(format!("{line:?}: the reason does not name {needle:?}: {e}"))
        }
        Err(_) => None,
    }
}

/// Every line refused with its number and a reason naming its needle; all
/// that are not are reported at once.
fn refused(cases: &[(&str, &str)]) {
    let wrong: Vec<String> = cases.iter().filter_map(|(l, n)| not_refused(l, n)).collect();
    assert!(
        wrong.is_empty(),
        "{} of {} not refused as they should be:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}

#[test]
fn locked_goes_on_a_coil_or_a_holding_register_once() {
    refused(&[
        ("share v bool di:0 locked", "locked"),
        ("share v int ir:0 locked", "locked"),
        ("share v real ir:0:f32 locked", "locked"),
        ("share v int hr:0 locked locked", "locked"),
        ("share v bool coil:0 locked locked", "locked"),
    ]);
}

#[test]
fn a_bool_takes_no_limit_or_decimals() {
    let mut cases = Vec::new();
    for opt in ["min=0", "max=1", "warn=..1", "alarm=0..", "decimals=0"] {
        let key = opt.split('=').next().unwrap();
        cases.push((format!("share v bool coil:0 {opt}"), key));
        cases.push((format!("share v bool di:0 {opt}"), key));
    }
    let cases: Vec<(&str, &str)> = cases.iter().map(|(l, k)| (l.as_str(), *k)).collect();
    refused(&cases);
}

#[test]
fn limits_follow_the_rules_a_point_has() {
    refused(&[
        // min below max.
        ("share v int hr:0 min=5 max=5", "min"),
        ("share v int hr:0 min=6 max=5", "min"),
        ("share v real hr:0:f32 min=1.5 max=-1.5", "min"),
        // Each display option at most once.
        ("share v int hr:0 min=1 min=2", "min"),
        ("share v int hr:0 max=1 max=2", "max"),
        ("share v int hr:0 decimals=1 decimals=2", "decimals"),
        ("share v int hr:0 warn=..1 warn=..2", "warn"),
        // Numbers only, and finite ones.
        ("share v int hr:0 min=abc", "abc"),
        ("share v int hr:0 max=12x", "12x"),
        ("share v int hr:0 min=", "min"),
        ("share v real hr:0:f32 min=NaN", "nan"),
        ("share v real hr:0:f32 max=inf", "inf"),
        ("share v real hr:0:f32 max=-infinity", "inf"),
        ("share v real hr:0:f32 min=1e999", "1e999"),
        // decimals 0 to 3.
        ("share v int hr:0 decimals=4", "decimals"),
        ("share v int hr:0 decimals=-1", "decimals"),
        ("share v int hr:0 decimals=x", "decimals"),
        // warn and alarm: one side at least, in order.
        ("share v int hr:0 warn=..", "warn"),
        ("share v int hr:0 alarm=..", "alarm"),
        ("share v int hr:0 warn=10..5", "warn"),
        ("share v int hr:0 warn=..100 alarm=..50", "alarm"),
        ("share v int hr:0 warn=5", "warn"),
    ]);
}

/// The options a share takes are listed in full (docs/EDGE.md): any other
/// word or key after the address is refused, so a misspelt `max=` is not
/// a value left without its limit.
#[test]
fn an_unknown_word_or_key_after_the_address_is_refused() {
    refused(&[
        ("share v int hr:0 extra", "extra"),
        ("share v int hr:0 lockd", "lockd"),
        ("share v int hr:0 min=1 readonly", "readonly"),
        ("share v int hr:0 limit=5", "limit"),
        ("share v int hr:0 mx=100", "mx"),
        ("share v int hr:0 min=0 maxx=100", "maxx"),
        ("share v int hr:0 wired=ifm/if6123", "wired"),
        ("share v int hr:0 safe=0", "safe"),
        ("share v int hr:0 poll_ms=50", "poll_ms"),
        ("share v int hr:0 =5", "=5"),
        // Locked is a word: with a value it would be read as not locked.
        ("share v int hr:0 locked=1", "locked"),
        ("share v bool coil:0 locked=true", "locked"),
    ]);
}

#[test]
fn options_before_the_address_are_refused() {
    let e = iomap::parse("share v int locked hr:0\n").expect_err("locked first");
    assert_eq!(e.line, 1, "{e}");
    let e = iomap::parse("share v int min=0 hr:0\n").expect_err("min first");
    assert_eq!(e.line, 1, "{e}");
    let e = iomap::parse("share v locked int hr:0\n").expect_err("locked as the type");
    assert_eq!(e.line, 1, "{e}");
}

#[test]
fn what_a_share_was_refused_for_before_still_is() {
    // The options leave the older checks in force. (Their wording is
    // older than this change: only the line is pinned.)
    refused(&[
        ("share v bool hr:0 locked", ""),
        ("share v int coil:0 locked", ""),
        ("share v int hr:100 locked", ""),
        ("share ok int hr:5 locked", ""),
    ]);
}

#[test]
fn a_comment_after_the_options_is_a_comment() {
    let s = one("share v int hr:0 locked min=0 max=9 # not=an option");
    assert!(s.locked);
    assert_eq!(s.show.max, Some(9.0));
}

/// A unit a share cannot show refuses the line (docs/EDGE.md, round 3 of
/// the review): empty, over 16 characters, or not printable ASCII. On a
/// point such a unit is still dropped without a word, as it always was.
#[test]
fn a_share_unit_that_cannot_be_shown_is_refused_and_a_points_is_still_dropped() {
    refused(&[
        ("share v int hr:0 unit=", "unit"),
        ("share v bool di:0 unit=", "unit"),
        ("share v bool coil:0 locked unit=", "unit"),
        ("share v int hr:0 unit=abcdefghijklmnopq", "abcdefghijklmnopq"),
        (
            "share v real ir:0:f32 min=0 unit=abcdefghijklmnopqrstuvwxyz",
            "unit",
        ),
        ("share v int hr:0 unit=m\u{1}", "unit"),
        ("share v int hr:0 unit=m\u{7f}", "unit"),
    ]);
    assert_eq!(
        one("share v int hr:0 unit=abcdefghijklmnop").unit.as_deref(),
        Some("abcdefghijklmnop")
    );
    assert_eq!(
        one("share v bool di:0 unit=~!$%^&*()").unit.as_deref(),
        Some("~!$%^&*()")
    );
    for unit in ["", "abcdefghijklmnopq", "m\u{1}"] {
        let text = format!(
            "device rio modbus-tcp 192.168.3.60\nin p int rio hr:0 unit={unit}\nout q bool rio coil:0 unit={unit}\n"
        );
        let m =
            iomap::parse(&text).unwrap_or_else(|e| panic!("{text:?}: a point's unit refused the line: {e}"));
        assert!(
            m.points.iter().all(|p| p.unit.is_none()),
            "{text:?}: {:?}",
            m.points
        );
    }
}
