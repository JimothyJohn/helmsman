//! Enter stops the program in the simulation only (Nick, 2026-12-12, the
//! playground run; docs/help/keyboard.md, the Enter row). On a page
//! watching a box, a plain Enter with nothing open stops nothing, asks
//! nothing and sends nothing to the box. The simulation's half is
//! `ui_tests/enter_stop.rs`.

use super::*;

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

fn enter(pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn enter_on_a_box_stops_nothing_asks_nothing_and_sends_nothing() {
    let (b, _jar, mut h) = page_up();
    assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    // A tap, three taps in a frame, a held key.
    h.key(egui::Key::Enter);
    h.wait(0.3);
    h.frame(
        (0..3)
            .flat_map(|_| [enter(true, false), enter(false, false)])
            .collect(),
    );
    h.wait(0.3);
    h.frame(vec![enter(true, false)]);
    for k in 0..20 {
        h.frame(vec![enter(true, k % 2 == 0)]);
    }
    h.frame(vec![enter(false, false)]);
    h.wait(0.8);
    assert!(
        !h.drew("Stop the machine?") && !h.drew("Start the machine?"),
        "Enter on a box asks nothing"
    );
    assert_eq!(writes(&mut h), [], "Enter on a box sends nothing to its modules");
    assert_eq!(
        b.json("/api/modules/conveyor")["status"]["state"],
        "running",
        "the box still runs"
    );
}
