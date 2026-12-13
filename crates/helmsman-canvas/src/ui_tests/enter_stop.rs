//! Enter stops the program in the simulation (Nick, 2026-12-12: "Pressing
//! enter should stop the program", the playground run; docs/help/keyboard.md,
//! the Enter row). A new, plain Enter press with nothing else owning the key
//! does what the Stop glyph (Shift+F8) does: the run ends, every value goes
//! back to its initial one, the clock to zero. It never starts the program.
//! A field, a focused button, a menu or a dialog keeps Enter for itself, and
//! Describe's own Enter (send, answer, deploy) never stops as well. Driven
//! through the page with key events and clicks as a person meets it; the
//! box's half (Enter on a box stops and asks nothing) is
//! `box_projects_tests/enter_stop_tests.rs`.

use eframe::egui::{self, Event, Key, Modifiers};

use super::{App, Harness, sim_view};
use crate::app::Screen;
use crate::editor::Pane;
use crate::playground::{Point, RunState};
use crate::playground_view::PlaygroundView;

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

fn run_state(h: &Harness) -> RunState {
    h.app.sim.as_ref().expect("the simulation").session.state()
}

fn scans(h: &Harness) -> u64 {
    h.app.sim.as_ref().expect("the simulation").session.scans
}

fn clock(h: &Harness) -> u64 {
    h.app.sim.as_ref().expect("the simulation").session.now_ms
}

/// Every point of the virtual I/O panel with its value.
fn points(h: &Harness) -> Vec<Point> {
    let s = &h.app.sim.as_ref().expect("the simulation").session;
    s.inputs().chain(s.outputs()).cloned().collect()
}

fn key_ev(key: Key, pressed: bool, repeat: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers,
    }
}

fn enter(pressed: bool, repeat: bool) -> Event {
    key_ev(Key::Enter, pressed, repeat, Modifiers::NONE)
}

/// One new press of Enter and its release, in two frames, then 0.1 s.
fn tap(h: &mut Harness) {
    tap_with(h, Modifiers::NONE);
}

fn tap_with(h: &mut Harness, m: Modifiers) {
    h.frame(vec![key_ev(Key::Enter, true, false, m)]);
    h.frame(vec![key_ev(Key::Enter, false, false, m)]);
    h.wait(0.1);
}

/// Nothing has the keyboard.
fn keyboard_nowhere(h: &mut Harness) {
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(
        h.ctx.memory(egui::Memory::focused).is_none(),
        "nothing has the keyboard"
    );
    assert!(!h.ctx.egui_wants_keyboard_input(), "no field has the keyboard");
}

/// The simulation with the Code tab, running for a second, nothing
/// focused.
fn running_page() -> Harness {
    let mut h = Harness::code();
    h.wait(1.0);
    keyboard_nowhere(&mut h);
    assert_eq!(run_state(&h), RunState::Running, "the page opens running");
    assert!(scans(&h) > 0 && clock(&h) > 0, "a second of the run is there");
    h
}

/// Stopped as the Stop glyph stops: not running, no scan, the clock at
/// zero.
#[track_caller]
fn assert_stopped(h: &Harness, what: &str) {
    assert_eq!(run_state(h), RunState::Stopped, "{what}: stopped");
    assert_eq!(scans(h), 0, "{what}: nothing of the run is left");
    assert_eq!(clock(h), 0, "{what}: the clock is at zero");
}

/// Not stopped by the key: still running, or (`paused_ok`) paused with
/// the run's state held. Never the Stop's clean slate.
#[track_caller]
fn assert_not_stopped(h: &Harness, what: &str) {
    assert_ne!(run_state(h), RunState::Stopped, "{what}: the program was stopped");
    assert!(scans(h) > 0, "{what}: the run's scans are gone");
    assert!(clock(h) > 0, "{what}: the clock went back to zero");
}

// ======================================================================
// Enter stops
// ======================================================================

#[test]
fn enter_stops_the_running_simulation_as_the_stop_glyph_does() {
    let mut by_enter = running_page();
    let mut by_glyph = running_page();
    assert_eq!(by_enter.time, by_glyph.time, "the two pages are at one time");
    tap(&mut by_enter);
    by_glyph.key(Modifiers::SHIFT, Key::F8);
    by_glyph.wait(0.1);
    assert_stopped(&by_glyph, "control: Shift+F8");
    assert_stopped(&by_enter, "Enter");
    assert_eq!(by_enter.time, by_glyph.time);
    assert_eq!(
        points(&by_enter),
        points(&by_glyph),
        "Enter leaves every point as the Stop glyph does"
    );
    assert!(
        by_enter.app.sim.as_ref().unwrap().session.trace.is_none(),
        "no scan to show, as after Stop"
    );
    // And it stays stopped: nothing runs on by itself afterwards.
    by_enter.wait(1.0);
    assert_stopped(&by_enter, "a second after Enter");
}

#[test]
fn enter_stops_a_paused_simulation() {
    let mut h = running_page();
    // Pause with the run glyph, then with Ctrl/Cmd+Enter.
    for how in ["the run glyph", "Ctrl/Cmd+Enter"] {
        let mut h = running_page();
        if how == "the run glyph" {
            h.press("run");
        } else {
            h.key(Modifiers::COMMAND, Key::Enter);
        }
        h.wait(0.2);
        keyboard_nowhere(&mut h);
        assert_eq!(run_state(&h), RunState::Paused, "{how}: paused");
        assert!(scans(&h) > 0, "{how}: a pause keeps the run");
        tap(&mut h);
        assert_stopped(&h, &format!("Enter after a pause by {how}"));
    }
    // Paused at a scan's end by a step: still a stop.
    h.key(Modifiers::SHIFT, Key::F8);
    h.key(Modifiers::NONE, Key::F8);
    h.wait(0.1);
    keyboard_nowhere(&mut h);
    assert!(scans(&h) > 0, "a step ran a scan");
    assert_ne!(run_state(&h), RunState::Running);
    tap(&mut h);
    assert_stopped(&h, "Enter after a step");
}

#[test]
fn enter_on_the_monitor_stops_the_simulation_too() {
    let mut h = Harness::new(App::sim());
    h.press("monitor");
    assert_eq!(h.app.screen, Screen::Monitor);
    h.wait(1.0);
    keyboard_nowhere(&mut h);
    assert_eq!(run_state(&h), RunState::Running);
    tap(&mut h);
    assert_stopped(&h, "Enter on the Monitor");
}

// ======================================================================
// Enter never starts
// ======================================================================

#[test]
fn enter_never_starts_a_stopped_program() {
    for how in ["Enter", "Shift+F8", "the stop glyph"] {
        let mut h = running_page();
        match how {
            "Enter" => tap(&mut h),
            "Shift+F8" => h.key(Modifiers::SHIFT, Key::F8),
            _ => h.press("stop"),
        }
        h.wait(0.2);
        keyboard_nowhere(&mut h);
        assert_stopped(&h, &format!("stopped by {how}"));
        for k in 0..4 {
            tap(&mut h);
            h.wait(0.3);
            assert_stopped(&h, &format!("stopped by {how}, then Enter #{}", k + 1));
        }
        // A burst of taps in one frame neither.
        h.frame(
            (0..3)
                .flat_map(|_| [enter(true, false), enter(false, false)])
                .collect(),
        );
        h.wait(0.3);
        assert_stopped(&h, &format!("stopped by {how}, then three taps in a frame"));
        // The run glyph still runs it.
        h.press("run");
        h.wait(0.3);
        assert_eq!(run_state(&h), RunState::Running, "{how}: Run runs again");
    }
}

#[test]
fn enter_in_a_fresh_project_that_was_never_run_does_not_start_it() {
    let mut h = running_page();
    h.key(Modifiers::SHIFT, Key::F8);
    h.wait(0.1);
    sim(&mut h).open_project("blink");
    h.wait(0.3);
    keyboard_nowhere(&mut h);
    let was = run_state(&h);
    if was == RunState::Running {
        // A project opens running: Enter stops it, and a second Enter
        // leaves it stopped.
        tap(&mut h);
        assert_stopped(&h, "Enter in the newly opened project");
    }
    tap(&mut h);
    h.wait(0.3);
    assert_stopped(&h, "Enter does not start the project");
}

// ======================================================================
// Enter with a modifier is not Stop
// ======================================================================

#[test]
fn enter_with_shift_or_alt_does_not_stop() {
    for (name, m) in [
        ("Shift", Modifiers::SHIFT),
        ("Alt", Modifiers::ALT),
        ("Alt+Shift", Modifiers::ALT | Modifiers::SHIFT),
    ] {
        let mut h = running_page();
        tap_with(&mut h, m);
        h.wait(0.2);
        assert_not_stopped(&h, &format!("{name}+Enter"));
        assert_eq!(run_state(&h), RunState::Running, "{name}+Enter: still running");
    }
}

#[test]
fn ctrl_or_cmd_enter_still_runs_and_pauses_and_never_stops() {
    let mut h = running_page();
    tap_with(&mut h, Modifiers::COMMAND);
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Paused, "Ctrl/Cmd+Enter pauses");
    assert_not_stopped(&h, "Ctrl/Cmd+Enter");
    let held = (scans(&h), clock(&h));
    h.wait(0.3);
    assert_eq!((scans(&h), clock(&h)), held, "paused: the run stands");
    tap_with(&mut h, Modifiers::COMMAND);
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Running, "and runs again");
    assert!(clock(&h) > held.1, "from where it paused, not from zero");
    // Ctrl or Cmd alone, as each platform reports it.
    for (name, m) in [("Ctrl", Modifiers::CTRL), ("Cmd", Modifiers::MAC_CMD)] {
        let mut h = running_page();
        tap_with(&mut h, m);
        h.wait(0.2);
        assert_not_stopped(&h, &format!("{name}+Enter"));
    }
}

#[test]
fn shift_cmd_enter_deploys_and_does_not_stop() {
    for (name, m) in [
        ("Shift+Cmd", Modifiers::COMMAND | Modifiers::SHIFT),
        ("Ctrl+Shift", Modifiers::CTRL | Modifiers::SHIFT),
    ] {
        let mut h = running_page();
        tap_with(&mut h, m);
        h.wait(0.3);
        assert_ne!(
            run_state(&h),
            RunState::Stopped,
            "{name}+Enter stopped the program"
        );
        assert!(clock(&h) > 0, "{name}+Enter: the clock went back to zero");
    }
}

// ======================================================================
// Enter's other owners: fields, buttons, menus and dialogs
// ======================================================================

#[test]
fn enter_in_the_code_editor_is_a_new_line_and_stops_nothing() {
    let mut h = running_page();
    let src = h.app.sim.as_ref().unwrap().session.src.clone();
    let id = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.ctx.egui_wants_keyboard_input(), "the editor has the keyboard");
    tap(&mut h);
    h.wait(0.2);
    assert_not_stopped(&h, "Enter in the code editor");
    assert_eq!(run_state(&h), RunState::Running);
    let now = h.app.sim.as_ref().unwrap().session.src.clone();
    assert_eq!(
        now.matches('\n').count(),
        src.matches('\n').count() + 1,
        "Enter was a new line in the editor"
    );
}

#[test]
fn enter_in_the_find_bar_stops_nothing() {
    let mut h = Harness::blink();
    h.press("pane code");
    h.wait(1.0);
    assert_eq!(run_state(&h), RunState::Running);
    h.key(Modifiers::COMMAND, Key::F);
    h.frame(vec![]);
    assert!(h.app.chrome.find.is_some(), "the find bar is open");
    h.frame(vec![Event::Text("lamp".into())]);
    h.frame(vec![]);
    assert!(h.ctx.egui_wants_keyboard_input(), "the find bar has the keyboard");
    tap(&mut h);
    h.wait(0.2);
    assert_not_stopped(&h, "Enter in the find bar");
    assert_eq!(run_state(&h), RunState::Running);
}

#[test]
fn enter_in_the_empty_describe_field_stops_nothing() {
    let mut h = running_page();
    h.app.chrome.show(Pane::Claude);
    h.wait(0.3);
    h.click(h.rect("agent instruction").center());
    h.frame(vec![]);
    assert!(h.ctx.egui_wants_keyboard_input(), "the field has the keyboard");
    assert!(sim(&mut h).instruct.draft.is_empty(), "the field is empty");
    tap(&mut h);
    h.wait(0.2);
    assert_not_stopped(&h, "Enter in the empty Describe field");
    assert_eq!(run_state(&h), RunState::Running);
}

/// The start-state field takes words only while the program is stopped
/// (`ui_tests::start_state`): Enter typed there leaves it stopped, the
/// field's own Enter starting nothing.
#[test]
fn enter_in_the_start_state_field_starts_nothing() {
    use crate::claude::{Free, Incoming, Takes};
    let mut h = Harness::new(App::sim());
    h.app.chrome.dock(Pane::Io, true);
    {
        let v = sim(&mut h);
        v.chat.receive(Incoming::Proxy(false));
        v.chat.set_free_base("https://relay.example");
        v.chat.receive(Incoming::Takes(Takes {
            thinking_off: true,
            agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
        }));
        v.chat.receive(Incoming::Free(Free::Open));
    }
    h.wait(0.3);
    h.key(Modifiers::SHIFT, Key::F8);
    h.press("tab io");
    h.wait(1.0);
    assert_stopped(&h, "stopped first");
    h.click(h.rect("start field").center());
    h.frame(vec![]);
    assert!(
        h.ctx.egui_wants_keyboard_input(),
        "the start field has the keyboard"
    );
    h.frame(vec![Event::Text("start pressed".into())]);
    h.frame(vec![]);
    assert_eq!(sim(&mut h).start.draft, "start pressed", "typed into the field");
    tap(&mut h);
    h.wait(0.3);
    assert_stopped(&h, "Enter in the start-state field");
}

#[test]
fn enter_that_names_a_project_in_the_rename_prompt_stops_nothing() {
    let mut h = running_page();
    sim(&mut h).proj.create("mine", None);
    sim(&mut h)
        .proj
        .files
        .insert("main.st".into(), crate::instruct_tests::LAMP.into());
    sim(&mut h).proj.save();
    sim(&mut h).open_project("mine");
    h.wait(1.0);
    assert_eq!(run_state(&h), RunState::Running, "mine runs");
    h.press("pane files");
    h.wait(0.3);
    h.right_click(h.rect("project mine").center());
    h.wait(0.2);
    h.press("menu rename project");
    h.wait(0.2);
    assert!(
        h.ctx.egui_wants_keyboard_input(),
        "the name field has the keyboard"
    );
    h.frame(vec![
        key_ev(Key::A, true, false, Modifiers::COMMAND),
        key_ev(Key::A, false, false, Modifiers::COMMAND),
    ]);
    h.frame(vec![Event::Text("ours".into())]);
    h.frame(vec![]);
    // The Enter that takes the name (the field lets the keyboard go in
    // that same frame).
    tap(&mut h);
    h.wait(0.3);
    assert_not_stopped(&h, "the Enter that took the new name");
    assert!(
        sim(&mut h).proj.saved.keys().any(|k| k.contains("ours")),
        "the Enter renamed the project: {:?}",
        sim(&mut h).proj.saved.keys().collect::<Vec<_>>()
    );
}

#[test]
fn enter_on_a_button_reached_with_tab_is_that_buttons_click_and_no_stop() {
    // The run glyph: egui clicks it with Enter, which pauses. A pause holds
    // the run; a stop as well would throw it away.
    let mut h = running_page();
    super::steer_notes::tab_onto(&mut h, "run");
    tap(&mut h);
    h.wait(0.2);
    assert_eq!(
        run_state(&h),
        RunState::Paused,
        "Enter on the focused run glyph is its click: a pause, not a stop"
    );
    assert_not_stopped(&h, "Enter on the focused run glyph");
    // And again: its click runs; Enter on it never stops.
    tap(&mut h);
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Running, "a second click runs");

    // A tab's button: Enter shows its tab and stops nothing.
    let mut h = running_page();
    super::steer_notes::tab_onto(&mut h, "tab io");
    tap(&mut h);
    h.wait(0.2);
    assert!(h.app.chrome.showing(Pane::Io), "Enter on the tab showed it");
    assert_not_stopped(&h, "Enter on a focused tab button");
    assert_eq!(run_state(&h), RunState::Running);
}

#[test]
fn enter_with_the_menu_open_stops_nothing() {
    let mut h = running_page();
    h.press("bar menu");
    h.wait(0.2);
    assert!(h.has("bar file") || h.has("bar view"), "the menu is open");
    tap(&mut h);
    h.wait(0.2);
    assert_not_stopped(&h, "Enter with the menu open");
    assert_eq!(run_state(&h), RunState::Running);

    // A submenu.
    let mut h = running_page();
    h.press("bar view");
    h.wait(0.2);
    tap(&mut h);
    h.wait(0.2);
    assert_not_stopped(&h, "Enter with the View menu open");
}

#[test]
fn enter_with_the_diagrams_menu_open_stops_nothing() {
    let mut h = running_page();
    let n = sim_view(&h).diagram().nodes.first().expect("a block").id;
    {
        let v = sim(&mut h).viewer.as_mut().expect("a diagram");
        v.reveal(n);
        v.refit();
    }
    h.wait(0.2);
    let at = sim_view(&h)
        .block_on_screen(n)
        .expect("the block is drawn")
        .center();
    h.right_click(at);
    h.frame(vec![]);
    assert!(sim(&mut h).dmenu.is_open(), "the diagram's menu is open");
    assert_eq!(
        run_state(&h),
        RunState::Running,
        "the right click stopped nothing"
    );
    h.frame(vec![enter(true, false)]);
    let open_then = sim(&mut h).dmenu.is_open();
    h.frame(vec![enter(false, false)]);
    h.wait(0.2);
    assert_not_stopped(
        &h,
        &format!("Enter with the diagram's menu open (menu still open after the press: {open_then})"),
    );
}

#[test]
fn enter_with_a_projects_menu_or_the_rename_dialog_open_stops_nothing() {
    let mut h = running_page();
    sim(&mut h).proj.create("mine", None);
    sim(&mut h)
        .proj
        .files
        .insert("main.st".into(), crate::instruct_tests::LAMP.into());
    sim(&mut h).proj.save();
    sim(&mut h).open_project("mine");
    h.wait(1.0);
    h.press("pane files");
    h.wait(0.3);
    h.right_click(h.rect("project mine").center());
    h.wait(0.2);
    assert!(h.has("menu rename project"), "the project's menu is open");
    tap(&mut h);
    h.wait(0.2);
    assert_not_stopped(&h, "Enter with a project's menu open");
}

/// Enter pressed in the same frame as the click that opens the menu: the
/// menu, not the page, has it.
#[test]
fn enter_in_the_frame_a_menu_opens_stops_nothing() {
    let mut h = running_page();
    let at = h.rect("bar menu").center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.frame(vec![Harness::button(at, true)]);
    h.frame(vec![Harness::button(at, false), enter(true, false)]);
    h.frame(vec![enter(false, false)]);
    h.wait(0.2);
    assert!(h.has("bar file") || h.has("bar view"), "the menu is open");
    assert_not_stopped(&h, "Enter in the frame the menu opened");
}

// ======================================================================
// Describe's own Enter: send, answer, deploy
// ======================================================================

mod describe {
    use eframe::egui::Event;

    use super::super::{App, Harness};
    use super::{RunState, assert_not_stopped, enter, run_state, sim, tap};
    use crate::ask::State;
    use crate::claude::{Free, Incoming, Takes};
    use crate::instruct_tests::{FOLLOWS, LAMP, latches, reply, stream};
    use crate::playground_view::PlaygroundView;

    const INSTRUCTION: &str = "Keep the lamp on once start was pressed.";
    const QUESTION: &str = "Q: After a power loss, does the lamp come back on by itself?\nA: Stays off until start is pressed\nA: Comes back on by itself";
    const ARM: f64 = 0.5;

    fn in_app(v: PlaygroundView) -> Harness {
        let mut app = App::sim();
        app.sim = Some(v);
        let mut h = Harness::new(app);
        h.app.chrome.dock(crate::editor::Pane::Claude, true);
        if !h.has("agent instruction") {
            h.press("tab claude");
        }
        h.wait(1.0);
        assert!(h.has("agent instruction"), "the Describe tab is up");
        assert_eq!(run_state(&h), RunState::Running, "project mine runs");
        h
    }

    /// Project `mine` on a free chat that asks questions.
    fn asking_page() -> Harness {
        let mut v = crate::instruct_tests::mine();
        v.chat.receive(Incoming::Proxy(false));
        v.chat.set_free_base("https://relay.example");
        v.chat.receive(Incoming::Takes(Takes {
            thinking_off: true,
            agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
        }));
        v.chat.receive(Incoming::Free(Free::Open));
        in_app(v)
    }

    /// Project `mine` on the local proxy: no question is asked.
    fn plain_page() -> Harness {
        let mut v = PlaygroundView::with_storage(Box::new(crate::sim_projects::MemStorage::default()));
        v.chat.receive(Incoming::Proxy(true));
        v.proj.create("mine", None);
        v.proj.files.insert("main.st".into(), LAMP.into());
        v.proj.add_file("test_lamp.st", FOLLOWS.into());
        v.proj.save();
        v.open_project("mine");
        v.proj.open_file("main.st");
        in_app(v)
    }

    fn focus_field(h: &mut Harness) {
        let at = h.rect("agent instruction").center();
        h.click(at);
        h.frame(vec![]);
    }

    fn latched() -> String {
        LAMP.replace("lamp := start;", "lamp := start OR lamp;")
    }

    fn latched_answer() -> String {
        format!(
            "Why: the lamp latches.\n\n```st\n{}```\n\n{}",
            latched(),
            latches()
        )
    }

    fn card_open(h: &mut Harness) -> bool {
        sim(h)
            .card
            .as_ref()
            .is_some_and(|c| c.state == State::Open && c.picked.is_none() && c.shown().is_some())
    }

    fn question_arrives(h: &mut Harness) {
        let (seq, _) = sim(h).side.sent.last().cloned().expect("a question request");
        let v = sim(h);
        v.side.inbox.push(Incoming::Chunk {
            seq,
            text: stream(QUESTION),
        });
        v.side.inbox.push(Incoming::End { seq });
        h.frame(vec![]);
    }

    /// Types `text` into the field and sends it with Enter, released.
    fn send(h: &mut Harness, text: &str) {
        focus_field(h);
        h.frame(vec![Event::Text(text.into())]);
        h.frame(vec![]);
        let n = sim(h).link.sent.len();
        tap(h);
        assert_eq!(
            sim(h).link.sent.len(),
            n + 1,
            "Enter sent the instruction: {:?}",
            sim(h).instruct.outcome
        );
    }

    fn the_running_source(h: &mut Harness) -> String {
        sim(h)
            .session
            .build
            .as_ref()
            .map(|b| b.src.clone())
            .unwrap_or_default()
    }

    #[test]
    fn the_enter_that_sends_an_instruction_does_not_also_stop() {
        let mut h = plain_page();
        send(&mut h, INSTRUCTION);
        h.wait(0.2);
        assert_not_stopped(&h, "the Enter that sent the instruction");
        assert_eq!(run_state(&h), RunState::Running);
    }

    #[test]
    fn the_enter_that_answers_the_question_does_not_also_stop() {
        for keyboard_in_field in [true, false] {
            let what = if keyboard_in_field {
                "the field focused"
            } else {
                "the keyboard nowhere"
            };
            let mut h = asking_page();
            send(&mut h, INSTRUCTION);
            question_arrives(&mut h);
            h.wait(ARM + 0.3);
            assert!(card_open(&mut h), "{what}: the question is up");
            if keyboard_in_field {
                focus_field(&mut h);
            } else {
                super::keyboard_nowhere(&mut h);
            }
            let n = sim(&mut h).link.sent.len();
            tap(&mut h);
            assert_eq!(
                sim(&mut h).card.as_ref().and_then(|c| c.picked),
                Some(0),
                "{what}: Enter took the first answer"
            );
            assert_eq!(sim(&mut h).link.sent.len(), n + 1, "{what}: sent again");
            h.wait(0.2);
            assert_not_stopped(&h, &format!("{what}: the Enter that answered"));
            assert_eq!(run_state(&h), RunState::Running, "{what}");
        }
    }

    #[test]
    fn the_enter_that_deploys_the_held_change_does_not_also_stop() {
        for keyboard_in_field in [true, false] {
            let what = if keyboard_in_field {
                "the field focused"
            } else {
                "the keyboard nowhere"
            };
            let mut h = plain_page();
            send(&mut h, INSTRUCTION);
            reply(sim(&mut h), &latched_answer());
            h.frame(vec![]);
            assert!(
                sim(&mut h).instruct.pending.is_some(),
                "{what}: the change is held: {:?}",
                sim(&mut h).instruct.outcome
            );
            h.wait(ARM + 0.3);
            if keyboard_in_field {
                focus_field(&mut h);
            } else {
                super::keyboard_nowhere(&mut h);
            }
            assert!(sim(&mut h).instruct.draft.is_empty(), "{what}: the box is blank");
            assert_eq!(run_state(&h), RunState::Running, "{what}: running before");
            tap(&mut h);
            h.wait(0.3);
            // With a change to deploy the Enter deploys it, focused or not
            // (FEATURES.md, "Enter for the deployment": "the next Enter in
            // the empty box applies it ... and deploys it"; docs/help/agent.md:
            // only "with nothing to send, answer or deploy" does Enter stop).
            assert_eq!(
                the_running_source(&mut h),
                latched(),
                "{what}: the Enter deployed the held change ({:?})",
                sim(&mut h).instruct.outcome
            );
            assert!(
                sim(&mut h).instruct.pending.is_none(),
                "{what}: nothing is held once deployed"
            );
            assert_eq!(
                run_state(&h),
                RunState::Running,
                "{what}: the Enter that deployed also stopped"
            );
            assert!(super::clock(&h) > 0, "{what}: the clock was reset by a stop");
        }
    }

    #[test]
    fn a_held_send_enter_that_repeats_does_not_stop() {
        let mut h = plain_page();
        focus_field(&mut h);
        h.frame(vec![Event::Text(INSTRUCTION.into())]);
        h.frame(vec![]);
        h.frame(vec![enter(true, false)]);
        assert_eq!(sim(&mut h).link.sent.len(), 1, "sent");
        for k in 0..30 {
            h.frame(vec![enter(true, k % 2 == 1)]);
        }
        h.frame(vec![enter(false, false)]);
        h.wait(0.2);
        assert_not_stopped(&h, "the sending Enter, held and repeating");
    }
}

// ======================================================================
// A held Enter, and one held through a window blur
// ======================================================================

/// Counts the frames in which the program went from not stopped to
/// stopped, over `frames`.
fn stops_over(h: &mut Harness, frames: Vec<Vec<Event>>) -> usize {
    let mut n = 0;
    for f in frames {
        let before = run_state(h);
        h.frame(f);
        if before != RunState::Stopped && run_state(h) == RunState::Stopped {
            n += 1;
        }
    }
    n
}

#[test]
fn a_held_enter_stops_once_and_its_repeats_never_stop_again() {
    // The press, then a second of key-downs as the platforms report a held
    // key, then the release. egui marks every key-down after the first as a
    // repeat while the key is down (whatever flag the platform sent), so
    // what this pins is that the program sees one press for the hold: the
    // stop happens once, and once Run runs it again, the hold's further
    // key-downs and its release never stop it a second time. A key-down
    // egui does report as new while the key was never let go (after a
    // window blur) is `an_enter_held_through_a_window_blur_is_not_a_new_press`.
    let mut h = running_page();
    let mut frames = vec![vec![enter(true, false)]];
    for k in 0..60 {
        frames.push(vec![enter(true, k % 3 == 0)]);
    }
    let n = stops_over(&mut h, frames);
    assert_eq!(n, 1, "one stop for the press, held");
    assert_stopped(&h, "held");
    // While the key is still down, the run glyph runs it; the held key's
    // further key-downs and its release do not stop it again.
    h.press("run");
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Running, "Run, the key still held");
    let mut frames = Vec::new();
    for k in 0..40 {
        frames.push(vec![enter(true, k % 2 == 0)]);
    }
    frames.push(vec![enter(false, false)]);
    frames.push(vec![]);
    let n = stops_over(&mut h, frames);
    assert_eq!(n, 0, "the held key's repeats and release stopped it again");
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Running);
    // A new press after the release stops.
    tap(&mut h);
    assert_stopped(&h, "the next press after the release");
}

#[test]
fn an_enter_held_through_a_window_blur_is_not_a_new_press() {
    let mut h = running_page();
    // Down, and it stops.
    h.frame(vec![enter(true, false)]);
    h.frame(vec![enter(true, true)]);
    h.wait(0.1);
    assert_stopped(&h, "the press");
    h.press("run");
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Running, "Run, the key still held");
    // The window loses focus with the key down and gets it back; the key
    // arrives again as a first key-down (`repeat: false`), and repeats.
    h.frame(vec![Event::WindowFocused(false)]);
    h.wait(1.0);
    h.frame(vec![Event::WindowFocused(true)]);
    let mut frames = vec![vec![enter(true, false)]];
    for _ in 0..10 {
        frames.push(vec![enter(true, true)]);
    }
    let n = stops_over(&mut h, frames);
    assert_eq!(n, 0, "the key held through the blur stopped the program");
    assert_eq!(run_state(&h), RunState::Running);
    h.frame(vec![enter(false, false)]);
    h.wait(0.2);
    assert_eq!(run_state(&h), RunState::Running, "its release neither");
    // Let go: the next press stops.
    tap(&mut h);
    assert_stopped(&h, "a new press after the release");
}
