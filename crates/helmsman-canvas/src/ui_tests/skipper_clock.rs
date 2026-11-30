//! The Skipper's wall clock on its page (Nick, 2026-11-26: "The clock on
//! the Skipper must sync to the browser/device so it's an actual
//! timestamp, not a time passed since it went alive"). The page reads
//! `GET /api/node` every 10 s while it watches a Skipper; holding the
//! token, it sets the Skipper's clock from the browser's when the Skipper
//! has none or is more than 2 s off, at most every 30 s. The toolbar shows
//! the Skipper's time as a time of day. Every call goes to the real
//! Skipper router (`node_map_tests::Skipper`); its answers are read by the
//! page's own code.

use crate::box_projects::{Answer, PCall, PReq};
use crate::node_map_tests::{Skipper, TOKEN};
use crate::skipper_clock::{MAX_SKEW_MS, SET_EVERY, SkipperClock};

use super::{App, Harness};

/// 2026-11-26T14:03:27Z.
const NOW: u64 = 1_795_701_807_000;
/// The fake Skipper's uptime (`Skipper::new`).
const UPTIME: u64 = 100_000;

fn answer(status: u16, body: &str) -> Answer {
    Answer {
        status,
        retry_after: None,
        body: body.into(),
    }
}

/// One page instant: what the clock asks at page time `now`, sent to `sk`
/// and answered, until it asks nothing more. `wall`: the browser's clock
/// then; `token`: the page holds the Skipper's token. Every request sent.
fn tick(c: &mut SkipperClock, sk: &mut Skipper, now: f64, wall: u64, token: bool) -> Vec<PReq> {
    let mut sent = Vec::new();
    for _ in 0..8 {
        let out = c.step(now, true);
        if out.is_empty() {
            return sent;
        }
        for r in out {
            let (status, body) = sk.call(&r, token.then_some(TOKEN));
            let a = answer(status, &body);
            match r.call {
                PCall::NodeInfo => c.node_info(&a, now, wall, token),
                PCall::SetTime => c.time_set(&a),
                ref other => panic!("not a clock call: {other:?}"),
            }
            sent.push(r);
        }
    }
    panic!("the clock kept asking at {now}: {sent:?}");
}

fn sets(sent: &[PReq]) -> Vec<u64> {
    sent.iter()
        .filter(|r| matches!(r.call, PCall::SetTime))
        .map(|r| {
            assert_eq!((r.method, r.url.as_str()), ("PUT", "/api/time"));
            let j: serde_json::Value = serde_json::from_slice(r.body.as_ref().unwrap()).unwrap();
            j["unix_ms"].as_u64().unwrap()
        })
        .collect()
}

fn gets(sent: &[PReq]) -> usize {
    sent.iter()
        .filter(|r| matches!(r.call, PCall::NodeInfo))
        .inspect(|r| assert_eq!((r.method, r.url.as_str()), ("GET", "/api/node")))
        .count()
}

/// A Skipper whose clock reads `NOW + skew` now.
fn skewed(skew: i64) -> Skipper {
    let mut sk = Skipper::new();
    assert_eq!(sk.view.uptime_ms, UPTIME);
    sk.view.clock_offset_ms = Some(NOW.checked_add_signed(skew).unwrap() - UPTIME);
    sk
}

#[test]
fn the_node_is_read_every_10_s_of_page_time_and_only_while_watched() {
    let mut c = SkipperClock::default();
    for k in 0..200 {
        assert!(c.step(f64::from(k) * 0.5, false).is_empty(), "not watching");
    }
    let mut sk = skewed(0);
    let mut at = Vec::new();
    for k in 0..=70 {
        let now = 100.0 + f64::from(k) * 0.5;
        if gets(&tick(&mut c, &mut sk, now, NOW, true)) > 0 {
            at.push(now);
        }
    }
    assert_eq!(at.first(), Some(&100.0), "at once: {at:?}");
    assert!(at.windows(2).all(|w| w[1] - w[0] >= 10.0 - 1e-9), "{at:?}");
    assert!(at.len() >= 3, "every 10 s over 35 s: {at:?}");
}

#[test]
fn without_the_token_the_page_never_sets_the_clock() {
    for sk in [Skipper::new(), skewed(-60_000), skewed(3_600_000)] {
        let mut sk = sk;
        let mut c = SkipperClock::default();
        let mut sent = Vec::new();
        for k in 0..=240 {
            sent.extend(tick(&mut c, &mut sk, f64::from(k) * 0.5, NOW, false));
        }
        assert!(gets(&sent) > 0);
        assert_eq!(sets(&sent), Vec::<u64>::new());
    }
}

#[test]
fn an_unset_clock_is_set_to_the_browsers_time_and_read_back() {
    let mut sk = Skipper::new();
    assert_eq!(sk.view.clock_offset_ms, None);
    let mut c = SkipperClock::default();
    let sent = tick(&mut c, &mut sk, 50.0, NOW, true);
    assert_eq!(sets(&sent), [NOW], "{sent:?}");
    assert_eq!(gets(&sent), 2, "read, set, then read again at once: {sent:?}");
    assert_eq!(sk.view.unix_ms_at(UPTIME), Some(NOW));
    let w = c.wall(UPTIME).expect("a time once read");
    assert!(w.from_node, "the Skipper says it now");
    // Set and in step: nothing more is sent but the 10 s read.
    let mut more = Vec::new();
    for k in 1..=120 {
        more.extend(tick(&mut c, &mut sk, 50.0 + f64::from(k) * 0.5, NOW, true));
    }
    assert_eq!(sets(&more), Vec::<u64>::new());
}

#[test]
fn a_clock_2000_ms_off_is_left_and_2001_ms_off_is_set() {
    assert_eq!(MAX_SKEW_MS, 2000);
    for (skew, set) in [
        (0, false),
        (-2000, false),
        (2000, false),
        (-2001, true),
        (2001, true),
        (-86_400_000, true),
    ] {
        let mut sk = skewed(skew);
        let mut c = SkipperClock::default();
        let sent = tick(&mut c, &mut sk, 7.0, NOW, true);
        let want: Vec<u64> = if set { vec![NOW] } else { vec![] };
        assert_eq!(sets(&sent), want, "skew {skew} ms");
    }
}

#[test]
fn the_clock_is_set_at_most_every_30_s() {
    assert!((SET_EVERY - 30.0).abs() < 1e-9);
    // A Skipper that forgets the time at once (a restart between): the
    // page would set it at every read without the limit.
    let mut sk = Skipper::new();
    let mut c = SkipperClock::default();
    let mut at = Vec::new();
    for k in 0..=260 {
        let now = 20.0 + f64::from(k) * 0.5;
        let sent = tick(&mut c, &mut sk, now, NOW, true);
        sk.view.clock_offset_ms = None;
        if !sets(&sent).is_empty() {
            at.push(now);
        }
    }
    assert_eq!(at.first(), Some(&20.0), "{at:?}");
    assert!(
        at.windows(2).all(|w| w[1] - w[0] >= 30.0 - 1e-9),
        "at most every 30 s: {at:?}"
    );
    assert!(at.len() >= 3, "but again once 30 s are up: {at:?}");
}

#[test]
fn leaving_the_skipper_starts_the_clock_afresh() {
    let mut sk = Skipper::new();
    let mut c = SkipperClock::default();
    assert_eq!(sets(&tick(&mut c, &mut sk, 0.0, NOW, true)), [NOW]);
    sk.view.clock_offset_ms = None;
    assert!(c.wall(UPTIME).is_some());
    assert_eq!(c.step(4.0, false).len(), 0);
    assert_eq!(c.wall(UPTIME), None, "nothing kept from the Skipper left");
    assert_eq!(c.uptime_now(4.0), None);
    // Back on it 5 s later: read at once, and set at once (the 30 s were
    // the old watch's).
    let sent = tick(&mut c, &mut sk, 5.0, NOW + 5_000, true);
    assert_eq!(gets(&sent), 2, "{sent:?}");
    assert_eq!(sets(&sent), [NOW + 5_000]);
}

#[test]
fn the_time_shown_is_the_skippers_own_else_the_browsers() {
    // The Skipper's own: unix at its uptime, then on with its uptime.
    let mut sk = skewed(0);
    let mut c = SkipperClock::default();
    tick(&mut c, &mut sk, 200.0, NOW + 500, false);
    let w = c.wall(UPTIME + 5_000).unwrap();
    assert!(w.from_node);
    // 12-hour time (Nick, 2026-11-29); the dated form carries the same.
    assert_eq!(w.time, "2:03:32 PM");
    assert!(
        w.dated.contains("2026-11-26") && w.dated.contains("2:03:32 PM") && !w.dated.contains("14:03"),
        "{:?}",
        w.dated
    );
    let w0 = c.wall(UPTIME).unwrap();
    assert_eq!(
        w0.time, "2:03:27 PM",
        "the Skipper's time, not the browser's (500 ms on)"
    );
    // No clock on the Skipper and no token: the browser's clock at the
    // answer stands for the Skipper's uptime then.
    let mut sk = Skipper::new();
    let mut c = SkipperClock::default();
    tick(&mut c, &mut sk, 200.0, NOW, false);
    let w = c.wall(UPTIME + 2_000).unwrap();
    assert!(!w.from_node);
    assert_eq!(w.time, "2:03:29 PM");
    assert_eq!(
        c.uptime_now(203.5),
        Some(UPTIME + 3_500),
        "uptime runs with the page"
    );
    // The tooltip says which clock it is.
    let mine = SkipperClock::tip(&c.wall(UPTIME).unwrap(), "The Skipper's clock");
    let mut sk = skewed(0);
    let mut c2 = SkipperClock::default();
    tick(&mut c2, &mut sk, 200.0, NOW, false);
    let its = SkipperClock::tip(&c2.wall(UPTIME).unwrap(), "The Skipper's clock");
    assert_ne!(mine, its);
    assert!(mine.to_lowercase().contains("browser"), "{mine}");
    for tip in [&mine, &its] {
        assert!(
            tip.contains("2026-11-26") && tip.contains("2:03:27 PM") && !tip.contains("14:03:27"),
            "the date and the label's own 12-hour time: {mine} / {its}"
        );
    }
    // Before any reading, nothing to show.
    assert_eq!(SkipperClock::default().wall(UPTIME), None);
}

#[test]
fn a_hostile_answer_is_read_without_harm() {
    for (status, body) in [
        (500, "{}"),
        (200, "not json"),
        (200, "[]"),
        (200, r#"{"uptime_ms": "x", "unix_ms": "y"}"#),
        (200, r#"{"uptime_ms": 100000, "unix_ms": 1e20}"#),
        (200, r#"{"uptime_ms": 100000, "unix_ms": -5}"#),
        (
            200,
            r#"{"uptime_ms": 18446744073709551615, "unix_ms": 18446744073709551615}"#,
        ),
        (
            200,
            r#"{"uptime_ms": 100000, "unix_ms": {"unix_ms": 1795701807000}}"#,
        ),
        (200, r#"{"uptime_ms": -1, "unix_ms": null}"#),
    ] {
        let mut c = SkipperClock::default();
        let first = c.step(0.0, true);
        assert_eq!(first.len(), 1);
        c.node_info(&answer(status, body), 0.0, NOW, true);
        c.time_set(&answer(status, body));
        for r in c.step(1.0, true) {
            if let Some(b) = &r.body {
                let j: serde_json::Value = serde_json::from_slice(b).unwrap();
                assert_eq!(
                    j["unix_ms"].as_u64(),
                    Some(NOW),
                    "only ever the browser's time: {body}"
                );
            }
        }
        if let Some(w) = c.wall(100_000) {
            assert!(twelve_hour(&w.time), "{body}: {w:?}");
        }
    }
}

/// The toolbar: a Skipper's page shows its time of day, a box's keeps
/// `t=…s`.
#[test]
fn a_skippers_toolbar_shows_its_time_and_a_boxs_keeps_seconds() {
    let bench = crate::box_tests::Bench::new();
    let (state, _) = crate::box_tests::watch(&bench);
    let mut h = Harness::new(App::boxed());
    h.app.boxv.as_mut().unwrap().state = state;
    h.wait(0.3);
    assert!(h.drew("t="), "a box page counts seconds");
    // The same page on a Skipper with its clock set: the Skipper's time.
    let mut sk = skewed(0);
    let r = PReq::get(PCall::NodeInfo, "/api/node".into());
    let (status, body) = sk.call(&r, Some(TOKEN));
    // A Skipper's page: the page watches a remote node (as the sign-in
    // panel leaves it), with its token held.
    {
        let r = h.app.review.as_mut().unwrap();
        r.remote = Some("http://192.168.33.56:8080".into());
        r.token_held = true;
    }
    h.wait(0.1);
    let now = h.time;
    {
        let v = h.app.boxv.as_mut().unwrap();
        assert!(v.watches_node);
        v.state.scan = None;
        v.clock.node_info(&answer(status, &body), now, NOW, true);
    }
    h.wait(0.3);
    assert!(h.drew("2:03:27 PM"), "the Skipper's time of day, 12-hour");
    assert!(!h.drew("14:03:27"), "not 24-hour");
    assert!(!h.drew("t="), "not seconds since it started");
}

// ---- 12-hour time (Nick, 2026-11-29) ----------------------------------------
//
// The toolbar clock reads like a wall clock: `4:30:45 PM`, the hour with
// no leading zero (12 at midnight and at noon), minutes and seconds two
// digits, then AM or PM. The tooltip may say the date too, but its time
// is the label's.

/// 2026-11-26T00:00:00Z, the midnight before [`NOW`].
const MIDNIGHT: u64 = NOW - (14 * 3600 + 3 * 60 + 27) * 1000;

/// Whether `s` is a 12-hour time and nothing else: `H:MM:SS AM` or
/// `H:MM:SS PM`, H 1 to 12 with no leading zero.
fn twelve_hour(s: &str) -> bool {
    let Some((hms, half)) = s.split_once(' ') else {
        return false;
    };
    let parts: Vec<&str> = hms.split(':').collect();
    let [h, m, sec] = parts.as_slice() else {
        return false;
    };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    matches!(half, "AM" | "PM")
        && digits(h)
        && !h.starts_with('0')
        && h.parse::<u32>().is_ok_and(|h| (1..=12).contains(&h))
        && m.len() == 2
        && digits(m)
        && m.parse::<u32>().is_ok_and(|m| m < 60)
        && sec.len() == 2
        && digits(sec)
        && sec.parse::<u32>().is_ok_and(|s| s < 60)
}

/// The naive 12-hour time of day of `unix_ms` (UTC, as the native build
/// shows it: [`NOW`] is 14:03:27Z and showed as 14:03:27).
fn naive(unix_ms: u64) -> String {
    let day = (unix_ms / 1000) % 86_400;
    let (h, m, s) = (day / 3600, day / 60 % 60, day % 60);
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    let half = if h < 12 { "AM" } else { "PM" };
    format!("{h12}:{m:02}:{s:02} {half}")
}

/// A clock that has read a Skipper whose own clock says `unix_ms` at
/// uptime [`UPTIME`], the page not holding its token.
fn read_at(unix_ms: u64) -> SkipperClock {
    let mut c = SkipperClock::default();
    assert_eq!(c.step(0.0, true).len(), 1, "it asks for the node info first");
    let body = format!(r#"{{"uptime_ms": {UPTIME}, "unix_ms": {unix_ms}}}"#);
    c.node_info(&answer(200, &body), 0.0, NOW, false);
    c
}

#[test]
fn the_clock_shows_12_hour_time_with_am_or_pm() {
    for ((h, m, s), want) in [
        ((0, 0, 0), "12:00:00 AM"),
        ((0, 0, 1), "12:00:01 AM"),
        ((0, 59, 59), "12:59:59 AM"),
        ((1, 0, 0), "1:00:00 AM"),
        ((9, 5, 7), "9:05:07 AM"),
        ((10, 0, 0), "10:00:00 AM"),
        ((11, 59, 59), "11:59:59 AM"),
        ((12, 0, 0), "12:00:00 PM"),
        ((12, 59, 59), "12:59:59 PM"),
        ((13, 0, 0), "1:00:00 PM"),
        ((14, 3, 27), "2:03:27 PM"),
        ((16, 30, 45), "4:30:45 PM"),
        ((22, 58, 58), "10:58:58 PM"),
        ((23, 59, 59), "11:59:59 PM"),
    ] {
        let unix = MIDNIGHT + (h * 3600 + m * 60 + s) * 1000;
        let c = read_at(unix);
        let w = c.wall(UPTIME).expect("a time once read");
        assert!(w.from_node, "{want}: the Skipper's own clock");
        assert_eq!(w.time, want, "{h:02}:{m:02}:{s:02}Z");
        // The last millisecond of that second is still that second.
        assert_eq!(
            c.wall(UPTIME + 999).unwrap().time,
            want,
            "{h:02}:{m:02}:{s:02}.999Z"
        );
    }
}

/// Every second of one day against the naive 12-hour form.
#[test]
fn every_second_of_a_day_is_the_naive_12_hour_time() {
    let c = read_at(MIDNIGHT);
    let mut bad = Vec::new();
    for k in 0..86_400u64 {
        let w = c.wall(UPTIME + k * 1000).unwrap();
        let want = naive(MIDNIGHT + k * 1000);
        if w.time != want || !twelve_hour(&w.time) {
            bad.push(format!("{k} s after midnight: {:?}, want {want:?}", w.time));
        }
        if bad.len() > 8 {
            break;
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // The day after starts at 12 AM again.
    assert_eq!(c.wall(UPTIME + 86_400_000).unwrap().time, "12:00:00 AM");
}

/// The tooltip says the same time as the label, in the same 12-hour form,
/// never the 24-hour one beside it.
#[test]
fn the_tooltip_says_the_labels_time_never_a_24_hour_one() {
    for (h, m, s) in [
        (0, 0, 0),
        (0, 59, 59),
        (9, 5, 7),
        (12, 0, 0),
        (13, 0, 0),
        (16, 30, 45),
        (23, 59, 59),
    ] {
        let c = read_at(MIDNIGHT + (h * 3600 + m * 60 + s) * 1000);
        let w = c.wall(UPTIME).unwrap();
        let tip = SkipperClock::tip(&w, "The Skipper's clock");
        assert!(tip.contains(&w.time), "{tip:?} against the label {:?}", w.time);
        assert!(w.dated.contains(&w.time), "{:?} against {:?}", w.dated, w.time);
        let h24 = format!("{h:02}:{m:02}:{s:02}");
        if !(10..=12).contains(&h) {
            // (10, 11 and 12 o'clock read the same up to the seconds.)
            assert!(!tip.contains(&h24), "no 24-hour {h24} in {tip:?}");
            assert!(!w.dated.contains(&h24), "no 24-hour {h24} in {:?}", w.dated);
        }
    }
}

/// Hostile readings: the far past and future, and values a u64 can hold
/// but no calendar uses. Whatever is shown is a well-formed 12-hour time,
/// and when the Skipper's own clock said it, that time of day.
#[test]
fn any_reading_shows_a_well_formed_12_hour_time_or_none() {
    let mut shown = 0;
    for unix in [
        0,
        1,
        999,
        43_199_999,
        43_200_000,
        86_399_999,
        86_400_000,
        253_402_300_799_000, // 9999-12-31T23:59:59Z
        253_402_300_800_000, // 10000-01-01T00:00:00Z
        1 << 53,
        (1 << 53) + 1,
        u64::from(u32::MAX) * 1000,
        i64::MAX.unsigned_abs(),
        u64::MAX / 2,
        u64::MAX - UPTIME,
        u64::MAX,
    ] {
        let c = read_at(unix);
        for at in [UPTIME, UPTIME + 1, 0] {
            let Some(w) = c.wall(at) else { continue };
            shown += 1;
            assert!(twelve_hour(&w.time), "{unix} at {at}: {:?}", w.time);
            if w.from_node && at == UPTIME {
                assert_eq!(w.time, naive(unix), "{unix}");
            }
            let tip = SkipperClock::tip(&w, "The Skipper's clock");
            assert!(tip.contains(&w.time), "{unix}: {tip:?}");
        }
    }
    assert!(shown >= 20, "most of these show a time: {shown}");
}

/// A box page reading a Skipper whose clock says `unix_ms`, `width` pt
/// wide: the header as drawn, and where the clock's text is (if drawn).
fn toolbar_at(width: f32, unix_ms: u64) -> (Harness, Option<eframe::egui::Rect>) {
    toolbar_with(width, unix_ms, false)
}

/// [`toolbar_at`], with an engineer signed in and a project open when
/// `working` (what a person at the bench has on the page).
fn toolbar_with(width: f32, unix_ms: u64, working: bool) -> (Harness, Option<eframe::egui::Rect>) {
    use eframe::egui::Shape;
    fn walk(s: &Shape, want: &str, out: &mut Option<eframe::egui::Rect>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, want, out)),
            Shape::Text(t) if t.galley.job.text.contains(want) => {
                assert_eq!(t.galley.rows.len(), 1, "the clock is one line: {want:?}");
                assert!(!t.galley.elided, "the clock is not cut: {want:?}");
                *out = Some(t.galley.rect.translate(t.pos.to_vec2()));
            }
            _ => {}
        }
    }
    let bench = crate::box_tests::Bench::new();
    let (state, _) = crate::box_tests::watch(&bench);
    let mut h = Harness::new(App::boxed());
    h.size.x = width;
    h.app.boxv.as_mut().unwrap().state = state;
    h.wait(0.3);
    {
        let r = h.app.review.as_mut().unwrap();
        r.remote = Some("http://192.168.33.56:8080".into());
        r.token_held = true;
        if working {
            r.state.session = Some(crate::review::Session {
                user: Some("alice".into()),
                role: "engineer".into(),
            });
        }
    }
    if working {
        let v = h.app.boxv.as_mut().unwrap();
        v.projects.available = Some(true);
        v.projects.open = Some(crate::box_projects::OpenProject {
            name: "conveyor_line_2".into(),
            ..crate::box_projects::OpenProject::default()
        });
    }
    h.wait(0.1);
    let now = h.time;
    {
        let v = h.app.boxv.as_mut().unwrap();
        v.state.scan = None;
        let body = format!(r#"{{"uptime_ms": {UPTIME}, "unix_ms": {unix_ms}}}"#);
        v.clock.node_info(&answer(200, &body), now, NOW, true);
    }
    h.wait(0.3);
    let want = naive(unix_ms);
    let mut at = None;
    for c in &h.shapes {
        walk(&c.shape, &want, &mut at);
    }
    (h, at)
}

/// The wider 12-hour label leaves the header one row and overlaps nothing
/// in it, at every width where the 24-hour label it replaces did (1400 pt,
/// the toolbar test's own, down to 760 pt; on 2026-11-29 the 24-hour label
/// already ran into the project's title at 740 pt and the Editor switch at
/// 700, so those widths are not this change's to hold).
#[test]
fn the_12_hour_clock_keeps_the_header_one_row_and_clear_of_its_controls() {
    // 10:58:58 PM and 12:58:58 AM: the widest labels a day has.
    for unix in [
        MIDNIGHT + (22 * 3600 + 58 * 60 + 58) * 1000,
        MIDNIGHT + (58 * 60 + 58) * 1000,
    ] {
        let mut drawn_at = Vec::new();
        for width in [1400.0, 1200.0, 1000.0, 900.0, 800.0, 760.0] {
            let (h, clock) = toolbar_at(width, unix);
            let header = h.rect("header");
            let others: Vec<(String, eframe::egui::Rect)> = h
                .app
                .chrome
                .hits
                .iter()
                .filter(|(k, r)| {
                    k != "header" && header.contains_rect(*r) && r.height() < header.height() + 1.0
                })
                .cloned()
                .collect();
            for (i, (a, ra)) in others.iter().enumerate() {
                for (b, rb) in &others[i + 1..] {
                    assert!(
                        !ra.shrink(0.5).intersects(rb.shrink(0.5)),
                        "{a} {ra:?} overlaps {b} {rb:?} at {width} pt"
                    );
                }
            }
            let Some(c) = clock else { continue };
            drawn_at.push(width);
            assert!(
                c.left() >= 0.0 && c.right() <= width + 0.5,
                "{} at {c:?} is off a {width} pt page",
                naive(unix)
            );
            assert!(
                header.contains_rect(c),
                "{c:?} outside the header {header:?} at {width} pt"
            );
            for (k, r) in &others {
                assert!(
                    !c.shrink(0.5).intersects(r.shrink(0.5)),
                    "the clock {} {c:?} overlaps {k} {r:?} at {width} pt",
                    naive(unix)
                );
            }
            // One row: the clock sits level with the mark and the help.
            for key in ["mark", "help"] {
                let r = h.rect(key);
                assert!(
                    (r.center().y - c.center().y).abs() <= 6.0,
                    "the clock {c:?} is not on {key}'s row {r:?} at {width} pt: the header wrapped"
                );
            }
        }
        assert_eq!(
            drawn_at,
            [1400.0, 1200.0, 1000.0, 900.0, 800.0, 760.0],
            "{} is drawn at every width the 24-hour label was",
            naive(unix)
        );
    }
}

/// The header keeps the project's title on an ordinary laptop's window
/// beside the widest 12-hour label, a person signed in and a project open
/// (the reviewer's read of PR #682: the title now goes whenever less than
/// its room is left, at any width).
#[test]
fn the_title_stays_beside_the_12_hour_clock_at_laptop_widths() {
    let widest = MIDNIGHT + (22 * 3600 + 58 * 60 + 58) * 1000;
    let mut missing = Vec::new();
    for width in [1400.0, 1280.0, 1200.0] {
        let (h, clock) = toolbar_with(width, widest, true);
        let clock = clock.unwrap_or_else(|| panic!("no clock drawn at {width} pt"));
        let Some(title) = h.app.chrome.rect("title") else {
            let header = h.rect("header");
            let drawn: Vec<String> = h
                .app
                .chrome
                .hits
                .iter()
                .filter(|(k, r)| k != "header" && header.contains_rect(*r))
                .map(|(k, r)| format!("{k} {:.0}..{:.0}", r.left(), r.right()))
                .collect();
            missing.push(format!(
                "{width} pt: no title; clock {:.0}..{:.0}; header {drawn:?}",
                clock.left(),
                clock.right()
            ));
            continue;
        };
        assert!(
            title.width() > 8.0 && !title.intersects(clock),
            "{width} pt: the title {title:?} beside the clock {clock:?}"
        );
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}
