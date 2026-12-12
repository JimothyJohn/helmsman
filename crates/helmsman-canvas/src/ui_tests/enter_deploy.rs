//! Enter for the instruction, Enter for the answer, Enter for the
//! deployment (Nick, 2026-12-03: "Buttery smooth"; docs/UI.md, the bullet
//! of that name and the one after it; docs/help/agent.md, "**Deploy** is
//! the green button"). The simulation's half, driven through the page with
//! key events and clicks as a person meets it, the Agent's and the small
//! model's answers scripted. The box's half (the sheet "What changes on
//! the machine") is `box_projects_tests/enter_deploy_tests.rs`.

use eframe::egui::{self, Color32, Event, Key, Modifiers, Rect, Shape};

use super::{App, Harness};
use crate::ask::State;
use crate::claude::{Free, Incoming, Takes};
use crate::instruct_tests::{FOLLOWS, LAMP, follows, latches, reply, stream};
use crate::playground_view::PlaygroundView;
use crate::verify_tests::{answer_with, commented, off};

const INSTRUCTION: &str = "Keep the lamp on once start was pressed.";
const QUESTION: &str = "Q: After a power loss, does the lamp come back on by itself?\nA: Stays off until start is pressed\nA: Comes back on by itself";
/// Enter takes nothing for this long after there first is something for it
/// to take (the question card's rule and the deploy's), page seconds.
const ARM: f64 = 0.5;
/// The Describe row's panel at its default width, points.
const PANEL_W: f32 = 236.0;

// ---- the page ----

/// Project `mine` (`main.st` is [`LAMP`], its requirement test beside it)
/// on a free chat that asks questions; the Agent tab in the right pane.
fn asking_page() -> Harness {
    let mut v = crate::instruct_tests::mine();
    v.chat.receive(Incoming::Proxy(false));
    v.chat.set_free_base("https://relay.example");
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    v.chat.receive(Incoming::Free(Free::Open));
    in_app(v, true)
}

/// Project `mine` on the local proxy: no question is asked.
fn plain_page() -> Harness {
    plain_page_at(true)
}

fn plain_page_at(agent_right: bool) -> Harness {
    let mut v = PlaygroundView::with_storage(Box::new(crate::sim_projects::MemStorage::default()));
    v.chat.receive(Incoming::Proxy(true));
    v.proj.create("mine", None);
    v.proj.files.insert("main.st".into(), LAMP.into());
    v.proj.add_file("test_lamp.st", FOLLOWS.into());
    v.proj.save();
    v.open_project("mine");
    v.proj.open_file("main.st");
    in_app(v, agent_right)
}

fn in_app(v: PlaygroundView, agent_right: bool) -> Harness {
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, agent_right);
    if !h.has("agent instruction") {
        h.press(if agent_right { "tab claude" } else { "pane claude" });
    }
    h.wait(0.3);
    assert!(h.has("agent instruction"), "the Describe tab is up");
    h
}

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

/// The source the simulation runs.
fn running(h: &mut Harness) -> String {
    sim(h)
        .session
        .build
        .as_ref()
        .map(|b| b.src.clone())
        .unwrap_or_default()
}

fn versions(h: &mut Harness) -> usize {
    sim(h).proj.revisions().len()
}

fn main_st(h: &mut Harness) -> String {
    sim(h).proj.files["main.st"].clone()
}

fn latched() -> String {
    LAMP.replace("lamp := start;", "lamp := start OR lamp;")
}

/// The Agent's answer that latches the lamp; it passes its checks.
fn latched_answer() -> String {
    format!(
        "Why: the lamp latches.\n\n```st\n{}```\n\n{}",
        latched(),
        latches()
    )
}

/// The lamp commented, with a scenario of its own that fails: held with a
/// check that did not pass (a red test refuses nothing).
fn red_answer(fails: usize) -> String {
    let scen: Vec<String> = (0..fails).map(|k| off(&format!("off_{k}"), false)).collect();
    answer_with(&commented(), &scen)
}

// ---- keys ----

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

/// One new press of `key` and its release, in two frames, then 0.1 s.
pub(super) fn tap_key(h: &mut Harness, key: Key) {
    h.frame(vec![key_ev(key, true, false, Modifiers::NONE)]);
    h.frame(vec![key_ev(key, false, false, Modifiers::NONE)]);
    h.wait(0.1);
}

fn tap(h: &mut Harness) {
    tap_key(h, Key::Enter);
}

/// A held key as the platforms report it: key-downs every 3 frames, some
/// flagged as repeats, no release, for about `secs`.
fn hold(h: &mut Harness, key: Key, secs: f64) {
    let n = (secs * 20.0).ceil() as usize;
    for k in 0..n {
        h.frame(vec![key_ev(key, true, k % 2 == 1, Modifiers::NONE)]);
        h.frame(vec![]);
        h.frame(vec![]);
    }
}

/// Types a comment into the code editor, as a person edits by hand; the
/// comment.
fn type_in_editor(h: &mut Harness) -> &'static str {
    let mark = "(* by hand *)";
    h.app.chrome.show(crate::editor::Pane::Code);
    h.wait(0.2);
    let id = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    h.frame(vec![Event::Text(format!("{mark}\n"))]);
    h.wait(0.2);
    assert!(main_st(h).contains(mark), "typed into main.st: {:?}", main_st(h));
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    mark
}

fn focus_field(h: &mut Harness) {
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
}

/// Types `text` into the empty box and presses Enter in it, the key left
/// down (no release yet).
fn send_with_enter_down(h: &mut Harness, text: &str) {
    focus_field(h);
    h.frame(vec![Event::Text(text.into())]);
    h.frame(vec![]);
    let n = sim(h).link.sent.len();
    h.frame(vec![enter(true, false)]);
    assert_eq!(
        sim(h).link.sent.len(),
        n + 1,
        "Enter sent the instruction: {:?}",
        sim(h).instruct.outcome
    );
}

/// The small model answers its request in flight with [`QUESTION`].
fn question_arrives(h: &mut Harness, events: Vec<Event>) {
    let (seq, _) = sim(h).side.sent.last().cloned().expect("a question request");
    let v = sim(h);
    v.side.inbox.push(Incoming::Chunk {
        seq,
        text: stream(QUESTION),
    });
    v.side.inbox.push(Incoming::End { seq });
    h.frame(events);
}

fn card_open(h: &mut Harness) -> bool {
    sim(h)
        .card
        .as_ref()
        .is_some_and(|c| c.state == State::Open && c.picked.is_none() && c.shown().is_some())
}

/// The Agent answers the request in flight with `text`, in a frame that
/// carries `events`.
fn change_arrives(h: &mut Harness, text: &str, events: Vec<Event>) {
    reply(sim(h), text);
    h.frame(events);
}

/// The plain page with the latched change held, the sending Enter let go,
/// and `after` seconds since the change arrived.
fn held(after: f64) -> Harness {
    let mut h = plain_page();
    send_with_enter_down(&mut h, INSTRUCTION);
    h.frame(vec![enter(false, false)]);
    h.wait(0.1);
    change_arrives(&mut h, &latched_answer(), vec![]);
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "the change is held: {:?}",
        sim(&mut h).instruct.outcome
    );
    h.wait(after);
    h
}

/// Nothing was applied or deployed since `h` showed (`versions`, `main`,
/// `ran`).
fn assert_untouched(h: &mut Harness, what: &str, before: &(usize, String, String)) {
    assert_eq!(versions(h), before.0, "{what}: no version was added");
    assert_eq!(main_st(h), before.1, "{what}: main.st is as it was");
    assert_eq!(running(h), before.2, "{what}: the simulation runs what it ran");
}

fn snapshot(h: &mut Harness) -> (usize, String, String) {
    (versions(h), main_st(h), running(h))
}

/// Applied as a version and running: one version more than `before`,
/// main.st and the running program are `new`, nothing held.
fn assert_deployed(h: &mut Harness, what: &str, before: usize, new: &str) {
    assert_eq!(
        versions(h),
        before + 1,
        "{what}: the change is a version in History: {:?}",
        sim(h).instruct.outcome
    );
    assert_eq!(main_st(h), new, "{what}: main.st is the change");
    assert_eq!(running(h), new, "{what}: the change runs");
    assert!(sim(h).instruct.pending.is_none(), "{what}: nothing is held");
}

// ---- shapes ----

fn texts(h: &Harness) -> Vec<(String, Color32, Rect)> {
    fn walk(s: &Shape, out: &mut Vec<(String, Color32, Rect)>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            Shape::Text(t) => {
                let colour = t
                    .galley
                    .job
                    .sections
                    .first()
                    .map_or(t.fallback_color, |s| s.format.color);
                let colour = if colour == Color32::PLACEHOLDER {
                    t.fallback_color
                } else {
                    colour
                };
                out.push((t.galley.text().to_string(), colour, t.visual_bounding_rect()));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// The text drawn inside the control `key`, joined.
fn text_in(h: &Harness, key: &str) -> String {
    let r = h.rect(key).expand(2.0);
    texts(h)
        .into_iter()
        .filter(|(_, _, b)| r.contains(b.center()))
        .map(|(t, _, _)| t)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The fill of the button `key`: the last filled rectangle drawn over most
/// of its rect.
pub(super) fn fill_of(shapes: &[egui::epaint::ClippedShape], r: Rect) -> Option<Color32> {
    fn walk(s: &Shape, r: Rect, out: &mut Option<Color32>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            Shape::Rect(rs) if rs.fill.a() > 0 => {
                let i = rs.rect.intersect(r);
                if i.is_positive() && i.area() >= 0.6 * r.area() && rs.rect.area() <= 2.0 * r.area() {
                    *out = Some(rs.fill);
                }
            }
            _ => {}
        }
    }
    let mut out = None;
    for c in shapes {
        walk(&c.shape, r, &mut out);
    }
    out
}

pub(super) fn is_green(c: Color32) -> bool {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    g >= 100 && g > r + 40 && g > b + 30
}

pub(super) fn is_yellow(c: Color32) -> bool {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    r >= 180 && g >= 140 && b < 110 && (r - g).abs() < 90
}

/// Amber, the warning ink: red and green both up, green clearly below red,
/// little blue; neither the refusal's red nor the Send's yellow.
pub(super) fn is_amber(c: Color32) -> bool {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    r >= 180 && (90..=200).contains(&g) && b < 110 && r - g >= 40
}

fn tip_of(h: &mut Harness, key: &str) -> String {
    h.frame(vec![Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.wait(0.5);
    let mut before: Vec<String> = texts(h).into_iter().map(|t| t.0).collect();
    h.frame(vec![Event::PointerMoved(h.rect(key).center())]);
    h.wait(1.5);
    let mut tip = Vec::new();
    for (t, _, _) in texts(h) {
        if let Some(i) = before.iter().position(|b| *b == t) {
            before.remove(i);
        } else {
            tip.push(t);
        }
    }
    tip.join(" | ")
}

// ---- the keyboard on a button ----

pub(super) fn tab(h: &mut Harness, shift: bool) {
    let m = if shift { Modifiers::SHIFT } else { Modifiers::NONE };
    h.frame(vec![
        key_ev(Key::Tab, true, false, m),
        key_ev(Key::Tab, false, false, m),
    ]);
}

/// Whether the keyboard is on the control `key`: the focused widget and
/// the control each hold the other's centre.
pub(super) fn focused_on(h: &Harness, key: &str) -> bool {
    let Some(id) = h.ctx.memory(egui::Memory::focused) else {
        return false;
    };
    let Some(r) = h.ctx.read_response(id).map(|r| r.rect) else {
        return false;
    };
    h.app
        .chrome
        .rect(key)
        .is_some_and(|k| k.contains(r.center()) && r.contains(k.center()))
}

/// Shift+Tab, from nothing focused, until the keyboard is on `key`. (Tab
/// in the instruction box is a tab character, and the code editor keeps a
/// Tab for itself, so the way to the row's buttons is backwards from the
/// end of the page.)
pub(super) fn tab_onto(h: &mut Harness, key: &str) {
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    // Coarse, one move a frame, to the held change's buttons (they come
    // just before the row's in this order); a move is applied at the next
    // frame's start, so one may still be queued.
    let near = ["agent discard", "agent apply", "agent show changes"];
    for _ in 0..60 {
        if near.iter().any(|k| focused_on(h, k)) || focused_on(h, key) {
            break;
        }
        tab(h, true);
    }
    h.frame(vec![]);
    // Fine: one move, then an idle frame, until the keyboard is on `key`.
    for _ in 0..20 {
        if focused_on(h, key) {
            break;
        }
        tab(h, true);
        h.frame(vec![]);
    }
    assert!(focused_on(h, key), "Shift+Tab reached {key}");
    h.frame(vec![]);
    assert!(focused_on(h, key), "the keyboard stays on {key}");
}

// ======================================================================
// Three presses of one key
// ======================================================================

#[test]
fn enter_sends_enter_answers_and_enter_applies_and_deploys_three_presses_and_nothing_else() {
    let mut h = asking_page();
    let before = versions(&mut h);
    // 1: Enter sends the instruction.
    send_with_enter_down(&mut h, INSTRUCTION);
    h.frame(vec![enter(false, false)]);
    h.wait(0.1);
    // 2: the question; Enter answers it.
    question_arrives(&mut h, vec![]);
    h.wait(ARM + 0.2);
    assert!(card_open(&mut h), "the question is up");
    let n = sim(&mut h).link.sent.len();
    tap(&mut h);
    assert_eq!(
        sim(&mut h).card.as_ref().and_then(|c| c.picked),
        Some(0),
        "the second Enter took the first answer"
    );
    assert_eq!(sim(&mut h).link.sent.len(), n + 1, "sent again with the answer");
    // The change comes back held.
    change_arrives(&mut h, &latched_answer(), vec![]);
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "held: {:?}",
        sim(&mut h).instruct.outcome
    );
    assert_eq!(versions(&mut h), before, "nothing applied yet");
    h.wait(ARM + 0.2);
    // 3: Enter applies it as a version and runs it.
    tap(&mut h);
    h.wait(0.3);
    assert_deployed(&mut h, "the third Enter", before, &latched());
}

#[test]
fn with_nothing_held_enter_in_the_empty_box_deploys_an_edit_that_is_not_running() {
    let mut h = plain_page();
    let mark = type_in_editor(&mut h);
    assert!(!running(&mut h).contains(mark), "an edit is only checked");
    h.wait(ARM + 0.2);
    let fill = fill_of(&h.shapes, h.rect("agent deploy"));
    assert!(
        fill.is_some_and(is_green),
        "an edit that does not run yet is something to deploy: Deploy is {fill:?}"
    );
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.3);
    assert!(
        running(&mut h).contains(mark),
        "Enter in the empty box deployed the edit: it runs {:?}",
        running(&mut h)
    );
}

// ======================================================================
// The Enter that sent or answered never deploys
// ======================================================================

#[test]
fn the_enter_that_sent_the_instruction_held_down_never_deploys_the_change_and_the_next_press_does() {
    let mut h = plain_page();
    let before = snapshot(&mut h);
    send_with_enter_down(&mut h, INSTRUCTION);
    hold(&mut h, Key::Enter, 0.3);
    // The change lands with the key still down, and the key goes on.
    change_arrives(&mut h, &latched_answer(), vec![enter(true, false)]);
    assert!(sim(&mut h).instruct.pending.is_some(), "held");
    hold(&mut h, Key::Enter, 1.5);
    assert_untouched(&mut h, "a held Enter", &before);
    assert!(sim(&mut h).instruct.pending.is_some(), "still held");
    // Let go: the release deploys nothing.
    h.frame(vec![enter(false, false)]);
    h.wait(0.2);
    assert_untouched(&mut h, "the release", &before);
    // A new press does.
    tap(&mut h);
    h.wait(0.3);
    assert_deployed(&mut h, "the press after the release", before.0, &latched());
}

#[test]
fn the_enter_that_answered_the_question_held_down_never_deploys_the_change_that_follows() {
    let mut h = asking_page();
    let before = snapshot(&mut h);
    send_with_enter_down(&mut h, INSTRUCTION);
    h.frame(vec![enter(false, false)]);
    h.wait(0.1);
    question_arrives(&mut h, vec![]);
    h.wait(ARM + 0.2);
    // The answering press, and the key stays down.
    h.frame(vec![enter(true, false)]);
    assert_eq!(
        sim(&mut h).card.as_ref().and_then(|c| c.picked),
        Some(0),
        "answered"
    );
    hold(&mut h, Key::Enter, 0.3);
    change_arrives(&mut h, &latched_answer(), vec![enter(true, true)]);
    assert!(sim(&mut h).instruct.pending.is_some(), "held");
    hold(&mut h, Key::Enter, 1.5);
    assert_untouched(&mut h, "the answering Enter held", &before);
    h.frame(vec![enter(false, false)]);
    h.wait(0.2);
    assert_untouched(&mut h, "its release", &before);
    tap(&mut h);
    h.wait(0.3);
    assert_deployed(&mut h, "a new press", before.0, &latched());
}

#[test]
fn a_press_in_the_first_half_second_after_the_change_arrived_does_not_deploy_and_one_after_does() {
    let mut h = held(0.0);
    let before = snapshot(&mut h);
    focus_field(&mut h);
    // The click took 4 frames (0.07 s); a press now and one at about 0.3 s.
    tap(&mut h);
    assert_untouched(&mut h, "Enter at about 0.1 s", &before);
    h.wait(0.1);
    tap(&mut h);
    assert_untouched(&mut h, "Enter at about 0.35 s", &before);
    assert!(sim(&mut h).instruct.pending.is_some(), "still held");
    h.wait(0.3);
    tap(&mut h);
    h.wait(0.3);
    assert_deployed(&mut h, "Enter after the half second", before.0, &latched());
}

#[test]
fn a_repeat_with_no_new_press_never_deploys() {
    let mut h = held(ARM + 0.3);
    let before = snapshot(&mut h);
    for _ in 0..30 {
        h.frame(vec![enter(true, true)]);
        h.frame(vec![]);
    }
    h.frame(vec![enter(false, false)]);
    h.wait(0.2);
    assert_untouched(&mut h, "repeats alone", &before);
    // Control: the next new press, in the same state, does deploy.
    tap(&mut h);
    h.wait(0.3);
    assert_deployed(&mut h, "the new press after the repeats", before.0, &latched());
}

/// Control for a guard: in a fresh page with the latched change held past
/// the half second, Enter in the empty box deploys it.
fn control_enter_deploys(what: &str) {
    let mut h = held(ARM + 0.3);
    let before = versions(&mut h);
    focus_field(&mut h);
    assert!(sim(&mut h).instruct.draft.is_empty(), "{what}: the box is empty");
    tap(&mut h);
    h.wait(0.3);
    assert_deployed(&mut h, what, before, &latched());
}

// ======================================================================
// Enter's other owners
// ======================================================================

#[test]
fn text_typed_in_the_box_is_sent_by_enter_and_nothing_is_deployed() {
    let mut h = held(ARM + 0.3);
    let before = snapshot(&mut h);
    focus_field(&mut h);
    h.frame(vec![Event::Text("Make the lamp blink.".into())]);
    h.frame(vec![]);
    let n = sim(&mut h).link.sent.len();
    tap(&mut h);
    assert_eq!(sim(&mut h).link.sent.len(), n + 1, "the text was sent");
    let body = sim(&mut h).link.sent.last().unwrap().1.body.clone();
    assert!(body.contains("Make the lamp blink."), "{body}");
    assert_untouched(&mut h, "Enter with text in the box", &before);
    control_enter_deploys("control: Enter in the empty box");
}

#[test]
fn with_a_question_open_enter_answers_and_does_not_deploy_the_held_change() {
    let mut h = asking_page();
    send_with_enter_down(&mut h, INSTRUCTION);
    h.frame(vec![enter(false, false)]);
    h.wait(0.1);
    question_arrives(&mut h, vec![]);
    h.wait(0.1);
    // The change arrives while the question is still open.
    change_arrives(&mut h, &latched_answer(), vec![]);
    assert!(sim(&mut h).instruct.pending.is_some(), "held");
    h.wait(ARM + 0.3);
    assert!(card_open(&mut h), "the question is still open");
    let before = snapshot(&mut h);
    tap(&mut h);
    assert_eq!(
        sim(&mut h).card.as_ref().and_then(|c| c.picked),
        Some(0),
        "Enter answered"
    );
    h.wait(0.3);
    assert_untouched(&mut h, "Enter on an open question", &before);
    control_enter_deploys("control: Enter with no question open");
}

#[test]
fn with_a_menu_open_or_the_agent_working_enter_does_not_deploy() {
    // A menu.
    let mut h = held(ARM + 0.3);
    let before = snapshot(&mut h);
    h.press("bar menu");
    h.wait(0.2);
    assert!(h.has("bar file") || h.has("bar view"), "the menu is open");
    tap(&mut h);
    h.wait(0.2);
    assert_untouched(&mut h, "Enter with the menu open", &before);
    control_enter_deploys("control: Enter with no menu open");

    // The Agent at work, an edit by hand waiting to be deployed.
    let mut h = plain_page();
    let mark = type_in_editor(&mut h);
    sim(&mut h).instruct.draft = "comment it".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert!(sim(&mut h).instruct.busy(), "the Agent works");
    h.wait(ARM + 0.3);
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.2);
    assert!(
        !running(&mut h).contains(mark),
        "Enter while the Agent works deployed the edit"
    );
}

// ======================================================================
// The button
// ======================================================================

#[test]
fn a_click_on_deploy_with_a_change_held_applies_it_as_a_version_and_runs_it() {
    let mut h = held(ARM + 0.2);
    let before = versions(&mut h);
    // One button at the row's end, and no Apply tick while the arrow can
    // apply (docs/UI.md, Nick 2026-12-05: "even having 2 to me is tacky";
    // it replaced "Apply by itself stays the tick").
    assert!(!h.has("agent apply"), "no Apply tick beside the arrow");
    assert!(!h.has("agent send"), "no Send beside the arrow");
    h.press("agent deploy");
    h.wait(0.3);
    assert_deployed(&mut h, "the click", before, &latched());
}

/// With nothing to deploy (what is open runs, nothing held), the row's one
/// button is Send: no gray arrow beside it any more (docs/UI.md, Nick
/// 2026-12-05: "even having 2 to me is tacky"). Send with the box empty
/// and Enter in it change nothing.
#[test]
fn with_nothing_to_deploy_the_row_shows_send_alone_and_nothing_is_deployed() {
    let mut h = plain_page();
    h.wait(0.5);
    assert!(h.has("agent send"), "Send is there");
    assert!(!h.has("agent deploy"), "no arrow with nothing to deploy");
    assert!(!h.has("agent stop"), "nor Stop");
    let before = snapshot(&mut h);
    let sent = sim(&mut h).link.sent.len();
    h.press("agent send");
    h.wait(0.3);
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.3);
    assert_untouched(&mut h, "Send and Enter with the box empty", &before);
    assert_eq!(sim(&mut h).link.sent.len(), sent, "nothing was sent");
    assert!(!h.has("agent deploy"), "still no arrow");
}

#[test]
fn tab_to_deploy_then_enter_or_space_deploys_and_follows_the_new_press_rule() {
    for key in [Key::Enter, Key::Space] {
        // Too soon: the keyboard reaches the button inside the half second.
        let mut h = held(0.0);
        let arrived = h.time;
        let before = snapshot(&mut h);
        tab_onto(&mut h, "agent deploy");
        let age = h.time - arrived;
        assert!(
            age < ARM - 0.06,
            "{key:?}: the test ran inside the half second: {age:.2} s"
        );
        tap_key(&mut h, key);
        assert_untouched(
            &mut h,
            &format!("{key:?} on the button early ({age:.2})"),
            &before,
        );

        // Pressed inside the half second and held across it: never; its
        // release neither; a new press after it does.
        let mut h = held(0.0);
        let arrived = h.time;
        let before = snapshot(&mut h);
        tab_onto(&mut h, "agent deploy");
        let age = h.time - arrived;
        assert!(
            age < ARM - 0.06,
            "{key:?}: pressed inside the half second: {age:.2} s"
        );
        h.frame(vec![key_ev(key, true, false, Modifiers::NONE)]);
        hold(&mut h, key, 1.5);
        assert_untouched(&mut h, &format!("{key:?} held across the half second"), &before);
        h.frame(vec![key_ev(key, false, false, Modifiers::NONE)]);
        h.wait(0.2);
        assert_untouched(&mut h, &format!("{key:?} released on the button"), &before);
        assert!(
            focused_on(&h, "agent deploy"),
            "{key:?}: the keyboard is still on Deploy"
        );
        tap_key(&mut h, key);
        h.wait(0.3);
        assert_deployed(
            &mut h,
            &format!("{key:?}: the press after the release"),
            before.0,
            &latched(),
        );

        // A new press, armed: applies and deploys.
        let mut h = held(ARM + 0.3);
        let before = versions(&mut h);
        tab_onto(&mut h, "agent deploy");
        tap_key(&mut h, key);
        h.wait(0.3);
        assert_deployed(&mut h, &format!("{key:?} on the button"), before, &latched());
    }
}

// ======================================================================
// What is not deployable
// ======================================================================

/// [`too_big_steps`](super::too_big_steps)'s plan: three steps of notes.
fn noted(n: usize) -> String {
    use std::fmt::Write as _;
    let notes = (0..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    LAMP.replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"))
}

/// Steps write themselves (Nick, 2026-12-05), each a version that runs at
/// once, as Apply does in the simulation (docs/UI.md, "Apply writes it as
/// before: in the simulation one revision that runs at once"). While
/// steps are still to come the row's one button is Stop, never the green
/// arrow, and Enter in the empty box adds nothing. After the last step
/// the result already runs: nothing waits for a run, so the row shows
/// Send alone and Enter in the empty box runs nothing new.
#[test]
fn a_plan_with_steps_to_come_shows_no_arrow_and_each_step_runs_as_it_is_written() {
    let mut h = plain_page();
    let answer = |code: &str| format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows());
    focus_field(&mut h);
    h.frame(vec![Event::Text("add thirty-one notes before the end".into())]);
    h.press("agent send");
    h.frame(vec![]);
    reply(sim(&mut h), &answer(&noted(31)));
    h.wait(0.3);
    reply(
        sim(&mut h),
        "1. Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.\n2. Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.\n3. Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.\n",
    );
    h.wait(0.3);
    let before = versions(&mut h);
    for (k, n) in [(1, 10), (2, 20)] {
        reply(sim(&mut h), &answer(&noted(n)));
        h.wait(ARM + 0.3);
        assert_eq!(main_st(&mut h), noted(n), "step {k} written with no press");
        assert_eq!(versions(&mut h), before + k, "step {k} is a version");
        assert_eq!(running(&mut h), noted(n), "step {k} runs at once, as Apply");
        assert!(sim(&mut h).instruct.pending.is_none(), "step {k}: nothing held");
        let (end, _) = end_button(&h, &format!("step {k} written"));
        assert_eq!(
            end, "agent stop",
            "step {k} written, more to come: Stop, no arrow"
        );
        focus_field(&mut h);
        tap(&mut h);
        h.wait(0.3);
        assert_eq!(versions(&mut h), before + k, "step {k}: Enter adds no version");
        assert_eq!(main_st(&mut h), noted(n), "step {k}: Enter changes nothing");
    }
    reply(sim(&mut h), &answer(&noted(31)));
    h.wait(ARM + 0.3);
    assert_eq!(main_st(&mut h), noted(31), "the last step written");
    assert_eq!(versions(&mut h), before + 3);
    assert_eq!(running(&mut h), noted(31), "and running");
    let (end, _) = end_button(&h, "after the last step");
    assert_eq!(end, "agent send", "nothing waits for a run: Send alone");
    let snap = snapshot(&mut h);
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.3);
    assert_untouched(&mut h, "Enter after the last step", &snap);
}

/// A step written whole over the cap (its checked answer could not be made
/// smaller, Nick 2026-12-04) with steps to come is a step like any other:
/// written as it came, no arrow while step 3 is asked, and Enter in the
/// empty box adds nothing.
#[test]
fn a_step_written_whole_with_steps_to_come_shows_no_arrow_and_enter_adds_nothing() {
    let mut h = plain_page();
    let answer = |code: &str| format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows());
    let steps = [
        "Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.",
        "Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.",
        "Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.",
    ];
    focus_field(&mut h);
    h.frame(vec![Event::Text("add thirty-one notes before the end".into())]);
    h.press("agent send");
    h.frame(vec![]);
    reply(sim(&mut h), &answer(&noted(31)));
    h.wait(0.3);
    reply(
        sim(&mut h),
        &format!("1. {}\n2. {}\n3. {}\n", steps[0], steps[1], steps[2]),
    );
    h.wait(0.3);
    reply(sim(&mut h), &answer(&noted(10)));
    h.wait(0.3);
    assert_eq!(main_st(&mut h), noted(10), "step 1 written");
    // Step 2 over the cap (31 lines more), its split the one step again:
    // written whole.
    reply(sim(&mut h), &answer(&noted(41)));
    h.wait(0.3);
    reply(sim(&mut h), &format!("1. {}\n", steps[1]));
    h.wait(ARM + 0.3);
    assert_eq!(main_st(&mut h), noted(41), "step 2 written whole");
    assert!(sim(&mut h).instruct.pending.is_none(), "nothing held");
    let (end, _) = end_button(&h, "step 3 asked");
    assert_eq!(end, "agent stop", "Stop while step 3 is asked, no arrow");
    let v = versions(&mut h);
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.3);
    assert_eq!(
        versions(&mut h),
        v,
        "Enter adds no version while steps are to come"
    );
    assert_eq!(main_st(&mut h), noted(41), "nothing more written");
}

#[test]
fn a_refused_change_is_red_and_not_deployable() {
    let mut h = plain_page();
    let before = snapshot(&mut h);
    let broken = crate::instruct_tests::st(&commented().replace("lamp := start;", "lamp := start +;"));
    focus_field(&mut h);
    h.frame(vec![Event::Text("say why the lamp is on".into())]);
    h.press("agent send");
    h.frame(vec![]);
    for _ in 0..3 {
        reply(sim(&mut h), &broken);
        h.wait(0.2);
    }
    assert!(!sim(&mut h).instruct.busy());
    h.wait(ARM + 0.3);
    assert!(!h.drew("Warning:"), "a refusal is not a warning");
    if h.has("agent deploy") {
        let fill = fill_of(&h.shapes, h.rect("agent deploy"));
        assert!(fill.is_none_or(|c| !is_green(c)), "Deploy is off: {fill:?}");
        h.press("agent deploy");
        h.wait(0.3);
    }
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.3);
    assert_untouched(&mut h, "a refused change", &before);
}

// ======================================================================
// Checks that did not pass: a warning that says it can be deployed
// ======================================================================

/// The plain page with the commented lamp held, `fails` of its own
/// scenarios failing, and the half second past.
fn held_red(fails: usize) -> Harness {
    held_red_at(fails, true)
}

fn held_red_at(fails: usize, agent_right: bool) -> Harness {
    let mut h = plain_page_at(agent_right);
    focus_field(&mut h);
    h.frame(vec![Event::Text("say why the lamp is on".into())]);
    h.press("agent send");
    h.frame(vec![]);
    let red = red_answer(fails);
    for _ in 0..3 {
        reply(sim(&mut h), &red);
        h.wait(0.2);
    }
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "held with checks that did not pass: {:?}",
        sim(&mut h).instruct.outcome
    );
    h.wait(ARM + 0.3);
    h
}

#[test]
fn a_change_whose_checks_did_not_pass_reads_as_a_warning_that_says_it_can_be_applied_and_deployed() {
    let h = held_red(1);
    assert!(h.has("agent pending checks"), "the one-line warning is there");
    let line = text_in(&h, "agent pending checks");
    assert!(line.starts_with("Warning:"), "it reads as a warning: {line:?}");
    assert!(
        line.to_lowercase().contains("can still apply and deploy"),
        "it says the change can still be applied and deployed: {line:?}"
    );
    // In the warning ink.
    let inks: Vec<Color32> = texts(&h)
        .into_iter()
        .filter(|(t, _, _)| t.starts_with("Warning:"))
        .map(|(_, c, _)| c)
        .collect();
    assert!(
        !inks.is_empty() && inks.iter().all(|c| is_amber(*c)),
        "amber: {inks:?}"
    );
    // The warning sits above the held change's buttons (Show Changes and
    // Discard; the green arrow applies, so no Apply tick: Nick
    // 2026-12-05), the checks under them.
    assert!(!h.has("agent apply"), "no Apply tick while the arrow can apply");
    let (warn, buttons) = (h.rect("agent pending checks"), h.rect("agent discard"));
    assert!(warn.bottom() <= buttons.top() + 1.0, "{warn:?} above {buttons:?}");
    assert!(h.has("agent pending check list"), "the checks are listed");
    let list = h.rect("agent pending check list");
    assert!(
        list.top() >= buttons.bottom() - 1.0,
        "the list {list:?} under {buttons:?}"
    );
    // Deploy is on, and green.
    let fill = fill_of(&h.shapes, h.rect("agent deploy"));
    assert!(fill.is_some_and(is_green), "Deploy is on for it: {fill:?}");
}

/// At window heights where a held change that passed shows its buttons
/// inside the answer area, one whose checks did not pass does too, at the
/// right pane's default width and in the left pane, and the green arrow
/// that applies it (no Apply tick since Nick 2026-12-05) is in the window
/// and works.
#[test]
fn a_long_check_list_never_pushes_the_held_changes_buttons_or_the_arrow_out_of_view() {
    for agent_right in [true, false] {
        for height in [super::TALL_H, 900.0] {
            for fails in [1, 6] {
                let what = format!("{height} pt tall, {fails} checks, Agent right {agent_right}");
                let mut h = held_red_at(fails, agent_right);
                h.size.y = height;
                h.wait(0.4);
                assert!(!h.has("agent apply"), "{what}: no Apply tick");
                assert!(h.has("agent discard"), "{what}: Discard is drawn");
                let (discard, area) = (h.rect("agent discard"), h.rect("agent answer area"));
                assert!(
                    area.contains_rect(discard),
                    "{what}: Discard {discard:?} is in view in the answer area {area:?}"
                );
                if h.has("agent pending check list") {
                    let list = h.rect("agent pending check list");
                    assert!(
                        list.top() >= discard.bottom() - 1.0,
                        "{what}: the list {list:?} is under Discard {discard:?}"
                    );
                }
                let window = Rect::from_min_size(egui::Pos2::ZERO, h.size);
                let arrow = h.rect("agent deploy");
                assert!(
                    window.contains_rect(arrow),
                    "{what}: the arrow {arrow:?} is in the window"
                );
                // And it works from there.
                let before = versions(&mut h);
                h.apply_by_arrow();
                h.wait(0.3);
                assert_eq!(versions(&mut h), before + 1, "{what}: the arrow applied");
            }
        }
    }
}

#[test]
fn a_change_whose_checks_did_not_pass_is_deployed_by_enter_or_the_button() {
    for by_enter in [true, false] {
        let mut h = held_red(1);
        let before = versions(&mut h);
        if by_enter {
            focus_field(&mut h);
            tap(&mut h);
        } else {
            h.press("agent deploy");
        }
        h.wait(0.3);
        assert_deployed(
            &mut h,
            if by_enter { "Enter" } else { "the button" },
            before,
            &commented(),
        );
    }
}

#[test]
fn after_apply_of_a_change_whose_checks_did_not_pass_the_status_is_a_warning_it_can_be_deployed() {
    let mut h = held_red(1);
    h.apply_by_arrow();
    h.wait(0.3);
    let needle = "Warning: the change is in the program and can be deployed";
    let found: Vec<(String, Color32)> = texts(&h)
        .into_iter()
        .filter(|(t, _, _)| t.starts_with(needle))
        .map(|(t, c, _)| (t, c))
        .collect();
    assert!(
        !found.is_empty(),
        "the status line starts {needle:?}: {:?}",
        sim(&mut h).instruct.outcome.as_ref().map(|o| o.status.clone())
    );
    assert!(
        found.iter().all(|(_, c)| is_amber(*c)),
        "in the warning ink: {found:?}"
    );
}

// ======================================================================
// Layout and colour
// ======================================================================

/// The one button at the Describe row's right end: Stop while the Agent
/// works, the green arrow, or Send; never two of them (docs/UI.md, Nick
/// 2026-12-05: "even having 2 to me is tacky"). Its key and place.
fn end_button(h: &Harness, what: &str) -> (&'static str, Rect) {
    let drawn: Vec<(&'static str, Rect)> = ["agent stop", "agent deploy", "agent send"]
        .into_iter()
        .filter_map(|k| h.app.chrome.rect(k).map(|r| (k, r)))
        .collect();
    assert_eq!(
        drawn.len(),
        1,
        "{what}: exactly one of Stop, the arrow and Send: {drawn:?}"
    );
    drawn[0]
}

/// The controls drawn in the Describe row (the band of its end button),
/// but the box.
fn row(h: &Harness) -> Vec<(String, Rect)> {
    let (_, end) = end_button(h, "the row");
    h.app
        .chrome
        .hits
        .iter()
        .filter(|(k, r)| {
            k.starts_with("agent ")
                && k != "agent instruction"
                && r.center().y > end.top()
                && r.center().y < end.bottom()
        })
        .cloned()
        .collect()
}

fn assert_row_fits(h: &Harness, what: &str) {
    let field = h.rect("agent instruction");
    let r = row(h);
    for (i, (a, ra)) in r.iter().enumerate() {
        assert!(
            ra.left() >= field.left() - 1.0 && ra.right() <= field.right() + 1.0,
            "{what}: {a} {ra:?} inside the box's width {field:?}"
        );
        for (b, rb) in &r[i + 1..] {
            assert!(
                ra.intersect(*rb).width() <= 1.0,
                "{what}: {a} {ra:?} overlaps {b} {rb:?}"
            );
        }
    }
    let (key, end) = end_button(h, what);
    assert!(
        (end.right() - field.right()).abs() <= 4.0,
        "{what}: {key} at the right end: {end:?} {field:?}"
    );
}

#[test]
fn the_describe_row_fits_either_pane_at_its_default_width() {
    for agent_right in [true, false] {
        let side = if agent_right { "right" } else { "left" };
        let mut h = plain_page_at(agent_right);
        let width = |h: &Harness| {
            let s = h.app.chrome.sizes;
            if agent_right { s.right } else { s.left }.expect("the pane is open")
        };
        let w = width(&h);
        if agent_right {
            assert!(
                (w - PANEL_W).abs() <= 1.0,
                "the right pane opens at its default width: {w}"
            );
        }
        let fits = |h: &Harness, what: &str| {
            assert_row_fits(h, &format!("{side}: {what}"));
            let now = width(h);
            assert!(
                (now - w).abs() <= 1.0,
                "{side}: {what}: the pane is {now} pt wide, it was {w}"
            );
        };
        fits(&h, "at rest");
        send_with_enter_down(&mut h, INSTRUCTION);
        h.frame(vec![enter(false, false)]);
        change_arrives(&mut h, &latched_answer(), vec![]);
        h.wait(0.2);
        fits(&h, "a change held");
        h.apply_by_arrow();
        h.wait(0.3);
        let names: Vec<String> = row(&h).into_iter().map(|(k, _)| k).collect();
        assert!(names.len() >= 5, "{side}: five buttons share the row: {names:?}");
        fits(&h, "after the arrow");
        focus_field(&mut h);
        h.frame(vec![Event::Text("reword it".into())]);
        h.frame(vec![]);
        fits(&h, "typed");
        h.press("agent send");
        h.frame(vec![]);
        fits(&h, "while the Agent works");
        reply(
            sim(&mut h),
            &crate::instruct_tests::st(&latched().replace("END_PROGRAM", "(* x *)\nEND_PROGRAM")),
        );
        for k in 0..6 {
            h.wait(0.1);
            fits(&h, &format!("a second change held, frame {k}"));
        }
    }
}

#[test]
fn deploy_is_green_when_there_is_something_to_deploy_and_send_stays_yellow() {
    let mut h = held(ARM + 0.2);
    // Several frames: the pulse may change its shade, never its hue.
    for _ in 0..10 {
        let fill = fill_of(&h.shapes, h.rect("agent deploy"));
        assert!(fill.is_some_and(is_green), "Deploy is green: {fill:?}");
        assert!(!fill.is_some_and(is_yellow), "not yellow: {fill:?}");
        h.wait(0.1);
    }
    let d = h.rect("agent deploy");
    assert_eq!(end_button(&h, "held").0, "agent deploy", "the arrow alone");
    // Typing turns the arrow back into Send, yellow and at the arrow's
    // height and place (docs/UI.md, Nick 2026-12-05).
    focus_field(&mut h);
    h.frame(vec![Event::Text("x".into())]);
    h.frame(vec![]);
    assert_eq!(end_button(&h, "typed").0, "agent send", "Send alone once typed");
    let send = fill_of(&h.shapes, h.rect("agent send"));
    assert!(send.is_some_and(is_yellow), "Send stays yellow: {send:?}");
    let s = h.rect("agent send");
    assert!(
        (s.height() - d.height()).abs() <= 1.0,
        "at Send's height: {s:?} {d:?}"
    );
    assert!(
        (s.right() - d.right()).abs() <= 1.0,
        "in the arrow's place at the row's end: {s:?} {d:?}"
    );
    // Emptied again: the arrow is back.
    h.frame(vec![key_ev(Key::Backspace, true, false, Modifiers::NONE)]);
    h.frame(vec![key_ev(Key::Backspace, false, false, Modifiers::NONE)]);
    h.frame(vec![]);
    assert!(sim(&mut h).instruct.draft.is_empty(), "the box is empty");
    assert_eq!(end_button(&h, "emptied").0, "agent deploy", "the arrow is back");
}

/// The Code header's Deploy is green with an edit to deploy, and so is
/// the row's arrow, which then stands alone at the row's end.
#[test]
fn the_code_headers_deploy_is_green_with_an_edit_to_deploy() {
    let mut h = plain_page();
    h.app.chrome.show(crate::editor::Pane::Code);
    h.wait(0.5);
    assert!(h.has("code deploy"));
    assert_eq!(
        end_button(&h, "at rest").0,
        "agent send",
        "nothing to deploy: Send"
    );
    type_in_editor(&mut h);
    h.wait(0.6);
    assert_eq!(
        end_button(&h, "an edit").0,
        "agent deploy",
        "an edit waits: the arrow"
    );
    for k in ["code deploy", "agent deploy"] {
        let c = fill_of(&h.shapes, h.rect(k));
        assert!(
            c.is_some_and(is_green),
            "{k}: green with an edit to deploy: {c:?}"
        );
        assert!(!c.is_some_and(is_yellow), "{k}: not yellow: {c:?}");
    }
}

// ======================================================================
// Review round 1 (2026-12-03): Deploy goes on only from a change that was
// written, and only says it can deploy where it does
// ======================================================================

/// What the page's Messages log gained since it held `from` lines.
fn logged_since(h: &mut Harness, from: usize) -> Vec<String> {
    sim(h).log.iter().skip(from).map(|m| m.text.clone()).collect()
}

/// docs/UI.md "Apply refuses if the file changed since Send", and Deploy
/// with a change held is Apply then deploy: when the Apply part is
/// refused, nothing is deployed either. The edit by hand stays in the
/// file, is not run, and no version is added; the tab says nothing was
/// applied.
#[test]
fn after_an_edit_by_hand_since_send_deploy_or_enter_applies_nothing_and_deploys_nothing() {
    for by_enter in [false, true] {
        let what = if by_enter {
            "Enter in the empty box"
        } else {
            "a click on Deploy"
        };
        let mut h = held(ARM + 0.3);
        let ran = running(&mut h);
        let mark = type_in_editor(&mut h);
        h.wait(ARM + 0.2);
        assert!(sim(&mut h).instruct.pending.is_some(), "{what}: still held");
        let (revs, edited) = (versions(&mut h), main_st(&mut h));
        let logs = sim(&mut h).log.len();
        if by_enter {
            focus_field(&mut h);
            assert!(sim(&mut h).instruct.draft.is_empty(), "{what}: the box is empty");
            tap(&mut h);
        } else {
            h.press("agent deploy");
        }
        h.wait(0.4);
        let said = logged_since(&mut h, logs);
        assert_eq!(versions(&mut h), revs, "{what}: no version was added: {said:?}");
        assert_eq!(main_st(&mut h), edited, "{what}: the edit by hand stands");
        assert!(
            !running(&mut h).contains(mark),
            "{what}: the edit by hand was deployed: {said:?}"
        );
        assert_eq!(running(&mut h), ran, "{what}: the page runs what it ran");
        assert!(
            !said.iter().any(|m| m.starts_with("Deployed")),
            "{what}: a deploy was logged: {said:?}"
        );
        let notice = sim(&mut h).notice.clone().unwrap_or_default();
        assert!(
            !notice.contains("is running in this page"),
            "{what}: the page says something runs: {notice:?}"
        );
        h.frame(vec![]);
        let tab = text_in(&h, "agent answer area").to_lowercase();
        assert!(
            tab.contains("nothing was applied") || tab.contains("not applied"),
            "{what}: the tab says the change was not applied: {tab:?}"
        );
    }
}

/// A new program from the Agent asks for its project's name before it is
/// anywhere (docs/UI.md, "a new project ... written once"). While that
/// is asked, nothing deploys it: what is open is not run again and the
/// name is still asked.
#[test]
fn a_new_program_waiting_for_its_name_is_not_deployed_and_what_is_open_is_not_redeployed() {
    let mut h = plain_page();
    sim(&mut h).open_project("blink");
    h.wait(0.3);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    focus_field(&mut h);
    h.frame(vec![Event::Text("make a lamp that latches".into())]);
    h.press("agent send");
    h.frame(vec![]);
    for _ in 0..3 {
        if !sim(&mut h).instruct.busy() {
            break;
        }
        reply(sim(&mut h), &latched_answer());
        h.wait(0.2);
    }
    assert!(sim(&mut h).program_name.is_some(), "the name is asked");
    h.wait(ARM + 0.3);
    let (ran, logs) = (running(&mut h), sim(&mut h).log.len());
    // While the name is asked the row's one button is Stop: no arrow to
    // press (docs/UI.md, Nick 2026-12-05), and Enter in the box deploys
    // nothing.
    assert_eq!(end_button(&h, "naming").0, "agent stop", "Stop, no arrow");
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.4);
    let said = logged_since(&mut h, logs);
    assert!(
        !said.iter().any(|m| m.starts_with("Deployed")),
        "a deploy was logged before the name: {said:?}"
    );
    assert_eq!(running(&mut h), ran, "what is open was not run again");
    assert!(sim(&mut h).program_name.is_some(), "the name is still asked");
}

/// docs/help/agent.md (2026-12-05): "A step that fails its checks is
/// tried again by itself. If it fails a second time the plan stops
/// there". Step 1's own scenario fails every try, its retry's too: it is
/// not written and not held, the plan ends with nothing done, the row
/// shows no green arrow, nothing on the page promises a deploy, and Enter
/// deploys nothing.
#[test]
fn a_step_whose_checks_do_not_pass_twice_ends_the_plan_and_promises_no_deploy() {
    let mut h = plain_page();
    let answer = |code: &str| format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows());
    focus_field(&mut h);
    h.frame(vec![Event::Text("add thirty-one notes before the end".into())]);
    h.press("agent send");
    h.frame(vec![]);
    reply(sim(&mut h), &answer(&noted(31)));
    h.wait(0.3);
    reply(
        sim(&mut h),
        "1. Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.\n2. Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.\n3. Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.\n",
    );
    h.wait(0.3);
    let before = snapshot(&mut h);
    // Step 1, with a scenario of its own that fails.
    let red = answer_with(&noted(10), &[off("off_0", false)]);
    for _ in 0..2 * (usize::from(crate::verify::RETRIES) + 1) {
        reply(sim(&mut h), &red);
        h.wait(0.2);
    }
    h.wait(ARM + 0.3);
    assert!(
        !sim(&mut h).instruct.busy() && !h.has("agent run steps"),
        "the plan ends, not paused: {:?}",
        sim(&mut h).instruct.outcome
    );
    assert!(sim(&mut h).instruct.pending.is_none(), "nothing is held");
    assert_untouched(&mut h, "a step whose checks did not pass", &before);
    assert!(!h.has("agent deploy"), "no green arrow: nothing was done");
    let page: String = texts(&h)
        .into_iter()
        .map(|t| t.0)
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    assert!(
        !page.contains("can be deployed"),
        "nothing promises a deploy: {page}"
    );
    focus_field(&mut h);
    tap(&mut h);
    h.wait(0.3);
    assert_untouched(&mut h, "Enter after the plan ended", &before);
}

/// docs/UI.md: Deploy is "gray when there is nothing to deploy (in the
/// page: the files are what runs, and the Code header's Deploy is gray
/// with it)". Its tip says there is nothing new and names the shortcut,
/// Ctrl Shift Enter. Any edit that reaches the files turns it green, typed
/// or not, and deploying it makes it gray again.
#[test]
fn the_code_headers_deploy_is_gray_with_nothing_new_and_green_after_any_edit() {
    let mut h = plain_page();
    h.app.chrome.show(crate::editor::Pane::Code);
    h.wait(0.6);
    assert!(h.has("code deploy"));
    let c = fill_of(&h.shapes, h.rect("code deploy"));
    assert!(
        c.is_none_or(|c| !is_green(c)),
        "gray with the files what runs: {c:?}"
    );
    let tip = tip_of(&mut h, "code deploy");
    let low = tip.to_lowercase();
    assert!(
        low.contains("nothing new") || low.contains("nothing to deploy") || low.contains("already runs"),
        "the tip says there is nothing new: {tip:?}"
    );
    assert!(
        tip.contains("Ctrl Shift Enter"),
        "the tip names the shortcut: {tip:?}"
    );

    // An edit that reaches the files without a key typed (as a paste or a
    // restore does): green.
    sim(&mut h)
        .proj
        .current_text_mut()
        .expect("main.st is open")
        .clone_from(&latched());
    h.frame(vec![Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.wait(0.6);
    let c = fill_of(&h.shapes, h.rect("code deploy"));
    assert!(c.is_some_and(is_green), "green with an edit to deploy: {c:?}");

    // Deployed: what runs is the files again, gray again.
    h.press("code deploy");
    h.wait(0.6);
    assert_eq!(running(&mut h), latched(), "the edit runs");
    h.frame(vec![Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.wait(0.3);
    let c = fill_of(&h.shapes, h.rect("code deploy"));
    assert!(c.is_none_or(|c| !is_green(c)), "gray once it runs: {c:?}");
}

// ======================================================================
// A held change can always be applied
// ======================================================================

/// With the box empty the green arrow applies the held change and there is
/// no Apply tick; with any other text in it the button is Send, and the
/// held change shows its Apply tick, which a click, or Tab then Enter or
/// Space, takes (docs/UI.md "One button").
#[test]
fn with_other_text_in_the_box_a_held_change_shows_an_apply_tick_that_applies_it() {
    {
        let h = held(ARM + 0.2);
        assert!(
            h.has("agent deploy") && !h.has("agent apply") && !h.has("agent send"),
            "the box empty: the arrow alone applies"
        );
    }
    for how in ["a click", "Tab, Enter", "Tab, Space"] {
        let mut h = held(ARM + 0.2);
        let before = versions(&mut h);
        sim(&mut h).instruct.draft = "and make the horn blow".into();
        h.frame(vec![]);
        h.wait(0.1);
        assert!(h.has("agent send"), "{how}: other text, so Send");
        assert!(
            h.has("agent apply"),
            "{how}: an Apply control shows for the held change"
        );
        match how {
            "a click" => h.press("agent apply"),
            "Tab, Enter" => {
                tab_onto(&mut h, "agent apply");
                tap_key(&mut h, Key::Enter);
            }
            _ => {
                tab_onto(&mut h, "agent apply");
                tap_key(&mut h, Key::Space);
            }
        }
        h.wait(0.3);
        assert!(
            sim(&mut h).instruct.pending.is_none(),
            "{how}: the change was applied"
        );
        assert_eq!(versions(&mut h), before + 1, "{how}: a version in History");
        assert_eq!(main_st(&mut h), latched(), "{how}: main.st is the change");
    }
}
