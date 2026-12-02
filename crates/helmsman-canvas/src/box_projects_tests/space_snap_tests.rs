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
