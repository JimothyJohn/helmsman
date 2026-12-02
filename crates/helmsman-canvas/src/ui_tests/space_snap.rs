//! Space over a side pane snaps the pane to its widest content (Nick,
//! 2026-12-01: "For hotkeys: I want spacebar to snap the active pane
//! (usually left) to match the max width of the item inside the
//! container. I like the idea of quickly looking deeply or narrowly at
//! specific things."), and Space anywhere else keeps its job: on its
//! release it runs or stops the program (Nick, 2026-11-26).
//!
//! The active pane is the side pane under the pointer. A second Space
//! while it is still at the snapped width puts back the width it had.
//! The box page's half is in `box_projects_tests/space_snap_tests.rs`.
//!
//! "The widest content" is measured from outside: the text of a known
//! long name, laid out on one line at the font the page painted it in.

// The asserts carry a message saying what was expected.
#![allow(clippy::assert_is_empty)]

use eframe::egui::{self, Event, Key, Modifiers, Pos2, Vec2};

use super::{App, Harness};
use crate::chat_about::{Chip, Kind};
use crate::editor::{Chrome, Pane};
use crate::pane_layout::Sizes;

/// A name that is wider than the right pane's default and the left's.
const MID: &str = "conveyor_infeed_photo_eye_blocked_too_long_x";
/// Wider than MID, to tell two tabs' snaps apart.
const WIDER: &str = "conveyor_infeed_photo_eye_blocked_too_long_and_the_far_end_x";
/// The pane's own minimum (`editor.rs`: the left pane's `min_size`).
const MIN_PANE: f32 = 120.0;
/// What a pane may add to a row's text: padding, a scroll bar, an icon.
const SLACK: f32 = 160.0;
/// How wide the pane's padding is at the least: the first tab button sits
/// 16 pt in.
const PAD: f32 = 16.0;
/// What the page leaves the diagram at the very least today: the left
/// pane's maximum is the window less 40 pt, every frame (`editor.rs`).
const DIAGRAM_MIN: f32 = 40.0;

fn space(pressed: bool, repeat: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key: Key::Space,
        physical_key: None,
        pressed,
        repeat,
        modifiers,
    }
}

fn running(h: &Harness) -> bool {
    h.app.sim.as_ref().unwrap().session.running
}

/// A Space press and release, then the page settles.
fn tap(h: &mut Harness) {
    h.frame(vec![space(true, false, Modifiers::NONE)]);
    h.frame(vec![space(false, false, Modifiers::NONE)]);
    h.wait(0.4);
}

fn hover(h: &mut Harness, at: Pos2) {
    h.frame(vec![Event::PointerMoved(at)]);
}

/// A point over the left or right pane, clear of its edge and its tabs.
fn over(h: &Harness, right: bool) -> Pos2 {
    let x = if right { h.size.x - 40.0 } else { 40.0 };
    Pos2::new(x, h.size.y * 0.4)
}

fn width(h: &Harness, right: bool) -> f32 {
    let w = if right {
        h.app.chrome.sizes.right
    } else {
        h.app.chrome.sizes.left
    };
    w.unwrap_or_else(|| panic!("the {} pane is not open", if right { "right" } else { "left" }))
}

/// Asks for width `to` and returns the width the pane took: a tab has a
/// least width of its own (the I/O tab 187 pt, the Code tab 523 pt at
/// the 520 asked), which is today's, with no Space pressed.
fn resize(h: &mut Harness, right: bool, to: f32) -> f32 {
    h.app.chrome.resize = Some(Sizes {
        left: (!right).then_some(to),
        right: right.then_some(to),
        bottom: None,
    });
    h.wait(0.4);
    let got = width(h, right);
    assert!(
        (got - to).abs() < 12.0 || got > to,
        "setup: asked for {to}, the pane took {got}"
    );
    got
}

/// The page with `p` showing in the left pane, or docked right.
fn page(p: Pane, right: bool) -> Harness {
    page_at(p, right, Vec2::new(1400.0, super::TALL_H))
}

fn page_at(p: Pane, right: bool, size: Vec2) -> Harness {
    let mut h = Harness::new(App::sim());
    h.size = size;
    h.app.chrome.show(p);
    if right {
        h.app.chrome.dock(p, true);
        h.app.chrome.show(p);
    }
    h.wait(0.4);
    h
}

/// Puts a row named `needle` on `p`'s tab. The Describe tab has no row of
/// its own to name: it gets a chip, which the page cuts itself.
fn fill(h: &mut Harness, p: Pane, needle: &str) {
    match p {
        Pane::Files => {
            let v = h.app.sim.as_mut().unwrap();
            if needle.len() <= 48 {
                // A project's name is 1 to 48 of a-z 0-9 _ -.
                v.proj.create(needle, None);
            } else {
                // A file's is up to 64 before its .st.
                v.proj.create("mine", None);
                v.proj
                    .files
                    .insert(format!("{needle}.st"), "PROGRAM x\nEND_PROGRAM\n".into());
                v.proj.save();
            }
        }
        Pane::Io => {
            let src = format!("PROGRAM wide\nVAR_INPUT\n  {needle} : BOOL;\nEND_VAR\nEND_PROGRAM\n");
            h.app.sim.as_mut().unwrap().load(&src, "test");
        }
        Pane::Devices => {
            let sim = h.app.sim.as_mut().unwrap();
            sim.proj.create("wide", None);
            sim.proj.add_file(
                "io.map",
                format!("device e1213 modbus-tcp 10.0.0.5:502 unit=1\nin {needle} bool e1213 di:0\n"),
            );
        }
        Pane::Code => {
            let v = h.app.sim.as_mut().unwrap();
            v.proj.create("mine", None);
            v.proj.files.insert(
                "main.st".into(),
                // Declared and used, so no diagnostic row sits under the code.
                format!("PROGRAM main\nVAR\n  {needle} : BOOL;\nEND_VAR\n  {needle} := TRUE;\nEND_PROGRAM\n"),
            );
            v.proj.save_as("long", None);
            v.open_project("mine");
        }
        Pane::Claude => {
            let v = h.app.sim.as_mut().unwrap();
            v.chat.receive(crate::claude::Incoming::Proxy(true));
            v.instruct.add_chip(Chip::new(
                needle,
                Kind::Block,
                "a.st",
                10,
                "x := 1;",
                vec![needle.into()],
                vec![needle.into()],
            ));
        }
        Pane::Help => {}
    }
    h.wait(0.4);
}

/// The tabs whose rows carry a name the test can find on screen.
const NAMED: [Pane; 4] = [Pane::Files, Pane::Io, Pane::Devices, Pane::Code];
/// Every tab the simulation has.
const ALL: [Pane; 5] = [Pane::Files, Pane::Io, Pane::Devices, Pane::Code, Pane::Claude];

/// How wide the text painted for `needle` is on one line, at the font
/// the page painted it in: nothing wrapped, nothing cut.
fn natural(h: &Harness, needle: &str) -> Option<f32> {
    fn walk(s: &egui::Shape, needle: &str, out: &mut Option<egui::epaint::text::LayoutJob>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, needle, out)),
            egui::Shape::Text(t) if t.galley.job.text.contains(needle) => {
                out.get_or_insert_with(|| (*t.galley.job).clone());
            }
            _ => {}
        }
    }
    let mut job = None;
    for c in &h.shapes {
        walk(&c.shape, needle, &mut job);
    }
    let mut job = job?;
    job.wrap.max_width = f32::INFINITY;
    job.wrap.max_rows = usize::MAX;
    Some(h.ctx.fonts_mut(|f| f.layout_job(job)).size().x)
}

fn diagram_ok(h: &Harness, what: &str) {
    let d = h.app.chrome.diagram.width();
    assert!(d >= DIAGRAM_MIN - 0.5, "{what}: the diagram is {d} pt wide");
}

/// Space held and released over the pane at `at`, in the frames a keyboard
/// makes, with the pointer left where it is.
fn snap(h: &mut Harness, right: bool) {
    let at = over(h, right);
    hover(h, at);
    tap(h);
}

// ---- the snap ------------------------------------------------------------

#[test]
fn space_over_a_pane_snaps_it_to_its_widest_row_on_every_tab_and_side() {
    for right in [false, true] {
        for p in NAMED {
            let mut h = page(p, right);
            fill(&mut h, p, MID);
            let nat = natural(&h, MID).unwrap_or_else(|| panic!("setup: {p:?} draws {MID}"));
            let was = width(&h, right);
            assert!(
                nat > was,
                "setup: {p:?} right={right}: {nat} fits the {was} pt pane already"
            );
            let on = running(&h);
            snap(&mut h, right);
            let w = width(&h, right);
            let ctx = format!("{p:?} right={right}: pane {was} -> {w}, the name is {nat}");
            assert!(w >= nat + PAD, "wider than it was, to hold the name: {ctx}");
            assert!(w <= nat + SLACK, "no wider than the name and its padding: {ctx}");
            assert!(h.drew(MID) && !h.elided(MID), "the name is shown whole: {ctx}");
            assert_eq!(running(&h), on, "Space over a pane never runs or stops: {ctx}");
            diagram_ok(&h, &ctx);
        }
    }
}

#[test]
fn a_pane_with_little_in_it_snaps_narrower_and_keeps_its_tabs_and_chevron() {
    for right in [false, true] {
        let mut h = page(Pane::Io, right);
        h.app.sim.as_mut().unwrap().load(
            "PROGRAM tiny\nVAR_INPUT\n  a : BOOL;\nEND_VAR\nEND_PROGRAM\n",
            "test",
        );
        h.wait(0.3);
        resize(&mut h, right, 700.0);
        snap(&mut h, right);
        let w = width(&h, right);
        assert!(
            w < 600.0,
            "right={right}: snapped to the little in it, not left at 700: {w}"
        );
        assert!(
            w >= MIN_PANE,
            "right={right}: never under the pane's own minimum: {w}"
        );
        let row = h.rect(if right { "tabs right" } else { "tabs left" });
        let chevron = h.rect(if right { "right" } else { "left" });
        let edge = if right { h.size.x - w } else { w };
        if right {
            assert!(
                row.left() >= edge - 0.5 && chevron.left() >= edge - 0.5,
                "tabs/chevron cut by the pane's edge"
            );
        } else {
            assert!(
                row.right() <= edge + 0.5 && chevron.right() <= edge + 0.5,
                "tabs/chevron cut by the pane's edge"
            );
        }
        diagram_ok(&h, "narrow");
    }
}

#[test]
fn the_snap_does_not_depend_on_the_width_the_pane_started_at() {
    for right in [false, true] {
        for p in ALL {
            let mut at = Vec::new();
            for start in [180.0, 307.0, 520.0, 800.0] {
                let mut h = page(p, right);
                // The Describe tab cuts a chip's text to the pane's width
                // itself, so a chip's width follows the start: it has none.
                if p != Pane::Claude {
                    fill(&mut h, p, MID);
                }
                let took = resize(&mut h, right, start);
                snap(&mut h, right);
                at.push((took, width(&h, right)));
            }
            let (lo, hi) = at
                .iter()
                .fold((f32::MAX, f32::MIN), |(a, b), (_, w)| (a.min(*w), b.max(*w)));
            assert!(
                hi - lo <= 2.0,
                "{p:?} right={right}: the snapped width follows where the pane started: {at:?}"
            );
        }
    }
}

#[test]
fn a_wider_row_makes_a_wider_snap_by_as_much_as_the_text() {
    // Two names, one snap each: the difference is the two names' widths.
    for p in NAMED {
        let mut out = Vec::new();
        for needle in [MID, WIDER] {
            let mut h = page(p, false);
            fill(&mut h, p, needle);
            let nat = natural(&h, needle).unwrap();
            snap(&mut h, false);
            out.push((nat, width(&h, false)));
        }
        let (dn, dw) = (out[1].0 - out[0].0, out[1].1 - out[0].1);
        assert!(dn > 60.0, "setup: the names differ by {dn}");
        assert!(
            (dw - dn).abs() <= 6.0,
            "{p:?}: the names differ by {dn} pt, the snaps by {dw}: {out:?}"
        );
    }
}

// ---- the toggle ----------------------------------------------------------

#[test]
fn a_second_space_puts_the_width_back_and_a_third_snaps_again() {
    for right in [false, true] {
        for p in ALL {
            let mut h = page(p, right);
            fill(&mut h, p, WIDER);
            // Far from every snap: the widest is about 700 pt.
            let before = resize(&mut h, right, 1000.0);
            snap(&mut h, right);
            let snapped = width(&h, right);
            assert!(
                (snapped - before).abs() > 4.0,
                "setup: {p:?} right={right}: the first Space left {before} as it was"
            );
            snap(&mut h, right);
            let back = width(&h, right);
            assert!(
                (back - before).abs() <= 1.5,
                "{p:?} right={right}: the second Space should put back {before}, got {back} (snapped {snapped})"
            );
            snap(&mut h, right);
            assert!(
                (width(&h, right) - snapped).abs() <= 1.5,
                "{p:?} right={right}: the third snaps again: {snapped}, got {}",
                width(&h, right)
            );
        }
    }
}

/// Where to grab a pane's edge from inside it, and where to drag it to.
fn edge_drag(h: &mut Harness, right: bool, by: f32) {
    let y = h.app.chrome.diagram.center().y;
    let from = if right {
        Pos2::new(h.app.chrome.diagram.right() + 3.0, y)
    } else {
        Pos2::new(h.app.chrome.diagram.left() - 3.0, y)
    };
    let to = Pos2::new(from.x + if right { -by } else { by }, y);
    h.drag(from, to);
    h.wait(0.4);
}

#[test]
fn dragging_the_edge_after_a_snap_makes_the_next_space_snap_not_restore() {
    for right in [false, true] {
        let mut h = page(Pane::Files, right);
        fill(&mut h, Pane::Files, MID);
        let before = width(&h, right);
        snap(&mut h, right);
        let snapped = width(&h, right);
        edge_drag(&mut h, right, 90.0);
        let dragged = width(&h, right);
        assert!(
            (dragged - snapped).abs() > 30.0,
            "setup: the drag moved the edge: {snapped} -> {dragged}"
        );
        snap(&mut h, right);
        let w = width(&h, right);
        assert!(
            (w - snapped).abs() <= 1.5,
            "right={right}: after a drag Space snaps again to {snapped}, not to {before} or {dragged}: {w}"
        );
    }
}

#[test]
fn switching_tab_after_a_snap_makes_the_next_space_snap_to_the_new_tab() {
    for right in [false, true] {
        // The Files tab's snap, then the Devices tab's, in one page.
        let mut h = page(Pane::Files, right);
        fill(&mut h, Pane::Files, MID);
        fill(&mut h, Pane::Devices, WIDER);
        snap(&mut h, right);
        let files = width(&h, right);
        if right {
            h.app.chrome.dock(Pane::Devices, true);
            h.app.chrome.show(Pane::Devices);
            h.wait(0.4);
        } else {
            h.press("pane devices");
            h.wait(0.4);
        }
        snap(&mut h, right);
        let after = width(&h, right);
        // The same tab in a page that never saw the Files snap.
        let mut fresh = page(Pane::Devices, right);
        fill(&mut fresh, Pane::Devices, WIDER);
        snap(&mut fresh, right);
        let want = width(&fresh, right);
        assert!(
            (want - files).abs() > 20.0,
            "setup: the two tabs snap alike: {files} {want}"
        );
        assert!(
            (after - want).abs() <= 1.5,
            "right={right}: Space on the new tab snaps to it ({want}), not back to the old width: {after}"
        );
    }
}

// ---- Space keeps its job elsewhere, and a snap never runs or stops -------

#[test]
fn space_anywhere_but_over_a_side_pane_runs_and_stops_as_before_and_moves_no_pane() {
    let mut h = page(Pane::Files, false);
    h.app.chrome.dock(Pane::Io, true);
    h.wait(0.4);
    let (l, r) = (width(&h, false), width(&h, true));
    let spots = [
        ("the diagram", h.app.chrome.diagram.center()),
        ("the bottom panel", h.rect("trend plot").center()),
        ("the header", Pos2::new(700.0, 8.0)),
    ];
    for (name, at) in spots {
        for want in [false, true] {
            let on = running(&h);
            hover(&mut h, at);
            tap(&mut h);
            assert_eq!(
                running(&h),
                !on,
                "Space over {name} toggles the program (was {on}, wanted {want})"
            );
            assert!(
                (width(&h, false) - l).abs() < 0.5,
                "Space over {name} moved the left pane"
            );
            assert!(
                (width(&h, true) - r).abs() < 0.5,
                "Space over {name} moved the right pane"
            );
        }
    }
}

#[test]
fn space_over_a_pane_never_runs_or_stops_whichever_state_it_is_in() {
    for right in [false, true] {
        for run in [true, false] {
            let mut h = page(Pane::Files, right);
            fill(&mut h, Pane::Files, MID);
            h.app.sim.as_mut().unwrap().session.set_running(run);
            h.wait(0.2);
            let was = width(&h, right);
            snap(&mut h, right);
            snap(&mut h, right);
            snap(&mut h, right);
            assert_eq!(
                running(&h),
                run,
                "right={right}: three Spaces over the pane ran or stopped it"
            );
            assert!(
                (width(&h, right) - was).abs() > 4.0,
                "setup: the pane was snapped, not ignored"
            );
        }
    }
}

#[test]
fn space_after_a_click_on_a_pane_tab_snaps_the_pane_it_does_not_run() {
    // Today a button holds no keyboard focus here: a click on a tab, then
    // Space with the pointer still on it, runs or stops the program.
    // Over a pane that Space is the snap's.
    let mut h = page(Pane::Files, false);
    fill(&mut h, Pane::Files, MID);
    h.press("pane devices");
    h.wait(0.3);
    assert!(
        h.ctx.memory(egui::Memory::focused).is_none(),
        "setup: a clicked tab holds no focus"
    );
    let (on, was) = (running(&h), width(&h, false));
    tap(&mut h);
    assert_eq!(running(&h), on, "Space over the pane ran or stopped the program");
    assert!((width(&h, false) - was).abs() > 4.0, "the pane was not snapped");
}

#[test]
fn space_after_a_click_on_a_header_button_runs_and_stops_as_it_does_today() {
    let mut h = page(Pane::Files, false);
    let (w, on) = (width(&h, false), running(&h));
    h.press("save");
    h.wait(0.2);
    tap(&mut h);
    assert_eq!(
        running(&h),
        !on,
        "Space with the pointer on a header button runs or stops"
    );
    assert!((width(&h, false) - w).abs() < 0.5, "and moves no pane");
}

// ---- keys and states that are not the snap -------------------------------

#[test]
fn a_chord_with_space_in_it_snaps_nothing() {
    for mods in [
        Modifiers::CTRL,
        Modifiers::SHIFT,
        Modifiers::ALT,
        Modifiers::COMMAND,
    ] {
        let mut h = page(Pane::Files, false);
        fill(&mut h, Pane::Files, MID);
        let (w, on) = (width(&h, false), running(&h));
        let at = over(&h, false);
        hover(&mut h, at);
        h.frame(vec![space(true, false, mods)]);
        h.frame(vec![space(false, false, mods)]);
        h.wait(0.4);
        assert!(
            (width(&h, false) - w).abs() < 0.5,
            "{mods:?}+Space snapped the pane"
        );
        assert_eq!(running(&h), on, "{mods:?}+Space ran or stopped");
        // The control: the plain key does snap, in the same page.
        snap(&mut h, false);
        assert!(
            (width(&h, false) - w).abs() > 4.0,
            "setup: a plain Space snaps {w}"
        );
    }
}

#[test]
fn a_held_key_snaps_once_however_long_it_is_held() {
    let mut h = page(Pane::Files, false);
    fill(&mut h, Pane::Files, MID);
    let before = width(&h, false);
    let at = over(&h, false);
    hover(&mut h, at);
    h.frame(vec![space(true, false, Modifiers::NONE)]);
    assert!((width(&h, false) - before).abs() < 0.5, "Space acts on release");
    for _ in 0..8 {
        h.frame(vec![space(true, true, Modifiers::NONE)]);
    }
    h.frame(vec![space(false, false, Modifiers::NONE)]);
    h.wait(0.4);
    let once = width(&h, false);
    assert!(
        (once - before).abs() > 4.0,
        "setup: it snapped: {before} -> {once}"
    );
    // One more press is the second Space, which puts the width back.
    tap(&mut h);
    assert!(
        (width(&h, false) - before).abs() <= 1.5,
        "eight repeats counted as presses"
    );
}

#[test]
fn space_held_through_a_drag_over_a_pane_does_not_snap_it() {
    let mut h = page(Pane::Files, false);
    fill(&mut h, Pane::Files, MID);
    let before = width(&h, false);
    let from = over(&h, false);
    let to = from + Vec2::new(0.0, 80.0);
    hover(&mut h, from);
    h.frame(vec![space(true, false, Modifiers::NONE)]);
    h.frame(vec![Harness::button(from, true)]);
    for k in 1..=8 {
        #[allow(clippy::cast_precision_loss)]
        h.frame(vec![Event::PointerMoved(from.lerp(to, k as f32 / 8.0))]);
    }
    h.frame(vec![Harness::button(to, false)]);
    h.frame(vec![space(false, false, Modifiers::NONE)]);
    h.wait(0.4);
    assert!(
        (width(&h, false) - before).abs() < 0.5,
        "a Space-drag is a pan, not a snap"
    );
    snap(&mut h, false);
    assert!(
        (width(&h, false) - before).abs() > 4.0,
        "setup: the next plain Space snaps {before}"
    );
}

#[test]
fn space_in_a_text_field_inside_the_pane_types_a_space_and_snaps_nothing() {
    let mut h = page(Pane::Claude, false);
    resize(&mut h, false, 520.0);
    h.click(h.rect("agent instruction").center());
    h.frame(vec![]);
    assert!(
        h.ctx.egui_wants_keyboard_input(),
        "setup: the field has the keyboard"
    );
    let (w, on) = (width(&h, false), running(&h));
    // The pointer is over the pane, in the field.
    h.frame(vec![Event::Text("lamp".into())]);
    h.frame(vec![space(true, false, Modifiers::NONE), Event::Text(" ".into())]);
    h.frame(vec![space(false, false, Modifiers::NONE)]);
    h.frame(vec![Event::Text("on".into())]);
    h.wait(0.4);
    assert_eq!(
        h.app.sim.as_ref().unwrap().instruct.draft,
        "lamp on",
        "it typed a space"
    );
    assert!(
        (width(&h, false) - w).abs() < 0.5,
        "the field's Space snapped the pane"
    );
    assert_eq!(running(&h), on);
    // The control: out of the field, the same key snaps the same pane.
    let away = h.app.chrome.diagram.center();
    h.click(away);
    h.frame(vec![]);
    assert!(!h.ctx.egui_wants_keyboard_input(), "setup: the field let go");
    snap(&mut h, false);
    assert!(
        (width(&h, false) - w).abs() > 4.0,
        "setup: a plain Space snaps {w}"
    );
}

// ---- stability, limits, hostile content ----------------------------------

#[test]
fn a_snapped_pane_stays_put_for_hundreds_of_frames_on_every_tab() {
    for right in [false, true] {
        for p in ALL {
            let mut h = page(p, right);
            fill(&mut h, p, MID);
            let start = resize(&mut h, right, 1000.0);
            snap(&mut h, right);
            let w = width(&h, right);
            assert!(
                (w - start).abs() > 4.0,
                "setup: {p:?} right={right}: the Space did not snap"
            );
            for k in 0..400 {
                h.frame(vec![]);
                if k % 50 == 0 {
                    let now = width(&h, right);
                    assert!(
                        (now - w).abs() <= 1.0,
                        "{p:?} right={right}: frame {k}: {w} -> {now}"
                    );
                }
            }
            assert!(
                (width(&h, right) - w).abs() <= 1.0,
                "{p:?} right={right} crept: {w} -> {}",
                width(&h, right)
            );
        }
    }
}

#[test]
fn live_values_that_change_width_every_frame_do_not_move_a_snapped_pane() {
    for right in [false, true] {
        let mut h = page(Pane::Io, right);
        let src = "PROGRAM live\nVAR_OUTPUT\n  count : DINT;\n  ratio : REAL;\nEND_VAR\n\
                   count := count + 997;\nIF count > 900000 THEN count := 0; END_IF;\n\
                   ratio := ratio * 1.37 + 0.01;\nIF ratio > 1000000.0 THEN ratio := 0.0; END_IF;\nEND_PROGRAM\n";
        assert!(
            h.app.sim.as_mut().unwrap().session.load(src),
            "setup: the program loads"
        );
        h.app.sim.as_mut().unwrap().session.set_running(true);
        h.wait(0.5);
        assert!(running(&h), "setup: it runs");
        let start = resize(&mut h, right, 1000.0);
        snap(&mut h, right);
        let w = width(&h, right);
        assert!(
            (w - start).abs() > 4.0,
            "setup: right={right}: the Space did not snap"
        );
        for k in 0..600 {
            h.frame(vec![]);
            if k % 100 == 0 {
                let now = width(&h, right);
                assert!((now - w).abs() <= 1.0, "right={right}: frame {k}: {w} -> {now}");
            }
        }
        assert!(running(&h), "Space over the pane stopped the program");
        assert!(
            (width(&h, right) - w).abs() <= 1.0,
            "right={right}: the values moved the pane"
        );
    }
}

#[test]
fn one_enormous_item_snaps_to_the_most_the_page_allows_and_leaves_the_diagram() {
    // The longest row each tab really takes: a project's name is 1 to 48
    // characters and a file's 64, so the Files tab's is tested in a
    // narrow window, where it is more than the page allows; the others
    // take 82 characters. A page that cannot hold the row is the clamp.
    let long = format!("{WIDER}_end_and_more_and_more");
    for right in [false, true] {
        for p in NAMED {
            let size = Vec2::new(if right { 760.0 } else { 560.0 }, super::TALL_H);
            let name = if p == Pane::Files {
                format!("{WIDER}_end")
            } else {
                long.clone()
            };
            let mut h = page_at(p, right, size);
            fill(&mut h, p, &name);
            let nat = natural(&h, &name).unwrap_or_else(|| panic!("setup: {p:?} draws the name"));
            snap(&mut h, right);
            let w = width(&h, right);
            let ctx = format!("{p:?} right={right}: {w} pt of {}, the name is {nat}", h.size.x);
            assert!(nat > w, "setup: the name is more than the page allows: {ctx}");
            assert!(w > h.size.x * 0.25, "it still snaps wide: {ctx}");
            assert!(
                w <= h.size.x - DIAGRAM_MIN + 0.5,
                "never past the page less {DIAGRAM_MIN} pt: {ctx}"
            );
            diagram_ok(&h, &ctx);
            for _ in 0..120 {
                h.frame(vec![]);
            }
            assert!((width(&h, right) - w).abs() <= 1.0, "it creeps: {ctx}");
            snap(&mut h, right);
            assert!(
                width(&h, right) < w - 40.0,
                "and the second Space puts the old width back: {ctx}"
            );
        }
    }
}

#[test]
fn both_panes_snapped_to_enormous_items_still_leave_the_diagram() {
    let huge = format!("{}_end", "very_long_name_".repeat(30));
    let mut h = page(Pane::Code, false);
    h.app.chrome.dock(Pane::Io, true);
    h.wait(0.3);
    fill(&mut h, Pane::Code, &huge);
    fill(&mut h, Pane::Io, &huge);
    snap(&mut h, false);
    assert!(width(&h, false) > 600.0, "setup: the left snapped wide");
    snap(&mut h, true);
    diagram_ok(&h, "both panes snapped to enormous items");
    for _ in 0..60 {
        h.frame(vec![]);
    }
    diagram_ok(&h, "and 60 frames later");
}

#[test]
fn on_a_phone_and_a_narrow_window_the_snap_stays_inside_the_page() {
    for size in [
        Vec2::new(360.0, 780.0),
        Vec2::new(520.0, 800.0),
        Vec2::new(900.0, 800.0),
    ] {
        for p in NAMED {
            let mut h = page_at(p, false, size);
            fill(&mut h, p, WIDER);
            let on = running(&h);
            snap(&mut h, false);
            let w = width(&h, false);
            let ctx = format!("{p:?} at {size:?}: {w}");
            assert!(w >= MIN_PANE - 0.5, "{ctx}");
            assert!(
                w <= size.x - DIAGRAM_MIN + 0.5,
                "inside the page less {DIAGRAM_MIN} pt: {ctx}"
            );
            assert_eq!(running(&h), on, "{ctx}: Space over a pane ran or stopped");
            let (a, _) = (w, 0);
            for _ in 0..120 {
                h.frame(vec![]);
            }
            assert!((width(&h, false) - a).abs() <= 1.0, "{ctx}: crept");
            snap(&mut h, false);
            assert!(
                width(&h, false) <= size.x - DIAGRAM_MIN + 0.5,
                "{ctx}: the second Space"
            );
        }
    }
}

#[test]
fn an_empty_pane_snaps_to_its_tabs_and_not_to_nothing() {
    for right in [false, true] {
        for p in [Pane::Devices, Pane::Io, Pane::Claude] {
            let mut h = page(p, right);
            if p == Pane::Io {
                h.app
                    .sim
                    .as_mut()
                    .unwrap()
                    .load("PROGRAM empty\nEND_PROGRAM\n", "test");
                h.wait(0.3);
            }
            let start = resize(&mut h, right, 600.0);
            let on = running(&h);
            snap(&mut h, right);
            let w = width(&h, right);
            assert!(w >= MIN_PANE, "{p:?} right={right}: {w}");
            assert!(
                w < start - 100.0,
                "{p:?} right={right}: little in it, but left at {start}: {w}"
            );
            let row = h.rect(if right { "tabs right" } else { "tabs left" });
            let chevron = h.rect(if right { "right" } else { "left" });
            if right {
                assert!(
                    row.left() >= h.size.x - w - 0.5 && chevron.left() >= h.size.x - w - 0.5,
                    "{p:?}: tabs cut"
                );
            } else {
                assert!(
                    row.right() <= w + 0.5 && chevron.right() <= w + 0.5,
                    "{p:?}: tabs cut"
                );
            }
            assert_eq!(running(&h), on, "{p:?}: Space over an empty pane ran or stopped");
            snap(&mut h, right);
            assert!(
                (width(&h, right) - start).abs() <= 1.5,
                "{p:?} right={right}: second Space restores"
            );
        }
    }
}

#[test]
fn a_collapsed_pane_is_not_snapped_and_comes_back_at_its_old_width() {
    let mut h = page(Pane::Files, false);
    fill(&mut h, Pane::Files, MID);
    let took = resize(&mut h, false, 450.0);
    h.app.chrome.left = false;
    h.wait(0.5);
    assert!(!h.app.chrome.left, "setup: collapsed");
    let kept = h.app.chrome.sizes.left;
    for at in [Pos2::new(20.0, 500.0), Pos2::new(40.0, 500.0)] {
        hover(&mut h, at);
        tap(&mut h);
        assert!(!h.app.chrome.left, "Space opened a collapsed pane");
        assert_eq!(
            h.app.chrome.sizes.left, kept,
            "Space changed a collapsed pane's saved width"
        );
    }
    h.app.chrome.left = true;
    h.wait(0.5);
    assert!(
        (width(&h, false) - took).abs() <= 1.5,
        "opened at {}",
        width(&h, false)
    );
}

#[test]
fn no_right_pane_means_the_right_edge_is_the_diagram_and_space_runs_as_before() {
    let mut h = page(Pane::Files, false);
    assert!(h.app.chrome.rights.is_empty(), "setup: no tab on the right");
    let w = width(&h, false);
    let on = running(&h);
    let at = Pos2::new(h.size.x - 40.0, 400.0);
    hover(&mut h, at);
    tap(&mut h);
    assert_eq!(
        running(&h),
        !on,
        "nothing is there but the diagram: Space runs or stops"
    );
    assert!((width(&h, false) - w).abs() < 0.5);
    assert!(h.app.chrome.rights.is_empty());
}

#[test]
fn other_tabs_leave_a_snapped_pane_its_width() {
    let mut h = page(Pane::Files, false);
    h.app.chrome.dock(Pane::Io, true);
    h.wait(0.3);
    fill(&mut h, Pane::Files, MID);
    snap(&mut h, false);
    snap(&mut h, true);
    let (l, r) = (width(&h, false), width(&h, true));
    for key in [
        "pane files",
        "pane devices",
        "pane code",
        "tab claude",
        "tab io",
        "pane files",
    ] {
        h.press(key);
        h.wait(0.3);
        let (gl, gr) = (width(&h, false) - l, width(&h, true) - r);
        assert!(
            (-0.5..=8.0).contains(&gl),
            "after {key} the left pane moved {gl} pt"
        );
        assert!(
            (-0.5..=8.0).contains(&gr),
            "after {key} the right pane moved {gr} pt"
        );
    }
}

// ---- kept and restored ---------------------------------------------------

#[test]
fn a_snapped_width_is_kept_in_the_layout_and_comes_back_like_a_dragged_one() {
    for right in [false, true] {
        let mut h = page(Pane::Files, right);
        fill(&mut h, Pane::Files, MID);
        snap(&mut h, right);
        let w = width(&h, right);
        let kept = h.app.chrome.layout();
        let k = if right { kept.sizes.right } else { kept.sizes.left };
        assert_eq!(
            k.map(f32::round),
            Some(w.round()),
            "right={right}: the layout keeps the snapped width"
        );
        // Through a layout's file form and back.
        let json = kept.to_json("snapped");
        let text = serde_json::to_string(&serde_json::json!({
            "format": crate::pane_layout::FORMAT, "layouts": [json]
        }))
        .unwrap();
        let parsed = crate::pane_layout::parse(&text).expect("the layout file reads back");
        let mut other = Harness::new(App::sim());
        other.app.chrome.apply(&parsed[0].1);
        other.wait(0.5);
        assert!(
            (width(&other, right) - w).abs() <= 1.5,
            "right={right}: restored at {}, not {w}",
            width(&other, right)
        );
    }
}

#[test]
fn a_layout_from_before_the_snap_still_loads_without_a_width() {
    let h = page(Pane::Files, false);
    let mut json = h.app.chrome.layout().to_json("old");
    for k in ["left_width", "right_width", "bottom_height"] {
        json.as_object_mut().unwrap().remove(k);
    }
    let text = serde_json::to_string(&serde_json::json!({
        "format": crate::pane_layout::FORMAT, "layouts": [json]
    }))
    .unwrap();
    let parsed = crate::pane_layout::parse(&text).expect("an old layout loads");
    assert_eq!(parsed[0].1.sizes, Sizes::default());
    assert!(Chrome::restored("dock=2 left=1 right=0 lefts=claude,code pane=code").left);
}

// ---- the table and Help > Show hotkeys -----------------------------------

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_hotkey_table_says_both_jobs_of_space() {
    let md = crate::hotkeys::markdown();
    let row = md
        .lines()
        .find(|l| l.starts_with("| Space |"))
        .expect("a row for Space");
    let low = row.to_lowercase();
    for kept in ["run or stop", "stop the machine?", "drag pans the diagram"] {
        assert!(low.contains(kept), "the old job is still told ({kept}): {row}");
    }
    assert!(
        low.contains("pane") && low.contains("width"),
        "the row says Space over a pane sets its width: {row}"
    );
    assert_eq!(
        md.lines().filter(|l| l.starts_with("| Space |")).count(),
        1,
        "one row, not two"
    );
}

#[test]
fn show_hotkeys_names_space_on_each_open_side_pane() {
    let mut h = page(Pane::Files, false);
    h.app.chrome.dock(Pane::Io, true);
    h.wait(0.3);
    h.app.chrome.hotkeys = true;
    h.wait(0.3);
    let badges = crate::glyphs::badges(&h.ctx);
    let space = |lo: f32, hi: f32| {
        badges
            .iter()
            .any(|(_, t, r)| t.to_lowercase().contains("space") && r.center().x >= lo && r.center().x <= hi)
    };
    let d = h.app.chrome.diagram;
    assert!(
        space(0.0, d.left() + 1.0),
        "no Space badge on the left pane: {badges:?}"
    );
    assert!(
        space(d.right() - 1.0, h.size.x),
        "no Space badge on the right pane: {badges:?}"
    );
}

// ---- rows that are not text ----------------------------------------------

/// Every control the pane drew that lies in it sits inside it.
fn nothing_cut(h: &Harness, right: bool, what: &str) {
    let w = width(h, right);
    let (lo, hi) = if right { (h.size.x - w, h.size.x) } else { (0.0, w) };
    for (k, r) in &h.app.chrome.hits {
        let c = r.center().x;
        // The pane's own controls: the diagram's toolbar is not its.
        let ours = [
            "io ",
            "agent",
            "device",
            "file",
            "project",
            "tabs ",
            "tab ",
            "pane ",
            "st editor",
        ];
        if !ours.iter().any(|p| k.starts_with(p))
            || c < lo
            || c > hi
            || r.height() > h.size.y * 0.5
            || r.width() > h.size.x * 0.9
        {
            continue;
        }
        assert!(
            r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
            "{what}: {k} {r:?} is cut by the pane's edge ({lo}..{hi}, {w} pt wide)"
        );
    }
}

#[test]
fn a_pane_whose_widest_thing_is_a_control_is_not_cut_after_a_snap() {
    for right in [false, true] {
        let mut h = page(Pane::Io, right);
        h.app.sim.as_mut().unwrap().load(IO_NUMBERS, "test");
        h.wait(0.4);
        h.press("tab io");
        h.wait(0.4);
        // One card open, a click apart from the last (two are a double
        // click, which goes to the code).
        h.wait(1.0);
        let at = h.rect("io card n").center();
        h.click(at);
        h.wait(0.3);
        let shown = if right {
            h.app.chrome.side
        } else {
            h.app.chrome.pane
        };
        assert_eq!(shown, Pane::Io, "setup: the card opened in place");
        for start in [1000.0, 200.0] {
            resize(&mut h, right, start);
            snap(&mut h, right);
            nothing_cut(&h, right, &format!("I/O cards open, from {start}"));
            h.press("io grid");
            h.wait(0.3);
            resize(&mut h, right, start);
            snap(&mut h, right);
            nothing_cut(&h, right, &format!("I/O grid, from {start}"));
            h.press("io grid");
            h.wait(0.3);
        }
    }
}

const IO_NUMBERS: &str = "PROGRAM c\nVAR_INPUT\n  a : BOOL;\n  n : INT;\n  r : REAL;\nEND_VAR\nVAR_OUTPUT\n  o : BOOL;\nEND_VAR\no := a;\nEND_PROGRAM\n";

/// The row of an INT or REAL input has a control beside its name. With
/// only a BOOL on the tab the snap goes to 254 pt, whatever the start;
/// with a number input beside it the snap followed the start (900 -> 883,
/// 300 -> 283): the control's width was taken from the pane it sat in.
#[test]
fn a_number_input_on_the_io_tab_does_not_make_the_snap_follow_where_the_pane_was() {
    for right in [false, true] {
        for (what, var) in [("INT", "n : INT"), ("REAL", "r : REAL")] {
            let src = format!("PROGRAM c\nVAR_INPUT\n  a : BOOL;\n  {var};\nEND_VAR\nEND_PROGRAM\n");
            let mut at = Vec::new();
            for start in [300.0, 700.0, 900.0] {
                let mut h = page(Pane::Io, right);
                h.app.sim.as_mut().unwrap().load(&src, "test");
                h.wait(0.4);
                let took = resize(&mut h, right, start);
                snap(&mut h, right);
                at.push((took, width(&h, right)));
            }
            let (lo, hi) = at
                .iter()
                .fold((f32::MAX, f32::MIN), |(a, b), (_, w)| (a.min(*w), b.max(*w)));
            assert!(
                hi - lo <= 2.0,
                "{what} right={right}: the snapped width follows where the pane started: {at:?}"
            );
            assert!(
                hi < 600.0,
                "{what} right={right}: two short rows, snapped to {hi}"
            );
        }
    }
}

// ---- settling, and a form's stretching controls --------------------------

#[test]
fn one_space_settles_within_a_few_frames_and_the_toggle_still_puts_back_the_old_width() {
    for right in [false, true] {
        let mut h = page(Pane::Files, right);
        fill(&mut h, Pane::Files, MID);
        let before = resize(&mut h, right, 800.0);
        let at = over(&h, right);
        hover(&mut h, at);
        h.frame(vec![space(true, false, Modifiers::NONE)]);
        let mut seen = vec![width(&h, right)];
        h.frame(vec![space(false, false, Modifiers::NONE)]);
        for _ in 0..12 {
            seen.push(width(&h, right));
            h.frame(vec![]);
        }
        let changes = seen.windows(2).filter(|w| (w[1] - w[0]).abs() > 1.0).count();
        assert!(
            changes <= 5,
            "right={right}: the width changed on {changes} frames: {seen:?}"
        );
        let settled = width(&h, right);
        assert!(
            (settled - before).abs() > 4.0,
            "setup: it snapped {before} -> {settled}"
        );
        for k in 0..400 {
            h.frame(vec![]);
            assert!(
                (width(&h, right) - settled).abs() <= 1.0,
                "right={right}: frame {k} after settling: {settled} -> {}",
                width(&h, right)
            );
        }
        snap(&mut h, right);
        assert!(
            (width(&h, right) - before).abs() <= 1.5,
            "right={right}: the second Space puts back {before}, got {}",
            width(&h, right)
        );
    }
}

#[test]
fn a_second_space_while_the_first_is_settling_leaves_a_width_somebody_chose() {
    for gap in [1, 2, 3, 5] {
        let mut h = page(Pane::Files, false);
        fill(&mut h, Pane::Files, MID);
        let before = resize(&mut h, false, 800.0);
        // The snap this content gives, from a page that never saw a second Space.
        let mut fresh = page(Pane::Files, false);
        fill(&mut fresh, Pane::Files, MID);
        resize(&mut fresh, false, 800.0);
        snap(&mut fresh, false);
        let snapped = width(&fresh, false);
        let at = over(&h, false);
        hover(&mut h, at);
        h.frame(vec![space(true, false, Modifiers::NONE)]);
        h.frame(vec![space(false, false, Modifiers::NONE)]);
        for _ in 0..gap {
            h.frame(vec![]);
        }
        h.frame(vec![space(true, false, Modifiers::NONE)]);
        h.frame(vec![space(false, false, Modifiers::NONE)]);
        h.wait(1.0);
        let w = width(&h, false);
        assert!(
            (w - before).abs() <= 1.5 || (w - snapped).abs() <= 1.5,
            "gap {gap}: left at {w}, neither the width before ({before}) nor the snap ({snapped})"
        );
        for _ in 0..200 {
            h.frame(vec![]);
        }
        assert!(
            (width(&h, false) - w).abs() <= 1.0,
            "gap {gap}: it moves on after {w}"
        );
    }
}

/// The Devices tab's action row ("more available", "Remove unused") wraps:
/// on one line at about 529 pt, the second button on a second line below
/// that, and both are stable. A Space fits the pane to the row on one line
/// or wrapped, by how wide the pane was: a known limit, so the rule here
/// is at most two widths, each a whole and steady result. The device form
/// is a window over the pane, 538 pt wide whatever the pane's width, so
/// it is no row of the pane: the snap is the same with it open or shut.
#[test]
fn a_wrapping_row_of_buttons_snaps_to_one_of_two_widths_each_whole_stable_and_toggled() {
    for right in [false, true] {
        let mut results: Vec<(bool, f32, f32)> = Vec::new();
        for form in [false, true] {
            for start in [300.0, 400.0, 700.0, 900.0] {
                let mut h = page(Pane::Devices, right);
                fill(&mut h, Pane::Devices, "a");
                h.app.chrome.advanced = true;
                h.wait(0.3);
                if form {
                    assert!(h.has("devices blank"), "setup: no blank space to right-click");
                    let p = h.rect("devices blank").center();
                    h.right_click(p);
                    h.press("menu new device");
                    h.wait(0.4);
                    assert!(h.has("device form"), "setup: the form is open");
                }
                let took = resize(&mut h, right, start);
                snap(&mut h, right);
                let w = width(&h, right);
                let ctx = format!("right={right} form={form} start {took}: snapped {w}");
                // (a) nothing of the pane is cut or elided.
                if !form {
                    nothing_cut(&h, right, &ctx);
                }
                assert!(!h.elided("a_"), "{ctx}: a row is elided");
                // (b) steady for 400 frames.
                for k in 0..400 {
                    h.frame(vec![]);
                    assert!(
                        (width(&h, right) - w).abs() <= 1.0,
                        "{ctx}: frame {k}: now {}",
                        width(&h, right)
                    );
                }
                // (c) the second Space puts back the width it had.
                snap(&mut h, right);
                assert!(
                    (width(&h, right) - took).abs() <= 1.5,
                    "{ctx}: the second Space puts back {took}, got {}",
                    width(&h, right)
                );
                results.push((form, took, w));
            }
        }
        // (d) at most two widths, within 2 pt of each other.
        let mut kinds: Vec<f32> = Vec::new();
        for (_, _, w) in &results {
            if !kinds.iter().any(|k| (k - w).abs() <= 2.0) {
                kinds.push(*w);
            }
        }
        assert!(
            kinds.len() <= 2,
            "right={right}: more than two widths: {results:?}"
        );
        // The form's presence changes nothing: start by start, the same.
        let shut: Vec<_> = results.iter().filter(|r| !r.0).collect();
        let open: Vec<_> = results.iter().filter(|r| r.0).collect();
        for (a, b) in shut.iter().zip(open.iter()) {
            assert!(
                (a.2 - b.2).abs() <= 2.0,
                "right={right}: start {}: {} without the form, {} with it",
                a.1,
                a.2,
                b.2
            );
        }
    }
}
