//! Eight Describe and deploy messages that said the wrong thing or nothing
//! (the cards describe-stop-after-last-step, describe-limit-words,
//! describe-not-done-under-checks, describe-head-clips-advice,
//! describe-box-time-stop-wording, deploy-refusal-names-direction,
//! describe-stop-undo-lost; the eighth, describe-overlong-send-silent, is
//! `ui_tests/send_states.rs`). Each is driven the way the engineer meets
//! it: a box with its real API, the page's own buttons, and the words the
//! page puts on the screen.

use super::too_big_steps_tests::{
    answer, answer_and_hold_the_save, answered, asked, box_page, box_step_one_asked, box_step_two_asked,
    box_stopped, gap_ends, noted, saves, screen_text, status,
};
use super::*;
use crate::instruct::{Kind, Outcome};
use crate::instruct_tests::LAMP;

/// Words the engineer is never shown (the Voice section: no relay, and the
/// box's own "send another message", which is not what the page says).
const INTERNAL: [&str; 4] = ["relay", "model turns", "relay steps", "send another message"];

#[track_caller]
fn no_internal_words(said: &str) {
    let low = said.to_lowercase();
    for w in INTERNAL {
        assert!(!low.contains(w), "no {w:?} in what the engineer reads: {said}");
    }
}

/// Everything the run's outcome says: status, reason, each problem.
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

// ---- 1. describe-stop-after-last-step ----

/// Stop while the plan's LAST step is being saved: the plan ends like a
/// normal finish (decided in review 2026-12-14): "All 3 steps applied.",
/// not red, nothing put back in the box, and no claim that steps were not
/// asked for.
#[test]
fn on_a_box_stop_while_the_last_step_saves_ends_the_plan_like_a_normal_finish() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    // Step 2 answered and saved; step 3 asked; step 3 answered, its save
    // on its way.
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20))), 1);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(31)));
    h.press("agent stop");
    h.frame(vec![]);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    let o = h.bv().instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status.starts_with("All 3 steps applied. Step 3 of 3:"),
        "a normal finish: {:?}",
        o.status
    );
    assert_eq!(o.kind, Kind::Applied, "not red: {o:?}");
    let page = screen_text(&h);
    for wrong in ["Stopped after", "were not asked for", "not done"] {
        assert!(!page.contains(wrong), "no {wrong:?}: {page}");
    }
    assert_eq!(
        h.bv().instruct.draft,
        "",
        "the instruction is not put back in the box"
    );
    assert_eq!(on_box(&b, "line", "main.st"), noted(31), "the last step is saved");
    assert!(!h.bv().instruct.busy(), "the plan ended");
}

/// The other side of it: a Stop in the middle of the plan still says the
/// steps after it were not asked for.
#[test]
fn on_a_box_stop_while_a_middle_step_saves_still_says_the_steps_after_it_were_not_asked_for() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    h.press("agent stop");
    h.frame(vec![]);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    assert_eq!(
        status(&mut h),
        "Stopped after step 1 of 3: it was applied and sent to the box to save, and the steps after it were not asked for."
    );
    assert_eq!(asked(&mut h), n, "step 2 was not asked for");
}

// ---- 7. describe-stop-undo-lost ----

/// A plan with step 1 written and the plan stopped in the middle: `saving`
/// is a Stop while step 1's save is on its way, otherwise a Stop while
/// step 2 is asked. Returns once the page is quiet.
fn stopped_mid_plan(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>, saving: bool) {
    if saving {
        box_step_one_asked(b, jar, h, sent);
        let held = answer_and_hold_the_save(b, jar, h, &answer(&noted(10)));
        h.press("agent stop");
        h.frame(vec![]);
        gap_ends(b, jar, h, sent, held);
    } else {
        box_step_two_asked(b, jar, h, sent);
        h.press("agent stop");
        h.frame(vec![]);
        sent.extend(settle_box(b, jar, h));
        h.wait(0.5);
        sent.extend(settle_box(b, jar, h));
    }
}

/// After a Stop in the middle of a plan (while a step saves, or while the
/// next is asked), the step just written keeps its Undo, and it puts the
/// file back as it was before that step.
fn on_a_box_the_step_written_before_a_stop_keeps_its_undo_and_it_works_when(saving: bool) {
    {
        let when = if saving {
            "Stop while the step saves"
        } else {
            "Stop while step 2 is asked"
        };
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        stopped_mid_plan(&b, &jar, &mut h, &mut sent, saving);
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(10),
            "{when}: step 1 is saved"
        );
        assert!(!h.bv().instruct.busy(), "{when}: the plan ended");
        assert!(
            h.bv().instruct.undo().is_some(),
            "{when}: the step written keeps its Undo: {}",
            screen_text(&h)
        );
        h.bv().undo_change();
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.5);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(
            on_box(&b, "line", "main.st"),
            LAMP,
            "{when}: Undo put the file back as it was before the step: {}",
            screen_text(&h)
        );
    }
}

#[test]
fn on_a_box_the_step_written_before_a_stop_keeps_its_undo_and_it_works_while_the_step_saves() {
    on_a_box_the_step_written_before_a_stop_keeps_its_undo_and_it_works_when(true);
}

#[test]
fn on_a_box_the_step_written_before_a_stop_keeps_its_undo_and_it_works_while_the_next_step_is_asked() {
    on_a_box_the_step_written_before_a_stop_keeps_its_undo_and_it_works_when(false);
}

/// ...and it is gated as Undo always is: refused once the file was edited
/// since (the box's file is left as it is), and while an instruction runs.
fn on_a_box_the_undo_kept_after_a_stop_is_refused_when_the_file_was_edited_since_when(saving: bool) {
    {
        let when = if saving {
            "Stop while the step saves"
        } else {
            "Stop while step 2 is asked"
        };
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        stopped_mid_plan(&b, &jar, &mut h, &mut sent, saving);
        assert!(
            h.bv().instruct.undo().is_some(),
            "{when}: Undo is kept: {}",
            screen_text(&h)
        );
        // The engineer types in the file: it is no longer what the step wrote.
        let edited = format!("{}(* mine *)\n", noted(10));
        h.bv().projects.current_mut().unwrap().text.clone_from(&edited);
        h.wait(0.3);
        h.bv().undo_change();
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.5);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(10),
            "{when}: the box's file is not put back over an edited file"
        );
        assert_eq!(
            h.bv().projects.current_mut().unwrap().text,
            edited,
            "{when}: the edit is still there"
        );
    }
}

#[test]
fn on_a_box_the_undo_kept_after_a_stop_is_refused_when_the_file_was_edited_since_while_the_step_saves() {
    on_a_box_the_undo_kept_after_a_stop_is_refused_when_the_file_was_edited_since_when(true);
}

#[test]
fn on_a_box_the_undo_kept_after_a_stop_is_refused_when_the_file_was_edited_since_while_the_next_step_is_asked()
 {
    on_a_box_the_undo_kept_after_a_stop_is_refused_when_the_file_was_edited_since_when(false);
}

// ---- 2 and 5. describe-limit-words, describe-box-time-stop-wording ----

const LIMIT_SENTENCE: &str =
    "It reached the most back-and-forth one answer may take (24 rounds) before it was finished.";

/// A plan's step that hits the box's limit of model turns or relay steps
/// says it in plain words, with the number, and never the box's internals.
#[test]
fn on_a_box_a_plan_step_at_the_turn_limit_says_the_most_back_and_forth_in_plain_words() {
    for (name, why) in [
        (
            "model turns",
            "stopped at the 24 model turns budget; send another message to continue",
        ),
        (
            "relay steps",
            "stopped at the 24 relay steps budget; send another message to continue",
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = box_stopped(&b, &jar, &mut h, &mut sent, "budget", why);
        h.wait(1.0);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(more, 0, "{name}: no split, nothing asked");
        let said = outcome_text(&mut h);
        assert!(said.contains(LIMIT_SENTENCE), "{name}: the sentence: {said}");
        no_internal_words(&said);
        no_internal_words(&screen_text(&h));
    }
}

/// Outside a plan, one instruction that hits the same limit says the same
/// sentence, and what to do.
#[test]
fn on_a_box_one_instruction_at_the_turn_limit_says_the_most_back_and_forth_and_to_send_again() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "latch the lamp".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    let more = box_stopped(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "budget",
        "stopped at the 24 model turns budget; send another message to continue",
    );
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(more, 0, "nothing more asked");
    let said = outcome_text(&mut h);
    // After "main.st is unchanged:" the page's sentence reads on in lower case.
    let want = format!(
        "main.st is unchanged: {} Send the instruction again.",
        LIMIT_SENTENCE.replacen("It", "it", 1)
    );
    assert!(said.contains(&want), "{said}");
    no_internal_words(&said);
    no_internal_words(&screen_text(&h));
    assert_eq!(on_box(&b, "line", "main.st"), LAMP, "nothing changed");
}

/// A single instruction (no plan) that reaches the box's time budget: the
/// page's own sentence, not the box's "send another message to continue".
#[test]
fn on_a_box_one_instruction_at_the_time_budget_says_it_timed_out_and_to_send_again() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "latch the lamp".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    let _ = box_stopped(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "budget",
        "stopped at the time budget; send another message to continue",
    );
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    let s = status(&mut h);
    assert_eq!(
        s.to_lowercase(),
        "main.st is unchanged: it timed out: the answer reached the time limit before it was finished. send the instruction again.",
        "{s:?}"
    );
    no_internal_words(&s);
    no_internal_words(&screen_text(&h));
    assert_eq!(on_box(&b, "line", "main.st"), LAMP, "nothing changed");
    assert_eq!(saves(&sent), 0, "nothing saved");
}

// ---- 3. describe-not-done-under-checks ----

fn outcome(kind: Kind, status: &str, problems: &[&str]) -> Outcome {
    Outcome {
        kind,
        status: status.into(),
        why: None,
        problems: problems.iter().map(|s| (*s).to_string()).collect(),
        undo: None,
        review: Vec::new(),
        offers: Vec::new(),
    }
}

/// Under "N checks did not pass:" only the checks that failed are listed:
/// a "Not done: step k" line is a step, not a check. The steps not done
/// are in Messages, and counted in "more".
#[test]
fn under_a_head_of_failed_checks_only_the_checks_are_listed_and_not_done_goes_to_messages() {
    let o = outcome(
        Kind::Applied,
        "Step 1 of 3 applied; step 2 was not done and changed nothing; 2 checks did not pass",
        &[
            "Not done: step 2: Add the next ten notes.",
            "Not done: step 3: Add the last eleven notes.",
            "scenario lamp_on: expected lamp = TRUE at 1 s, got FALSE",
            "requirement r1: no scenario covers it",
        ],
    );
    let a = crate::instruct::answer(&o);
    assert!(a.head.ends_with("did not pass:"), "the head: {:?}", a.head);
    assert!(
        !a.lines.iter().any(|l| l.contains("Not done")),
        "no step under the checks: {:?}",
        a.lines
    );
    assert_eq!(
        a.lines.len(),
        2,
        "the two failed checks are the lines: {:?}",
        a.lines
    );
    assert!(a.lines[0].contains("scenario lamp_on") && a.lines[1].contains("requirement r1"));
    assert_eq!(a.more, 2, "the steps not done are counted in the rest: {a:?}");
    // They are still in the Messages log's full text.
    assert!(
        o.log_entry().1.contains("Not done: step 2"),
        "Messages keep the steps not done"
    );
}

/// Beside no failed check, "Not done" lines are listed as before.
#[test]
fn without_failed_checks_the_not_done_lines_are_still_listed() {
    let o = outcome(
        Kind::Failed,
        "Step 1 of 3 applied; step 2 was not done and changed nothing. The steps applied are kept.",
        &["Not done: step 2: a.", "Not done: step 3: b."],
    );
    let a = crate::instruct::answer(&o);
    assert_eq!(a.lines.len(), 2, "{a:?}");
    assert!(a.lines[0].starts_with("Not done: step 2"), "{a:?}");
}

// ---- 4. describe-head-clips-advice ----

/// An answer whose code names `n` things the program does not declare, so
/// the step's checks fail with a long reason.
fn broken_long(n: usize) -> String {
    let body = (0..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "lamp := ghost_number_{k};");
        out
    });
    format!(
        "Why: a comment.\n\n```st\nPROGRAM lamp_p\n{body}END_PROGRAM\n```\n\n{}",
        crate::instruct_tests::follows()
    )
}

const ADVICE: &str = "The steps applied are kept";
const SEND_AGAIN: &str = "Send the instruction again for the rest.";

/// A plan's step that fails with a long reason: the head still ends with
/// the advice; the whole reason is in Messages.
#[test]
fn on_a_box_a_long_reason_never_clips_the_kept_steps_advice_off_the_head() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    // Its checks fail on every fix, then on the one automatic retry too.
    for _ in 0..2 {
        for _ in 0..=crate::verify::RETRIES {
            let _ = answered(&b, &jar, &mut h, &mut sent, &broken_long(14));
        }
    }
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "the plan ended");
    let o = h.bv().instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status
            .starts_with("Step 1 of 3 applied; step 2 was not done and changed nothing"),
        "{o:?}"
    );
    assert!(
        o.status.contains(ADVICE) && o.status.ends_with(SEND_AGAIN),
        "the head ends with the advice, whole: {:?}",
        o.status
    );
    let why = o
        .problems
        .iter()
        .find(|p| p.starts_with("Why step 2 was not done: "))
        .unwrap_or_else(|| panic!("the full reason is in Messages: {:?}", o.problems));
    // The whole reason (every ghost the checks named) is in that line.
    assert!(
        why.contains("undeclared variable LAMP (declare it in a VAR block)."),
        "all of it, the end the head cut: {why}"
    );
    let page = screen_text(&h);
    assert!(
        page.contains(SEND_AGAIN),
        "the advice is on the page, whole: {page}"
    );
}

/// A short reason is not moved anywhere: it stays in the head and Messages
/// carry no extra "Why step k" line.
#[test]
fn on_a_box_a_short_reason_stays_whole_in_the_head() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let _ = box_stopped(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "budget",
        "stopped at the 24 model turns budget; send another message to continue",
    );
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    let o = h.bv().instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status.contains(ADVICE) && o.status.ends_with(SEND_AGAIN),
        "{o:?}"
    );
    assert!(
        !o.problems.iter().any(|p| p.starts_with("Why step")),
        "nothing was cut, so nothing is repeated: {:?}",
        o.problems
    );
}

// ---- 6. deploy-refusal-names-direction ----

/// A project of `src` with `map`, deployed from the page: what the page
/// says when the box refuses.
fn deploy_refusal(src: &str, map: &str) -> String {
    use crate::box_projects::Deploy;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("blocks.st", BLOCKS), ("main.st", src), ("io.map", map)],
    );
    let before = b.json("/api/running");
    v.projects.deploy();
    settle(&b, &jar, &mut v.projects);
    let Deploy::Failed(why) = &v.projects.deploy else {
        panic!("not refused: {:?}", v.projects.deploy);
    };
    assert_eq!(b.json("/api/running"), before, "a refused deploy changes nothing");
    why.clone()
}

#[test]
fn an_output_with_no_signal_is_refused_as_an_output_and_says_what_to_check() {
    // The map has the input and the horn, not the lamp the program drives.
    let why = deploy_refusal(
        MAIN,
        "in  start bool box di:0\nout horn  bool box do:1 safe=false\n",
    );
    assert!(
        why.contains("Output lamp has no signal on this box: assign each to a device output channel"),
        "{why}"
    );
    assert!(
        why.ends_with("or check that the name matches its io.map row, then deploy again."),
        "{why}"
    );
    assert!(
        !why.contains("Input lamp") && !why.contains("Input start"),
        "no input is named: {why}"
    );
}

#[test]
fn an_input_with_no_signal_is_refused_as_before() {
    let why = deploy_refusal(
        MAIN,
        "out lamp  bool box do:0 safe=false\nout horn  bool box do:1 safe=false\n",
    );
    assert!(
        why.contains("Input start has no signal on this box: assign each to a device channel (Assign to device I/O in the I/O tab), then deploy again."),
        "{why}"
    );
    assert!(!why.contains("Output "), "{why}");
}

#[test]
fn a_refusal_naming_an_input_and_an_output_says_each_in_its_own_sentence() {
    let why = deploy_refusal(MAIN, "out horn  bool box do:1 safe=false\n");
    let input = "Input start has no signal on this box: assign each to a device channel (Assign to device I/O in the I/O tab), then deploy again.";
    assert!(why.contains(input), "{why}");
    let at = why
        .find("Output lamp has no signal on this box:")
        .unwrap_or_else(|| panic!("{why}"));
    assert!(
        why[at..].ends_with("or check that the name matches its io.map row, then deploy again."),
        "{why}"
    );
    assert_eq!(
        why.matches("then deploy again.").count(),
        2,
        "two sentences: {why}"
    );
}

// ---- a cut reason, and Undo when the project goes (review, 2026-12-14) ----

/// A cut reason ends in one ellipsis, never an ellipsis and a period, in
/// the head and in what the page draws.
#[test]
fn on_a_box_a_cut_reason_never_ends_in_an_ellipsis_and_a_period() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    for _ in 0..2 {
        for _ in 0..=crate::verify::RETRIES {
            let _ = answered(&b, &jar, &mut h, &mut sent, &broken_long(14));
        }
    }
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    let o = h.bv().instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status.contains('\u{2026}'),
        "the reason was cut, so this checks something: {:?}",
        o.status
    );
    assert!(
        !o.status.contains("\u{2026}.") && !screen_text(&h).contains("\u{2026}."),
        "an ellipsis then a period: {:?}",
        o.status
    );
}

/// The open project changes while the next step is asked: the plan ends and
/// its outcome offers no Undo (the file it would restore is another
/// project's). Only a Stop keeps one.
#[test]
fn on_a_box_switching_project_while_the_next_step_is_asked_leaves_no_undo() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    make(&b, &jar, &mut h.bv().projects, "second", &[("main.st", LAMP)]);
    settle_box(&b, &jar, &mut h);
    h.bv().projects.open_project("line");
    settle_box(&b, &jar, &mut h);
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    h.bv().projects.open_project("second");
    sent.extend(settle_box(&b, &jar, &mut h));
    let _ = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
    assert!(
        h.bv().instruct.outcome.as_ref().is_some_and(|o| o.undo.is_none()),
        "no Undo for another project: {:?}",
        h.bv().instruct.outcome
    );
    assert!(h.bv().instruct.undo().is_none());
    assert_eq!(
        on_box(&b, "second", "main.st"),
        LAMP,
        "the other project is untouched"
    );
}

/// The open project goes away while the next step is asked: no Undo either.
#[test]
fn on_a_box_deleting_the_project_while_the_next_step_is_asked_leaves_no_undo() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    h.bv().projects.delete("line");
    sent.extend(settle_box(&b, &jar, &mut h));
    let _ = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
    assert!(
        h.bv().instruct.undo().is_none(),
        "no Undo for a project that is gone: {:?}",
        h.bv().instruct.outcome
    );
}
