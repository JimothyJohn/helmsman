//! A note the engineer sent is never lost without a word, on a box (the
//! reviewer's round on feat/steer-mid-run, 2026-12-12, the coordinator's
//! contract): either a later request carries it, or the run's outcome
//! lists "You added: ..." and says it was not sent when no request carried
//! it. A History record lists only notes a request of that change
//! carried. The page's half is `ui_tests/steer_notes_lost.rs`.

use super::steer_notes_tests::{messages_from, note, type_in};
use super::too_big_steps_tests::{
    INSTRUCTION, NAMES, answer, answer_and_hold_the_save, answered, asked, asked_last, assert_stop_only,
    box_page, box_step_one_asked, box_step_two_asked, box_stopped, broken, deliver, gap_ends, gap_tap, has,
    noted, saves, screen_text,
};
use super::*;
use crate::instruct_tests::LAMP;

/// Everything the run's outcome says.
fn outcome_text(h: &mut Harness) -> String {
    h.bv().instruct.outcome.as_ref().map_or_else(String::new, |o| {
        format!(
            "{}\n{}\n{}",
            o.status,
            o.why.clone().unwrap_or_default(),
            o.problems.join("\n")
        )
    })
}

/// The contract: `text`, sent by the engineer after `n` messages went to
/// the box's Agent, is carried by a later message, or the outcome lists it
/// and says it was not sent.
#[track_caller]
fn not_lost(h: &mut Harness, text: &str, n: usize, when: &str) {
    if messages_from(h, n).iter().any(|m| m.contains(text)) {
        return;
    }
    let o = outcome_text(h);
    assert!(
        !h.bv().instruct.busy(),
        "{when}: the run neither carried the note nor ended: {}",
        screen_text(h)
    );
    assert!(
        o.contains(&format!("You added: {text}")) && o.contains("not sent"),
        "{when}: no message carried the note, and the outcome does not list it as not sent.\n\
         outcome: {o}\npage: {}",
        screen_text(h)
    );
}

/// Sends a note while a step's save is on its way: typed, then Enter.
fn note_in_the_gap(h: &mut Harness, text: &str) {
    type_in(h, text);
    gap_tap(h, egui::Key::Enter);
    h.frame(vec![]);
    assert!(
        h.bv().instruct.notes.iter().any(|n| n == text),
        "the note was taken: {}",
        screen_text(h)
    );
}

// ---- 1. A note while a step is being saved ----

/// The last step's save is on its way when the note comes: there is no
/// next step, so the plan's last answer is asked again with the note
/// (the coordinator's decision, 2026-12-12).
#[test]
fn on_a_box_a_note_sent_while_the_last_step_saves_is_asked_again_with_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20))),
        1,
        "step 3 asked"
    );
    assert!(asked_last(&mut h).contains(NAMES[2]));
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(31)));
    let n = asked(&mut h);
    note_in_the_gap(&mut h, "end with a blank comment");
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    let after = messages_from(&mut h, n);
    assert!(
        after.iter().any(|m| m.contains("end with a blank comment")),
        "the last step is asked again with the note; messages after it: {after:?}; outcome: {}; page: {}",
        outcome_text(&mut h),
        screen_text(&h)
    );
}

/// The same while step 2 of 3 saves: step 3 carries the note.
#[test]
fn on_a_box_a_note_sent_while_a_middle_step_saves_goes_with_the_next_step() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(20)));
    let n = asked(&mut h);
    note_in_the_gap(&mut h, "number them from one");
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    let after = messages_from(&mut h, n);
    assert_eq!(after.len(), 1, "step 3 once: {after:?}");
    assert!(
        after[0].contains(NAMES[2]) && after[0].contains("number them from one"),
        "{}",
        after[0]
    );
}

// ---- 2. Stop, a refused save, a dropped step, between steps ----

#[test]
fn on_a_box_a_note_sent_while_a_step_saves_then_stop_is_listed_as_not_sent() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    note_in_the_gap(&mut h, "number them from one");
    assert_stop_only(&h, "the note taken, the box empty");
    h.press("agent stop");
    h.frame(vec![]);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    not_lost(&mut h, "number them from one", n, "Stop while the step saved");
}

#[test]
fn on_a_box_a_note_sent_while_a_save_the_box_refuses_is_on_its_way_is_listed_as_not_sent() {
    let b = Bench::new();
    let (jar, jb) = (Jar::default(), Jar::default());
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    // A second page saves main.st while step 1 is asked: step 1's save
    // will be refused (a version conflict).
    let mut c = page(&b, &jb, Some(("alice", ALICE)));
    c.projects.open_project("line");
    settle(&b, &jb, &mut c.projects);
    c.projects.open_file("main.st");
    settle(&b, &jb, &mut c.projects);
    let theirs = format!("(* theirs *)\n{LAMP}");
    c.projects.current_mut().unwrap().text.clone_from(&theirs);
    c.projects.save();
    settle(&b, &jb, &mut c.projects);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    note_in_the_gap(&mut h, "number them from one");
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    assert_eq!(on_box(&b, "line", "main.st"), theirs, "the save was refused");
    not_lost(&mut h, "number them from one", n, "the step's save refused");
}

#[test]
fn on_a_box_a_note_sent_while_a_step_saves_then_the_project_switched_is_listed_as_not_sent() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    make(&b, &jar, &mut h.bv().projects, "second", &[("main.st", LAMP)]);
    settle_box(&b, &jar, &mut h);
    open_line(&b, &jar, &mut h);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    note_in_the_gap(&mut h, "number them from one");
    h.bv().projects.open_project("second");
    sent.extend(settle_box(&b, &jar, &mut h));
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    assert_eq!(asked(&mut h), n, "nothing more is asked of the old plan");
    not_lost(
        &mut h,
        "number them from one",
        n,
        "the step dropped by a project switch",
    );
}

// ---- 3. The planning request was out when the note came ----

/// [`INSTRUCTION`] sent and answered over the cap: the plan is asked.
fn box_plan_asked(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) {
    h.bv().instruct.draft = INSTRUCTION.into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(b, jar, h));
    assert_eq!(
        answered(b, jar, h, sent, &answer(&noted(31))),
        1,
        "a plan is asked"
    );
}

#[test]
fn on_a_box_a_note_while_the_plan_is_asked_then_words_only_is_asked_again_with_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_plan_asked(&b, &jar, &mut h, &mut sent);
    note(&mut h, "keep them in order");
    let more = answered(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "Do you want the notes numbered from zero or one?",
    );
    assert_eq!(more, 1, "asked again with the note: {}", screen_text(&h));
    assert!(asked_last(&mut h).contains("keep them in order"));
}

#[test]
fn on_a_box_a_note_while_the_plan_is_asked_then_code_is_asked_again_and_history_lists_no_unsent_note() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    let before = h.bv().projects.history.last().map_or(0, |r| r.n);
    box_plan_asked(&b, &jar, &mut h, &mut sent);
    note(&mut h, "keep them in order");
    let n = asked(&mut h);
    let _ = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(5)));
    let asked_again = messages_from(&mut h, n)
        .iter()
        .any(|m| m.contains("keep them in order"));
    for _ in 0..4 {
        if !h.bv().instruct.busy() {
            break;
        }
        let _ = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(5)));
    }
    if h.bv().instruct.pending.is_some() {
        apply_on_box(h.bv());
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.3);
        sent.extend(settle_box(&b, &jar, &mut h));
    }
    let carried = messages_from(&mut h, 0)
        .iter()
        .any(|m| m.contains("keep them in order"));
    let revs: Vec<u32> = h
        .bv()
        .projects
        .history
        .iter()
        .map(|r| r.n)
        .filter(|&k| k > before)
        .collect();
    for k in revs {
        let page = b.json(&format!("/api/projects/line/history/{k}"));
        let text = page["page"].as_str().unwrap_or_default().to_string();
        assert!(
            carried || !text.contains("You added: keep them in order"),
            "revision {k} lists the note though no message carried it: {text}"
        );
    }
    assert!(
        asked_again,
        "a code answer to the plan request after a note is asked again with it: {}",
        screen_text(&h)
    );
}

// ---- 4. The box's limits stop a plan after a note ----

#[test]
fn on_a_box_a_plan_stopped_at_a_limit_after_a_note_lists_it_as_not_sent_beside_not_done() {
    for (limit, why) in [
        (
            "time",
            "stopped at the time budget; send another message to continue",
        ),
        (
            "model turns",
            "stopped at the 24 model turns budget; send another message to continue",
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        note(&mut h, "number them from one");
        let n = asked(&mut h);
        let _ = box_stopped(&b, &jar, &mut h, &mut sent, "budget", why);
        h.wait(0.5);
        sent.extend(settle_box(&b, &jar, &mut h));
        not_lost(&mut h, "number them from one", n, limit);
        let o = outcome_text(&mut h);
        assert!(
            o.to_lowercase().contains("not done"),
            "{limit}: the not-done lines stay: {o}"
        );
    }
}

// ---- The race the old dev test pinned ----

/// Stop, then Send, while a step's save is on its way, and the old step's
/// save lands while the new run's request is out: nothing of the old plan
/// is asked or saved again, and the new run goes on as its own.
#[test]
fn on_a_box_a_new_run_in_flight_when_the_old_steps_save_lands_is_left_alone() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    assert_stop_only(&h, "the save on its way");
    h.press("agent stop");
    h.frame(vec![]);
    h.bv().instruct.draft = "comment it".into();
    h.frame(vec![]);
    let n = asked(&mut h);
    h.press("agent send");
    h.frame(vec![]);
    let out = std::mem::take(&mut h.bv().psent);
    assert_eq!(saves(&out), 0, "no save goes out with the new run");
    if !out.is_empty() {
        deliver(&b, &jar, &mut h, out);
    }
    assert_eq!(
        asked(&mut h),
        n + 1,
        "the new instruction is out: {}",
        screen_text(&h)
    );
    assert!(asked_last(&mut h).contains("comment it"));
    sent.extend(held.iter().cloned());
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(
        asked(&mut h),
        n + 1,
        "nothing more asked: {:?}",
        messages_from(&mut h, n)
    );
    assert_eq!(saves(&sent), 1, "step 1 saved once, nothing else");
    assert!(h.bv().instruct.busy(), "the new run is still out");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(12)));
    assert_eq!(more, 0);
    for m in messages_from(&mut h, n) {
        assert!(!m.contains(NAMES[1]), "the old plan's step 2 is never asked: {m}");
    }
    assert!(
        has(&h, "agent pending"),
        "the new change is held: {}",
        screen_text(&h)
    );
    assert_eq!(saves(&sent), 1, "nothing of the old plan saved again");
}

// ---- Smaller: the instruction put back between steps ----

/// Up in the empty box while a step saves puts the instruction back; that
/// is no note: Stop stays the button and Enter adds nothing.
#[test]
fn on_a_box_the_instruction_put_back_between_steps_keeps_stop_and_is_no_note() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
    gap_tap(&mut h, egui::Key::ArrowUp);
    h.frame(vec![]);
    let put_back = h.bv().instruct.draft.clone();
    assert_stop_only(&h, &format!("the instruction put back ({put_back:?})"));
    gap_tap(&mut h, egui::Key::Enter);
    h.frame(vec![]);
    assert!(
        h.bv().instruct.notes.is_empty(),
        "Enter on the instruction put back adds no note: {:?}",
        h.bv().instruct.notes
    );
    assert_eq!(asked(&mut h), n, "nothing sent");
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    let after = messages_from(&mut h, n);
    assert_eq!(after.len(), 1, "step 2 once: {after:?}");
}

// ---- A design batch on a box, built on the copy, that ends early ----

/// A two-step design built on the copy (the coordinator, 2026-12-12): a
/// note while step 1 is asked (step 2 carries it), another while step 2,
/// the last, is asked; step 2 stops at the box's time budget, so the
/// batch ends early. The page lists both notes and says the second was
/// not sent (no message carried it), and no History record lists a note
/// no message carried.
#[test]
fn on_a_box_a_design_batch_stopped_at_a_limit_after_notes_lists_them_and_history_only_what_was_sent() {
    use crate::box_design_tests::{answer as step, horn, lamp_and_horn_design};
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().design.shelved = false;
    h.bv().design.read = Some(crate::design_step::Read::new(
        lamp_and_horn_design(),
        1,
        "A lamp.".into(),
    ));
    h.bv().keep_design();
    sent.extend(settle_box(&b, &jar, &mut h));
    h.bv().build_design(&egui::Context::default());
    h.frame(vec![]);
    assert_eq!(asked(&mut h), 1, "step 1 asked: {}", screen_text(&h));
    note(&mut h, "sound it twice");
    assert_eq!(
        answered(
            &b,
            &jar,
            &mut h,
            &mut sent,
            &step(&horn(), &crate::instruct_tests::horn_follows())
        ),
        1,
        "step 2 asked: {}",
        screen_text(&h)
    );
    assert!(
        asked_last(&mut h).contains("sound it twice"),
        "step 2 carries the first note"
    );
    note(&mut h, "keep it quiet at night");
    let n = asked(&mut h);
    let _ = box_stopped(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "budget",
        "stopped at the time budget; send another message to continue",
    );
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    let late = messages_from(&mut h, n)
        .iter()
        .any(|m| m.contains("keep it quiet at night"));
    let page = screen_text(&h);
    if !late {
        assert!(
            !h.bv().instruct.busy(),
            "the batch neither asked again nor ended: {page}"
        );
        assert!(
            page.contains("You added: keep it quiet at night") && page.contains("not sent"),
            "no message carried the late note, and the page does not list it as not sent: {page}"
        );
    }
    assert!(
        page.contains("You added: sound it twice"),
        "the page lists the first note: {page}"
    );
    if h.bv().instruct.pending.is_some() {
        apply_on_box(h.bv());
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.3);
        sent.extend(settle_box(&b, &jar, &mut h));
    }
    let open = h
        .bv()
        .projects
        .open
        .as_ref()
        .expect("a project open")
        .name
        .clone();
    let carried = messages_from(&mut h, 0);
    let revs: Vec<u32> = h.bv().projects.history.iter().map(|r| r.n).collect();
    assert!(!revs.is_empty(), "the batch wrote what it finished");
    for k in revs {
        let text = b.json(&format!("/api/projects/{open}/history/{k}"))["page"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        for n in ["sound it twice", "keep it quiet at night"] {
            if text.contains(&format!("You added: {n}")) {
                assert!(
                    carried.iter().any(|m| m.contains(n)),
                    "revision {k} of {open} lists \"{n}\" though no message carried it: {text}"
                );
            }
        }
    }
}

// ---- Probes of the fix (the coordinator, 2026-12-12) ----

/// The plan's last step saved while a note was typed: asked again with
/// the note (the contract above). Returns how many messages had gone out
/// before that ask.
fn last_step_asked_again(
    b: &Bench,
    jar: &Jar,
    h: &mut Harness,
    sent: &mut Vec<PReq>,
    notes: &[&str],
) -> usize {
    box_step_two_asked(b, jar, h, sent);
    assert_eq!(answered(b, jar, h, sent, &answer(&noted(20))), 1, "step 3 asked");
    let held = answer_and_hold_the_save(b, jar, h, &answer(&noted(31)));
    let n = asked(h);
    for text in notes {
        note_in_the_gap(h, text);
    }
    gap_ends(b, jar, h, sent, held);
    assert_eq!(asked(h), n + 1, "step 3 asked again once: {}", screen_text(h));
    n
}

/// The last step, asked again for a late note, fails its checks on that
/// ask and every fix: step 3 as saved stands on the box, nothing is saved
/// twice, and the outcome does not say step 3 was not done.
#[test]
fn on_a_box_the_last_step_asked_again_for_a_note_that_then_fails_keeps_the_saved_step_and_says_so() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    let _ = last_step_asked_again(&b, &jar, &mut h, &mut sent, &["end with a blank comment"]);
    for _ in 0..2 * (usize::from(crate::verify::RETRIES) + 1) + 2 {
        if !h.bv().instruct.busy() {
            break;
        }
        answered(&b, &jar, &mut h, &mut sent, &broken());
    }
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(31), "step 3 as saved stands");
    assert_eq!(saves(&sent), 3, "each step saved once, nothing twice");
    let o = outcome_text(&mut h);
    let low = o.to_lowercase();
    assert!(
        !low.contains("step 3 was not done") && !o.contains("Not done: step 3"),
        "step 3 was saved: the outcome must not say it was not done: {o}"
    );
    assert!(
        o.contains("You added: end with a blank comment"),
        "the note is listed: {o}"
    );
}

/// Two notes typed while the last step saves: one more ask, carrying
/// both, not two.
#[test]
fn on_a_box_two_notes_while_the_last_step_saves_ask_once_more_not_twice() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    let n = last_step_asked_again(
        &b,
        &jar,
        &mut h,
        &mut sent,
        &["end with a blank comment", "keep the order"],
    );
    let m = asked_last(&mut h);
    assert!(
        m.contains("end with a blank comment") && m.contains("keep the order"),
        "{m}"
    );
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(30))),
        0,
        "no third ask"
    );
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(asked(&mut h), n + 1, "{:?}", messages_from(&mut h, n));
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
}

/// A note in every save of the last step: each asks once more until the
/// run holds 8 notes; the ninth is not taken, and the plan ends. No loop.
#[test]
fn on_a_box_notes_in_each_save_of_the_last_step_stop_at_eight_and_the_plan_ends() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    let n = last_step_asked_again(&b, &jar, &mut h, &mut sent, &["note 1"]);
    // Each answer differs from the one saved before it, so each is saved.
    for k in 2..=8 {
        let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(30 + k)));
        note_in_the_gap(&mut h, &format!("note {k}"));
        gap_ends(&b, &jar, &mut h, &mut sent, held);
        assert_eq!(
            asked(&mut h),
            n + k,
            "asked again for note {k}: {}",
            screen_text(&h)
        );
    }
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(40)));
    type_in(&mut h, "note 9");
    gap_tap(&mut h, egui::Key::Enter);
    h.frame(vec![]);
    assert_eq!(h.bv().instruct.notes.len(), 8, "the ninth is not taken");
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(asked(&mut h), n + 8, "nothing more asked");
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
}

/// A note carried by a message that never reached the box's Agent (the
/// request could not be made or the stream broke): it was not used, so
/// unless a later message carries it, the outcome lists it as not sent.
#[test]
fn on_a_box_a_note_whose_message_broke_on_the_way_is_not_counted_as_sent() {
    use crate::box_agent::Incoming;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    note(&mut h, "number them from one");
    assert_eq!(
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20))),
        1,
        "step 3 asked"
    );
    assert!(asked_last(&mut h).contains("number them from one"));
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    h.bv().agent.apply(Incoming::Failed {
        seq,
        why: "connection refused".into(),
    });
    let n = asked(&mut h);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    if asked(&mut h) > n {
        // Asked again: that message carries it, if it is answered.
        return;
    }
    not_lost(&mut h, "number them from one", n, "the message broke on the way");
}

/// The last step, asked again for a late note, comes back the same as
/// saved (the note needed no change): step 3 as saved stands, nothing is
/// saved twice, and the outcome does not say step 3 was not done.
#[test]
fn on_a_box_the_last_step_asked_again_for_a_note_that_comes_back_unchanged_keeps_the_saved_step() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    let n = last_step_asked_again(&b, &jar, &mut h, &mut sent, &["end with a blank comment"]);
    for _ in 0..2 * (usize::from(crate::verify::RETRIES) + 1) + 2 {
        if !h.bv().instruct.busy() {
            break;
        }
        answered(&b, &jar, &mut h, &mut sent, &answer(&noted(31)));
    }
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(31), "step 3 as saved stands");
    assert_eq!(saves(&sent), 3, "each step saved once, nothing twice");
    let o = outcome_text(&mut h);
    assert!(
        !o.to_lowercase().contains("step 3 was not done") && !o.contains("Not done: step 3"),
        "step 3 was saved: the outcome must not say it was not done: {o}"
    );
    assert_eq!(
        asked(&mut h),
        n + 1,
        "the same answer is no failure to fix: {:?}",
        messages_from(&mut h, n)
    );
}
