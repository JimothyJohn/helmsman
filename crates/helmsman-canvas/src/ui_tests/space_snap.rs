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

use eframe::egui::{self, Event, Key, Modifiers, Pos2, Rect, Vec2};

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

/// For each piece of text containing `needle` that the last frame drew in
/// the left pane (`right` false) or the right one, whether it was cut
/// with an ellipsis. Another pane may list the same name at its own width:
/// since 2026-12-05 the Devices tab lists a port with no io.map line under
/// Simulated (Nick: "All of the simulated variables should be under their
/// own Simulated device"), so "shown whole" is read in one pane.
fn elided_in_pane(h: &Harness, needle: &str, right: bool) -> Vec<bool> {
    fn walk(s: &egui::Shape, needle: &str, xs: (f32, f32), out: &mut Vec<bool>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, needle, xs, out)),
            egui::Shape::Text(t) if t.galley.job.text.contains(needle) => {
                let x = t.visual_bounding_rect().center().x;
                if (xs.0..=xs.1).contains(&x) {
                    out.push(t.galley.elided);
                }
            }
            _ => {}
        }
    }
    let w = width(h, right);
    let xs = if right { (h.size.x - w, h.size.x) } else { (0.0, w) };
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, needle, xs, &mut out);
    }
    out
}

/// The pane on `right`'s side drew `needle`, and nowhere in it cut short.
fn whole_in_pane(h: &Harness, needle: &str, right: bool) -> bool {
    let seen = elided_in_pane(h, needle, right);
    !seen.is_empty() && seen.iter().all(|elided| !elided)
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
    // How many times the other pane listed the name too (the I/O tab's
    // port under Simulated in the Devices tab beside it).
    let mut elsewhere = 0;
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
            // A point row in the Devices tab carries its rename pencil
            // after the name (#684, `rename point <name>`): what the row
            // needs is the name, the pane's slack, and that button with
            // the gap before it, measured as drawn.
            let pencil = (p == Pane::Devices)
                .then(|| h.app.chrome.rect(&format!("rename point {MID}")))
                .map_or(0.0, |r| {
                    let r = r.unwrap_or_else(|| panic!("setup: right={right}: the point row has its pencil"));
                    r.width() + h.ctx.global_style().spacing.item_spacing.x
                });
            let ctx =
                format!("{p:?} right={right}: pane {was} -> {w}, the name is {nat}, its pencil {pencil}");
            assert!(
                w >= nat + PAD + pencil,
                "wider than it was, to hold the name: {ctx}"
            );
            assert!(
                w <= nat + SLACK + pencil,
                "no wider than the name and its padding: {ctx}"
            );
            assert!(
                whole_in_pane(&h, MID, right),
                "the name is shown whole in the snapped pane: {ctx}: {:?}",
                elided_in_pane(&h, MID, right)
            );
            // The port has no io.map line: with the Devices tab in the
            // other pane, it is listed there too, at that pane's width.
            if p == Pane::Io && right && h.app.chrome.devices_open() {
                assert!(
                    !elided_in_pane(&h, MID, !right).is_empty(),
                    "the other pane's Devices tab lists the port under Simulated: {ctx}"
                );
                elsewhere += 1;
            }
            assert_eq!(running(&h), on, "Space over a pane never runs or stops: {ctx}");
            diagram_ok(&h, &ctx);
        }
    }
    assert_eq!(
        elsewhere, 1,
        "the I/O tab docked right had the Devices tab beside it, listing the name"
    );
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

// ---- review round 1: pointer, frame order, rows with buttons, windows ----

fn key_event(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// An I/O tab with one short row: it snaps far narrower than 600 pt.
fn tiny_io(right: bool) -> Harness {
    let mut h = page(Pane::Io, right);
    h.app.sim.as_mut().unwrap().load(
        "PROGRAM tiny\nVAR_INPUT\n  a : BOOL;\nEND_VAR\nEND_PROGRAM\n",
        "test",
    );
    h.wait(0.3);
    h
}

/// A point inside a 600 pt pane, 30 pt from its inner edge, level with `over`.
fn near_the_edge(h: &Harness, right: bool) -> Pos2 {
    let x = if right { h.size.x - 570.0 } else { 570.0 };
    Pos2::new(x, h.size.y * 0.4)
}

/// Finding 1. A snap that narrows the pane leaves the pointer over the
/// diagram. The next Space is the user's "put it back": no run or stop,
/// while the pointer has not moved since the snap.
#[test]
fn the_space_after_a_narrowing_snap_puts_back_while_the_pointer_has_not_moved() {
    for right in [false, true] {
        let mut h = tiny_io(right);
        let before = resize(&mut h, right, 600.0);
        let at = near_the_edge(&h, right);
        hover(&mut h, at);
        let on = running(&h);
        tap(&mut h);
        let snapped = width(&h, right);
        assert!(
            snapped < 540.0 && (snapped - before).abs() > 4.0,
            "setup: right={right}: snapped {before} -> {snapped}"
        );
        let over_pane = if right {
            at.x >= h.app.chrome.diagram.right()
        } else {
            at.x <= h.app.chrome.diagram.left()
        };
        assert!(
            !over_pane,
            "setup: right={right}: the pointer is over the diagram now"
        );
        // The pointer stays where it was between all three presses.
        tap(&mut h);
        assert_eq!(
            running(&h),
            on,
            "right={right}: the second Space (pointer unmoved) ran or stopped the program"
        );
        assert!(
            (width(&h, right) - before).abs() <= 1.5,
            "right={right}: the second Space puts back {before}, got {} (snapped {snapped})",
            width(&h, right)
        );
        tap(&mut h);
        assert_eq!(
            running(&h),
            on,
            "right={right}: the third Space ran or stopped the program"
        );
        assert!(
            (width(&h, right) - snapped).abs() <= 1.5,
            "right={right}: the third Space snaps again to {snapped}, got {}",
            width(&h, right)
        );
    }
}

/// The other half of finding 1 (Nick's decision): once the pointer has
/// moved after the snap, Space over the diagram is the diagram's again.
#[test]
fn once_the_pointer_has_moved_after_a_snap_space_over_the_diagram_runs_or_stops() {
    for right in [false, true] {
        let mut h = tiny_io(right);
        resize(&mut h, right, 600.0);
        let at = near_the_edge(&h, right);
        hover(&mut h, at);
        let on = running(&h);
        tap(&mut h);
        let snapped = width(&h, right);
        assert!(snapped < 540.0, "setup: right={right}: snapped to {snapped}");
        // A small move, still over the diagram, then a move to its middle.
        for to in [
            at + Vec2::new(if right { -6.0 } else { 6.0 }, 0.0),
            h.app.chrome.diagram.center(),
        ] {
            hover(&mut h, to);
            tap(&mut h);
            assert_eq!(
                running(&h),
                !on,
                "right={right}: Space over the diagram after the pointer moved to {to:?} did not run or stop"
            );
            assert!(
                (width(&h, right) - snapped).abs() <= 1.5,
                "right={right}: and moved the pane: {snapped} -> {}",
                width(&h, right)
            );
            // Back to where it was for the next round.
            h.app.sim.as_mut().unwrap().session.set_running(on);
            h.wait(0.2);
        }
    }
}

/// Finding 2. Space released over the pane and the next Space pressed over
/// the diagram in the same frame: the first is a tap over the pane, the
/// second runs only when it is released.
#[test]
fn a_space_released_over_the_pane_and_another_pressed_over_the_diagram_in_one_frame() {
    let mut h = page(Pane::Files, false);
    fill(&mut h, Pane::Files, MID);
    let was = width(&h, false);
    let on = running(&h);
    let pane = over(&h, false);
    let away = h.app.chrome.diagram.center();
    hover(&mut h, pane);
    h.frame(vec![space(true, false, Modifiers::NONE)]);
    h.frame(vec![
        Event::PointerMoved(away),
        space(false, false, Modifiers::NONE),
        space(true, false, Modifiers::NONE),
    ]);
    h.wait(0.4);
    assert!(
        (width(&h, false) - was).abs() > 4.0,
        "the first tap, released over the pane, snaps it"
    );
    assert_eq!(running(&h), on, "the second Space has not been released yet");
    let snapped = width(&h, false);
    h.frame(vec![space(false, false, Modifiers::NONE)]);
    h.wait(0.4);
    assert_eq!(
        running(&h),
        !on,
        "the second Space, pressed and released over the diagram, runs or stops"
    );
    assert!(
        (width(&h, false) - snapped).abs() <= 1.5,
        "and does not move the pane again"
    );
}

/// Finding 5. The bounds of a row that ends in buttons: its text in full
/// beside its buttons, in a pane no wider than that needs.
fn row_with_buttons(
    start: f32,
    right: bool,
    set_up: &dyn Fn(&mut Harness),
    name_key: &str,
    button_keys: [&str; 2],
    shown: &str,
    also_in_other_pane: bool,
) -> (f32, f32) {
    let mut h = page(Pane::Io, right);
    set_up(&mut h);
    // What the row needs: its text where it starts, then its buttons and
    // whatever the row keeps free to the pane's edge beyond them (measured
    // in a wide pane, 1000 pt: the window holds that beside the other pane).
    let wide = resize(&mut h, right, 1000.0);
    let (left0, edge) = if right {
        (h.size.x - wide, h.size.x)
    } else {
        (0.0, wide)
    };
    let name = h.rect(name_key);
    let (b0, b1) = (h.rect(button_keys[0]), h.rect(button_keys[1]));
    let need = name.right() - left0 + (edge - b0.left().min(b1.left()));
    let took = resize(&mut h, right, start);
    snap(&mut h, right);
    let w = width(&h, right);
    let ctx = format!("right={right} from {took}: pane {w}, the row needs {need}");
    assert!(
        whole_in_pane(&h, shown, right),
        "the text is shown whole in the snapped pane: {ctx}: {:?}",
        elided_in_pane(&h, shown, right)
    );
    if also_in_other_pane {
        assert!(
            !elided_in_pane(&h, shown, !right).is_empty(),
            "the other pane lists the same name too: {ctx}"
        );
    }
    let (lo, hi) = if right { (h.size.x - w, h.size.x) } else { (0.0, w) };
    let name = h.rect(name_key);
    let (b0, b1) = (h.rect(button_keys[0]), h.rect(button_keys[1]));
    for r in [b0, b1] {
        assert!(
            r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
            "a button is cut by the pane's edge ({lo}..{hi}): {r:?}: {ctx}"
        );
    }
    assert!(
        name.right() <= b0.left().min(b1.left()) + 0.5,
        "the text runs under its buttons: {name:?} {b0:?} {b1:?}: {ctx}"
    );
    assert!(w >= need, "narrower than the row needs: {ctx}");
    assert!(w <= need + 100.0, "wider than the row needs: {ctx}");
    (took, w)
}

const LONG_NAME: &str = "conveyor_infeed_photo_eye_station_number_7";

#[test]
fn a_device_row_with_its_edit_and_delete_buttons_shows_its_whole_name_after_a_snap() {
    for right in [false, true] {
        let mut at = Vec::new();
        for start in [200.0, 900.0] {
            let set_up = |h: &mut Harness| {
                h.app.chrome.show(Pane::Devices);
                if right {
                    h.app.chrome.dock(Pane::Devices, true);
                    h.app.chrome.show(Pane::Devices);
                }
                let sim = h.app.sim.as_mut().unwrap();
                sim.proj.create("wide", None);
                sim.proj.add_file(
                    "io.map",
                    format!(
                        "device {LONG_NAME} modbus-tcp 10.0.0.5:502 unit=1\nin a bool {LONG_NAME} di:0\n"
                    ),
                );
                h.wait(0.4);
            };
            at.push(row_with_buttons(
                start,
                right,
                &set_up,
                &format!("device {LONG_NAME}"),
                [
                    &format!("edit device {LONG_NAME}"),
                    &format!("delete device {LONG_NAME}"),
                ],
                LONG_NAME,
                false,
            ));
        }
        assert!(
            (at[0].1 - at[1].1).abs() <= 2.0,
            "right={right}: the snap follows where the pane started: {at:?}"
        );
    }
}

#[test]
fn an_io_card_header_with_its_buttons_shows_its_whole_name_after_a_snap() {
    for right in [false, true] {
        let mut at = Vec::new();
        for start in [200.0, 900.0] {
            let set_up = |h: &mut Harness| {
                if right {
                    h.app.chrome.dock(Pane::Io, true);
                    h.app.chrome.show(Pane::Io);
                }
                let src = format!("PROGRAM wide\nVAR_INPUT\n  {LONG_NAME} : BOOL;\nEND_VAR\nEND_PROGRAM\n");
                h.app.sim.as_mut().unwrap().load(&src, "test");
                h.wait(1.0);
                resize(h, right, 1000.0);
                let card = h.rect(&format!("io card {LONG_NAME}")).center();
                h.click(card);
                h.wait(0.4);
            };
            at.push(row_with_buttons(
                start,
                right,
                &set_up,
                &format!("input {LONG_NAME}"),
                [
                    &format!("io code {LONG_NAME}"),
                    &format!("io diagram {LONG_NAME}"),
                ],
                LONG_NAME,
                // Docked right, the Devices tab beside it lists the port,
                // which has no io.map line, under Simulated.
                right,
            ));
        }
        assert!(
            (at[0].1 - at[1].1).abs() <= 2.0,
            "right={right}: the snap follows where the pane started: {at:?}"
        );
    }
}

#[test]
fn the_describe_tabs_send_row_is_whole_after_a_snap_from_any_start() {
    for right in [false, true] {
        let mut at = Vec::new();
        for start in [200.0, 900.0] {
            let mut h = page(Pane::Claude, right);
            fill(&mut h, Pane::Claude, MID);
            let took = resize(&mut h, right, start);
            snap(&mut h, right);
            let w = width(&h, right);
            let (lo, hi) = if right { (h.size.x - w, h.size.x) } else { (0.0, w) };
            for key in ["agent instruction", "agent versions", "agent send"] {
                let r = h.rect(key);
                assert!(
                    r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
                    "right={right} from {took}: {key} {r:?} is cut by the pane's edge ({lo}..{hi})"
                );
            }
            // The clock is no longer the row's leftmost (Nick, 2026-12-12:
            // it follows the arrows), so every button in the Send row is
            // probed, whichever of them shows.
            let send = h.rect("agent send");
            let row: Vec<(String, egui::Rect)> = h
                .app
                .chrome
                .hits
                .iter()
                .filter(|(k, r)| {
                    k.starts_with("agent ")
                        && *k != "agent instruction"
                        && r.center().y > send.top()
                        && r.center().y < send.bottom()
                })
                .cloned()
                .collect();
            assert!(row.len() >= 2, "right={right} from {took}: the Send row: {row:?}");
            for (key, r) in &row {
                assert!(
                    r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
                    "right={right} from {took}: {key} {r:?} is cut by the pane's edge ({lo}..{hi})"
                );
            }
            let (v, s) = (h.rect("agent versions"), h.rect("agent send"));
            assert!(
                v.right() <= s.left() + 0.5,
                "right={right} from {took}: the Send row's buttons overlap: {v:?} {s:?}"
            );
            at.push(w);
        }
        assert!(
            (at[0] - at[1]).abs() <= 2.0,
            "right={right}: the Describe snap follows where the pane started: {at:?}"
        );
    }
}

/// Finding 8. A floating window over the pane is in front of it: Space with
/// the pointer on the window does nothing to the pane behind it.
#[test]
fn space_over_a_window_lying_over_the_pane_does_nothing_to_the_pane() {
    let mut h = page(Pane::Devices, false);
    fill(&mut h, Pane::Devices, "a");
    let p = h.rect("devices blank").center();
    h.right_click(p);
    h.press("menu new device");
    h.wait(0.4);
    assert!(h.has("device form"), "setup: the form is open");
    let was = width(&h, false);
    let form = h.rect("device form");
    let pane_right = h.app.chrome.diagram.left();
    assert!(
        form.left() < pane_right - 40.0,
        "setup: the form {form:?} lies over the pane (to {pane_right})"
    );
    // A spot on the form that is also over the pane, off every field.
    let at = Pos2::new(
        f32::midpoint(form.left().max(0.0), form.right().min(pane_right)),
        form.top() + 8.0,
    );
    h.click(at);
    h.wait(0.3);
    if h.ctx.egui_wants_keyboard_input() {
        h.ctx.memory_mut(egui::Memory::stop_text_input);
        h.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }
    assert!(
        !h.ctx.egui_wants_keyboard_input(),
        "setup: no field holds the keyboard"
    );
    hover(&mut h, at);
    tap(&mut h);
    assert!(
        (width(&h, false) - was).abs() < 0.5,
        "Space with the pointer on the form snapped the pane behind it: {was} -> {}",
        width(&h, false)
    );
}

/// Finding 9. A Space held on the Editor and let go on the Monitor does not
/// snap the Editor's pane when the Editor comes back.
#[test]
fn a_space_pressed_over_the_pane_and_let_go_on_the_monitor_snaps_nothing_later() {
    let mut h = page(Pane::Files, false);
    fill(&mut h, Pane::Files, MID);
    let was = width(&h, false);
    let at = over(&h, false);
    hover(&mut h, at);
    h.frame(vec![space(true, false, Modifiers::NONE)]);
    h.frame(vec![key_event(Key::M, true), key_event(Key::M, false)]);
    assert_eq!(h.app.screen, super::Screen::Monitor, "setup: on the Monitor");
    h.frame(vec![space(false, false, Modifiers::NONE)]);
    h.wait(0.4);
    h.frame(vec![key_event(Key::E, true), key_event(Key::E, false)]);
    assert_eq!(h.app.screen, super::Screen::Editor, "setup: back on the Editor");
    h.wait(0.6);
    assert!(
        (width(&h, false) - was).abs() < 0.5,
        "the Space let go on the Monitor snapped the Editor's pane: {was} -> {}",
        width(&h, false)
    );
}

/// Every text a frame painted, with where.
fn texts(s: &egui::Shape, out: &mut Vec<(String, Rect)>) {
    match s {
        egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
        egui::Shape::Text(t) => out.push((t.galley.job.text.clone(), t.visual_bounding_rect())),
        _ => {}
    }
}

/// Finding 10. Show hotkeys: the right-pane toggle's chip is its own key,
/// and the Space chip is a chip of its own.
#[test]
fn show_hotkeys_gives_the_right_pane_toggle_its_own_key_and_space_its_own_chip() {
    let mut h = page(Pane::Io, false);
    h.app.chrome.dock(Pane::Files, true);
    h.wait(0.3);
    h.app.sim.as_mut().unwrap().load(
        "PROGRAM tiny\nVAR_INPUT\n  a : BOOL;\nEND_VAR\nEND_PROGRAM\n",
        "test",
    );
    h.app.chrome.hotkeys = true;
    h.wait(0.4);
    let own = crate::hotkeys::short(&h.ctx, crate::hotkeys::Action::Panel);
    assert!(
        own.contains('3'),
        "the right-pane toggle's own key ends in 3: {own:?}"
    );
    let badges = crate::glyphs::badges(&h.ctx);
    let panel: Vec<_> = badges
        .iter()
        .filter(|(a, _, _)| *a == crate::hotkeys::Action::Panel)
        .collect();
    assert!(!panel.is_empty(), "the right-pane toggle has a chip: {badges:?}");
    for (_, t, _) in &panel {
        assert_eq!(
            *t, own,
            "a chip filed under the right-pane toggle reads {t:?}, not {own:?}"
        );
    }
    let chevron = h.rect("right");
    let pane_left = h.size.x - width(&h, true);
    for (_, _, r) in &panel {
        assert!(
            r.left() >= pane_left - 0.5 && r.right() <= h.size.x + 0.5,
            "the right-pane toggle's chip {r:?} is cut by the pane's edge ({pane_left}..{}) or the window",
            h.size.x
        );
    }
    assert!(
        panel.iter().any(|(_, _, r)| r.expand(1.0).intersects(chevron)),
        "the right-pane toggle's chip does not touch its control {chevron:?}: {panel:?}"
    );
    for (a, t, r) in &badges {
        if *a == crate::hotkeys::Action::Panel {
            continue;
        }
        for (_, _, pr) in &panel {
            assert!(
                !r.intersects(*pr),
                "the right-pane toggle's chip {pr:?} covers the {t:?} chip at {r:?}"
            );
        }
    }
    let spaces: Vec<_> = badges
        .iter()
        .filter(|(_, t, _)| t.to_lowercase().contains("space"))
        .collect();
    assert!(spaces.len() >= 2, "a Space chip for each open pane: {badges:?}");
    // The Space chip covers no text of the pane or the diagram.
    let mut all = Vec::new();
    for c in &h.shapes {
        texts(&c.shape, &mut all);
    }
    for (_, chip, r) in &spaces {
        for (t, tr) in &all {
            let is_chip = badges.iter().any(|(_, bt, _)| bt == t);
            assert!(
                is_chip || t.trim().is_empty() || !r.intersects(*tr),
                "the {chip:?} chip at {r:?} covers {t:?} at {tr:?}"
            );
        }
    }
}

// ---- review round 2: grid view, two panes, pointer slack ----------------

/// Left I/O tab in grid view with a long-named input and a short one.
fn grid_io() -> Harness {
    let mut h = page(Pane::Io, false);
    h.app.chrome.io_grid = true;
    let src = format!("PROGRAM wide\nVAR_INPUT\n  {LONG_NAME} : BOOL;\n  b : BOOL;\nEND_VAR\nEND_PROGRAM\n");
    h.app.sim.as_mut().unwrap().load(&src, "test");
    h.wait(0.6);
    h
}

/// Round 2 A. In grid view a wider pane adds columns; a Space from 300 or
/// from 500 used to run 300 -> 661 -> 1043 -> 1360, a frame at a time.
#[test]
fn a_snap_in_the_io_grid_with_a_long_name_settles_in_one_space_and_leaves_the_diagram_room() {
    for start in [300.0, 500.0] {
        let mut h = grid_io();
        let took = resize(&mut h, false, start);
        snap(&mut h, false);
        let settled = width(&h, false);
        let max = h.size.x - DIAGRAM_MIN;
        assert!(
            settled < max - 300.0,
            "from {took}: the grid snap ran to {settled} of a possible {max}: the diagram has {} pt",
            h.app.chrome.diagram.width()
        );
        // A tile's cut name asks for no room: the grid needs about what the
        // list rows around it need, not the name's full length (538 pt).
        assert!(
            settled < 400.0,
            "from {took}: the grid snap ran to {settled} for a tile's cut name"
        );
        assert!(
            h.app.chrome.diagram.width() >= 300.0,
            "from {took}: the grid snap leaves the diagram {} pt",
            h.app.chrome.diagram.width()
        );
        // The same width on every frame after: it has settled.
        for i in 0..30 {
            h.wait(0.1);
            assert!(
                (width(&h, false) - settled).abs() <= 1.5,
                "from {took}: frame {i} after the snap moved the pane {settled} -> {}",
                width(&h, false)
            );
        }
        // A new snap from the settled width does not grow it. (A second
        // Space with nothing changed is the put-back, FEATURES.md line 451;
        // dragging the edge makes the next Space snap again, line 457.)
        edge_drag(&mut h, false, 40.0);
        assert!(
            width(&h, false) > settled + 20.0,
            "setup: the drag moved the pane {settled} -> {}",
            width(&h, false)
        );
        snap(&mut h, false);
        let again = width(&h, false);
        assert!(
            (again - settled).abs() <= 2.0,
            "from {took}: a new snap after a drag from {settled} left the pane at {again}"
        );
        for i in 0..30 {
            h.wait(0.1);
            assert!(
                (width(&h, false) - again).abs() <= 1.5,
                "from {took}: after the new snap, frame {i}: {again} -> {}",
                width(&h, false)
            );
        }
    }
}

/// The long-named device in `Devices` and a long-named file in `Files`.
fn two_panes(devices_right: bool, devices_at: f32, files_at: f32) -> Harness {
    let mut h = page(Pane::Devices, devices_right);
    {
        let sim = h.app.sim.as_mut().unwrap();
        sim.proj.create("wide", None);
        sim.proj.add_file(
            "io.map",
            format!("device {LONG_NAME} modbus-tcp 10.0.0.5:502 unit=1\nin a bool {LONG_NAME} di:0\n"),
        );
        sim.proj
            .files
            .insert(format!("{MID}.st"), "PROGRAM x\nEND_PROGRAM\n".into());
        sim.proj.save();
    }
    h.wait(0.4);
    h.app.chrome.dock(Pane::Files, !devices_right);
    h.app.chrome.show(Pane::Files);
    h.wait(0.4);
    resize(&mut h, devices_right, devices_at);
    resize(&mut h, !devices_right, files_at);
    h
}

/// Round 2 B. One pane's snap counts that pane's rows only: a device name
/// cut in the other pane made the right pane snap to 1160 (259 otherwise).
#[test]
fn a_snap_counts_its_own_panes_rows_whatever_the_other_pane_holds() {
    // Files on the right, Devices on the left; then the other way round.
    for files_right in [true, false] {
        let mut snapped = Vec::new();
        for devices_at in [200.0, 700.0] {
            let mut h = two_panes(!files_right, devices_at, 300.0);
            snap(&mut h, files_right);
            snapped.push((devices_at, width(&h, files_right)));
            diagram_ok(&h, "two panes");
        }
        assert!(
            (snapped[0].1 - snapped[1].1).abs() <= 2.0,
            "files_right={files_right}: the Files pane snaps to {} with the Devices pane at {}, to {} at {}",
            snapped[0].1,
            snapped[0].0,
            snapped[1].1,
            snapped[1].0
        );
    }
}

/// Round 2 C. A trackpad's jitter is not a move: 3 pt still puts back, 10 pt
/// hands Space to the diagram. (The slack is 4 pt.)
#[test]
fn a_pointer_nudge_of_three_points_after_a_narrowing_snap_still_puts_back_ten_does_not() {
    for right in [false, true] {
        for (nudge, puts_back) in [(3.0_f32, true), (10.0, false)] {
            let mut h = tiny_io(right);
            let before = resize(&mut h, right, 600.0);
            let at = near_the_edge(&h, right);
            hover(&mut h, at);
            let on = running(&h);
            tap(&mut h);
            let snapped = width(&h, right);
            assert!(snapped < 540.0, "setup: right={right}: snapped to {snapped}");
            hover(&mut h, at + Vec2::new(if right { -nudge } else { nudge }, 0.0));
            tap(&mut h);
            if puts_back {
                assert_eq!(
                    running(&h),
                    on,
                    "right={right}: a {nudge} pt nudge, then Space, ran or stopped the program"
                );
                assert!(
                    (width(&h, right) - before).abs() <= 1.5,
                    "right={right}: a {nudge} pt nudge, then Space, should put back {before}, got {} (snapped {snapped})",
                    width(&h, right)
                );
            } else {
                assert_eq!(
                    running(&h),
                    !on,
                    "right={right}: a {nudge} pt nudge, then Space over the diagram, did not run or stop"
                );
                assert!(
                    (width(&h, right) - snapped).abs() <= 1.5,
                    "right={right}: a {nudge} pt nudge, then Space, moved the pane {snapped} -> {}",
                    width(&h, right)
                );
            }
        }
    }
}

/// Round 4. The Files tab with an example open and running: its row, the
/// name, the dot and "running" beside the arrow, is whole after a Space,
/// whichever side and whatever width the pane started at.
#[test]
fn space_on_the_files_tab_leaves_the_running_projects_row_whole() {
    for right in [false, true] {
        for start in [300.0, 200.0, 700.0] {
            let mut h = page(Pane::Files, right);
            let took = resize(&mut h, right, start);
            snap(&mut h, right);
            let w = width(&h, right);
            let (lo, hi) = if right { (h.size.x - w, h.size.x) } else { (0.0, w) };
            let mut all = Vec::new();
            for c in &h.shapes {
                texts(&c.shape, &mut all);
            }
            let mut seen = false;
            for c in &h.shapes {
                fn rows(s: &egui::Shape, out: &mut Vec<(String, Rect)>) {
                    match s {
                        egui::Shape::Vec(v) => v.iter().for_each(|s| rows(s, out)),
                        egui::Shape::Text(t) if t.galley.job.text.contains("\u{25cf} running") => {
                            let shown: String = t.galley.rows.iter().map(|r| r.text()).collect();
                            out.push((shown, t.visual_bounding_rect()));
                        }
                        _ => {}
                    }
                }
                let mut v = Vec::new();
                rows(&c.shape, &mut v);
                for (shown, r) in v {
                    seen = true;
                    assert!(
                        shown.contains("running") && !shown.contains('\u{2026}'),
                        "right={right} from {took}: the running row reads {shown:?} at {w} pt"
                    );
                    assert!(
                        r.left() >= lo - 0.5 && r.right() <= hi + 0.5,
                        "right={right} from {took}: the running row {r:?} is cut by the pane ({lo}..{hi})"
                    );
                }
            }
            assert!(seen, "setup: right={right}: no running row on the Files tab");
        }
    }
}
