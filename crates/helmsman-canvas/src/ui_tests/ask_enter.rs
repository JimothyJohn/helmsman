//! Enter takes the first answer (Nick, 2026-12-01): "the top option should
//! be the most obvious, and recommended choice that they can just hit
//! enter ... after they hit enter to send the agent a message and it
//! responds they can hit enter to answer the top choice and make there an
//! Enter symbol on the top option so they know they can just hit enter to
//! rush through the options".
//!
//! The simulation's question card only: a box page has no question card.
//! Driven through the page with key events as a person meets it, the
//! Agent's and the small model's answers scripted.

use eframe::egui::{self, Event, Key, Modifiers, Rect, Shape, Vec2};

use super::sim_view;

use super::{App, Harness};
use crate::ask::{Card, MAX_ANSWER, MAX_QUESTION, Question, State};
use crate::claude::{Free, Incoming, Takes};
use crate::instruct_tests::{mine, stream};
use crate::playground_view::PlaygroundView;

const INSTRUCTION: &str = "Keep the lamp on once start was pressed.";
const QUESTION: &str = "Q: After a power loss, does the lamp come back on by itself?\nA: Stays off until start is pressed\nA: Comes back on by itself";
const FIRST: &str = "Stays off until start is pressed";
/// A card that has just shown takes no Enter for this long, in page
/// seconds (Nick's rule, 2026-12-01); a click answers at any time.
const ARM: f64 = 0.5;

/// The page on project `mine`, a free chat serving `ask`, the Agent tab at
/// the right pane's default width.
fn page() -> Harness {
    page_at(true)
}

/// [`page`], the Agent docked in the right pane (`true`) or the left.
fn page_at(agent_right: bool) -> Harness {
    let mut v = mine();
    v.chat.receive(Incoming::Proxy(false));
    v.chat.set_free_base("https://relay.example");
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    v.chat.receive(Incoming::Free(Free::Open));
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, agent_right);
    if !h.has("agent instruction") {
        h.press(if agent_right { "tab claude" } else { "pane claude" });
    }
    h.wait(0.3);
    h
}

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

fn enter(pressed: bool, repeat: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat,
        modifiers,
    }
}

/// One new press of Enter and its release, in two frames.
fn tap(h: &mut Harness) {
    h.frame(vec![enter(true, false, Modifiers::NONE)]);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.1);
}

/// The instruction typed and sent with Enter, the key still down (no
/// release yet): what the engineer's finger is doing when the question
/// arrives.
fn send_with_enter_held(h: &mut Harness) {
    sim(h).instruct.draft = INSTRUCTION.into();
    h.frame(vec![]);
    let field = h.rect("agent instruction");
    h.click(field.center());
    h.frame(vec![enter(true, false, Modifiers::NONE)]);
    assert_eq!(sim(h).link.sent.len(), 1, "{:?}", sim(h).instruct.outcome);
}

/// The small model answers its request in flight with `text`; the key
/// events of the frame are `events`.
fn question_arrives(h: &mut Harness, text: &str, events: Vec<Event>) {
    let (seq, _) = sim(h).side.sent.last().cloned().expect("a question request");
    let v = sim(h);
    v.side.inbox.push(Incoming::Chunk {
        seq,
        text: stream(text),
    });
    v.side.inbox.push(Incoming::End { seq });
    h.frame(events);
}

fn card(h: &mut Harness) -> Card {
    sim(h).card.clone().expect("a card")
}

fn open(h: &mut Harness) -> bool {
    sim(h)
        .card
        .as_ref()
        .is_some_and(|c| c.state == State::Open && c.picked.is_none() && c.shown().is_some())
}

/// What the first answer's resend said, once it went.
fn last_request(h: &mut Harness) -> String {
    sim(h).link.sent.last().expect("a request").1.body.clone()
}

/// A question is under way and open, the Enter that sent the instruction
/// released: the state in which an Enter can answer.
fn open_card() -> Harness {
    open_card_at(true)
}

fn open_card_at(agent_right: bool) -> Harness {
    let mut h = page_at(agent_right);
    send_with_enter_held(&mut h);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.1);
    question_arrives(&mut h, QUESTION, vec![]);
    // Past the half second in which Enter does not answer yet (ARM).
    h.wait(ARM + 0.2);
    assert!(open(&mut h));
    h
}

/// The run failed (the Agent cannot be reached) and the question is still
/// open: the state after the card's bug of 2026-12-01.
fn failed_with_open_card() -> Harness {
    failed_with_open_card_at(true)
}

fn failed_with_open_card_at(agent_right: bool) -> Harness {
    let mut h = open_card_at(agent_right);
    let (seq, _) = sim(&mut h).link.sent.last().cloned().unwrap();
    sim(&mut h).link.inbox.push(Incoming::Unreachable {
        seq,
        why: "offline".into(),
    });
    h.wait(0.5);
    assert!(!sim(&mut h).instruct.busy());
    h
}

// ---- Enter answers ----

#[test]
fn enter_after_the_one_that_sent_the_instruction_picks_the_first_answer() {
    let mut h = open_card();
    let before = sim(&mut h).link.sent.len();
    tap(&mut h);
    let c = card(&mut h);
    assert_eq!(c.picked, Some(0), "the first answer: {c:?}");
    assert_eq!(
        sim(&mut h).link.sent.len(),
        before + 1,
        "sent again with the answer"
    );
    let said = last_request(&mut h);
    assert!(
        said.contains(&format!("the engineer answered: \\\"{FIRST}\\\"")),
        "{said}"
    );
    // Once answered, Enter answers nothing more.
    tap(&mut h);
    tap(&mut h);
    assert_eq!(sim(&mut h).link.sent.len(), before + 1);
    assert_eq!(card(&mut h).picked, Some(0));
}

#[test]
fn the_enter_that_sent_the_instruction_never_answers_the_question_that_comes_after_it() {
    // The key is still down when the question arrives, and it repeats.
    let mut h = page();
    send_with_enter_held(&mut h);
    h.frame(vec![enter(true, true, Modifiers::NONE)]);
    question_arrives(&mut h, QUESTION, vec![enter(true, true, Modifiers::NONE)]);
    for _ in 0..3 {
        h.frame(vec![enter(true, true, Modifiers::NONE)]);
    }
    assert!(open(&mut h), "a held key is not an answer: {:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
    // Released in the very frame the question lands: still not an answer.
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.3);
    assert!(open(&mut h), "{:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
    // A new press is, once the card has been up for a while.
    h.wait(ARM + 0.1);
    tap(&mut h);
    assert_eq!(card(&mut h).picked, Some(0));
    assert_eq!(sim(&mut h).link.sent.len(), 2);

    // The question arrives in the frame the key is released in.
    let mut h = page();
    send_with_enter_held(&mut h);
    question_arrives(&mut h, QUESTION, vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.3);
    assert!(open(&mut h), "{:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
}

#[test]
fn a_key_that_repeats_is_not_an_answer() {
    // Repeat events alone, with no new press among them (the browser
    // gives a key that was down when the window took the focus back).
    let mut h = open_card();
    for _ in 0..5 {
        h.frame(vec![enter(true, true, Modifiers::NONE)]);
    }
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.2);
    assert!(open(&mut h), "{:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
}

#[test]
fn a_key_pressed_before_the_question_came_and_held_while_it_does_is_not_an_answer() {
    let mut h = page();
    send_with_enter_held(&mut h);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.1);
    // Down again, still the question's wait; it arrives with the key down.
    h.frame(vec![enter(true, false, Modifiers::NONE)]);
    question_arrives(&mut h, QUESTION, vec![enter(true, true, Modifiers::NONE)]);
    for _ in 0..5 {
        h.frame(vec![enter(true, true, Modifiers::NONE)]);
    }
    assert!(open(&mut h), "held down through the question: {:?}", card(&mut h));
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.2);
    assert!(open(&mut h), "{:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
    h.wait(ARM + 0.1);
    tap(&mut h);
    assert_eq!(
        card(&mut h).picked,
        Some(0),
        "a new press after the release answers"
    );
}

#[test]
fn enter_with_a_modifier_is_not_an_answer() {
    for (name, mods) in [
        ("Shift", Modifiers::SHIFT),
        ("Ctrl", Modifiers::CTRL),
        ("Alt", Modifiers::ALT),
        ("Command", Modifiers::COMMAND),
        ("Ctrl+Shift", Modifiers::CTRL | Modifiers::SHIFT),
    ] {
        let mut h = open_card();
        h.frame(vec![enter(true, false, mods)]);
        h.frame(vec![enter(false, false, mods)]);
        h.wait(0.2);
        assert!(open(&mut h), "{name}+Enter answered: {:?}", card(&mut h));
        assert_eq!(sim(&mut h).link.sent.len(), 1, "{name}");
    }
}

#[test]
fn enter_in_a_field_with_text_sends_the_text_and_does_not_answer() {
    // The safer of the two: the engineer who typed something means to send
    // it, and an answer taken instead would throw their text away.
    let mut h = failed_with_open_card();
    assert!(
        open(&mut h),
        "the question is still there: {:?}",
        sim(&mut h).card
    );
    sim(&mut h).instruct.draft = "Make the lamp blink.".into();
    h.frame(vec![]);
    let field = h.rect("agent instruction");
    h.click(field.center());
    let before = sim(&mut h).link.sent.len();
    tap(&mut h);
    assert_eq!(sim(&mut h).link.sent.len(), before + 1, "the typed text was sent");
    let said = last_request(&mut h);
    assert!(said.contains("Make the lamp blink."), "{said}");
    assert!(
        !said.contains("the engineer answered"),
        "no answer rode along with it: {said}"
    );
    assert_eq!(
        sim(&mut h).card.as_ref().and_then(|c| c.picked),
        None,
        "no answer was taken"
    );
}

#[test]
fn enter_in_the_empty_field_after_a_failed_run_answers_with_the_first_answer() {
    let mut h = failed_with_open_card();
    let before = sim(&mut h).link.sent.len();
    tap(&mut h);
    assert_eq!(card(&mut h).picked, Some(0));
    assert_eq!(
        sim(&mut h).link.sent.len(),
        before + 1,
        "the instruction goes again"
    );
    let said = last_request(&mut h);
    assert!(said.contains(INSTRUCTION), "{said}");
    assert!(said.contains(FIRST), "{said}");
    assert!(sim(&mut h).instruct.busy());
}

#[test]
fn enter_does_not_answer_while_another_field_or_a_menu_has_the_keyboard() {
    // The versions' search box.
    let mut h = open_card();
    h.press("agent versions");
    h.wait(0.2);
    let find = h.rect("agent versions find");
    h.click(find.center());
    tap(&mut h);
    assert!(
        open(&mut h),
        "Enter in the search box answered: {:?}",
        card(&mut h)
    );
    assert_eq!(sim(&mut h).link.sent.len(), 1);

    // The menu.
    let mut h = open_card();
    h.press("bar menu");
    h.wait(0.2);
    assert!(h.has("bar file") || h.has("bar view"), "the menu is open");
    tap(&mut h);
    assert!(
        open(&mut h),
        "Enter in the open menu answered: {:?}",
        card(&mut h)
    );
    assert_eq!(sim(&mut h).link.sent.len(), 1);

    // The code editor, where Enter is a new line.
    let mut h = open_card();
    h.app.chrome.dock(crate::editor::Pane::Code, false);
    h.app.chrome.show(crate::editor::Pane::Code);
    h.wait(0.3);
    assert!(h.has("agent card"), "the card is beside the editor");
    let before = sim(&mut h).proj.files["main.st"].clone();
    let id = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    tap(&mut h);
    assert!(open(&mut h), "Enter in the editor answered: {:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
    assert_ne!(
        sim(&mut h).proj.files["main.st"],
        before,
        "the editor had the keyboard: Enter was a new line there"
    );
}

// ---- the symbol ----

fn texts(h: &Harness) -> Vec<String> {
    fn walk(s: &Shape, out: &mut Vec<String>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            Shape::Text(t) => out.push(t.galley.job.text.clone()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// What drawing `key`'s tooltip adds to the page: the texts of the frame
/// with the pointer resting on it, less those it had without.
fn tip_of(h: &mut Harness, key: &str) -> Vec<String> {
    h.frame(vec![Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.wait(0.5);
    let mut before = texts(h);
    h.frame(vec![Event::PointerMoved(h.rect(key).center())]);
    h.wait(1.5);
    let mut tip = Vec::new();
    for t in texts(h) {
        if let Some(i) = before.iter().position(|b| *b == t) {
            before.remove(i);
        } else {
            tip.push(t);
        }
    }
    tip
}

/// Ink drawn inside `r`: shapes other than the button's own ground.
fn ink_in(h: &Harness, r: Rect) -> usize {
    fn walk(s: &Shape, r: Rect, n: &mut usize) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, n)),
            Shape::LineSegment { points, .. } if r.contains(points[0]) && r.contains(points[1]) => *n += 1,
            Shape::Path(p) if p.points.first().is_some_and(|q| r.contains(*q)) => *n += 1,
            Shape::Text(t) if r.contains(t.pos) => *n += 1,
            Shape::Mesh(m) if m.vertices.first().is_some_and(|v| r.contains(v.pos)) => *n += 1,
            _ => {}
        }
    }
    let mut n = 0;
    for c in &h.shapes {
        walk(&c.shape, r, &mut n);
    }
    n
}

#[test]
fn only_the_first_answer_wears_the_enter_symbol_and_its_tip_says_enter_picks_it() {
    let mut h = open_card();
    assert!(h.has("agent answer 0") && h.has("agent answer 1"));
    // The symbol: one, inside the first answer's button, with ink in it.
    let sym = h
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k == "agent answer enter")
        .count();
    assert_eq!(sym, 1, "one Enter symbol on the card: {:?}", h.app.chrome.hits);
    let (first, second) = (h.rect("agent answer 0"), h.rect("agent answer 1"));
    let s = h.rect("agent answer enter");
    assert!(
        first.contains_rect(s),
        "the symbol {s:?} is on the first answer {first:?}"
    );
    assert!(
        s.width() >= 8.0 && s.height() >= 8.0,
        "a symbol the eye can find: {s:?}"
    );
    assert!(ink_in(&h, s) > 0, "something is drawn where the symbol is: {s:?}");
    assert!(!second.intersects(s));
    // Tooltips: the first says Enter picks it, the others never mention it.
    let tip = tip_of(&mut h, "agent answer 0").join(" | ");
    assert!(tip.contains("Enter"), "the first answer's tip: {tip}");
    let tip = tip_of(&mut h, "agent answer 1").join(" | ");
    assert!(!tip.contains("Enter"), "the second answer's tip: {tip}");
    // The symbol's own hover says the same.
    let tip = tip_of(&mut h, "agent answer enter").join(" | ");
    assert!(tip.contains("Enter"), "the symbol's tip: {tip}");
}

#[test]
fn three_answers_have_one_symbol_and_an_answered_or_unasked_card_has_none() {
    let mut h = page();
    // While it is asked, nothing is shown.
    sim(&mut h).instruct.draft = INSTRUCTION.into();
    h.frame(vec![]);
    h.click(h.rect("agent instruction").center());
    tap(&mut h);
    assert!(!h.has("agent answer enter"), "no question yet");
    question_arrives(&mut h, "Q: What then?\nA: One\nA: Two\nA: Three", vec![]);
    h.wait(0.2);
    assert!(h.has("agent answer 2"));
    let n = h
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k == "agent answer enter")
        .count();
    assert_eq!(n, 1);
    // Picked with the mouse: the buttons and the symbol are gone.
    h.press("agent answer 1");
    h.wait(0.3);
    assert_eq!(card(&mut h).picked, Some(1));
    assert!(!h.has("agent answer enter") && !h.has("agent answer 0"));
}

/// The card's rects hold inside the page and the panel.
fn fits(h: &Harness, what: &str, panel_width: f32, base: &[(f32, String)]) {
    let c = h.rect("agent card");
    assert!(
        c.width() <= panel_width,
        "{what}: the card is {} pt wide",
        c.width()
    );
    assert!(
        c.right() <= h.size.x + 0.5 && c.left() >= -0.5,
        "{what}: {c:?} off the page"
    );
    for k in [
        "agent question",
        "agent answer 0",
        "agent answer 1",
        "agent answer 2",
        "agent answer enter",
    ] {
        if h.has(k) {
            let r = h.rect(k);
            assert!(
                r.left() >= c.left() - 0.5 && r.right() <= c.right() + 0.5,
                "{what}: {k} {r:?} is inside the card {c:?}"
            );
        }
    }
    // Small text the page had before the card was there is not the card's.
    let extra: Vec<_> = h.small_text().into_iter().filter(|t| !base.contains(t)).collect();
    assert!(extra.is_empty(), "{what}: the card draws small text {extra:?}");
}

#[test]
fn the_card_with_the_symbol_fits_the_panel_at_its_default_width_with_the_longest_answers() {
    let long = |n: usize| {
        "does the motor stay off "
            .repeat(n)
            .chars()
            .take(n)
            .collect::<String>()
    };
    let mut h = page();
    let right = h.rect("right");
    sim(&mut h).instruct.draft = INSTRUCTION.into();
    h.frame(vec![]);
    h.click(h.rect("agent instruction").center());
    tap(&mut h);
    let base = h.small_text();
    sim(&mut h).card = Some(Card {
        question: Some(Question {
            text: long(MAX_QUESTION),
            // One answer with no space in it cannot wrap at a word; the
            // first one is the one with the symbol.
            answers: vec!["W".repeat(MAX_ANSWER), long(MAX_ANSWER), "Short".into()],
        }),
        picked: None,
        state: State::Open,
    });
    h.wait(0.4);
    assert!(h.has("agent answer enter"));
    fits(&h, "unbroken first answer", 236.0, &base);
    let grew = right.left() - h.rect("right").left();
    assert!((0.0..=8.0).contains(&grew), "the right panel grew {grew} pt");
    // The first answer is the long one that wraps; the symbol stays on it.
    sim(&mut h).card = Some(Card {
        question: Some(Question {
            text: long(MAX_QUESTION),
            answers: vec![long(MAX_ANSWER), "W".repeat(MAX_ANSWER), "Short".into()],
        }),
        picked: None,
        state: State::Open,
    });
    h.wait(0.4);
    fits(&h, "wrapping first answer", 236.0, &base);
    let grew = right.left() - h.rect("right").left();
    assert!((0.0..=8.0).contains(&grew), "the right panel grew {grew} pt");
    // A short first answer.
    sim(&mut h).card = Some(Card {
        question: Some(Question {
            text: "Does it restart?".into(),
            answers: vec!["Yes".into(), "No".into()],
        }),
        picked: None,
        state: State::Open,
    });
    h.wait(0.4);
    fits(&h, "short answers", 236.0, &base);
    let (first, s) = (h.rect("agent answer 0"), h.rect("agent answer enter"));
    assert!(first.contains_rect(s));
}

#[test]
fn the_card_with_the_symbol_fits_a_phones_width() {
    for width in [390.0, 360.0, 320.0] {
        let mut h = page();
        // On a phone the right pane is squeezed to a sliver (the field
        // itself is off the page there, with or without a card): the
        // Agent is read in the left pane, which has the room.
        h.app.chrome.dock(crate::editor::Pane::Claude, false);
        h.size = Vec2::new(width, 780.0);
        h.wait(0.4);
        if !h.has("agent instruction") {
            h.press("tab claude");
            h.wait(0.3);
        }
        assert!(
            h.has("agent instruction"),
            "{width}: the Agent tab is on the phone"
        );
        sim(&mut h).instruct.draft = INSTRUCTION.into();
        h.frame(vec![]);
        h.click(h.rect("agent instruction").center());
        tap(&mut h);
        let base = h.small_text();
        sim(&mut h).card = Some(Card {
            question: Some(Question {
                text: "does the motor stay off "
                    .repeat(8)
                    .chars()
                    .take(MAX_QUESTION)
                    .collect(),
                answers: vec![
                    "W".repeat(MAX_ANSWER),
                    "does the motor stay off "
                        .repeat(4)
                        .chars()
                        .take(MAX_ANSWER)
                        .collect(),
                ],
            }),
            picked: None,
            state: State::Open,
        });
        h.wait(0.4);
        assert!(h.has("agent card"), "{width}: the card is on the phone");
        assert!(
            h.has("agent answer enter"),
            "{width}: the Enter symbol is on the first answer"
        );
        fits(&h, &format!("{width} pt"), width, &base);
    }
}

// ---- the recalled instruction (rule A) ----

/// Clicks on the page where nothing takes the keyboard.
fn click_away(h: &mut Harness) {
    h.click(egui::pos2(700.0, 600.0));
    h.wait(0.1);
    assert!(
        h.ctx.memory(egui::Memory::focused).is_none(),
        "nothing has the keyboard"
    );
}

fn focus_field(h: &mut Harness) {
    let field = h.rect("agent instruction");
    h.click(field.center());
    h.wait(0.1);
}

#[test]
fn after_a_failed_run_enter_answers_while_the_field_holds_only_the_recalled_instruction() {
    for focused in [true, false] {
        let mut h = failed_with_open_card();
        assert_eq!(
            sim(&mut h).instruct.draft,
            INSTRUCTION,
            "the failed instruction is back in the field"
        );
        if focused {
            focus_field(&mut h);
        } else {
            click_away(&mut h);
        }
        let before = sim(&mut h).link.sent.len();
        tap(&mut h);
        let what = if focused { "focused" } else { "unfocused" };
        assert_eq!(card(&mut h).picked, Some(0), "{what}: {:?}", card(&mut h));
        assert_eq!(sim(&mut h).link.sent.len(), before + 1, "{what}: sent again once");
        let said = last_request(&mut h);
        assert!(said.contains(FIRST), "{what}: {said}");
        assert_eq!(
            sim(&mut h).instruct.draft,
            "",
            "{what}: the instruction is sent, so it is not in the field as a second copy"
        );
    }
}

#[test]
fn after_a_failed_run_enter_sends_what_the_engineer_edited_or_typed_and_replaces_the_question() {
    for text in [
        format!("{INSTRUCTION} And blink it."),
        "Make the lamp blink.".to_string(),
        INSTRUCTION.to_lowercase(),
    ] {
        let mut h = failed_with_open_card();
        sim(&mut h).instruct.draft.clone_from(&text);
        h.frame(vec![]);
        focus_field(&mut h);
        let before = sim(&mut h).link.sent.len();
        tap(&mut h);
        assert_eq!(
            sim(&mut h).link.sent.len(),
            before + 1,
            "{text}: the text was sent"
        );
        let said = last_request(&mut h);
        assert!(said.contains(text.trim_end_matches('.')), "{text}: {said}");
        assert!(!said.contains("the engineer answered"), "{text}: {said}");
        let c = card(&mut h);
        assert_eq!(c.picked, None, "{text}: no answer taken");
        assert_eq!(
            c.shown(),
            None,
            "{text}: the old question is gone, the new one's is asked"
        );
        assert!(sim(&mut h).instruct.busy());
    }
}

#[test]
fn enter_with_the_keyboard_nowhere_and_text_in_the_field_answers_nothing() {
    // Safer: text in the field means the engineer is composing a new
    // instruction, and an answer sent would be a surprise.
    let mut h = failed_with_open_card();
    sim(&mut h).instruct.draft = "Make the lamp blink.".into();
    h.frame(vec![]);
    click_away(&mut h);
    let before = sim(&mut h).link.sent.len();
    tap(&mut h);
    assert_eq!(card(&mut h).picked, None);
    assert_eq!(sim(&mut h).link.sent.len(), before);
    assert_eq!(
        sim(&mut h).instruct.draft,
        "Make the lamp blink.",
        "the text is kept"
    );
}

// ---- the note under a question whose run has ended ----

/// The Agent answers its request in flight with a change that passes: it
/// is held for Apply.
fn change_arrives(h: &mut Harness) {
    use crate::instruct_tests::{latches, reply};
    let latched = crate::verify_tests::LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    let text = format!("Why: the lamp latches.\n\n```st\n{latched}```\n\n{}", latches());
    reply(sim(h), &text);
    h.wait(0.3);
}

#[test]
fn the_note_shows_only_once_the_run_has_ended_and_fits_the_panel_at_its_default_width() {
    let mut h = open_card();
    let right = h.rect("right");
    assert!(!h.has("agent card note"), "the run is under way: no note");
    let base = h.small_text();

    // Failed.
    let (seq, _) = sim(&mut h).link.sent.last().cloned().unwrap();
    sim(&mut h).link.inbox.push(Incoming::Unreachable {
        seq,
        why: "offline".into(),
    });
    h.wait(0.5);
    assert!(h.has("agent card note"), "the run ended: the note says so");
    assert!(h.drew("You can still answer"));
    assert!(h.drew("The change was not made"));
    let (card_r, note) = (h.rect("agent card"), h.rect("agent card note"));
    assert!(card_r.contains_rect(note), "{note:?} in {card_r:?}");
    assert!(card_r.width() <= 236.0, "{card_r:?}");
    assert!(card_r.bottom() <= super::TALL_H);
    let grew = right.left() - h.rect("right").left();
    assert!((0.0..=8.0).contains(&grew), "the right panel grew {grew} pt");
    let extra: Vec<_> = h.small_text().into_iter().filter(|t| !base.contains(t)).collect();
    assert!(extra.is_empty(), "{extra:?}");

    // Answered: sent again, the run is under way, no note.
    tap(&mut h);
    assert_eq!(card(&mut h).picked, Some(0));
    h.wait(0.3);
    assert!(!h.has("agent card note"), "answered and running: no note");

    // A change held.
    let mut h = open_card();
    change_arrives(&mut h);
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    assert!(open(&mut h), "{:?}", sim(&mut h).card);
    assert!(h.has("agent card note"));
    assert!(h.drew("held change"), "the note says the held change stays");
    let (card_r, note) = (h.rect("agent card"), h.rect("agent card note"));
    assert!(card_r.contains_rect(note) && card_r.width() <= 236.0);
    let grew = right.left() - h.rect("right").left();
    assert!((0.0..=8.0).contains(&grew), "the right panel grew {grew} pt");
}

// ---- whoever had the keyboard at the start of the frame keeps the Enter ----

/// Types `text` into the field `key` and taps Enter; `Some` when the
/// field is on screen.
fn enter_in(h: &mut Harness, key: &str, text: &str) -> Option<()> {
    if !h.has(key) {
        return None;
    }
    let r = h.rect(key);
    h.click(r.center());
    h.frame(vec![Event::Text(text.into())]);
    h.wait(0.1);
    tap(h);
    Some(())
}

#[test]
fn enter_in_a_field_of_the_other_pane_does_that_fields_own_thing_and_answers_nothing() {
    use crate::editor::Pane;
    let mut reached = Vec::new();
    for agent_right in [true, false] {
        // The field's tab goes in the pane the Agent is not in.
        let pane = !agent_right;
        for (which, field, own_action) in [
            (Pane::Io, "start field", true),
            (Pane::Devices, "io search", false),
        ] {
            let mut h = failed_with_open_card_at(agent_right);
            let src = sim(&mut h).session.src.clone();
            sim(&mut h).load(&src, "test");
            h.app.chrome.dock(which, pane);
            h.wait(0.3);
            let tab_key = if which == Pane::Io {
                "tab io"
            } else {
                "pane devices"
            };
            if h.has(tab_key) {
                h.press(tab_key);
            }
            h.wait(0.5);
            assert!(
                open(&mut h),
                "{field}: the card is open to start with: {:?}",
                sim(&mut h).card
            );
            let (agent, start) = (sim(&mut h).link.sent.len(), sim(&mut h).start_link.sent.len());
            if enter_in(&mut h, field, "all inputs off").is_none() {
                continue;
            }
            reached.push((agent_right, field));
            let what = format!(
                "{field}, the Agent docked {}",
                if agent_right { "right" } else { "left" }
            );
            assert!(
                open(&mut h),
                "{what}: Enter in it answered: {:?}",
                sim(&mut h).card
            );
            assert_eq!(sim(&mut h).link.sent.len(), agent, "{what}: a paid run went out");
            if own_action {
                assert_eq!(
                    sim(&mut h).start_link.sent.len(),
                    start + 1,
                    "{what}: the field's own Enter happened"
                );
            }
        }
    }
    assert!(
        reached.contains(&(true, "start field")) && reached.contains(&(false, "start field")),
        "the start-state field is reached on both sides: {reached:?}"
    );
}

#[test]
fn enter_with_a_menu_opened_later_in_the_frame_does_not_answer() {
    for agent_right in [true, false] {
        let mut h = failed_with_open_card_at(agent_right);
        let n = sim_view(&h).diagram().nodes.first().expect("a block").id;
        {
            let v = sim(&mut h).viewer.as_mut().expect("a diagram");
            v.reveal(n);
            v.refit();
        }
        h.frame(vec![]);
        h.frame(vec![]);
        let at = sim_view(&h)
            .block_on_screen(n)
            .expect("the block is drawn")
            .center();
        h.right_click(at);
        h.frame(vec![]);
        assert!(sim(&mut h).dmenu.is_open(), "the diagram's menu is open");
        let before = sim(&mut h).link.sent.len();
        tap(&mut h);
        assert!(
            open(&mut h),
            "Enter with the diagram's menu open answered (Agent {}): {:?}",
            if agent_right { "right" } else { "left" },
            sim(&mut h).card
        );
        assert_eq!(sim(&mut h).link.sent.len(), before);
    }
}

// ---- the half second ----

/// The question has just arrived (the run is under way, the sending
/// Enter released); no time has passed since.
fn just_arrived() -> Harness {
    let mut h = page();
    send_with_enter_held(&mut h);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.1);
    question_arrives(&mut h, QUESTION, vec![]);
    assert!(open(&mut h));
    h
}

#[test]
fn enter_does_not_answer_in_the_first_half_second_and_does_after() {
    let mut h = just_arrived();
    let side_n = sim(&mut h).side.sent.len();
    let (draft, outcome) = (
        sim(&mut h).instruct.draft.clone(),
        sim(&mut h).instruct.outcome.clone(),
    );
    h.wait(0.1);
    tap(&mut h);
    assert!(open(&mut h), "Enter at 0.1 s answered: {:?}", card(&mut h));
    h.wait(0.1);
    tap(&mut h);
    assert!(open(&mut h), "Enter at 0.35 s answered: {:?}", card(&mut h));
    // Nothing else came of those presses.
    assert_eq!(sim(&mut h).link.sent.len(), 1);
    assert_eq!(sim(&mut h).side.sent.len(), side_n);
    assert_eq!(sim(&mut h).instruct.draft, draft);
    assert_eq!(sim(&mut h).instruct.outcome, outcome);
    assert!(sim(&mut h).instruct.busy(), "the run goes on");
    // Past the half second a new press answers.
    h.wait(0.4);
    tap(&mut h);
    assert_eq!(
        card(&mut h).picked,
        Some(0),
        "Enter at 0.75 s: {:?}",
        card(&mut h)
    );
}

#[test]
fn a_click_answers_at_any_time() {
    let mut h = just_arrived();
    h.press("agent answer 1");
    assert_eq!(card(&mut h).picked, Some(1), "{:?}", card(&mut h));
}

#[test]
fn in_the_first_half_second_enter_with_edited_text_still_sends_the_text() {
    let mut h = page();
    send_with_enter_held(&mut h);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.1);
    // The question and the run's failure arrive together.
    let (seq, _) = sim(&mut h).link.sent.last().cloned().unwrap();
    sim(&mut h).link.inbox.push(Incoming::Unreachable {
        seq,
        why: "offline".into(),
    });
    question_arrives(&mut h, QUESTION, vec![]);
    h.wait(0.05);
    assert!(open(&mut h) && !sim(&mut h).instruct.busy());
    sim(&mut h).instruct.draft = "Make the lamp blink.".into();
    h.frame(vec![]);
    focus_field(&mut h);
    let before = sim(&mut h).link.sent.len();
    tap(&mut h);
    assert_eq!(sim(&mut h).link.sent.len(), before + 1, "the text was sent");
    let said = last_request(&mut h);
    assert!(said.contains("Make the lamp blink."), "{said}");
    assert!(!said.contains("the engineer answered"), "{said}");
}

// ---- a key that is held, as the platforms really report it ----

/// `n` frames of a held Enter as eframe delivers it: key-down events with
/// `repeat: false` and no release between them.
fn held(h: &mut Harness, n: usize) {
    for _ in 0..n {
        h.frame(vec![enter(true, false, Modifiers::NONE)]);
    }
}

#[test]
fn an_enter_held_since_the_send_never_answers_however_long_it_is_held() {
    for focus_lost in [false, true] {
        let what = if focus_lost {
            "focus lost and regained"
        } else {
            "held"
        };
        let mut h = page();
        send_with_enter_held(&mut h);
        if focus_lost {
            h.frame(vec![Event::WindowFocused(false)]);
            h.frame(vec![Event::WindowFocused(true)]);
        }
        // The question arrives with the key down, and the key goes on
        // arriving as fresh presses for well over the half second.
        question_arrives(&mut h, QUESTION, vec![enter(true, false, Modifiers::NONE)]);
        held(&mut h, 60);
        assert!(open(&mut h), "{what}: a held key answered: {:?}", card(&mut h));
        assert_eq!(sim(&mut h).link.sent.len(), 1, "{what}");
        // Let go, and press again: that answers.
        h.frame(vec![enter(false, false, Modifiers::NONE)]);
        h.wait(0.1);
        assert!(open(&mut h), "{what}: the release answered");
        tap(&mut h);
        assert_eq!(
            card(&mut h).picked,
            Some(0),
            "{what}: a press after the release answers"
        );
    }
}

#[test]
fn enter_sends_nothing_into_a_project_that_was_replaced_under_the_question() {
    // The same text, so only the generation tells it from the project the
    // question was asked in.
    for agent_right in [true, false] {
        let mut h = failed_with_open_card_at(agent_right);
        let zip = sim(&mut h).proj.zip().expect("a zip").1;
        sim(&mut h).proj.upload("mine.zip", &zip);
        sim(&mut h).proj.replace();
        h.wait(ARM + 0.3);
        let (agent, side_n) = (sim(&mut h).link.sent.len(), sim(&mut h).side.sent.len());
        assert!(
            !open(&mut h),
            "the question went with its project: {:?}",
            sim(&mut h).card
        );
        tap(&mut h);
        tap(&mut h);
        assert_eq!(
            sim(&mut h).link.sent.len(),
            agent,
            "Enter sent into the new project"
        );
        assert_eq!(sim(&mut h).side.sent.len(), side_n);
        assert!(!sim(&mut h).instruct.busy());
    }
}

// ---- focus: a fresh press answers, a held key never does (Nick's
// decision of round 2: the first Enter after the window regained the focus
// answers when no Enter key-down was seen in the 0.25 s before it) ----

/// The window loses the focus and gets it back, as the web build reports
/// the canvas and a text field handing the focus to each other.
fn focus_change(h: &mut Harness) {
    h.frame(vec![Event::WindowFocused(false)]);
    h.frame(vec![Event::WindowFocused(true)]);
}

/// A held Enter as the platforms report it: a key-down every `gap` frames
/// (1 frame is 1/60 s, so 2 to 6 is 33 to 100 ms), no release between.
fn held_every(h: &mut Harness, downs: usize, gap: usize) {
    for _ in 0..downs {
        h.frame(vec![enter(true, false, Modifiers::NONE)]);
        for _ in 1..gap {
            h.frame(vec![]);
        }
    }
}

#[test]
fn a_fresh_enter_after_the_focus_came_back_answers_the_first_time() {
    for (gone, after) in [(0.0, 0.0), (0.0, 0.3), (0.0, 2.0), (3.0, 0.0), (30.0, 0.0)] {
        let mut h = open_card();
        h.frame(vec![Event::WindowFocused(false)]);
        h.wait(gone);
        h.frame(vec![Event::WindowFocused(true)]);
        h.wait(after);
        assert!(open(&mut h), "gone {gone} s, back {after} s");
        let before = sim(&mut h).link.sent.len();
        tap(&mut h);
        assert_eq!(
            card(&mut h).picked,
            Some(0),
            "gone {gone} s, back {after} s: the first Enter after the regain did not answer: {:?}",
            card(&mut h)
        );
        assert_eq!(
            sim(&mut h).link.sent.len(),
            before + 1,
            "gone {gone} s, back {after} s"
        );
    }
}

#[test]
fn a_fresh_enter_answers_after_the_focus_moved_between_the_canvas_and_a_field() {
    // Both ways, with the field empty (the recalled instruction is what a
    // failed run leaves, so the failed state is tried too).
    for failed in [false, true] {
        for to_field in [true, false] {
            let what = format!("failed {failed}, to the field {to_field}");
            let mut h = if failed {
                failed_with_open_card()
            } else {
                open_card()
            };
            if !to_field {
                focus_field(&mut h);
            }
            if to_field {
                focus_field(&mut h);
            } else {
                click_away(&mut h);
            }
            focus_change(&mut h);
            assert!(open(&mut h), "{what}");
            let before = sim(&mut h).link.sent.len();
            tap(&mut h);
            assert_eq!(
                card(&mut h).picked,
                Some(0),
                "{what}: the first Enter after the move did not answer: {:?}",
                card(&mut h)
            );
            assert_eq!(sim(&mut h).link.sent.len(), before + 1, "{what}");
        }
    }
}

#[test]
fn an_enter_held_across_a_focus_change_never_answers_however_long_and_the_next_press_does() {
    // The key goes down to send the instruction and stays down; the focus
    // changes before or after the question comes; key-downs 33, 50 and
    // 100 ms apart go on for four seconds.
    for gap in [2, 3, 6] {
        for focus_before_question in [true, false] {
            let what = format!("gap {gap} frames, focus change before the question {focus_before_question}");
            let mut h = page();
            send_with_enter_held(&mut h);
            held_every(&mut h, 2, gap);
            if focus_before_question {
                focus_change(&mut h);
                held_every(&mut h, 2, gap);
            }
            question_arrives(&mut h, QUESTION, vec![enter(true, false, Modifiers::NONE)]);
            held_every(&mut h, 2, gap);
            if !focus_before_question {
                focus_change(&mut h);
            }
            held_every(&mut h, 240 / gap, gap);
            assert!(open(&mut h), "{what}: a held key answered: {:?}", card(&mut h));
            assert_eq!(sim(&mut h).link.sent.len(), 1, "{what}");
            // The focus changes again in the middle of a long hold.
            focus_change(&mut h);
            held_every(&mut h, 240 / gap, gap);
            assert!(
                open(&mut h),
                "{what}: a held key answered after a second change: {:?}",
                card(&mut h)
            );
            h.frame(vec![enter(false, false, Modifiers::NONE)]);
            h.wait(0.1);
            assert!(open(&mut h), "{what}: the release answered");
            tap(&mut h);
            assert_eq!(card(&mut h).picked, Some(0), "{what}: the next press answers");
        }
    }
}

// ---- a new program named after the question (round 2, C) ----

/// `blink` open, an instruction sent, the question shown, the Agent's
/// program in and the name dialog open.
fn new_program_with_question() -> Harness {
    let mut h = page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    sim(&mut h).instruct.draft = "make a lamp that follows start".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(
        sim(&mut h).link.sent.len(),
        1,
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    question_arrives(&mut h, QUESTION, vec![]);
    h.wait(0.2);
    assert!(sim(&mut h).card.as_ref().is_some_and(|c| c.shown().is_some()));
    let answer = format!(
        "Why: as asked.\n\n```st\n{}```\n\n{}",
        crate::instruct_tests::LAMP,
        crate::instruct_tests::follows()
    );
    for _ in 0..5 {
        let n = sim(&mut h).link.sent.len();
        crate::instruct_tests::reply(sim(&mut h), &answer);
        h.wait(0.2);
        if !sim(&mut h).instruct.busy() || sim(&mut h).link.sent.len() == n {
            break;
        }
    }
    assert!(
        sim(&mut h).program_name.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    h
}

#[test]
fn a_new_program_whose_instruction_drew_a_question_is_written_and_not_reported_failed() {
    let mut h = new_program_with_question();
    sim(&mut h).program_name.as_mut().unwrap().input = "follower".into();
    h.frame(vec![]);
    h.press("program ok");
    h.wait(0.5);
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert_eq!(
        o.kind,
        crate::instruct::Kind::Applied,
        "the program was written: {o:?}"
    );
    assert_eq!(sim(&mut h).proj.open, "follower");
    assert!(
        !o.status.to_lowercase().contains("question was closed"),
        "a failure shown beside a program that was written: {}",
        o.status
    );
    h.wait(1.0);
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert_ne!(o.kind, crate::instruct::Kind::Failed, "later: {o:?}");
}

#[test]
fn cancelling_the_name_of_a_new_program_writes_nothing_and_claims_no_failure() {
    let mut h = new_program_with_question();
    let files = sim(&mut h).proj.files.clone();
    h.press("program cancel");
    h.wait(0.5);
    let seen = (
        sim(&mut h).proj.open.clone(),
        sim(&mut h).instruct.outcome.clone(),
        sim(&mut h).card.clone(),
    );
    eprintln!("OBSERVED after Cancel: {seen:?}");
    assert!(sim(&mut h).program_name.is_none(), "the dialog closed");
    assert_eq!(sim(&mut h).proj.open, "blink", "nothing was opened");
    assert_eq!(sim(&mut h).proj.files, files, "nothing was written");
    if let Some(o) = sim(&mut h).instruct.outcome.clone() {
        assert_ne!(
            o.kind,
            crate::instruct::Kind::Failed,
            "the tab claims a failure for something that did not fail: {}",
            o.status
        );
    }
}

// ---- round 2, adversarial: the 0.25 s rule at its edge ----

/// A card that has been up for about 0.35 s (Enter does not answer yet):
/// the first Enter key-down of the test goes in now, then `gap` frames
/// pass (1 frame is 1/60 s) and a second goes in. Returns the card.
fn two_downs(gap_frames: usize, release_between: bool) -> Harness {
    let mut h = page();
    send_with_enter_held(&mut h);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.1);
    question_arrives(&mut h, QUESTION, vec![]);
    h.wait(0.35);
    h.frame(vec![enter(true, false, Modifiers::NONE)]);
    assert!(open(&mut h), "inside the first half second");
    if release_between {
        h.frame(vec![enter(false, false, Modifiers::NONE)]);
        for _ in 1..gap_frames - 1 {
            h.frame(vec![]);
        }
    } else {
        for _ in 1..gap_frames {
            h.frame(vec![]);
        }
    }
    h.frame(vec![enter(true, false, Modifiers::NONE)]);
    h
}

#[test]
fn a_down_still_held_blocks_a_second_one_whatever_the_gap_and_a_seen_release_does_not() {
    // Round 3 (the coordinator's brief, 1): a second down with no release
    // seen is a held key and answers nothing, 0.233 s, 0.267 s or a second
    // after the first. The first Enter of this test is at about 0.35 s
    // (card age), inside its first half second, so it is not an answer.
    for gap in [14, 16, 40] {
        let mut h = two_downs(gap, false);
        assert!(
            open(&mut h),
            "no release seen: a down {gap} frames after another answered: {:?}",
            card(&mut h)
        );
        assert_eq!(sim(&mut h).link.sent.len(), 1, "gap {gap}");
    }
    // A release that was seen ends the first press at once: down, up,
    // down is a fresh press however short the gap, once the card is armed
    // (Enter, Enter, Enter rushes through the recommended options).
    // 4 frames (0.07 s) leave the card inside its first half second, so
    // that one stays open because of ENTER_ARM and for no other reason.
    let mut h = two_downs(4, true);
    assert!(open(&mut h), "inside the first half second: {:?}", card(&mut h));
    for gap in [14, 16] {
        let mut h = two_downs(gap, true);
        assert_eq!(
            card(&mut h).picked,
            Some(0),
            "a release was seen and the card was armed: a press {gap} frames after the first did not answer"
        );
    }
}

#[test]
fn a_release_that_happens_while_the_window_is_unfocused_does_not_leave_the_next_press_ignored() {
    // The key goes down, the window loses the focus, the release is never
    // seen (the page is not told), the window comes back a second later,
    // and a new press is a press.
    let mut h = open_card();
    let before = sim(&mut h).link.sent.len();
    held_every(&mut h, 3, 3);
    // That hold was a press and answered; reopen the case on a new card.
    assert_eq!(card(&mut h).picked, Some(0));
    assert_eq!(sim(&mut h).link.sent.len(), before + 1);

    let mut h = page();
    send_with_enter_held(&mut h);
    held_every(&mut h, 3, 3);
    h.frame(vec![Event::WindowFocused(false)]);
    h.wait(1.0);
    h.frame(vec![Event::WindowFocused(true)]);
    question_arrives(&mut h, QUESTION, vec![]);
    h.wait(ARM + 0.3);
    assert!(open(&mut h));
    tap(&mut h);
    assert_eq!(
        card(&mut h).picked,
        Some(0),
        "a press after an unseen release did not answer: {:?}",
        card(&mut h)
    );
}

#[test]
fn a_repeat_with_no_key_down_before_it_never_answers_and_a_press_after_it_does() {
    let mut h = open_card();
    focus_change(&mut h);
    for _ in 0..40 {
        h.frame(vec![enter(true, true, Modifiers::NONE)]);
        h.frame(vec![]);
    }
    assert!(open(&mut h), "a repeat answered: {:?}", card(&mut h));
    assert_eq!(sim(&mut h).link.sent.len(), 1);
    h.frame(vec![enter(false, false, Modifiers::NONE)]);
    h.wait(0.3);
    tap(&mut h);
    assert_eq!(card(&mut h).picked, Some(0));
}

#[test]
fn a_modified_enter_is_not_an_answer_and_a_plain_press_after_it_is() {
    for (name, mods) in [
        ("Shift", Modifiers::SHIFT),
        ("Alt", Modifiers::ALT),
        ("Command", Modifiers::COMMAND),
    ] {
        let mut h = open_card();
        focus_change(&mut h);
        h.frame(vec![enter(true, false, mods)]);
        h.frame(vec![enter(false, false, mods)]);
        assert!(open(&mut h), "{name}+Enter answered after a focus change");
        h.wait(0.5);
        tap(&mut h);
        assert_eq!(card(&mut h).picked, Some(0), "{name}: the plain press after it");
    }
}

// ---- the first answer's words ----

#[test]
fn after_the_run_ended_the_first_answers_tip_does_not_claim_the_change_is_checked() {
    let mut h = failed_with_open_card();
    let tip = tip_of(&mut h, "agent answer 0").join(" | ");
    assert!(
        !tip.contains("checked against it before it is written"),
        "no change is being made, so none is checked: {tip}"
    );
    assert!(tip.contains("Enter"), "it still says Enter picks it: {tip}");
}

// ---- round 3: a held key, a focused option, a rename, the closing
// sentence (the coordinator's brief of 2026-12-02) ----

/// A held Enter as an operating system reports it: the first down, nothing
/// for `delay` seconds, then a key-down every `rate` frames for 3 s. The
/// page is told `repeat: false` for each (raw key events reach it so);
/// every other one is flagged as a repeat in `flagged`.
fn held_with_os_delay(h: &mut Harness, delay: f64, rate: usize, flagged: bool) {
    h.frame(vec![enter(true, false, Modifiers::NONE)]);
    let idle = (delay * 60.0).round() as usize;
    for _ in 1..idle {
        h.frame(vec![]);
    }
    let downs = 180 / rate;
    for n in 0..downs {
        h.frame(vec![enter(true, flagged && n % 2 == 1, Modifiers::NONE)]);
        for _ in 1..rate {
            h.frame(vec![]);
        }
    }
}

#[test]
fn a_held_enter_never_answers_with_a_real_initial_delay_and_repeat_rate_and_a_press_after_the_release_does() {
    for delay in [0.3, 0.375, 0.5, 0.66, 1.0] {
        for rate in [2usize, 6] {
            for flagged in [false, true] {
                let what = format!("delay {delay} s, a repeat every {rate} frames, flagged {flagged}");
                let mut h = just_arrived();
                h.wait(0.2);
                held_with_os_delay(&mut h, delay, rate, flagged);
                assert!(open(&mut h), "{what}: a held Enter answered: {:?}", card(&mut h));
                assert_eq!(sim(&mut h).link.sent.len(), 1, "{what}");
                h.frame(vec![enter(false, false, Modifiers::NONE)]);
                h.wait(0.1);
                assert!(open(&mut h), "{what}: the release answered");
                tap(&mut h);
                assert_eq!(
                    card(&mut h).picked,
                    Some(0),
                    "{what}: the press after the release did not answer"
                );
            }
        }
    }
}

/// One frame carrying `n` Tab presses and their releases.
fn tab(h: &mut Harness, shift: bool, n: usize) {
    let modifiers = if shift { Modifiers::SHIFT } else { Modifiers::NONE };
    let ev = |pressed| Event::Key {
        key: Key::Tab,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    h.frame((0..n).flat_map(|_| [ev(true), ev(false)]).collect());
}

/// The answer button the keyboard is on, if it is on one.
fn focused_answer(h: &mut Harness) -> Option<usize> {
    let id = h.ctx.memory(egui::Memory::focused)?;
    let r = h.ctx.read_response(id)?.rect;
    ["agent answer 0", "agent answer 1"]
        .iter()
        .position(|k| h.has(k) && h.rect(k).intersects(r.shrink(2.0)))
}

/// Shift+Tab until the keyboard is on answer `k`, from nothing focused or
/// from the field; the card's age then, in seconds.
fn tab_onto_answer(h: &mut Harness, k: usize, from_field: bool, early: bool) -> f64 {
    let shown = h.time;
    if from_field {
        let field = h.rect("agent instruction");
        h.click(field.center());
        h.frame(vec![]);
    } else {
        h.ctx
            .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
        h.frame(vec![]);
    }
    // Coarse: two moves a frame until the keyboard is on an answer. A move
    // is applied at the next frame's start, so one may still be queued.
    for _ in 0..40 {
        if focused_answer(h).is_some() {
            break;
        }
        tab(h, true, 2);
    }
    // Settle: an idle frame, so nothing is queued, then one move at a time
    // (each followed by an idle frame) until the keyboard is on `k`.
    h.frame(vec![]);
    for _ in 0..40 {
        if focused_answer(h) == Some(k) {
            break;
        }
        // One answer short of `k`: forward; otherwise back.
        let forward = focused_answer(h).is_some_and(|on| on < k);
        tab(h, !forward, 1);
        h.frame(vec![]);
    }
    assert_eq!(focused_answer(h), Some(k), "Shift+Tab reached answer {k}");
    // Nothing queued: another idle frame leaves it there.
    h.frame(vec![]);
    assert_eq!(
        focused_answer(h),
        Some(k),
        "the keyboard stays on answer {k} while nothing is pressed"
    );
    let age = h.time - shown;
    assert!(
        !early || age < 0.45,
        "the test must run inside the first half second (age {age:.3} s, answer {k}, from the field {from_field})"
    );
    age
}

fn key_event(key: Key, pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn a_key_on_a_focused_answer_does_nothing_before_the_card_is_half_a_second_old() {
    for key in [Key::Enter, Key::Space] {
        for k in [0usize, 1] {
            for from_field in [false, true] {
                let what = format!("{key:?} on answer {k}, from the field {from_field}");
                let mut h = just_arrived();
                tab_onto_answer(&mut h, k, from_field, true);
                h.frame(vec![key_event(key, true, false)]);
                h.frame(vec![key_event(key, false, false)]);
                assert!(
                    open(&mut h),
                    "{what}: answered inside the first half second: {:?}",
                    card(&mut h)
                );
                assert_eq!(sim(&mut h).link.sent.len(), 1, "{what}");
            }
        }
    }
}

#[test]
fn a_key_held_on_a_focused_answer_never_answers_and_a_fresh_press_after_the_release_answers_once() {
    for key in [Key::Enter, Key::Space] {
        for k in [0usize, 1] {
            for (delay, rate) in [(0.3, 2usize), (0.5, 6), (0.66, 2)] {
                let what = format!("{key:?} on answer {k}, delay {delay} s, repeat every {rate} frames");
                let mut h = just_arrived();
                tab_onto_answer(&mut h, k, false, true);
                h.frame(vec![key_event(key, true, false)]);
                for _ in 1..(delay * 60.0_f64).round() as usize {
                    h.frame(vec![]);
                }
                for n in 0..180 / rate {
                    h.frame(vec![key_event(key, true, n % 2 == 1)]);
                    for _ in 1..rate {
                        h.frame(vec![]);
                    }
                }
                assert!(open(&mut h), "{what}: a held key answered: {:?}", card(&mut h));
                assert_eq!(sim(&mut h).link.sent.len(), 1, "{what}");
                assert!(sim(&mut h).instruct.busy(), "{what}: the hold ended the run");
                h.frame(vec![key_event(key, false, false)]);
                h.wait(0.1);
                assert!(open(&mut h), "{what}: the release answered");
                // The card is more than half a second old, the key was let
                // go: a new press takes the answer the keyboard is on, once.
                h.frame(vec![key_event(key, true, false)]);
                h.frame(vec![key_event(key, false, false)]);
                h.wait(0.3);
                assert_eq!(
                    card(&mut h).picked,
                    Some(k),
                    "{what}: the fresh press takes the focused answer"
                );
                assert_eq!(sim(&mut h).link.sent.len(), 2, "{what}: one more request");
            }
        }
    }
}

#[test]
fn a_key_on_a_focused_answer_after_half_a_second_answers_once() {
    for key in [Key::Enter, Key::Space] {
        let mut h = just_arrived();
        h.wait(ARM + 0.2);
        tab_onto_answer(&mut h, 1, false, false);
        h.frame(vec![key_event(key, true, false)]);
        h.frame(vec![key_event(key, false, false)]);
        h.wait(0.3);
        assert_eq!(card(&mut h).picked, Some(1), "{key:?}: the focused answer");
        assert_eq!(sim(&mut h).link.sent.len(), 2, "{key:?}: one more request");
    }
}

#[test]
fn a_fresh_key_with_the_keyboard_on_an_answer_takes_that_answer_once() {
    for key in [Key::Enter, Key::Space] {
        let mut h = just_arrived();
        h.wait(ARM + 0.2);
        tab_onto_answer(&mut h, 1, false, false);
        h.frame(vec![key_event(key, true, false)]);
        h.frame(vec![key_event(key, false, false)]);
        h.wait(0.3);
        assert_eq!(card(&mut h).picked, Some(1), "{key:?}: the focused answer");
        assert_eq!(sim(&mut h).link.sent.len(), 2, "{key:?}: one more request");
        let said = last_request(&mut h);
        assert!(said.contains("Comes back on by itself"), "{key:?}: {said}");
    }
}

#[test]
fn a_click_on_an_answer_inside_the_first_half_second_answers_at_once_whatever_has_the_keyboard() {
    for from_field in [false, true] {
        let mut h = just_arrived();
        tab_onto_answer(&mut h, 0, from_field, true);
        h.press("agent answer 1");
        h.frame(vec![]);
        assert_eq!(card(&mut h).picked, Some(1), "from the field {from_field}");
        assert_eq!(sim(&mut h).link.sent.len(), 2);
    }
}

// ---- a rename of the open project keeps its question ----

fn latched_answer() -> String {
    let code = crate::verify_tests::LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    format!(
        "Why: the lamp latches.\n\n```st\n{code}```\n\n{}",
        crate::instruct_tests::latches()
    )
}

#[test]
fn after_a_rename_of_the_open_project_the_question_is_still_up_and_the_answer_goes_to_the_new_name() {
    for by in ["a click", "Enter"] {
        let mut h = failed_with_open_card();
        sim(&mut h).proj.rename("mine", "mine2");
        h.wait(0.2);
        assert_eq!(sim(&mut h).proj.open, "mine2");
        let (is_open, has) = (open(&mut h), h.has("agent answer 0"));
        let state = (sim(&mut h).card.clone(), sim(&mut h).instruct.outcome.clone());
        assert!(
            is_open && has,
            "{by}: the card went with the rename: {:?} {:?}",
            state.0,
            state.1
        );
        if by == "Enter" {
            tap(&mut h);
        } else {
            h.press("agent answer 0");
        }
        h.wait(0.2);
        assert_eq!(sim(&mut h).link.sent.len(), 2, "{by}: the answer was sent");
        assert!(last_request(&mut h).contains(FIRST), "{by}");
        crate::instruct_tests::reply(sim(&mut h), &latched_answer());
        h.wait(0.3);
        crate::instruct_tests::apply(sim(&mut h));
        let v = sim(&mut h);
        assert_eq!(v.proj.open, "mine2", "{by}");
        assert!(
            v.proj.files["main.st"].contains("lamp := start OR lamp;"),
            "{by}: the change was written to the renamed project"
        );
        assert!(
            !v.proj.saved.contains_key("mine"),
            "{by}: no project of the old name"
        );
    }
}

#[test]
fn after_a_rename_while_the_run_is_under_way_the_question_is_still_up_and_answerable() {
    let mut h = open_card();
    sim(&mut h).proj.rename("mine", "mine2");
    h.wait(0.2);
    let (is_open, has) = (open(&mut h), h.has("agent answer 0"));
    let state = (sim(&mut h).card.clone(), sim(&mut h).instruct.outcome.clone());
    assert!(
        is_open && has,
        "the card went with the rename: {:?} {:?}",
        state.0,
        state.1
    );
    h.press("agent answer 0");
    h.wait(0.2);
    assert_eq!(card(&mut h).picked, Some(0));
}

// ---- the closing sentence ----

const AGENT_WORDS: &str = "which output drives the lamp, Q1 or Q2? Tell me and I will write it.";

/// A card that was open beside an outcome of `kind` (its text the Agent's
/// words), then lost to `act`: "delete", "replace" or "switch".
fn closed_by(kind: crate::instruct::Kind, act: &str) -> Harness {
    let mut h = failed_with_open_card();
    {
        let o = sim(&mut h).instruct.outcome.as_mut().expect("an outcome");
        o.kind = kind;
        o.status = AGENT_WORDS.into();
        // Applied shows "Done: <why>", the others their status.
        o.why = (kind == crate::instruct::Kind::Applied).then(|| AGENT_WORDS.to_string());
        o.problems.clear();
    }
    h.wait(0.1);
    assert!(
        h.drew(AGENT_WORDS),
        "{kind:?}: precondition, the outcome is on the page"
    );
    lose(&mut h, act);
    h
}

fn lose(h: &mut Harness, act: &str) {
    match act {
        "delete" => sim(h).proj.delete("mine"),
        "replace" => {
            let zip = sim(h).proj.zip().expect("a zip").1;
            sim(h).proj.upload("mine.zip", &zip);
            sim(h).proj.replace();
        }
        _ => {
            sim(h).proj.create("other", None);
            if sim(h).proj.open != "other" {
                sim(h).open_project("other");
            }
        }
    }
    h.wait(0.3);
}

fn sentence_for(act: &str) -> &'static str {
    match act {
        "delete" => "The question was closed because mine was deleted.",
        "replace" => "The question was closed because mine was replaced.",
        _ => "The question was closed because another project was opened.",
    }
}

#[test]
fn a_question_that_closes_says_why_in_plain_words_on_its_own_line_whatever_the_outcome_before() {
    use crate::instruct::Kind;
    for kind in [
        Kind::Said,
        Kind::Applied,
        Kind::Undone,
        Kind::Failed,
        Kind::Refused,
    ] {
        for act in ["delete", "replace", "switch"] {
            let what = format!("{kind:?} then {act}");
            let mut h = closed_by(kind, act);
            assert!(sim(&mut h).card.is_none(), "{what}: the card is still there");
            let sentence = sentence_for(act);
            let all = texts(&h);
            let line = all
                .iter()
                .flat_map(|t| t.split('\n'))
                .find(|l| l.contains(sentence))
                .unwrap_or_else(|| panic!("{what}: the page does not say {sentence:?}: {all:?}"));
            assert!(
                !line.contains(AGENT_WORDS) && !line.contains("hich output"),
                "{what}: the sentence is glued into the Agent's words: {line:?}"
            );
            assert!(h.drew(AGENT_WORDS), "{what}: the Agent's words are gone");
            for t in &all {
                assert!(
                    !t.contains("this page asked to") && !t.contains("after it was asked"),
                    "{what}: the page speaks of itself: {t:?}"
                );
            }
        }
    }
}

#[test]
fn a_switch_during_a_run_says_the_project_changed_once() {
    let mut h = open_card();
    lose(&mut h, "switch");
    assert!(sim(&mut h).card.is_none());
    let all = texts(&h);
    let lines: Vec<&str> = all.iter().flat_map(|t| t.split('\n')).collect();
    let sentence = "The question was closed because another project was opened.";
    assert_eq!(
        lines.iter().filter(|l| l.contains(sentence)).count(),
        1,
        "the reason is said once: {all:?}"
    );
    assert!(
        lines.contains(&sentence),
        "the reason is on its own line: {all:?}"
    );
    assert!(
        lines.contains(&"main.st is unchanged."),
        "the status says nothing was changed: {all:?}"
    );
    let all = all.join("\n");
    assert!(!all.contains("the open project changed"), "{all:?}");
    assert!(
        !all.contains("this page asked to") && !all.contains("after it was asked"),
        "{all:?}"
    );
}

#[test]
fn a_run_under_way_that_loses_its_project_says_plainly_what_happened() {
    for act in ["delete", "replace"] {
        let mut h = open_card();
        lose(&mut h, act);
        assert!(sim(&mut h).card.is_none(), "{act}");
        let all = texts(&h).join("\n");
        assert!(all.contains(sentence_for(act)), "{act}: {all:?}");
        assert!(
            !all.contains("this page asked to") && !all.contains("after it was asked"),
            "{act}: {all:?}"
        );
    }
}

#[test]
fn a_question_closed_by_the_engineers_own_switch_with_no_outcome_is_not_shown_as_a_failure() {
    let mut h = failed_with_open_card();
    sim(&mut h).instruct.outcome = None;
    h.wait(0.1);
    lose(&mut h, "switch");
    assert!(sim(&mut h).card.is_none());
    let kind = sim(&mut h).instruct.outcome.as_ref().map(|o| o.kind);
    assert_ne!(
        kind,
        Some(crate::instruct::Kind::Failed),
        "nothing was attempted or broken"
    );
    assert!(
        h.drew("The question was closed because another project was opened."),
        "{:?}",
        texts(&h)
    );
}

// ---- the keyboard stays on its answer when the run ends ----

/// The run under way ends: "fail" (the Agent cannot be reached) or "said"
/// (a plain reply).
fn the_run_ends(h: &mut Harness, how: &str) {
    let (seq, _) = sim(h).link.sent.last().cloned().expect("the run's request");
    if how == "fail" {
        sim(h).link.inbox.push(Incoming::Unreachable {
            seq,
            why: "could not reach the API".into(),
        });
    } else {
        sim(h).link.inbox.push(Incoming::Chunk {
            seq,
            text: stream("Nothing needs changing in this program."),
        });
        sim(h).link.inbox.push(Incoming::End { seq });
    }
    h.frame(vec![]);
    h.wait(0.2);
}

#[test]
fn the_keyboard_stays_on_its_answer_when_the_run_ends_and_a_fresh_key_takes_that_answer_once() {
    for how in ["fail", "said"] {
        for key in [Key::Enter, Key::Space] {
            for k in [0usize, 1] {
                let what = format!("{key:?} on answer {k}, the run ends: {how}");
                let mut h = just_arrived();
                h.wait(ARM + 0.2);
                assert!(sim(&mut h).instruct.busy(), "{what}: the run is under way");
                tab_onto_answer(&mut h, k, false, false);
                let running = sim(&mut h).session.running;
                the_run_ends(&mut h, how);
                assert!(!sim(&mut h).instruct.busy(), "{what}: the run ended");
                assert!(open(&mut h), "{what}: the question is still up");
                assert_eq!(
                    focused_answer(&mut h),
                    Some(k),
                    "{what}: the keyboard moved off the answer when the run ended"
                );
                let sent = sim(&mut h).link.sent.len();
                h.frame(vec![key_event(key, true, false)]);
                h.frame(vec![key_event(key, false, false)]);
                h.wait(0.1);
                assert_eq!(
                    card(&mut h).picked,
                    Some(k),
                    "{what}: the fresh key took another answer: {:?}",
                    card(&mut h)
                );
                assert_eq!(
                    sim(&mut h).link.sent.len(),
                    sent + 1,
                    "{what}: the answer goes once"
                );
                assert_eq!(
                    sim(&mut h).session.running,
                    running,
                    "{what}: the program's run state changed"
                );
            }
        }
    }
}
