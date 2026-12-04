//! A change too big for one answer, in steps (`crate::steps`, Nick
//! 2026-11-14): split up front for a big ask and after an answer that ran
//! out of room; each step is held and Apply writes it as its own version
//! before the next is asked for (Nick, 2026-12-02); a step that fails
//! pauses the plan. Scripted Agent streams, no network, no sleeps.

use eframe::egui;
use serde_json::json;

use crate::claude::Incoming;
use crate::instruct::{Kind, Mode, PlanState, Way};
use crate::instruct_tests::{LAMP, horn_follows, latches, mine, reply};
use crate::playground_view::PlaygroundView;
use crate::steps::{MAX_STEPS, big_ask, parse, plan_request, step_request};

/// The lamp with a horn that follows start.
fn horn() -> String {
    LAMP.replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n")
}

/// [`horn`], and the lamp latches.
fn horn_latched() -> String {
    horn().replace("lamp := start;\n", "lamp := start OR lamp;\n")
}

fn answer(code: &str, scenario: &str) -> String {
    format!("Why: step done.\n\n```st\n{code}```\n\n{scenario}")
}

pub(crate) const PLAN: &str = "1. Add a horn that sounds with start.\n2. Latch the lamp until power off.\n";

/// The Agent's answer in flight runs out of room halfway through the code.
pub(crate) fn cut_off(v: &mut PlaygroundView) {
    let (seq, _) = v.link.sent.last().cloned().expect("a request");
    let ev = |name: &str, data: serde_json::Value| format!("event: {name}\ndata: {data}\n\n");
    let text = [
        ev("message_start", json!({"type":"message_start","message":{"model":"m","id":"m","type":"message","role":"assistant","content":[],"stop_reason":null}})),
        ev("content_block_start", json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}})),
        ev("content_block_delta", json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Why: x.\n\n```st\nPROGRAM lamp\n"}})),
        ev("content_block_stop", json!({"type":"content_block_stop","index":0})),
        ev("message_delta", json!({"type":"message_delta","delta":{"stop_reason":"max_tokens"}})),
        ev("message_stop", json!({"type":"message_stop"})),
    ]
    .concat();
    v.link.inbox.push(Incoming::Chunk { seq, text });
    v.link.inbox.push(Incoming::End { seq });
    v.tick(&egui::Context::default());
}

/// The text of the last request's last user message.
fn last_user(v: &PlaygroundView) -> String {
    let (_, req) = v.link.sent.last().unwrap();
    let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
    body["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Sent as the page sends it, a big ask the way the notice's first
/// button does: in steps.
fn send(v: &mut PlaygroundView, instruction: &str) {
    v.instruct.draft = instruction.into();
    let way = if big_ask(instruction, Some(9)) {
        Way::Steps
    } else {
        Way::Ask
    };
    v.send_instruction_as(&egui::Context::default(), way);
}

fn press_send(v: &mut PlaygroundView, instruction: &str) {
    v.instruct.draft = instruction.into();
    v.send_instruction(&egui::Context::default());
}

const BIG: &str = "Latch the lamp.\n- Start sets it\n- Stop resets it\n- A power cut resets it\n";

fn plan_state(v: &PlaygroundView) -> Option<PlanState> {
    match &v.instruct.run.as_ref()?.mode {
        Mode::Steps(p) => Some(p.state.clone()),
        _ => None,
    }
}

// ---- the pure parts ----

#[test]
fn a_plan_is_its_numbered_lines() {
    assert_eq!(
        parse("Here is the plan:\n1. Add a horn.\n2) Latch the lamp.\n\n**3.** Blink it.\nThat's all."),
        ["Add a horn.", "Latch the lamp.", "Blink it."]
    );
    assert_eq!(parse("- 1. Add a horn.\n- 2. Latch."), ["Add a horn.", "Latch."]);
    assert_eq!(parse("No plan here."), Vec::<String>::new());
    assert!(
        parse("1. A step.\n```st\nPROGRAM p\nEND_PROGRAM\n```").is_empty(),
        "code is no plan"
    );
    assert!(
        parse("100. Not a step.\n1.").is_empty(),
        "three digits, or nothing after the number"
    );
    let many = (1..=20).fold(String::new(), |mut m, k| {
        use std::fmt::Write as _;
        let _ = writeln!(m, "{k}. step {k}");
        m
    });
    assert_eq!(parse(&many).len(), MAX_STEPS);
    assert!(parse(&format!("1. {}", "x".repeat(5000)))[0].chars().count() <= 300);
}

#[test]
fn a_big_ask_is_long_in_parts_or_on_a_long_file() {
    assert!(!big_ask("Latch the lamp until stop.", Some(9)));
    assert!(
        !big_ask("Make a traffic light.", None),
        "a new project alone is not big"
    );
    assert!(big_ask(&"word ".repeat(70), Some(9)), "long");
    assert!(
        big_ask(
            "Add a conveyor.\n- It starts on start\n- It stops on stop or a jam\n- A lamp shows a jam\n",
            Some(9)
        ),
        "four parts"
    );
    assert!(big_ask("Rename the lamp.", Some(200)), "a long file");
}

#[test]
fn the_requests_say_what_is_asked() {
    let p = plan_request("make it blink", true);
    assert!(
        p.contains("ran out of room") && p.contains("Do not write any code"),
        "{p}"
    );
    assert!(p.ends_with("The instruction: make it blink"), "{p}");
    assert!(plan_request("x", false).contains("planned first"));
    let steps = parse(PLAN);
    let s = step_request("horn and latch", &steps, 1);
    assert!(
        s.starts_with("Step 2 of 2 of a larger change. The whole change: horn and latch"),
        "{s}"
    );
    assert!(
        s.contains("1. Add a horn that sounds with start. (done, already in the file)"),
        "{s}"
    );
    assert!(
        s.contains("2. Latch the lamp until power off. (this answer)"),
        "{s}"
    );
    assert!(s.ends_with("Do step 2 only: Latch the lamp until power off. Keep what the earlier steps did working, and leave the later steps for later answers."), "{s}");
}

// ---- the flow ----

/// The answer that ran out of room becomes a plan; its first step goes
/// at once, with no approval (Nick, 2026-11-14: "just go"). Each step is
/// held for the engineer and Apply writes it as its own version, then the
/// next step is asked for with nothing typed and builds on the file as
/// applied (docs/UI.md "One step is small", Nick 2026-12-02: "the user
/// needs to be able to advance rather than redo the entire prompt").
/// Replaces the old contract, a plan run through on a copy and written
/// once at the end.
#[test]
fn an_answer_that_ran_out_of_room_goes_in_steps_each_held_and_applied() {
    let mut v = mine();
    let revs = v.proj.revisions().len();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    assert!(v.instruct.busy(), "no failure: {:?}", v.instruct.outcome);
    assert!(last_user(&v).contains("ran out of room before the code was finished"));
    assert!(last_user(&v).contains("The instruction: add a horn and latch the lamp"));

    let sent = v.link.sent.len();
    reply(&mut v, PLAN);
    assert_eq!(plan_state(&v), Some(PlanState::Running));
    assert_eq!(v.link.sent.len(), sent + 1, "step 1 goes without a click");
    assert!(last_user(&v).contains("Step 1 of 2"), "{}", last_user(&v));

    let sent = v.link.sent.len();
    reply(&mut v, &answer(&horn(), &horn_follows()));
    assert!(
        v.instruct.pending.is_some(),
        "step 1 is held: {:?}",
        v.instruct.outcome
    );
    assert_eq!(v.proj.files["main.st"], LAMP, "held, not written");
    assert!(!v.proj.files.contains_key("test_horn.st"));
    assert_eq!(v.proj.revisions().len(), revs);
    assert_eq!(v.link.sent.len(), sent, "step 2 waits for Apply");

    crate::instruct_tests::apply(&mut v);
    assert_eq!(v.proj.files["main.st"], horn(), "step 1 written");
    assert!(v.proj.files.contains_key("test_horn.st"), "with its scenario");
    assert_eq!(v.proj.revisions().len(), revs + 1, "step 1 is a version");
    assert_eq!(v.link.sent.len(), sent + 1, "step 2 asked with nothing typed");
    let step2 = last_user(&v);
    assert!(step2.contains("Step 2 of 2"), "{step2}");
    assert!(
        step2.contains("horn := start;"),
        "the step builds on the first: {step2}"
    );
    assert!(
        step2.contains("test_horn"),
        "with its scenario as a requirement test: {step2}"
    );

    let sent = v.link.sent.len();
    reply(&mut v, &answer(&horn_latched(), &latches()));
    assert!(!v.instruct.busy());
    assert_eq!(v.proj.files["main.st"], horn(), "step 2 held, not written");
    assert_eq!(v.proj.revisions().len(), revs + 1);
    crate::instruct_tests::apply(&mut v);
    let o = v.instruct.outcome.as_ref().unwrap();
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert_eq!(v.proj.files["main.st"], horn_latched());
    assert!(
        v.proj.files.contains_key("test_horn.st") && v.proj.files.contains_key("test_lamp_latches.st"),
        "{:?}",
        v.proj.files.keys().collect::<Vec<_>>()
    );
    assert_eq!(v.proj.revisions().len(), revs + 2, "one version per step");
    assert_eq!(v.link.sent.len(), sent, "nothing asked after the last step");
    assert!(v.instruct.pending.is_none() && !v.instruct.busy());
}

/// A step that still fails after its retries pauses the plan with what
/// failed; trying again asks for the same step; Stop ends the plan and
/// keeps the steps already applied (docs/help/agent.md: "Try this step
/// again, or Stop to keep what is applied so far"; Nick 2026-12-02).
/// Replaces "Stop drops the plan and the file is as it was", from when
/// no step was written before the last.
#[test]
fn a_step_that_fails_pauses_the_plan_and_stop_keeps_the_steps_applied() {
    let mut v = mine();
    let revs = v.proj.revisions().len();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    reply(&mut v, &answer(&horn(), &horn_follows()));
    crate::instruct_tests::apply(&mut v);
    assert!(last_user(&v).contains("Step 2 of 2"), "{}", last_user(&v));
    // Step 2 never latches: red on every try.
    let red = answer(&horn(), &latches());
    for _ in 0..=crate::verify::RETRIES {
        assert_eq!(plan_state(&v), Some(PlanState::Running));
        reply(&mut v, &red);
    }
    let Some(PlanState::Paused(problems)) = plan_state(&v) else {
        panic!("{:?}", plan_state(&v))
    };
    assert_ne!(problems, Vec::<String>::new());
    assert!(v.instruct.pending.is_none(), "a red step is not held to apply");
    assert_eq!(
        v.proj.files["main.st"],
        horn(),
        "step 1 stays, step 2 not written"
    );
    let sent = v.link.sent.len();
    v.run_steps(&egui::Context::default());
    assert_eq!(v.link.sent.len(), sent + 1);
    assert!(last_user(&v).contains("Step 2 of 2"), "the same step again");
    v.stop_answer();
    assert!(!v.instruct.busy());
    assert_eq!(v.proj.files["main.st"], horn(), "the step applied is kept");
    assert!(v.proj.files.contains_key("test_horn.st"), "with its scenario");
    assert!(!v.proj.files.contains_key("test_lamp_latches.st"));
    assert_eq!(v.proj.revisions().len(), revs + 1);
}

/// A step that runs out of room is split into smaller steps by the Agent
/// with nobody asked, and the plan carries on from the first of them
/// (Nick, 2026-11-14, a screenshot of it: a pause whose only way on was
/// "Try this step again", which ran out of room the same way). Step 1 is
/// applied first, as each step now waits for Apply (Nick 2026-12-02).
#[test]
fn a_step_that_runs_out_of_room_is_split_and_the_plan_carries_on() {
    let mut v = mine();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    reply(&mut v, &answer(&horn(), &horn_follows()));
    crate::instruct_tests::apply(&mut v);
    let sent = v.link.sent.len();
    cut_off(&mut v);
    assert!(
        !matches!(plan_state(&v), Some(PlanState::Paused(_))),
        "no pause: {:?}",
        plan_state(&v)
    );
    assert_eq!(v.link.sent.len(), sent + 1, "the split is asked for at once");
    let asked = last_user(&v);
    assert!(asked.contains("Step 2 ran out of room"), "{asked}");
    assert!(asked.contains("Do not write any code"), "{asked}");
    assert!(
        asked.contains("Latch the lamp until power off"),
        "the step to split: {asked}"
    );

    reply(
        &mut v,
        "1. Latch the lamp on start.\n2. Drop the latch at power off.\n",
    );
    assert_eq!(plan_state(&v), Some(PlanState::Running));
    let Mode::Steps(p) = &v.instruct.run.as_ref().unwrap().mode else {
        panic!("a plan")
    };
    assert_eq!(
        p.steps,
        [
            "Add a horn that sounds with start.",
            "Latch the lamp on start.",
            "Drop the latch at power off."
        ]
    );
    assert_eq!(p.done, 1, "the step applied is kept");
    assert!(last_user(&v).contains("Step 2 of 3"), "{}", last_user(&v));
    assert_eq!(v.proj.files["main.st"], horn(), "and stays written");
}

/// A step the Agent cannot split (its split is one step, or runs out of
/// room too) pauses with what happened in plain words: nothing was
/// changed by that step, and the way on is "Try this step again"; it no
/// longer sends the engineer off to ask for a part (docs/UI.md "One step
/// is small", Nick 2026-12-02: "rather than redo the entire prompt").
/// Trying again asks for the step once more.
#[test]
fn a_step_that_cannot_be_split_pauses_with_a_way_on() {
    let mut v = mine();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    cut_off(&mut v);
    reply(&mut v, "1. Add a horn that sounds with start.");
    let Some(PlanState::Paused(problems)) = plan_state(&v) else {
        panic!("{:?}", plan_state(&v))
    };
    assert_eq!(problems.len(), 1, "{problems:?}");
    let why = &problems[0];
    assert!(why.starts_with("Step 1 "), "names the step: {why}");
    assert!(why.contains("could not be split"), "{why}");
    assert!(why.contains("Nothing was changed"), "{why}");
    assert!(why.contains("Try this step again"), "{why}");
    assert!(
        !why.to_lowercase().contains("ask for"),
        "nobody is told to ask for a part: {why}"
    );
    assert_eq!(v.proj.files["main.st"], LAMP);
    let sent = v.link.sent.len();
    v.run_steps(&egui::Context::default());
    assert_eq!(v.link.sent.len(), sent + 1);
    assert!(last_user(&v).contains("Step 1 of 2"), "{}", last_user(&v));
    // Out of room again: one more split is tried, and that one out of
    // room pauses rather than looping.
    cut_off(&mut v);
    assert!(last_user(&v).contains("Step 1 ran out of room"));
    cut_off(&mut v);
    assert!(matches!(plan_state(&v), Some(PlanState::Paused(_))));
}

/// A big ask is planned before any code is asked for; a plan of one step
/// is just the instruction, sent at once with no approval.
#[test]
fn a_big_ask_is_planned_first_and_one_step_needs_no_approval() {
    let mut v = mine();
    let big = "Latch the lamp.\n- Start sets it\n- Stop resets it\n- A power cut resets it\n";
    send(&mut v, big);
    assert!(last_user(&v).contains("This instruction is big, so it is planned first"));
    reply(&mut v, "1. Latch the lamp.");
    assert!(matches!(v.instruct.run.as_ref().unwrap().mode, Mode::Direct));
    let asked = last_user(&v);
    assert!(asked.starts_with(big.trim()), "the instruction itself: {asked}");
    reply(
        &mut v,
        &answer(
            &LAMP.replace("lamp := start;", "lamp := start OR lamp;"),
            &latches(),
        ),
    );
    assert_eq!(v.proj.files["main.st"], LAMP, "held, not written");
    crate::instruct_tests::apply(&mut v);
    assert_eq!(v.instruct.outcome.as_ref().map(|o| o.kind), Some(Kind::Applied));
}

/// A big ask sent as typed goes nowhere: the draft stays, the notice has
/// the time in one go, and nothing is sent until the engineer picks.
#[test]
fn a_big_ask_is_held_with_its_estimate_until_the_engineer_picks() {
    let mut v = mine();
    let before = v.link.sent.len();
    press_send(&mut v, BIG);
    assert_eq!(v.link.sent.len(), before, "nothing is sent");
    assert!(v.instruct.run.is_none(), "no run");
    assert_eq!(v.instruct.draft, BIG, "what was typed is kept");
    let (least, most) = v.big.as_ref().expect("the notice").1;
    assert_eq!((least, most), crate::instruct::estimate_secs(Some(9)));
    assert_eq!(
        crate::instruct::big_notice(least, most),
        format!(
            "This is a big change (about {least} to {most} s in one go). Splitting it into checked steps is faster to get right."
        )
    );
    // Editing the draft takes the notice off; sending again re-offers.
    v.instruct.draft.push_str("Also a horn.");
    assert!(v.big.as_ref().is_some_and(|b| b.0 != v.instruct.draft));
}

#[test]
fn splitting_a_held_big_ask_sends_the_plan_request() {
    let mut v = mine();
    press_send(&mut v, BIG);
    v.send_instruction_as(&egui::Context::default(), Way::Steps);
    assert!(v.big.is_none());
    assert!(last_user(&v).contains("This instruction is big, so it is planned first"));
    assert!(v.instruct.run.is_some());
}

/// Send pressed again on the unchanged draft takes the way on offer.
#[test]
fn sending_the_held_ask_again_takes_the_steps() {
    let mut v = mine();
    press_send(&mut v, BIG);
    v.send_instruction(&egui::Context::default());
    assert!(last_user(&v).contains("This instruction is big, so it is planned first"));
}

#[test]
fn one_go_sends_the_instruction_as_typed() {
    let mut v = mine();
    press_send(&mut v, BIG);
    v.send_instruction_as(&egui::Context::default(), Way::OneGo);
    assert!(v.big.is_none());
    let asked = last_user(&v);
    assert!(!asked.contains("planned first"), "{asked}");
    assert!(asked.starts_with(BIG.trim()), "{asked}");
    assert!(matches!(v.instruct.run.as_ref().unwrap().mode, Mode::Direct));
}

#[test]
fn a_small_ask_goes_at_once_with_no_notice() {
    let mut v = mine();
    let before = v.link.sent.len();
    press_send(&mut v, "Latch the lamp until stop.");
    assert!(v.big.is_none());
    assert_eq!(v.link.sent.len(), before + 1, "sent at once");
    assert!(!last_user(&v).contains("planned first"));
}

/// A plan request answered with code after all is checked as the answer.
#[test]
fn a_plan_answered_with_code_is_taken_as_the_answer() {
    let mut v = mine();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, &answer(&horn(), &horn_follows()));
    assert_eq!(v.proj.files["main.st"], LAMP, "held, not written");
    crate::instruct_tests::apply(&mut v);
    assert_eq!(v.instruct.outcome.as_ref().map(|o| o.kind), Some(Kind::Applied));
    assert_eq!(v.proj.files["main.st"], horn());
}

/// Out of room again while planning, or a plan of one step after a
/// cut-off: the instruction ends and says to ask for one part.
#[test]
fn no_split_after_a_cut_off_ends_the_instruction() {
    for second in [None, Some("1. Do it all.")] {
        let mut v = mine();
        send(&mut v, "add a horn and latch the lamp");
        cut_off(&mut v);
        match second {
            None => cut_off(&mut v),
            Some(plan) => reply(&mut v, plan),
        }
        assert!(!v.instruct.busy(), "{second:?}");
        let o = v.instruct.outcome.as_ref().unwrap();
        assert_eq!(o.kind, Kind::Failed, "{second:?}");
        assert_eq!(v.proj.files["main.st"], LAMP);
    }
}

/// A plan's step that passed its checks over the cap and could not be made
/// smaller is held whole (Nick, 2026-12-04: the pause that threw such a
/// step away, "I hate this so much"): the cap warns instead of refusing.
/// Only such a step: an ordinary change over the cap is still refused, and
/// a change whose effect cannot be worked out is refused, whole or not.
mod a_whole_step {
    use proptest::prelude::*;

    use crate::change::{MAX_BLOCKS, MAX_LINES, Summary};

    /// The cap's warning, word for word, for a step of `size`.
    fn bigger(size: &str) -> String {
        format!(
            "This step is bigger than usual: {size} (a step is usually at most {MAX_BLOCKS} blocks or {MAX_LINES} lines). It could not be made smaller. Look it over before you apply."
        )
    }

    /// Nick's step 5: 10 blocks, 4 lines.
    fn step_five(whole: bool) -> Summary {
        Summary {
            blocks_changed: 10,
            lines_added: 4,
            whole,
            ..Summary::default()
        }
    }

    #[test]
    fn nicks_step_five_held_whole_is_not_refused_and_warns_in_these_words() {
        let s = step_five(true);
        assert!(s.over_cap(), "{s:?}");
        assert_eq!(s.refusal(), None, "held whole, not refused: {s:?}");
        assert_eq!(
            s.warning().as_deref(),
            Some(
                "This step is bigger than usual: 10 blocks, 4 lines (a step is usually at most 8 blocks or 30 lines). It could not be made smaller. Look it over before you apply."
            )
        );
    }

    #[test]
    fn the_same_change_not_whole_is_still_refused_as_too_big() {
        let s = step_five(false);
        let why = s.refusal().expect("refused");
        assert!(
            why.starts_with("Too big for one step: 10 blocks, 4 lines"),
            "{why}"
        );
        assert!(
            s.warning().is_none_or(|w| !w.contains("bigger than usual")),
            "an ordinary change over the cap gets no step warning: {:?}",
            s.warning()
        );
    }

    #[test]
    fn within_the_cap_whole_changes_nothing() {
        for (blocks, lines) in [
            (0, 0),
            (1, 1),
            (MAX_BLOCKS, MAX_LINES),
            (MAX_BLOCKS, 0),
            (0, MAX_LINES),
        ] {
            let not = Summary {
                blocks_added: blocks,
                lines_added: lines,
                ..Summary::default()
            };
            let whole = Summary {
                whole: true,
                ..not.clone()
            };
            assert!(!whole.over_cap(), "{blocks} blocks, {lines} lines");
            assert_eq!(whole.refusal(), None, "{blocks} blocks, {lines} lines");
            assert_eq!(whole.refusal(), not.refusal(), "{blocks} blocks, {lines} lines");
            assert_eq!(whole.warning(), not.warning(), "{blocks} blocks, {lines} lines");
        }
    }

    #[test]
    fn one_past_either_cap_held_whole_warns() {
        for (blocks, lines) in [
            (MAX_BLOCKS + 1, 0),
            (0, MAX_LINES + 1),
            (MAX_BLOCKS + 1, MAX_LINES + 1),
        ] {
            let s = Summary {
                blocks_added: blocks,
                lines_removed: lines,
                whole: true,
                ..Summary::default()
            };
            assert!(s.over_cap(), "{s:?}");
            assert_eq!(s.refusal(), None, "{s:?}");
            assert_eq!(s.warning(), Some(bigger(&s.size_line())), "{s:?}");
        }
    }

    #[test]
    fn a_change_that_cannot_be_worked_out_is_refused_whole_or_not() {
        for (blocks, lines) in [(0, 0), (10, 4), (0, MAX_LINES + 5)] {
            let s = Summary {
                blocks_changed: blocks,
                lines_added: lines,
                unknown: Some("the program does not build".into()),
                whole: true,
                ..Summary::default()
            };
            assert!(
                s.refusal().is_some(),
                "unknown is refused even held whole ({blocks} blocks, {lines} lines)"
            );
        }
    }

    #[test]
    fn an_unnamed_output_follows_the_size_warning_on_its_own_line() {
        let s = Summary {
            outputs: vec!["VALVE".into(), "LAMP".into()],
            unnamed: vec!["VALVE".into()],
            ..step_five(true)
        };
        let alone = Summary {
            whole: false,
            blocks_changed: 1,
            ..s.clone()
        };
        let unnamed = alone.warning().expect("the unnamed output warns on its own");
        assert!(unnamed.contains("VALVE"), "{unnamed}");
        assert_eq!(s.refusal(), None);
        let w = s.warning().expect("a warning");
        let lines: Vec<String> = w
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        let want: Vec<String> = std::iter::once(bigger("10 blocks, 4 lines"))
            .chain(unnamed.lines().map(str::to_string))
            .filter(|l| !l.trim().is_empty())
            .collect();
        assert_eq!(
            lines, want,
            "the size first, the unnamed output on its own line: {w:?}"
        );
    }

    #[test]
    fn a_file_that_did_not_compile_held_whole_over_the_line_cap_warns_with_its_lines() {
        let s = Summary {
            lines_added: MAX_LINES + 3,
            old_broken: true,
            whole: true,
            ..Summary::default()
        };
        assert!(s.over_cap(), "{s:?}");
        assert_eq!(s.refusal(), None, "{s:?}");
        let w = s.warning().expect("a warning");
        assert!(
            w.starts_with(&format!("This step is bigger than usual: {}", s.size_line())),
            "{w}"
        );
        assert!(
            w.contains("It could not be made smaller. Look it over before you apply."),
            "{w}"
        );
        let not = Summary {
            whole: false,
            ..s.clone()
        };
        assert!(
            not.refusal()
                .is_some_and(|r| r.starts_with("Too big for one step")),
            "not whole, it is refused: {not:?}"
        );
    }

    fn summary() -> impl Strategy<Value = Summary> {
        (
            (0usize..12, 0usize..12, 0usize..12),
            (0usize..40, 0usize..40),
            prop::collection::vec("[A-Z]{1,6}", 0..3),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(
                |((ba, bc, br), (la, lr), unnamed, unknown, old_broken, whole)| Summary {
                    lines_added: la,
                    lines_removed: lr,
                    blocks_added: if old_broken { 0 } else { ba },
                    blocks_changed: if old_broken { 0 } else { bc },
                    blocks_removed: if old_broken { 0 } else { br },
                    outputs: unnamed.clone(),
                    unnamed,
                    unknown: unknown.then(|| "cannot be worked out".to_string()),
                    old_broken,
                    whole,
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// Whatever the change: unknown is always refused; whole lifts the
        /// cap's refusal and nothing else; the step warning is there exactly
        /// when whole and over the cap; and whole never drops a warning the
        /// change has without it.
        #[test]
        fn whole_lifts_the_cap_and_nothing_else(s in summary()) {
            let not = Summary { whole: false, ..s.clone() };
            let whole = Summary { whole: true, ..s.clone() };
            if s.unknown.is_some() {
                prop_assert!(whole.refusal().is_some(), "{whole:?}");
                prop_assert!(not.refusal().is_some(), "{not:?}");
            } else {
                prop_assert_eq!(whole.refusal(), None, "{:?}", whole);
                if s.over_cap() {
                    prop_assert!(
                        not.refusal().is_some_and(|r| r.starts_with("Too big for one step")),
                        "{:?}", not
                    );
                } else {
                    prop_assert_eq!(not.refusal(), None, "{:?}", not);
                }
            }
            let has_step = |w: Option<String>| w.is_some_and(|w| w.contains("This step is bigger than usual"));
            prop_assert!(!has_step(not.warning()), "not whole, no step warning: {:?}", not.warning());
            if s.unknown.is_none() {
                prop_assert_eq!(has_step(whole.warning()), s.over_cap(), "{:?}: {:?}", whole, whole.warning());
            }
            // Held whole, a change keeps every warning it has without it.
            if let (Some(w), None) = (not.warning(), &s.unknown) {
                let got = whole.warning().unwrap_or_default();
                for line in w.lines().filter(|l| !l.trim().is_empty()) {
                    prop_assert!(got.contains(line), "whole keeps {line:?}: {got:?}");
                }
            }
        }
    }
}
