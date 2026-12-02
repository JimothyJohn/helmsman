//! Space over a side pane on a box page snaps the pane to its widest
//! content (Nick, 2026-12-01) and does nothing else: no "Stop the
//! machine?", nothing sent to the box. Anywhere else Space asks first, as
//! before (Nick, 2026-11-26). The simulation's half, with the widths and
//! the limits, is `ui_tests/space_snap.rs`; the page here is the bench
//! box's, its modules and its signed-in engineer.

use super::*;
use crate::editor::Pane;
use crate::pane_layout::Sizes;

/// The page's width, points (the harness's window).
const PAGE_W: f32 = 1400.0;
const DIAGRAM_MIN: f32 = 40.0;
/// How long the stop question is up before a key may answer it (seconds of
/// the page's clock; `skipper_running_tests::stop_press_tests::space_confirm_tests`).
const SEEN_S: f64 = 0.5;

fn page_up() -> (Bench, Jar, Harness) {
    let b = Bench::new();
    let jar = Jar::default();
    let v = drawn(&b, &jar);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    let _ = h.sent();
    (b, jar, h)
}

fn left_w(h: &Harness) -> f32 {
    h.app.chrome.sizes.left.expect("the left pane is open")
}

fn right_w(h: &Harness) -> f32 {
    h.app.chrome.sizes.right.expect("the right pane is open")
}

fn resize_left(h: &mut Harness, to: f32) {
    h.app.chrome.resize = Some(Sizes {
        left: Some(to),
        right: None,
        bottom: None,
    });
    h.wait(0.4);
    assert!(
        (left_w(h) - to).abs() < 1.5,
        "setup: resized to {to}: {}",
        left_w(h)
    );
}

fn hover(h: &mut Harness, at: Pos2) {
    h.frame(vec![Event::PointerMoved(at)]);
}

fn over_left() -> Pos2 {
    Pos2::new(40.0, 450.0)
}

fn over_right() -> Pos2 {
    Pos2::new(PAGE_W - 40.0, 450.0)
}

fn over_diagram(h: &Harness) -> Pos2 {
    h.app.chrome.diagram.center()
}

/// Everything the page sent that is not a read, bar its own desk
/// (`PUT /api/desk` is the page's state, no command).
fn writes_of(h: &mut Harness) -> Vec<(&'static str, String)> {
    h.sent()
        .into_iter()
        .filter(|q| q.method != "GET" && q.url != "/api/desk")
        .map(|q| (q.method, q.url))
        .collect()
}

fn state(b: &Bench) -> String {
    b.json("/api/modules/conveyor")["status"]["state"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn tab(h: &mut Harness, p: Pane) {
    if h.app.chrome.rect(&p.hit()).is_some() {
        h.press(&p.hit());
        h.wait(0.4);
    }
}

#[test]
fn space_over_the_left_pane_on_a_box_snaps_it_and_asks_and_sends_nothing() {
    let (b, _jar, mut h) = page_up();
    for p in Pane::ALL {
        if h.app.chrome.rect(&p.hit()).is_none() {
            continue;
        }
        tab(&mut h, p);
        resize_left(&mut h, 600.0);
        hover(&mut h, over_left());
        h.key(egui::Key::Space);
        h.wait(0.4);
        let w = left_w(&h);
        assert!(
            !h.drew("Stop the machine?"),
            "{p:?}: Space over a pane asked to stop the machine"
        );
        assert!(
            !h.drew("Start the machine?"),
            "{p:?}: Space over a pane asked to start the machine"
        );
        assert_eq!(writes_of(&mut h), [], "{p:?}: Space over a pane sent to the box");
        assert_eq!(state(&b), "running", "{p:?}: the program is still running");
        assert!(
            (w - 600.0).abs() > 4.0,
            "{p:?}: the pane was snapped, not left at 600: {w}"
        );
        assert!((120.0..=PAGE_W - DIAGRAM_MIN + 0.5).contains(&w), "{p:?}: {w}");
        assert!(
            h.app.chrome.diagram.width() >= DIAGRAM_MIN - 0.5,
            "{p:?}: the diagram"
        );
        // The second Space puts it back, and still asks nothing.
        h.key(egui::Key::Space);
        h.wait(0.4);
        assert!(
            (left_w(&h) - 600.0).abs() <= 1.5,
            "{p:?}: the second Space puts back 600, got {}",
            left_w(&h)
        );
        assert!(!h.drew("Stop the machine?"), "{p:?}");
        assert_eq!(writes_of(&mut h), [], "{p:?}");
        // And it holds still.
        let now = left_w(&h);
        for _ in 0..120 {
            h.frame(vec![]);
        }
        assert!((left_w(&h) - now).abs() <= 1.0, "{p:?}: the pane crept");
    }
}

#[test]
fn space_over_the_right_pane_on_a_box_snaps_it_and_asks_and_sends_nothing() {
    let (b, _jar, mut h) = page_up();
    h.app.chrome.dock(Pane::Io, true);
    h.wait(0.4);
    h.app.chrome.resize = Some(Sizes {
        left: None,
        right: Some(560.0),
        bottom: None,
    });
    h.wait(0.4);
    assert!((right_w(&h) - 560.0).abs() < 1.5, "setup: {}", right_w(&h));
    hover(&mut h, over_right());
    h.key(egui::Key::Space);
    h.wait(0.4);
    assert!(
        !h.drew("Stop the machine?"),
        "Space over the right pane asked to stop"
    );
    assert_eq!(writes_of(&mut h), [], "and sent nothing");
    assert_eq!(state(&b), "running");
    assert!(
        (right_w(&h) - 560.0).abs() > 4.0,
        "the right pane snapped: {}",
        right_w(&h)
    );
    assert!(h.app.chrome.diagram.width() >= DIAGRAM_MIN - 0.5);
}

#[test]
fn space_anywhere_else_on_a_box_still_asks_first_and_moves_no_pane() {
    let (b, _jar, mut h) = page_up();
    h.app.chrome.dock(Pane::Io, true);
    h.wait(0.4);
    let (l, r) = (left_w(&h), right_w(&h));
    let spots = [
        ("the diagram", over_diagram(&h)),
        ("the header", Pos2::new(700.0, 8.0)),
        ("the bottom panel", h.rect("trend window").center()),
    ];
    for (name, at) in spots {
        hover(&mut h, at);
        h.key(egui::Key::Space);
        h.wait(0.3);
        assert!(
            h.drew("Stop the machine?"),
            "Space over {name} asks first, as it did"
        );
        assert!(
            (left_w(&h) - l).abs() < 0.5 && (right_w(&h) - r).abs() < 0.5,
            "Space over {name} moved a pane"
        );
        h.key(egui::Key::Escape);
        h.wait(0.3);
        assert!(!h.drew("Stop the machine?"), "Esc cancels");
        assert_eq!(writes_of(&mut h), [], "{name}: nothing sent");
    }
    assert_eq!(state(&b), "running");
}

#[test]
fn the_question_up_over_a_pane_is_answered_by_space_and_snaps_nothing() {
    let (b, jar, mut h) = page_up();
    resize_left(&mut h, 520.0);
    let at = over_diagram(&h);
    hover(&mut h, at);
    h.key(egui::Key::Space);
    h.wait(0.3);
    assert!(h.drew("Stop the machine?"), "setup: the question is up");
    // A key answers it once it has been up half a second (`space_confirm_tests`
    // lets the page's clock run past it, with slack for frames that add up).
    h.wait(SEEN_S + 0.2);
    assert!(h.drew("Stop the machine?"), "setup: the question is still up");
    hover(&mut h, over_left());
    h.key(egui::Key::Space);
    h.wait(0.4);
    assert!(
        (left_w(&h) - 520.0).abs() < 0.5,
        "the Space that answers the question snapped the pane"
    );
    let reqs = h.sent();
    let w: Vec<_> = reqs
        .iter()
        .filter(|q| q.method != "GET" && q.url.starts_with("/api/modules"))
        .map(|q| (q.method, q.url.clone()))
        .collect();
    assert_eq!(
        w,
        [("POST", "/api/modules/conveyor/stop".to_string())],
        "Space confirms the question, as it did"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
}

#[test]
fn a_snapped_pane_on_a_box_asks_the_next_space_elsewhere_as_before() {
    let (_b, _jar, mut h) = page_up();
    resize_left(&mut h, 520.0);
    hover(&mut h, over_left());
    h.key(egui::Key::Space);
    h.wait(0.4);
    assert!((left_w(&h) - 520.0).abs() > 4.0, "setup: snapped");
    let at = over_diagram(&h);
    hover(&mut h, at);
    h.key(egui::Key::Space);
    h.wait(0.3);
    assert!(
        h.drew("Stop the machine?"),
        "the next Space, on the diagram, asks"
    );
}

/// Review finding 1. A snap that narrows the pane leaves the pointer where
/// it was, now over the diagram. The next Space is the user's "put it
/// back": it does not ask, run, stop or send, as long as the pointer has
/// not moved since the snap.
#[test]
fn the_space_after_a_narrowing_snap_puts_back_while_the_pointer_has_not_moved() {
    let (b, _jar, mut h) = page_up();
    let at = Pos2::new(570.0, 450.0);
    let mut tried = Vec::new();
    for p in Pane::ALL {
        if h.app.chrome.rect(&p.hit()).is_none() {
            continue;
        }
        tab(&mut h, p);
        resize_left(&mut h, 600.0);
        hover(&mut h, at);
        h.key(egui::Key::Space);
        h.wait(0.4);
        let snapped = left_w(&h);
        // Only a tab that snaps narrower than the pointer's place leaves
        // the pointer over the diagram.
        if snapped > at.x - 20.0 || (snapped - 600.0).abs() < 4.0 {
            continue;
        }
        tried.push(p);
        assert!(
            h.app.chrome.diagram.left() < at.x,
            "{p:?}: setup: the pointer is over the diagram now"
        );
        // The pointer does not move between presses.
        h.key(egui::Key::Space);
        h.wait(0.4);
        assert!(
            !h.drew("Stop the machine?") && !h.drew("Start the machine?"),
            "{p:?}: the second Space, pointer unmoved, asked about the machine"
        );
        assert_eq!(writes_of(&mut h), [], "{p:?}: the second Space sent to the box");
        assert!(
            (left_w(&h) - 600.0).abs() <= 1.5,
            "{p:?}: the second Space puts back 600, got {} (snapped {snapped})",
            left_w(&h)
        );
        // The third snaps again; the question would be old enough to be
        // answered by now, so a stray one would stop the machine.
        h.wait(SEEN_S + 0.2);
        h.key(egui::Key::Space);
        h.wait(0.4);
        assert!(
            !h.drew("Stop the machine?"),
            "{p:?}: the third Space asked to stop the machine"
        );
        assert_eq!(
            writes_of(&mut h),
            [],
            "{p:?}: the third Space sent a request to the box"
        );
        assert_eq!(state(&b), "running", "{p:?}: the program is still running");
        assert!(
            (left_w(&h) - snapped).abs() <= 1.5,
            "{p:?}: the third Space snaps again to {snapped}, got {}",
            left_w(&h)
        );
    }
    assert!(
        !tried.is_empty(),
        "setup: no tab snapped narrower than the pointer's place"
    );
}

/// The other half of finding 1 (Nick's decision): once the pointer has
/// moved since the snap, Space over the diagram is the diagram's again.
#[test]
fn once_the_pointer_has_moved_after_a_snap_space_over_the_diagram_asks_again() {
    let (_b, _jar, mut h) = page_up();
    let at = Pos2::new(570.0, 450.0);
    let mut tried = 0;
    for p in Pane::ALL {
        if h.app.chrome.rect(&p.hit()).is_none() {
            continue;
        }
        tab(&mut h, p);
        resize_left(&mut h, 600.0);
        hover(&mut h, at);
        h.key(egui::Key::Space);
        h.wait(0.4);
        let snapped = left_w(&h);
        if snapped > at.x - 20.0 || (snapped - 600.0).abs() < 4.0 {
            continue;
        }
        tried += 1;
        let away = over_diagram(&h);
        assert!(away != at, "setup: the pointer moves");
        hover(&mut h, away);
        h.key(egui::Key::Space);
        h.wait(0.3);
        assert!(
            h.drew("Stop the machine?"),
            "{p:?}: Space over the diagram after the pointer moved asks first, as it did"
        );
        assert!(
            (left_w(&h) - snapped).abs() <= 1.5,
            "{p:?}: and moves no pane: {snapped} -> {}",
            left_w(&h)
        );
        h.key(egui::Key::Escape);
        h.wait(0.3);
    }
    assert!(
        tried > 0,
        "setup: no tab snapped narrower than the pointer's place"
    );
}

/// Finding 6 (Nick's decision): wrapping prose counts for at most a reading
/// width of 480 pt. The Help tab is prose, so its snap is a reading width
/// plus the pane's margins and scroll bar, whatever width it started at,
/// and the diagram keeps far more than its minimum.
#[test]
fn the_help_tab_snaps_to_a_reading_width_not_the_widest_line_of_prose() {
    let (_b, _jar, mut h) = page_up();
    assert!(
        h.app.chrome.rect(&Pane::Help.hit()).is_some(),
        "setup: the box page has a Help tab"
    );
    tab(&mut h, Pane::Help);
    let mut widths = Vec::new();
    for start in [200.0, 400.0, 900.0] {
        resize_left(&mut h, start);
        hover(&mut h, over_left());
        h.key(egui::Key::Space);
        h.wait(0.4);
        let w = left_w(&h);
        let diagram = h.app.chrome.diagram.width();
        assert!(
            (w - start).abs() > 4.0 || start > 480.0,
            "Help from {start}: Space did not move the pane ({w})"
        );
        assert!(
            w <= 480.0 + 80.0,
            "Help from {start}: snapped to {w} pt, more than a 480 pt reading width and the pane's margins"
        );
        assert!(
            diagram >= 500.0,
            "Help from {start}: the diagram kept {diagram} pt of {PAGE_W}"
        );
        widths.push(w);
    }
    assert!(
        (widths[0] - widths[2]).abs() <= 2.0 && (widths[0] - widths[1]).abs() <= 2.0,
        "the Help snap follows where the pane started: {widths:?}"
    );
}
