//! The playground's trend picker (Nick, 2026-12-14: "I want them to be
//! collapsed so they don't take up so much room"): the program's signals
//! start folded into one button a device of io.map, then Simulated and
//! Other, each with its count and how many are on, as on the box page; a
//! click opens a group and a click on a signal pins it or takes it off.

use eframe::egui::{Event, Pos2, Rect};

use super::{App, Harness};

const PROGRAM: &str = "\
PROGRAM cell
VAR_INPUT
  part_in : BOOL;
  jam : BOOL;
  manual : BOOL;
  feed : BOOL;
  door : BOOL;
END_VAR
VAR_OUTPUT
  conveyor : BOOL;
  lamp : BOOL;
END_VAR
conveyor := part_in AND NOT jam AND NOT door;
lamp := jam OR manual OR feed;
END_PROGRAM
";

/// Two devices with points, declared zeta first; one declared device
/// with none; the box's own channel and the screen (still simulated);
/// another module's output; and `manual` on no line at all. `PART_IN`
/// is the program's `part_in` in another case.
const MAP: &str = "\
device zeta modbus-tcp 10.0.0.57:502 unit=1
device idle modbus-tcp 10.0.0.59:502 unit=1
device alpha modbus-tcp 10.0.0.58:502 unit=1
in  jam bool zeta di:1
out conveyor bool zeta do:0
in  PART_IN bool alpha di:0
in  feed bool module upstream.q
in  door bool box di:0
out lamp bool screen lamp
";

/// The simulation with a project of its own holding `src` and `map`,
/// saved, opened and running.
fn project(src: &str, map: &str) -> Harness {
    let mut h = Harness::new(App::sim());
    h.wait(0.3);
    {
        let v = h.app.sim.as_mut().unwrap();
        v.proj.create("cell", None);
        v.proj.files.insert("main.st".into(), src.into());
        if !map.is_empty() {
            v.proj.add_file(helmsman_project::IO_MAP, map.into());
        }
        v.proj.save();
        v.open_project("cell");
    }
    h.wait(0.3);
    {
        let s = &mut h.app.sim.as_mut().unwrap().session;
        s.set_running(true);
    }
    h.wait(0.5);
    h
}

/// A program of `n` BOOL inputs with long names and no map, loaded and
/// running (the rows the old legend wrapped onto).
fn stations(n: usize) -> Harness {
    inputs(&(0..n).map(station).collect::<Vec<_>>())
}

/// A program of BOOL inputs named `names` and no map, loaded and running.
fn inputs(names: &[String]) -> Harness {
    use std::fmt::Write as _;
    let mut src = String::from("PROGRAM cell\nVAR_INPUT\n");
    for n in names {
        let _ = writeln!(src, "  {n} : BOOL;");
    }
    src.push_str("END_VAR\nEND_PROGRAM\n");
    let mut h = Harness::new(App::sim());
    h.wait(0.3);
    {
        let s = &mut h.app.sim.as_mut().unwrap().session;
        assert!(s.load(&src), "{:?}", s.diag_lines());
        s.set_running(true);
    }
    h.wait(0.5);
    h
}

fn station(k: usize) -> String {
    format!("station_{k}_part_present_sensor")
}

fn pins(h: &Harness) -> Vec<String> {
    h.app.sim.as_ref().unwrap().session.trend.signals.clone()
}

fn pinned(h: &Harness, name: &str) -> bool {
    pins(h).iter().any(|p| p.eq_ignore_ascii_case(name))
}

/// The hits the trend's picker drew, in drawing order.
fn hits_with(h: &Harness, prefix: &str) -> Vec<String> {
    h.app
        .chrome
        .hits
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| k.starts_with(prefix))
        .collect()
}

/// The signals drawn as chips, lowercased and sorted.
fn chips(h: &Harness) -> Vec<String> {
    let mut v: Vec<String> = hits_with(h, "pin ")
        .into_iter()
        .map(|k| k["pin ".len()..].to_ascii_lowercase())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The hit of signal `name`'s chip (in any case: the hit carries the
/// simulation's spelling of the point).
#[track_caller]
fn chip(h: &Harness, name: &str) -> String {
    let want = format!("pin {name}");
    hits_with(h, "pin ")
        .into_iter()
        .find(|k| k.eq_ignore_ascii_case(&want))
        .unwrap_or_else(|| panic!("no chip for {name}: {:?}", chips(h)))
}

/// Every piece of text the last frame drew inside `r`.
fn texts_in(h: &Harness, r: Rect) -> Vec<String> {
    fn walk(shape: &eframe::egui::Shape, r: Rect, out: &mut Vec<String>) {
        match shape {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            eframe::egui::Shape::Text(t) if r.contains(t.pos) => out.push(t.galley.job.text.clone()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, r, &mut out);
    }
    out
}

/// The label the group button `group` should read: `▸ name count`, and
/// `(n on)` when n of `members` are pinned.
fn label(h: &Harness, open: bool, group: &str, members: &[&str]) -> String {
    let on = members.iter().filter(|m| pinned(h, m)).count();
    let arrow = if open { "▾" } else { "▸" };
    let base = format!("{arrow} {group} {}", members.len());
    if on > 0 { format!("{base} ({on} on)") } else { base }
}

/// The least plot height the folded picker leaves a 40-signal program at
/// the panel's default size. The old legend's two rows of chips left the
/// plot 104.2 pt (origin/dev 1518aec2, measured with this harness); the
/// folded picker is a row less (a 30 pt button), so the bound is the old
/// height and 25 pt of that row, the rest left as margin.
const MIN_PLOT: f32 = OLD_PLOT + 25.0;

/// What the old legend's rows of chips left the plot of a 40-signal
/// program at the panel's default size (origin/dev 1518aec2, this
/// harness): the picker never leaves the plot less, open or folded.
const OLD_PLOT: f32 = 104.2;

/// The picker's cap, open or folded (decided 2026-12-14 by the main
/// session: Nick asked for less room, so an opened group takes no more
/// than the old legend did): at most a third of the tab, in whole rows.
/// With a group open the row of device buttons is the first row; a chip
/// is either whole inside the picker or out of its view, never cut.
/// Returns the row pitch (device row top to the first chip's top).
#[track_caller]
fn open_cap_holds(h: &Harness, group: &str, names: &[String]) -> f32 {
    let legend = h.rect("trend signals");
    let tab = h.rect("trend tab");
    let button = h.rect(&format!("trend group {group}"));
    let first = h.rect(&chip(h, &names[0]));
    let pitch = first.top() - button.top();
    assert!(pitch > 0.0, "the signals are under the device row");
    assert!(
        legend.height() <= tab.height() / 3.0 + 0.5,
        "the picker is {} pt of the tab's {}: a third is the most",
        legend.height(),
        tab.height()
    );
    for n in names {
        let b = h.rect(&chip(h, n));
        let inside = legend.contains_rect(b);
        let below = b.top() >= legend.bottom() - 0.5;
        assert!(
            inside || below,
            "{n}'s chip {b:?} is cut by the picker {legend:?}"
        );
    }
    pitch
}

/// Turns the mouse wheel over the picker until its view has gone to the
/// end of its rows.
fn scroll_picker_to_end(h: &mut Harness) {
    use eframe::egui::{Modifiers, MouseWheelUnit, Vec2};
    let at = h.rect("trend signals").center();
    h.frame(vec![Event::PointerMoved(at)]);
    for _ in 0..4 {
        h.frame(vec![Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: Vec2::new(0.0, -400.0),
            modifiers: Modifiers::NONE,
            phase: eframe::egui::TouchPhase::Move,
            source: eframe::egui::MouseWheelSource::Wheel,
        }]);
        h.wait(0.3);
    }
}

const ZETA: [&str; 2] = ["jam", "conveyor"];
const ALPHA: [&str; 1] = ["part_in"];
const SIMULATED: [&str; 3] = ["manual", "door", "lamp"];
const OTHER: [&str; 1] = ["feed"];

#[test]
fn the_playground_trend_opens_with_its_signals_folded_by_device() {
    let h = project(PROGRAM, MAP);
    assert!(chips(&h).is_empty(), "no signal is drawn folded: {:?}", chips(&h));
    assert!(
        hits_with(&h, "trend signal ").is_empty() && hits_with(&h, "trend sim ").is_empty(),
        "the old chips are gone: {:?}",
        hits_with(&h, "trend s")
    );
    assert_eq!(
        hits_with(&h, "trend group "),
        [
            "trend group zeta",
            "trend group alpha",
            "trend group simulated",
            "trend group other"
        ],
        "one button a device with points, in io.map's order, then Simulated and Other"
    );
    let row = h.rect("trend signals");
    let lefts: Vec<f32> = ["zeta", "alpha", "simulated", "other"]
        .iter()
        .map(|g| h.rect(&format!("trend group {g}")).left())
        .collect();
    assert!(
        lefts.windows(2).all(|w| w[0] < w[1]),
        "drawn left to right in that order: {lefts:?}"
    );
    let drawn = texts_in(&h, row);
    for (g, members) in [
        ("zeta", &ZETA[..]),
        ("alpha", &ALPHA[..]),
        ("simulated", &SIMULATED[..]),
        ("other", &OTHER[..]),
    ] {
        let want = label(&h, false, g, members);
        assert!(drawn.contains(&want), "{g} reads {want:?}; drew {drawn:?}");
    }
    assert!(
        pins(&h).iter().any(|p| !p.is_empty()),
        "something starts pinned, so some button says how many are on: {:?}",
        pins(&h)
    );
    assert!(
        drawn.iter().any(|t| t.contains(" on)")),
        "a count of pins is shown: {drawn:?}"
    );
}

#[test]
fn a_group_opens_to_exactly_its_signals_and_folds_again() {
    let mut h = project(PROGRAM, MAP);
    for (g, members) in [
        ("zeta", &ZETA[..]),
        ("alpha", &ALPHA[..]),
        ("simulated", &SIMULATED[..]),
        ("other", &OTHER[..]),
    ] {
        h.press(&format!("trend group {g}"));
        h.wait(0.2);
        let mut want: Vec<String> = members.iter().map(|m| (*m).to_string()).collect();
        want.sort();
        assert_eq!(chips(&h), want, "{g} shows its signals and no other's");
        h.press(&format!("trend group {g}"));
        h.wait(0.2);
        assert!(chips(&h).is_empty(), "{g} folds again: {:?}", chips(&h));
    }
}

#[test]
fn a_click_on_a_signal_pins_it_and_another_takes_it_off() {
    let mut h = project(PROGRAM, MAP);
    h.press("trend group zeta");
    h.wait(0.2);
    let jam = chip(&h, "jam");
    let before = pinned(&h, "jam");
    h.press(&jam);
    h.wait(0.3);
    assert_ne!(pinned(&h, "jam"), before, "the click flips jam");
    assert_eq!(h.has("trend lane jam"), pinned(&h, "jam"), "its lane follows");
    let row = h.rect("trend signals");
    assert!(
        texts_in(&h, row).contains(&label(&h, true, "zeta", &ZETA)),
        "the button counts it: {:?}",
        texts_in(&h, row)
    );
    h.press(&jam);
    h.wait(0.3);
    assert_eq!(pinned(&h, "jam"), before, "a second click flips it back");
    assert_eq!(h.has("trend lane jam"), before);
}

/// The cap of six holds through the picker: once six are the engineer's
/// own, a seventh click pins nothing and takes none of them off. Folding
/// the group again hides the chips and leaves the lanes. Short names, so
/// every chip is in the picker's first row (no scrolling to reach one).
#[test]
fn the_cap_of_six_holds_and_folding_leaves_the_lanes() {
    let names: Vec<String> = (0..12).map(|k| format!("s{k}")).collect();
    let mut h = inputs(&names);
    h.press("trend group simulated");
    h.wait(0.2);
    let picked: Vec<String> = names[4..].to_vec();
    for n in &picked {
        assert!(!pinned(&h, n), "{n} starts off");
        h.press(&chip(&h, n));
        h.wait(0.2);
    }
    let mut got: Vec<String> = pins(&h).iter().map(|p| p.to_ascii_lowercase()).collect();
    got.sort();
    let mut want = picked[..6].to_vec();
    want.sort();
    assert_eq!(got, want, "six pins, all the engineer's first six");
    let row = h.rect("trend signals");
    assert!(
        texts_in(&h, row).iter().any(|t| t == "▾ simulated 12 (6 on)"),
        "{:?}",
        texts_in(&h, row)
    );
    h.press("trend group simulated");
    h.wait(0.3);
    assert!(chips(&h).is_empty(), "folded: {:?}", chips(&h));
    for n in &picked[..6] {
        assert!(h.has(&format!("trend lane {n}")), "{n}'s lane stays");
    }
    assert_eq!(pins(&h).len(), 6, "folding took nothing off");
}

/// Folded, a 40-signal program's picker is one row (the Window row comes
/// straight after its button) and leaves the plot more of the panel than
/// the old legend's rows of chips did ([`MIN_PLOT`]).
#[test]
fn forty_signals_fold_into_one_row_and_the_plot_keeps_the_room() {
    let h = stations(40);
    let tab = h.rect("trend tab");
    let button = h.rect("trend group simulated");
    let window = h.rect("trend window");
    let plot = h.rect("trend plot");
    assert!(
        window.top() - button.top() < button.height() * 1.6,
        "one row: the Window row starts {} pt under a {} pt button",
        window.top() - button.top(),
        button.height()
    );
    assert!(
        plot.height() >= MIN_PLOT,
        "the plot has {} pt of the tab's {}",
        plot.height(),
        tab.height()
    );
    assert!(
        tab.height() <= crate::editor::BOTTOM_H,
        "the panel grew to {}",
        tab.height()
    );
    assert_eq!(
        hits_with(&h, "trend group "),
        ["trend group simulated"],
        "no device, no Other"
    );
}

/// The old legend's checks, now on an opened group (the picker's cap as
/// decided 2026-12-14, `open_cap_holds`): a handful of long names wrap
/// onto rows of whole chips within a third of the tab, no wider than it,
/// the plot keeping what the old chips left it; the chips out of view are
/// reached by scrolling the picker, and each is whole when it shows.
#[test]
fn a_handful_in_an_open_group_wraps_in_whole_rows_and_every_chip_is_reachable() {
    let mut h = stations(6);
    h.press("trend group simulated");
    h.wait(0.3);
    let names: Vec<String> = (0..6).map(station).collect();
    let legend = h.rect("trend signals");
    let tab = h.rect("trend tab");
    let mut tops = Vec::new();
    for n in &names {
        let b = h.rect(&chip(&h, n));
        assert!(b.height() >= 16.0, "{n}'s chip is {} pt high", b.height());
        if !tops.iter().any(|t: &f32| (t - b.top()).abs() < 1.0) {
            tops.push(b.top());
        }
    }
    assert!(tops.len() > 1, "one row only: {tops:?}");
    open_cap_holds(&h, "simulated", &names);
    assert!(legend.right() <= tab.right() + 0.5, "no wider than the tab");
    let plot = h.rect("trend plot").height();
    assert!(
        plot >= OLD_PLOT,
        "the plot has {plot} pt, under the old chips' {OLD_PLOT}"
    );
    let shown = |h: &Harness| -> Vec<String> {
        let legend = h.rect("trend signals");
        names
            .iter()
            .filter(|n| legend.contains_rect(h.rect(&chip(h, n))))
            .cloned()
            .collect()
    };
    let mut reached = shown(&h);
    assert!(!reached.is_empty(), "some chip shows before any scrolling");
    scroll_picker_to_end(&mut h);
    let legend = h.rect("trend signals");
    let last = h.rect(&chip(&h, &names[5]));
    assert!(
        legend.contains_rect(last),
        "the last chip {last:?} is whole in the picker {legend:?} once scrolled"
    );
    reached.extend(shown(&h));
    reached.sort();
    reached.dedup();
    let mut all = names.clone();
    all.sort();
    assert_eq!(reached, all, "every chip shows whole, before or after scrolling");
    assert_eq!(h.rect("trend plot").height(), plot, "scrolling moved no plot");
}

/// A group of 40 opened stops at a third of the tab (`open_cap_holds`) in
/// whole rows and scrolls inside itself: the panel keeps its height and
/// width, the plot at least what the old chips left it, the side panels
/// theirs.
#[test]
fn an_opened_group_of_forty_scrolls_in_a_picker_capped_at_a_third() {
    let mut h = stations(40);
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.3);
    let (left, right) = (h.rect("left"), h.rect("right"));
    h.press("trend group simulated");
    h.wait(0.3);
    let legend = h.rect("trend signals");
    let tab = h.rect("trend tab");
    let plot = h.rect("trend plot");
    let pitch = open_cap_holds(&h, "simulated", &(0..40).map(station).collect::<Vec<_>>());
    assert!(legend.height() > pitch * 1.5, "more than one row is shown");
    assert!(
        tab.height() <= crate::editor::BOTTOM_H,
        "the panel grew to {}",
        tab.height()
    );
    assert!(
        plot.height() >= OLD_PLOT,
        "the plot has {} pt, under the old chips' {OLD_PLOT}",
        plot.height()
    );
    let last = h.rect(&chip(&h, &station(39)));
    assert!(
        last.top() >= legend.bottom() - 0.5,
        "the last chip is out of view"
    );
    scroll_picker_to_end(&mut h);
    let last = h.rect(&chip(&h, &station(39)));
    let legend = h.rect("trend signals");
    assert!(
        legend.contains_rect(last),
        "scrolled into view, whole {last:?} {legend:?}"
    );
    assert_eq!(h.rect("trend tab").height(), tab.height(), "the panel held");
    assert_eq!(h.rect("trend tab").width(), tab.width(), "and its width");
    assert_eq!(h.rect("trend plot").height(), plot.height(), "so did the plot");
    assert!(
        (0.0..=8.0).contains(&(h.rect("left").right() - left.right())),
        "left panel held"
    );
    assert!(
        (0.0..=8.0).contains(&(right.left() - h.rect("right").left())),
        "right panel held"
    );
}

/// The cap holds at any panel height, not only the default: the bottom
/// panel dragged taller by its top edge (15, 40 and 60 pt, tabs of about
/// 265 to 310 pt), a group of 40 open, the picker stays within a third
/// of the tab in whole rows and the plot keeps at least the old chips'
/// height.
#[test]
fn a_taller_panel_keeps_an_open_picker_within_a_third() {
    for dy in [15.0_f32, 40.0, 60.0] {
        let mut h = stations(40);
        let tab = h.rect("trend tab");
        let x = tab.center().x;
        // The panel's frame sits a little above its tab's content; the
        // first y from its top edge upward where a drag grows it.
        let mut grown = tab;
        for edge in [
            tab.top() - 17.0,
            tab.top() - 16.0,
            tab.top() - 18.0,
            tab.top() - 15.0,
        ] {
            h.drag(Pos2::new(x, edge), Pos2::new(x, edge - dy));
            h.wait(0.2);
            grown = h.rect("trend tab");
            if grown.height() > tab.height() + 5.0 {
                break;
            }
        }
        assert!(
            grown.height() >= tab.height() + dy - 5.0,
            "the drag of {dy} pt grew the tab from {} to {} pt",
            tab.height(),
            grown.height()
        );
        h.press("trend group simulated");
        h.wait(0.3);
        open_cap_holds(&h, "simulated", &(0..40).map(station).collect::<Vec<_>>());
        let plot = h.rect("trend plot").height();
        assert!(
            plot >= OLD_PLOT,
            "{dy} pt taller (tab {} pt): the plot has {plot} pt, under the old chips' {OLD_PLOT}",
            h.rect("trend tab").height()
        );
    }
}
