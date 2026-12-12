//! A note the engineer sent is never lost without a word (the reviewer's
//! round on feat/steer-mid-run, 2026-12-12, the coordinator's contract):
//! either a later request carries it, or the run's outcome lists "You
//! added: ..." and says it was not sent when no request carried it. A
//! History record lists only notes a request of that change carried.
//! The page's half; the box's is `box_projects_tests/steer_notes_lost_tests.rs`.

use eframe::egui::{Event, Key, Modifiers};

use super::Harness;
use super::enter_deploy::tap_key;
use super::steer_notes::{focus_box, ins, last_message, last_record, listed, note, type_in, working};
use super::too_big_steps::{
    INSTRUCTION, STEPS, answer, answered, noted, page, plan, red, requests, said, screen_text, sim,
    step_one_written, tip_of, type_and_send, versions,
};
use super::too_big_steps::{asked_last, horn_step, main_st, tall_page};
use crate::instruct_tests::LAMP;

/// Everything the run's outcome says: its status, why and every line.
fn outcome_text(h: &Harness) -> String {
    ins(h).outcome.as_ref().map_or_else(String::new, |o| {
        format!(
            "{}\n{}\n{}",
            o.status,
            o.why.clone().unwrap_or_default(),
            o.problems.join("\n")
        )
    })
}

/// Whether any request the page sent carries `text`.
fn ever_sent(h: &mut Harness, text: &str) -> bool {
    sim(h).link.sent.iter().any(|(_, r)| said(&r.body).contains(text))
}

/// The contract: `note`, added after `n` requests went out, is carried by
/// a request after them, or the outcome lists it and says it was not
/// sent.
#[track_caller]
fn not_lost(h: &mut Harness, text: &str, n: usize, when: &str) {
    let carried = sim(h).link.sent[n..]
        .iter()
        .any(|(_, r)| said(&r.body).contains(text));
    if carried {
        return;
    }
    let o = outcome_text(h);
    assert!(
        !ins(h).busy(),
        "{when}: the run neither asked again with the note nor ended: {}",
        screen_text(h)
    );
    assert!(
        o.contains(&format!("You added: {text}")) && o.contains("not sent"),
        "{when}: no request carried the note, and the outcome does not list it as not sent.\n\
         outcome: {o}\npage: {}",
        screen_text(h)
    );
}

/// [`not_lost`] read from the page as drawn: a held change shows its
/// lines without an outcome.
#[track_caller]
fn not_lost_on_screen(h: &mut Harness, text: &str, n: usize, when: &str) {
    let carried = sim(h).link.sent[n..]
        .iter()
        .any(|(_, r)| said(&r.body).contains(text));
    if carried {
        return;
    }
    let shown = screen_text(h);
    assert!(
        !ins(h).busy(),
        "{when}: the run neither asked again with the note nor ended: {shown}"
    );
    assert!(
        shown.contains(&format!("You added: {text}")) && shown.contains("not sent"),
        "{when}: no request carried the note, and the page does not list it as not sent: {shown}"
    );
}

/// Every text the last frame drew.
fn drawn_texts(h: &Harness) -> Vec<String> {
    fn walk(s: &eframe::egui::Shape, out: &mut Vec<String>) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            eframe::egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// How many requests so far ask for step 2 afresh (one message, the
/// step's own words): the first ask, and the automatic retry.
fn fresh_step_two_asks(h: &mut Harness) -> usize {
    sim(h)
        .link
        .sent
        .iter()
        .filter(|(_, req)| {
            let body: serde_json::Value = serde_json::from_str(&req.body).unwrap_or_default();
            let m = body["messages"].as_array().cloned().unwrap_or_default();
            m.len() == 1
                && m[0]["content"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("Step 2 of 3"))
        })
        .count()
}

/// A History record made since `before` versions lists only notes some
/// request carried.
#[track_caller]
fn history_lists_only_sent_notes(h: &mut Harness, before: usize, notes: &[&str]) {
    let revs: Vec<_> = sim(h).proj.revisions()[before..].to_vec();
    for r in revs {
        let rec = format!("{}\n{}", r.what, r.page.clone().unwrap_or_default());
        for n in notes {
            if rec.contains(&format!("You added: {n}")) {
                assert!(
                    ever_sent(h, n),
                    "version {} lists \"You added: {n}\" but no request carried it: {rec}",
                    r.n
                );
            }
        }
    }
}

/// The page with [`INSTRUCTION`] sent and answered over the cap: the
/// request for a plan is out.
fn plan_asked() -> Harness {
    let mut h = page();
    type_and_send(&mut h, INSTRUCTION);
    assert_eq!(answered(&mut h, &answer(&noted(31))), 1, "a plan is asked");
    h
}

// ---- 3. The planning request was out when the note came ----

#[test]
fn a_note_while_the_plan_is_asked_then_words_only_is_asked_again_with_it() {
    let mut h = plan_asked();
    note(&mut h, "keep them in order");
    let more = answered(&mut h, "Do you want the notes numbered from zero or one?");
    assert_eq!(more, 1, "asked again with the note: {}", screen_text(&h));
    assert!(last_message(&mut h).contains("keep them in order"));
}

#[test]
fn a_note_while_the_plan_is_asked_then_code_is_asked_again_and_history_lists_no_unsent_note() {
    let mut h = plan_asked();
    let before = versions(&mut h);
    note(&mut h, "keep them in order");
    let more = answered(&mut h, &answer(&noted(5)));
    let asked_again = more >= 1 && last_message(&mut h).contains("keep them in order");
    // Whatever came of it, History lists only notes a request carried.
    for _ in 0..4 {
        if !ins(&h).busy() {
            break;
        }
        answered(&mut h, &answer(&noted(5)));
    }
    if h.has("agent deploy") {
        h.apply_by_arrow();
        h.wait(0.3);
    }
    history_lists_only_sent_notes(&mut h, before, &["keep them in order"]);
    assert!(
        asked_again,
        "a code answer to the plan request after a note is asked again with it: {}",
        screen_text(&h)
    );
}

// ---- 4 and 6. Ends of a run with a late note ----

#[test]
fn a_late_note_when_the_fixes_run_out_is_not_lost() {
    let mut h = working("make the lamp latch");
    let mut n = 0;
    for k in 0..=crate::verify::RETRIES {
        if k == crate::verify::RETRIES {
            note(&mut h, "it may stay red");
            n = requests(&mut h);
        }
        if answered(&mut h, &red(LAMP)) == 0 {
            break;
        }
    }
    not_lost(&mut h, "it may stay red", n, "the fixes ran out");
}

#[test]
fn a_late_note_when_the_plan_comes_back_as_one_step_is_not_lost() {
    let mut h = plan_asked();
    note(&mut h, "keep them in order");
    let n = requests(&mut h);
    answered(&mut h, &plan(&STEPS[..1]));
    not_lost(&mut h, "keep them in order", n, "no plan of smaller steps");
}

#[test]
fn a_late_note_when_the_plan_request_is_cut_off_is_not_lost() {
    let mut h = plan_asked();
    note(&mut h, "keep them in order");
    let n = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    not_lost(&mut h, "keep them in order", n, "the plan request cut off");
}

#[test]
fn a_late_note_when_a_step_fails_its_checks_for_good_is_not_lost() {
    let mut h = page();
    step_one_written(&mut h);
    // Step 2 red on its first request and every fix; then its automatic
    // retry red the same way. The note comes while the last is out.
    let mut n = 0;
    let mut noted_once = false;
    for _ in 0..(2 * (crate::verify::RETRIES + 1) + 2) {
        if !ins(&h).busy() {
            break;
        }
        if !noted_once && fresh_step_two_asks(&mut h) >= 2 {
            note(&mut h, "it may stay red");
            n = requests(&mut h);
            noted_once = true;
        }
        answered(&mut h, &red(&noted(20)));
    }
    assert!(noted_once, "the step was retried by itself: {}", screen_text(&h));
    not_lost(&mut h, "it may stay red", n, "the plan ended on a step red twice");
}

#[test]
fn a_late_note_when_a_step_runs_out_of_room_for_good_is_not_lost() {
    let mut h = page();
    step_one_written(&mut h);
    let n0 = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    assert_eq!(requests(&mut h), n0 + 1, "step 2 is split");
    assert_eq!(answered(&mut h, &plan(&STEPS[1..2])), 1, "asked again by itself");
    note(&mut h, "fewer lines");
    let n = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    if requests(&mut h) > n {
        // Only a split may be asked: answer it as the one step again.
        answered(&mut h, &plan(&STEPS[1..2]));
    }
    not_lost(
        &mut h,
        "fewer lines",
        n,
        "the plan ended on a step out of room twice",
    );
}

// ---- 5. The box while a question is involved ----

const QUESTION: &str = "Q: After a power loss, does the lamp come back on by itself?\nA: Stays off until start is pressed\nA: Comes back on by itself";

/// The page on project `mine`, a free relay serving `ask`, as the
/// question-card tests set it up (`ui_tests::ask_enter`).
fn asking_page() -> Harness {
    use crate::claude::{Free, Incoming, Takes};
    let mut v = crate::instruct_tests::mine();
    v.chat.receive(Incoming::Proxy(false));
    v.chat.set_free_base("https://relay.example");
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    v.chat.receive(Incoming::Free(Free::Open));
    let mut app = crate::app::App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    if !h.has("agent instruction") {
        h.press("tab claude");
    }
    h.wait(0.3);
    h
}

/// The small model answers its request in flight with `text`.
fn question_arrives(h: &mut Harness, text: &str) {
    use crate::claude::Incoming;
    let (seq, _) = sim(h).side.sent.last().cloned().expect("a question request");
    let v = sim(h);
    v.side.inbox.push(Incoming::Chunk {
        seq,
        text: crate::instruct_tests::stream(text),
    });
    v.side.inbox.push(Incoming::End { seq });
    h.wait(0.8);
}

fn card_open(h: &mut Harness) -> bool {
    use crate::ask::State;
    sim(h)
        .card
        .as_ref()
        .is_some_and(|c| c.state == State::Open && c.picked.is_none() && c.shown().is_some())
}

/// Sends "make the lamp latch" with Enter, the ask round trip out.
fn sent_with_ask_out() -> Harness {
    let mut h = asking_page();
    type_in(&mut h, "make the lamp latch");
    tap_key(&mut h, Key::Enter);
    assert_eq!(sim(&mut h).link.sent.len(), 1, "the instruction went");
    assert!(!sim(&mut h).side.sent.is_empty(), "the question was asked");
    h
}

#[test]
fn keys_typed_right_after_send_while_the_question_is_asked_are_kept() {
    let mut h = sent_with_ask_out();
    // Straight on, the focus where Send left it.
    focus_box(&mut h);
    for c in ["k", "e", "e", "p"] {
        h.frame(vec![Event::Text(c.into())]);
    }
    h.frame(vec![]);
    assert_eq!(ins(&h).draft, "keep", "every key typed is in the box");
    question_arrives(&mut h, QUESTION);
    assert_eq!(
        ins(&h).draft,
        "keep",
        "the question's arrival keeps what was typed"
    );
}

#[test]
fn while_a_question_waits_the_box_takes_a_note_or_its_tip_says_to_answer_first() {
    let mut h = sent_with_ask_out();
    question_arrives(&mut h, QUESTION);
    assert!(card_open(&mut h), "the question is open");
    let tip = tip_of(&mut h, "agent instruction");
    type_in(&mut h, "keep it short");
    tap_key(&mut h, Key::Enter);
    h.frame(vec![]);
    let took = ins(&h).notes.iter().any(|n| n == "keep it short");
    if !took {
        assert!(
            !tip.contains("type a note to steer it"),
            "the box takes no note while the question waits, yet its tip says to type one: {tip}"
        );
        assert!(
            tip.contains("answer"),
            "the box's tip says to answer the question first: {tip}"
        );
    }
}

#[test]
fn once_the_question_is_answered_notes_work_for_the_rest_of_the_run() {
    let mut h = sent_with_ask_out();
    question_arrives(&mut h, QUESTION);
    assert!(card_open(&mut h));
    h.press("agent answer 0");
    h.wait(0.3);
    assert!(ins(&h).busy(), "the run goes on: {}", screen_text(&h));
    note(&mut h, "keep it short");
    assert_eq!(
        ins(&h).notes,
        vec!["keep it short".to_string()],
        "the note is taken: {}",
        screen_text(&h)
    );
    let n = requests(&mut h);
    let _ = answered(&mut h, &red(LAMP));
    assert!(requests(&mut h) > n, "a fix is asked");
    assert!(
        last_message(&mut h).contains("keep it short"),
        "{}",
        last_message(&mut h)
    );
}

// ---- Smaller ----

#[test]
fn at_eight_notes_sends_tip_says_the_note_was_not_added_and_how_to_get_stop_back() {
    let mut h = working("make the lamp latch");
    for k in 1..=8 {
        note(&mut h, &format!("note number {k}"));
    }
    type_in(&mut h, "note number 9");
    let tip = tip_of(&mut h, "agent send");
    assert!(
        tip.contains("not added") || tip.contains("not be added") || tip.contains("is not taken"),
        "the tip says this note was not added: {tip}"
    );
    assert!(
        tip.contains("stop") && (tip.contains("clear") || tip.contains("empty")),
        "the tip says how to get Stop back: {tip}"
    );
}

#[test]
fn a_note_with_shift_enter_line_breaks_is_one_line_and_the_tip_promises_none() {
    let mut h = working("make the lamp latch");
    let tip = tip_of(&mut h, "agent instruction");
    type_in(&mut h, "line one");
    let shift_enter = |pressed| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    };
    h.frame(vec![shift_enter(true)]);
    h.frame(vec![shift_enter(false)]);
    h.frame(vec![Event::Text("line two".into())]);
    tap_key(&mut h, Key::Enter);
    h.frame(vec![]);
    assert_eq!(ins(&h).notes.len(), 1, "one note: {:?}", ins(&h).notes);
    let shown: Vec<String> = drawn_texts(&h)
        .into_iter()
        .filter(|t| t.contains("You added: line one"))
        .collect();
    assert_eq!(shown.len(), 1, "the note is shown: {shown:?}");
    assert!(
        !shown[0].contains('\n') && shown[0].contains("line two"),
        "shown as one line: {:?}",
        shown[0]
    );
    assert!(
        !tip.contains("new line") && !tip.contains("shift"),
        "the box's tip promises no line breaks in a note: {tip}"
    );
}

#[test]
fn the_pages_asked_again_request_lists_each_note_once() {
    let mut h = working("make the lamp latch");
    note(&mut h, "add three comment lines");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 1, "asked again");
    let msg = last_message(&mut h);
    assert_eq!(
        msg.matches("add three comment lines").count(),
        1,
        "the note once: {msg}"
    );
    assert_eq!(listed(&msg).1, vec!["add three comment lines".to_string()]);
}

#[test]
fn eight_long_notes_leave_the_history_records_why_and_result_whole() {
    let mut h = working("make the lamp latch");
    for k in 0..8 {
        let long = format!("note {k}: {}", "keep the lamp exactly as it is now ".repeat(56));
        h.app.sim.as_mut().unwrap().instruct.draft = long;
        h.frame(vec![]);
        h.press("agent send");
        h.wait(0.1);
    }
    assert_eq!(ins(&h).notes.len(), 8, "eight notes taken");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 1, "asked again");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 0, "ends");
    h.apply_by_arrow();
    h.wait(0.3);
    let record = last_record(&mut h);
    assert!(
        record.contains("Why: as asked."),
        "the Why is whole: {}",
        &record[..record.len().min(400)]
    );
    assert!(
        record.contains("(test_lamp_follows.st): passed"),
        "the Result is whole: …{}",
        &record[record.len().saturating_sub(600)..]
    );
}

// ---- A plan on a copy (a new project, a design batch) that ends early
// after a note (the coordinator, 2026-12-12) ----

/// A new project (the example `blink`) in two steps: step 1 passes on
/// the copy, a note comes while step 2 is asked, step 2 runs out of room,
/// is split into itself and asked again; a second note comes while that
/// last try is out, and it runs out of room again: the plan ends early
/// and the program is named. Each note is carried by a later request or
/// listed as not sent, the outcome lists both, and no History record of
/// the new project lists a note no request carried.
#[test]
fn a_new_project_plan_that_ends_early_after_notes_lists_them_and_history_only_what_was_sent() {
    use crate::steps_tests::{PLAN, cut_off};
    let mut h = tall_page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    type_and_send(&mut h, "add a horn and latch the lamp");
    cut_off(sim(&mut h));
    h.wait(0.3);
    crate::instruct_tests::reply(sim(&mut h), PLAN);
    h.wait(0.3);
    assert!(
        asked_last(&mut h).contains("Step 1 of 2"),
        "{}",
        asked_last(&mut h)
    );
    assert_eq!(answered(&mut h, &horn_step()), 1, "step 2 asked");
    let first = requests(&mut h);
    note(&mut h, "sound it twice");
    cut_off(sim(&mut h));
    h.wait(0.3);
    assert!(
        asked_last(&mut h).contains("Do not write any code"),
        "step 2 is split: {}",
        asked_last(&mut h)
    );
    assert_eq!(
        answered(&mut h, &plan(&["Latch the lamp until power off."])),
        1,
        "asked again by itself"
    );
    note(&mut h, "keep it quiet at night");
    let n = requests(&mut h);
    let mut tries = 0;
    while ins(&h).busy() && sim(&mut h).program_name.is_none() && tries < 8 {
        tries += 1;
        if requests(&mut h) > n && asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(&mut h, &plan(&["Latch the lamp until power off."]));
        } else {
            cut_off(sim(&mut h));
            h.wait(0.3);
        }
    }
    h.wait(0.3);
    assert!(
        sim(&mut h).program_name.is_some(),
        "the name of the new program is asked: {}",
        screen_text(&h)
    );
    sim(&mut h).program_name.as_mut().unwrap().input = "horned".into();
    h.frame(vec![]);
    h.press("program ok");
    h.wait(0.5);
    assert!(!ins(&h).busy(), "the plan ended: {}", screen_text(&h));
    not_lost_on_screen(&mut h, "sound it twice", first, "a new project ended early");
    not_lost_on_screen(&mut h, "keep it quiet at night", n, "a new project ended early");
    let shown = screen_text(&h);
    assert!(
        shown.contains("You added: sound it twice") && shown.contains("You added: keep it quiet at night"),
        "the page lists every note with the outcome: {shown}"
    );
    history_lists_only_sent_notes(&mut h, 0, &["sound it twice", "keep it quiet at night"]);
}

/// A three-step design built on the copy: step 1 passes, step 2 runs out
/// of room and is asked again; a note comes while that last try is out,
/// and it runs out of room again: the batch ends early, held for the
/// arrow. The note is listed as not sent (no request carried it), and the
/// version the arrow writes does not list it.
#[test]
fn a_design_batch_that_ends_early_after_a_late_note_lists_it_as_not_sent_and_history_does_not() {
    let mut h = page();
    sim(&mut h).proj.files.insert(
        crate::design_step::DESIGN_FILE.into(),
        crate::design_page_tests::three_step_design(),
    );
    sim(&mut h).proj.save();
    sim(&mut h).design.set_base("https://design.example");
    sim(&mut h)
        .design_link
        .inbox
        .push(crate::claude::Incoming::DesignStatus(
            r#"{"open": true, "agents": ["design"], "design": {"open": true}}"#.into(),
        ));
    h.wait(0.3);
    assert!(h.has("design build"), "{}", screen_text(&h));
    let before = versions(&mut h);
    h.press("design build");
    h.wait(0.3);
    assert_eq!(answered(&mut h, &horn_step()), 1, "step 2 asked");
    let k = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    assert_eq!(requests(&mut h), k + 1, "step 2 asked again");
    note(&mut h, "keep it quiet at night");
    let n = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    let mut tries = 0;
    while ins(&h).busy() && tries < 6 {
        tries += 1;
        if asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(&mut h, &plan(&["Latch the lamp until power off."]));
        } else {
            crate::steps_tests::cut_off(sim(&mut h));
            h.wait(0.3);
        }
    }
    assert!(!ins(&h).busy(), "the batch ended: {}", screen_text(&h));
    not_lost_on_screen(&mut h, "keep it quiet at night", n, "a design batch ended early");
    assert!(
        ins(&h).pending.is_some(),
        "held for the arrow: {}",
        screen_text(&h)
    );
    h.press("agent deploy");
    h.wait(0.5);
    assert_ne!(main_st(&h), LAMP, "the arrow wrote the steps finished");
    history_lists_only_sent_notes(&mut h, before, &["keep it quiet at night"]);
}

// ---- Probes of the fix (the coordinator, 2026-12-12) ----

/// A note carried by a request that never reached the service (the link
/// could not reach it): it was not used, so unless a later request
/// carries it, the outcome lists it as not sent.
#[test]
fn a_note_whose_request_never_reached_the_service_is_not_counted_as_sent() {
    let mut h = working("make the lamp latch");
    note(&mut h, "keep it short");
    let _ = answered(&mut h, &red(LAMP));
    assert!(
        last_message(&mut h).contains("keep it short"),
        "the fix carries the note"
    );
    let (seq, _) = sim(&mut h).link.sent.last().cloned().expect("a request");
    sim(&mut h).link.inbox.push(crate::claude::Incoming::Unreachable {
        seq,
        why: "connection refused".into(),
    });
    h.wait(0.5);
    let n = requests(&mut h);
    not_lost(
        &mut h,
        "keep it short",
        n,
        "the request never reached the service",
    );
}

// ---- Notes on a plan on a copy, as drawn (the coordinator's grading
// pass, 2026-12-12) ----

/// The three-step design built on the copy, ended early and held: step
/// 1 passes, step 2 runs out of room; `carried` are typed while step 2's
/// first ask is out (its retry carries them), `late` while the retry is
/// out (no request carries them); the retry runs out of room too.
fn design_batch_held(carried: &[&str], late: &[&str]) -> Harness {
    let mut h = page();
    sim(&mut h).proj.files.insert(
        crate::design_step::DESIGN_FILE.into(),
        crate::design_page_tests::three_step_design(),
    );
    sim(&mut h).proj.save();
    sim(&mut h).design.set_base("https://design.example");
    sim(&mut h)
        .design_link
        .inbox
        .push(crate::claude::Incoming::DesignStatus(
            r#"{"open": true, "agents": ["design"], "design": {"open": true}}"#.into(),
        ));
    h.wait(0.3);
    h.press("design build");
    h.wait(0.3);
    assert_eq!(answered(&mut h, &horn_step()), 1, "step 2 asked");
    for text in carried {
        note(&mut h, text);
    }
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    for text in late {
        note(&mut h, text);
    }
    let mut tries = 0;
    while ins(&h).busy() && tries < 6 {
        tries += 1;
        if asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(&mut h, &plan(&["Latch the lamp until power off."]));
        } else {
            crate::steps_tests::cut_off(sim(&mut h));
            h.wait(0.3);
        }
    }
    assert!(!ins(&h).busy(), "the batch ended: {}", screen_text(&h));
    assert!(ins(&h).pending.is_some(), "held for the arrow");
    h
}

/// How many checks the page says did not pass (0 when it says none).
fn checks_not_passed(h: &Harness) -> usize {
    let page = screen_text(h);
    let low = page.to_lowercase();
    let Some(at) = low.find(" did not pass") else {
        return 0;
    };
    let before: Vec<&str> = low[..at].split_whitespace().collect();
    let k = before.len();
    if k >= 2 && before[k - 1].starts_with("check") {
        before[k - 2].parse().unwrap_or(0)
    } else {
        0
    }
}

/// The notes are listed, and never counted as checks that did not pass:
/// held, and after the arrow applies it, the count is the same as the
/// same batch's without notes.
#[test]
fn a_design_batch_with_notes_counts_the_same_checks_as_without_held_and_applied() {
    let mut plain = design_batch_held(&[], &[]);
    let mut noted = design_batch_held(&["sound it twice"], &["keep it quiet at night"]);
    let (p, n) = (checks_not_passed(&plain), checks_not_passed(&noted));
    assert_eq!(n, p, "held: notes add no check: {}", screen_text(&noted));
    let page = screen_text(&noted);
    for text in [
        "You added: sound it twice",
        "You added: keep it quiet at night",
        "not sent",
    ] {
        assert!(page.contains(text), "held: the page shows {text:?}: {page}");
    }
    plain.press("agent deploy");
    plain.wait(0.5);
    noted.press("agent deploy");
    noted.wait(0.5);
    let (p, n) = (checks_not_passed(&plain), checks_not_passed(&noted));
    assert_eq!(n, p, "applied: notes add no check: {}", screen_text(&noted));
}

/// After the arrow applies a batch that ended early with notes, the tab
/// still lists them and says which were not sent (docs/UI.md "One button":
/// a plan on a copy that ends early, "held, named or applied", lists
/// every note with its outcome and says which were not sent).
#[test]
fn a_design_batch_applied_after_notes_still_lists_them_and_the_not_sent_line() {
    let mut h = design_batch_held(&["sound it twice"], &["keep it quiet at night"]);
    h.press("agent deploy");
    h.wait(0.5);
    let page = screen_text(&h);
    for text in [
        "You added: sound it twice",
        "You added: keep it quiet at night",
        "not sent",
    ] {
        assert!(page.contains(text), "applied: the page shows {text:?}: {page}");
    }
}

/// A change applied whose only lines beyond the plain result are notes
/// that were sent reads Done, with no not-sent line and no check counted.
#[test]
fn an_applied_change_whose_only_extra_lines_are_sent_notes_reads_done() {
    let mut h = working("make the lamp latch");
    note(&mut h, "first: use a latch");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 1, "asked again");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 0, "ends");
    h.apply_by_arrow();
    h.wait(0.3);
    let head = super::too_big_steps::drawn_in(&h, "agent result")
        .into_iter()
        .map(|(t, ..)| t)
        .collect::<Vec<_>>()
        .join(" ");
    let page = screen_text(&h);
    assert!(
        head.trim_start().starts_with("Done"),
        "the head reads Done: {head:?}; page: {page}"
    );
    assert!(!page.contains("not sent"), "the note was sent: {page}");
    assert_eq!(checks_not_passed(&h), 0, "{page}");
}

/// The applied change's tab keeps listing the note it was given ("a run
/// that ends by any path ... lists every note with its outcome").
#[test]
fn an_applied_changes_tab_keeps_listing_its_sent_notes() {
    let mut h = working("make the lamp latch");
    note(&mut h, "first: use a latch");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 1, "asked again");
    assert_eq!(answered(&mut h, &answer(&noted(3))), 0, "ends");
    let held = screen_text(&h);
    assert!(held.contains("You added: first: use a latch"), "held: {held}");
    h.apply_by_arrow();
    h.wait(0.3);
    let page = screen_text(&h);
    assert!(
        page.contains("You added: first: use a latch"),
        "applied: the tab lists the note: {page}"
    );
}

/// Eight long notes on a held batch: at the panel's default width each is
/// drawn whole (wrapped, not cut short) and the panels keep their width.
#[test]
fn eight_long_notes_on_a_held_batch_keep_the_panels_width_and_are_not_elided() {
    let h0 = page();
    let (left, right) = (h0.rect("left"), h0.rect("right"));
    drop(h0);
    let texts: Vec<String> = (1..=8)
        .map(|k| {
            format!(
                "note {k}: {}",
                "keep every comment line short and plain ".repeat(6).trim_end()
            )
        })
        .collect();
    let late: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut h = design_batch_held(&[], &late);
    h.wait(0.5);
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 1.0 && r.abs() <= 1.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    let page = screen_text(&h);
    for k in 1..=8 {
        let start = format!("note {k}: keep every");
        assert!(page.contains(&start), "note {k} is drawn: {page}");
        assert!(!h.elided(&start), "note {k} is cut short");
    }
}

/// The same eight long notes on a held batch are drawn whole, so what
/// the not-sent line asks to send again can be read.
#[test]
fn eight_long_notes_on_a_held_batch_are_drawn_whole() {
    let texts: Vec<String> = (1..=8)
        .map(|k| {
            format!(
                "note {k}: {}",
                "keep every comment line short and plain ".repeat(6).trim_end()
            )
        })
        .collect();
    let late: Vec<&str> = texts.iter().map(String::as_str).collect();
    let mut h = design_batch_held(&[], &late);
    h.wait(0.5);
    let shown: String = drawn_texts(&h).join(" ");
    let squashed: String = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    for t in &texts {
        assert!(squashed.contains(t.as_str()), "drawn whole: {t}");
    }
}
