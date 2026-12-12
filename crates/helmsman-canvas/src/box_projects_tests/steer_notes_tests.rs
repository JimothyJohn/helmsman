//! A note typed while the Agent works steers the run, on a box (Nick,
//! 2026-12-05; docs/UI.md "One button"). On a box a plan's steps are each
//! saved to the box before the next is asked, so there is a moment, the
//! save on its way, when nothing is asked and Stop still holds: a note
//! typed while the run works must not turn into a new instruction there.
//! The playground's half is `ui_tests/steer_notes.rs`.

use super::too_big_steps_tests::{
    NAMES, answer, answer_and_hold_the_save, answered, asked, asked_last, box_page, box_step_one_asked,
    box_step_two_asked, gap_ends, gap_tab_onto, gap_tap, has, noted, saves, screen_text,
};
use super::*;

pub(super) fn type_in(h: &mut Harness, text: &str) {
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
    h.frame(vec![Event::Text(text.into())]);
    h.frame(vec![]);
}

pub(super) fn note(h: &mut Harness, text: &str) {
    type_in(h, text);
    gap_tap(h, egui::Key::Enter);
    h.frame(vec![]);
}

/// Every text the last frame drew.
pub(super) fn texts(h: &Harness) -> Vec<String> {
    fn walk(s: &egui::Shape, out: &mut Vec<String>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// The texts a pointer resting on `key` brings up, joined.
pub(super) fn tip_of(h: &mut Harness, key: &str) -> String {
    let away = egui::pos2(2.0, 2.0);
    h.frame(vec![Event::PointerMoved(away)]);
    h.frame(vec![]);
    let mut before = texts(h);
    let at = h.rect(key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    for _ in 0..90 {
        h.frame(vec![]);
    }
    let mut tip = Vec::new();
    for t in texts(h) {
        if let Some(i) = before.iter().position(|b| *b == t) {
            before.remove(i);
        } else {
            tip.push(t);
        }
    }
    h.frame(vec![Event::PointerMoved(away)]);
    h.frame(vec![]);
    tip.join(" ")
}

/// The words of every message the page sent the box's Agent from `from`.
pub(super) fn messages_from(h: &mut Harness, from: usize) -> Vec<String> {
    h.bv().chat_sent[from..]
        .iter()
        .map(|q| {
            let body: Json = serde_json::from_str(&q.body).unwrap_or_default();
            body["message"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

#[test]
fn on_a_box_a_note_typed_while_step_one_is_asked_goes_with_step_two() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let n = asked(&mut h);
    note(&mut h, "number the notes from one");
    assert_eq!(asked(&mut h), n, "the note sends nothing by itself");
    assert_eq!(
        h.bv().instruct.notes,
        vec!["number the notes from one".to_string()]
    );
    assert!(
        h.drew("You added: number the notes from one"),
        "{}",
        screen_text(&h)
    );
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(10)));
    assert_eq!(more, 1, "step 1 saved and step 2 asked: {}", screen_text(&h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(10), "step 1 is on the box");
    let msg = asked_last(&mut h);
    let listed = h.drew("You added: number the notes from one");
    assert!(
        msg.contains(NAMES[1]) && msg.contains("number the notes from one"),
        "step 2 carries the note (the tab still lists it: {listed}): {msg}"
    );
    assert!(listed, "the tab still lists the note: {}", screen_text(&h));
}

/// The note was typed while step 1 was asked (the button said it adds a
/// note) and Enter lands in the moment step 1's save is on its way. The
/// plan must go on with the note: no new instruction is sent, step 2 is
/// asked once the save lands, and it carries the note.
#[test]
fn on_a_box_a_note_sent_while_a_steps_save_is_on_its_way_does_not_replace_the_plan() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    type_in(&mut h, "number the notes from one");
    assert!(has(&h, "agent send"), "typed while step 1 is asked: Send");
    let n = asked(&mut h);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    assert_eq!(
        h.bv().instruct.draft,
        "number the notes from one",
        "what was typed stays"
    );
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
    gap_tap(&mut h, egui::Key::Enter);
    h.frame(vec![]);
    let in_gap = messages_from(&mut h, n);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    assert!(
        in_gap.is_empty(),
        "nothing is sent as a new instruction while the step saves: {in_gap:?}"
    );
    assert_eq!(on_box(&b, "line", "main.st"), noted(10), "step 1 is on the box");
    let after = messages_from(&mut h, n);
    assert_eq!(after.len(), 1, "one request after the save: step 2: {after:?}");
    assert!(
        after[0].contains(NAMES[1]) && after[0].contains("number the notes from one"),
        "step 2 is asked, with the note: {}",
        after[0]
    );
    assert!(h.bv().instruct.busy(), "the plan goes on: {}", screen_text(&h));
}

/// While a step's save is on its way with something typed, the button's
/// tooltip says what a press does, and the press does it.
#[test]
fn on_a_box_the_button_does_what_its_tooltip_says_while_a_steps_save_is_on_its_way() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    type_in(&mut h, "number the notes from one");
    let during_step = tip_of(&mut h, "agent send").to_lowercase();
    assert!(
        during_step.contains("note"),
        "while step 1 is asked, Send adds a note: {during_step}"
    );
    let n = asked(&mut h);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let key = ["agent send", "agent stop", "agent deploy"]
        .into_iter()
        .find(|k| has(&h, k))
        .expect("a button at the row's end");
    let tip = tip_of(&mut h, key).to_lowercase();
    h.press(key);
    h.frame(vec![]);
    let in_gap = messages_from(&mut h, n);
    let noted_it = h
        .bv()
        .instruct
        .notes
        .iter()
        .any(|t| t == "number the notes from one");
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    if tip.contains("note") {
        assert!(
            in_gap.is_empty() && noted_it,
            "the tooltip says it adds a note ({tip}); the press sent {in_gap:?} and noted it: {noted_it}"
        );
    } else {
        assert!(
            !in_gap.is_empty(),
            "the tooltip says {tip:?}; the press sent nothing"
        );
    }
}

/// Tab onto the button, then Enter or Space, with a note typed: the note
/// is added and nothing new is sent (egui clicks a focused button on
/// either key).
#[test]
fn on_a_box_tab_then_enter_or_space_on_send_adds_the_note() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let n = asked(&mut h);
        type_in(&mut h, "number the notes from one");
        gap_tab_onto(&mut h, "agent send");
        gap_tap(&mut h, key);
        h.frame(vec![]);
        assert_eq!(
            h.bv().instruct.notes,
            vec!["number the notes from one".to_string()],
            "{key:?} on Send adds the note"
        );
        assert_eq!(asked(&mut h), n, "{key:?}: nothing new sent");
        assert!(h.bv().instruct.busy(), "{key:?}: the plan goes on");
    }
}

/// A one-go change on a box asked again with a late note, applied: the
/// box's History record of it keeps the note.
#[test]
fn on_a_box_the_applied_changes_history_record_keeps_the_note() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "invert the lamp".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    note(&mut h, "keep the start input as it is");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(3)));
    assert_eq!(
        more,
        1,
        "the answer after the note is asked again: {}",
        screen_text(&h)
    );
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(3))),
        0,
        "held"
    );
    assert!(h.bv().instruct.pending.is_some(), "held: {}", screen_text(&h));
    apply_on_box(h.bv());
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(saves(&sent) >= 1, "saved to the box");
    let saved = h
        .bv()
        .projects
        .history
        .iter()
        .rev()
        .find(|r| r.what.contains("invert the lamp"))
        .cloned()
        .expect("the change's revision");
    let page = b.json(&format!("/api/projects/line/history/{}", saved.n));
    let text = page["page"].as_str().unwrap_or_default();
    assert!(
        text.contains("keep the start input as it is"),
        "the box's record keeps the note: {text}"
    );
}

/// On a box, an answer that would end the run and came after a note is
/// asked again, and the request asking again carries the note.
#[test]
fn on_a_box_the_answer_asked_again_after_a_note_carries_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "invert the lamp".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    note(&mut h, "keep the start input as it is");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(3)));
    assert_eq!(more, 1, "asked again: {}", screen_text(&h));
    let msg = asked_last(&mut h);
    assert!(
        msg.contains("keep the start input as it is"),
        "the request asking again carries the note: {msg}"
    );
}

// ---- Round 2 (2026-12-12): the coder's fix at 696a26fe ----

/// The line that opens the full list of the run's notes in a request, as
/// observed on the page.
const ALL_NOTES: &str = "The engineer added, while this was under way:";

/// The "- " lines after the last full list of notes in `message`, and how
/// many full lists it has.
pub(super) fn listed(message: &str) -> (usize, Vec<String>) {
    let lines: Vec<&str> = message.lines().collect();
    let opens: Vec<usize> = (0..lines.len())
        .filter(|&k| lines[k].trim() == ALL_NOTES)
        .collect();
    let mut out = Vec::new();
    if let Some(&k) = opens.last() {
        for l in &lines[k + 1..] {
            match l.strip_prefix("- ") {
                Some(n) => out.push(n.to_string()),
                None => break,
            }
        }
    }
    (opens.len(), out)
}

/// On a box, the request that asks again after a late note carries the
/// note once: the box keeps the conversation, and the request already
/// names the note that came late, so it is not listed a second time.
#[test]
fn on_a_box_the_answer_asked_again_lists_each_note_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "invert the lamp".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    note(&mut h, "keep the start input as it is");
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(3))),
        1,
        "asked again"
    );
    let msg = asked_last(&mut h);
    let times = msg.matches("keep the start input as it is").count();
    assert_eq!(times, 1, "the note is carried once: {msg}");
}

/// On a box, a note whose words are already in the step's request (the
/// plan names the whole change) is still sent with step 2.
#[test]
fn on_a_box_a_note_whose_words_are_in_the_request_is_still_sent_with_the_next_step() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    note(&mut h, "before the end");
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(10))),
        1,
        "step 2 asked"
    );
    let msg = asked_last(&mut h);
    assert!(msg.contains(NAMES[1]), "step 2: {msg}");
    assert_eq!(
        listed(&msg).1,
        vec!["before the end".to_string()],
        "the note is listed with step 2: {msg}"
    );
}

/// On a box, a note that is part of another note is sent too.
#[test]
fn on_a_box_a_note_inside_another_note_is_still_sent_with_the_next_step() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    note(&mut h, "number them from one, not zero");
    note(&mut h, "number them from one");
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(10))),
        1,
        "step 2 asked"
    );
    let msg = asked_last(&mut h);
    assert_eq!(
        listed(&msg).1,
        vec![
            "number them from one, not zero".to_string(),
            "number them from one".to_string()
        ],
        "both notes are listed with step 2: {msg}"
    );
}

/// A note sent while a step's save is on its way is listed as "You
/// added: ..." from the moment Send took it, as a note sent while a
/// request is out is: the button just said it adds it.
#[test]
fn on_a_box_a_note_sent_while_a_step_saves_is_listed_at_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    type_in(&mut h, "comment it");
    gap_tap(&mut h, egui::Key::Enter);
    h.frame(vec![]);
    assert_eq!(h.bv().instruct.notes, vec!["comment it".to_string()], "taken");
    let mut shown = Vec::new();
    for _ in 0..10 {
        h.frame(vec![]);
        shown.push(h.drew("You added: comment it"));
    }
    let in_gap = screen_text(&h);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    let after = h.drew("You added: comment it");
    assert!(
        shown.iter().all(|s| *s),
        "listed in every frame while the save is on its way: {shown:?} (after the save, step 2 asked: {after}): {in_gap}"
    );
    assert!(after, "listed once step 2 is asked: {}", screen_text(&h));
}

/// On a box, every later turn of the run (a fix after a failed check,
/// here) carries the notes in one list, never two.
#[test]
fn on_a_box_a_fix_after_a_note_lists_the_notes_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "make the lamp latch".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    note(&mut h, "keep the start input as it is");
    note(&mut h, "name it HOLD");
    let red = format!(
        "Why: as asked.\n\n```st\n{}```\n\n{}",
        crate::instruct_tests::LAMP,
        crate::instruct_tests::latches()
    );
    for k in 0..2 {
        let more = answered(&b, &jar, &mut h, &mut sent, &red);
        if more == 0 {
            assert!(
                k > 0,
                "a fix is asked after the first red answer: {}",
                screen_text(&h)
            );
            break;
        }
        let msg = asked_last(&mut h);
        let (opens, notes) = listed(&msg);
        assert!(opens <= 1, "turn {k}: at most one full list: {msg}");
        for n in ["keep the start input as it is", "name it HOLD"] {
            assert!(msg.contains(n), "turn {k}: carries {n:?}: {msg}");
            assert!(
                notes.iter().filter(|x| *x == n).count() <= 1,
                "turn {k}: {n:?} once in the list: {notes:?}"
            );
        }
    }
}
