//! A change too big for one answer, in steps (`crate::steps`, Nick
//! 2026-11-14): split up front for a big ask and after an answer that ran
//! out of room; each step that passes its checks is written as its own
//! version as it comes, and the next is asked for with nothing pressed
//! (Nick, 2026-12-05: "I don't want them to have to hit enter a million
//! times"); a step that fails is tried again by itself once, and failing
//! again ends the plan with what was done (Nick, 2026-12-05). Scripted
//! Agent streams, no network, no sleeps.

use eframe::egui;
use serde_json::json;

use crate::claude::Incoming;
use crate::instruct::{Kind, Mode, PlanState};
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

/// Sent as the page sends it: typed, and Send pressed once. A big ask
/// goes in steps by itself (Nick, 2026-12-13); there is nothing to pick.
fn send(v: &mut PlaygroundView, instruction: &str) {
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
/// at once, with no approval (Nick, 2026-11-14: "just go"). Each step
/// that passes its checks is written as its own version as it comes, and
/// the next step is asked for with nothing typed or pressed, building on
/// the file as written (Nick, 2026-12-05: "When it goes through the steps
/// it should just automatically add them"). The last step's outcome says
/// "All 2 steps applied." Replaces "each step held and applied", where
/// Apply was pressed per step (Nick 2026-12-02).
#[test]
fn an_answer_that_ran_out_of_room_goes_in_steps_each_written_as_it_comes() {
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
        v.instruct.pending.is_none(),
        "step 1 is not held: {:?}",
        v.instruct.outcome
    );
    assert_eq!(v.proj.files["main.st"], horn(), "step 1 written");
    assert!(v.proj.files.contains_key("test_horn.st"), "with its scenario");
    assert_eq!(v.proj.revisions().len(), revs + 1, "step 1 is a version");
    assert_eq!(v.link.sent.len(), sent + 1, "step 2 asked with nothing pressed");
    let o = v.instruct.outcome.as_ref().expect("step 1's outcome");
    assert!(o.status.starts_with("Step 1 of 2: Updated main.st"), "{o:?}");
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
    let o = v.instruct.outcome.as_ref().unwrap();
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert!(
        o.status
            .starts_with("All 2 steps applied. Step 2 of 2: Updated main.st"),
        "{o:?}"
    );
    assert_eq!(v.proj.files["main.st"], horn_latched(), "step 2 written");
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
/// Nick, 2026-12-05: "you should automatically try this step again and if
/// it fails find a way to deploy what's been done with notes". A step red
/// on every fix is asked for again by itself, once, with nothing pressed
/// and no pause; red again there, the plan ends: the step applied stays
/// with its scenario, the red step is not written, and the outcome says
/// it was tried twice, with "Not done: step 2: ...".
#[test]
fn a_step_that_fails_is_tried_again_by_itself_once_then_the_plan_ends_keeping_the_steps_applied() {
    let mut v = mine();
    let revs = v.proj.revisions().len();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    reply(&mut v, &answer(&horn(), &horn_follows()));
    assert_eq!(v.proj.files["main.st"], horn(), "step 1 written as it came");
    assert!(last_user(&v).contains("Step 2 of 2"), "{}", last_user(&v));
    // Step 2 never latches: red on every try.
    let red = answer(&horn(), &latches());
    for _ in 0..=crate::verify::RETRIES {
        assert_eq!(plan_state(&v), Some(PlanState::Running));
        reply(&mut v, &red);
    }
    assert_eq!(
        plan_state(&v),
        Some(PlanState::Running),
        "not paused: the step is asked again by itself"
    );
    assert!(
        last_user(&v).starts_with("Step 2 of 2"),
        "the same step again, fresh: {}",
        last_user(&v)
    );
    assert!(v.instruct.pending.is_none(), "a red step is not held to apply");
    let sent = v.link.sent.len();
    for _ in 0..=crate::verify::RETRIES {
        reply(&mut v, &red);
    }
    assert_eq!(
        v.link.sent.len(),
        sent + usize::from(crate::verify::RETRIES),
        "its fixes, and no third try"
    );
    assert!(!v.instruct.busy(), "the plan ended: {:?}", plan_state(&v));
    assert!(v.instruct.pending.is_none(), "nothing held");
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert!(o.status.contains("step 2"), "{:?}", o.status);
    assert!(
        o.problems.iter().any(|p| p.starts_with("Not done: step 2: ")),
        "{:?}",
        o.problems
    );
    assert_eq!(v.proj.files["main.st"], horn(), "the step applied is kept");
    assert!(v.proj.files.contains_key("test_horn.st"), "with its scenario");
    assert!(!v.proj.files.contains_key("test_lamp_latches.st"));
    assert_eq!(v.proj.revisions().len(), revs + 1);
}

/// A step that runs out of room is split into smaller steps by the Agent
/// with nobody asked, and the plan carries on from the first of them
/// (Nick, 2026-11-14, a screenshot of it: a pause whose only way on was
/// "Try this step again", which ran out of room the same way). Step 1 is
/// written as it comes (Nick 2026-12-05).
#[test]
fn a_step_that_runs_out_of_room_is_split_and_the_plan_carries_on() {
    let mut v = mine();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    reply(&mut v, &answer(&horn(), &horn_follows()));
    assert_eq!(v.proj.files["main.st"], horn(), "step 1 written as it came");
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

/// A step the Agent cannot split (its split is one step) is asked for
/// again by itself (Nick, 2026-12-05), with no pause and no "Try this step
/// again". Out of room again there, the plan ends with nothing done: the
/// run fails with a message that says it was tried twice and why in plain
/// words (too big, could not be split, nothing changed), never sending
/// the engineer off to ask for a part (docs/UI.md "One step is small"),
/// and the outcome lists "Not done: step k: ..." for both steps.
#[test]
fn a_step_that_cannot_be_split_is_tried_again_by_itself_then_ends_the_plan() {
    let mut v = mine();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    cut_off(&mut v);
    assert!(last_user(&v).contains("Step 1 ran out of room"));
    let sent = v.link.sent.len();
    reply(&mut v, "1. Add a horn that sounds with start.");
    assert_eq!(v.link.sent.len(), sent + 1, "asked again at once");
    assert_eq!(plan_state(&v), Some(PlanState::Running), "not paused");
    let asked = last_user(&v);
    assert!(asked.starts_with("Step 1 of 2"), "step 1 itself: {asked}");
    assert!(!asked.contains("Do not write any code"), "{asked}");
    // Out of room again: a split may be tried once more; it is the one
    // step again, and the plan ends rather than looping.
    cut_off(&mut v);
    if v.instruct.busy() {
        assert!(
            last_user(&v).contains("Do not write any code"),
            "{}",
            last_user(&v)
        );
        let sent = v.link.sent.len();
        reply(&mut v, "1. Add a horn that sounds with start.");
        assert_eq!(v.link.sent.len(), sent, "no third try");
    }
    assert!(!v.instruct.busy(), "the plan ended: {:?}", plan_state(&v));
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, Kind::Failed, "{o:?}");
    let why = format!("{} {}", o.status, o.problems.join(" "));
    assert!(
        o.status.to_lowercase().contains("step 1"),
        "names the step: {:?}",
        o.status
    );
    assert!(why.contains("could not be split"), "{why}");
    assert!(why.contains("Nothing was changed"), "{why}");
    assert!(!why.contains("Try this step again"), "{why}");
    assert!(
        !why.to_lowercase().contains("ask for"),
        "nobody is told to ask for a part: {why}"
    );
    for k in [1, 2] {
        assert!(
            o.problems
                .iter()
                .any(|p| p.starts_with(&format!("Not done: step {k}: "))),
            "{:?}",
            o.problems
        );
    }
    assert_eq!(v.proj.files["main.st"], LAMP);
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

// ---- a big ask goes in steps, with nothing to pick (Nick, 2026-12-13:
// "Whenever the prompt creates a long enough workflow that it gives the
// option to do it at once or in steps it should always do it in steps
// rather than giving the user an option. Doing it at once doesn't seem to
// be able to pass all of the tests.") ----

/// One sentence over 280 characters: big by its length alone.
fn long_ask() -> String {
    let ask = "Latch the lamp when start is pressed and keep it lit through every scan until stop is pressed or the power is cut, \
         and make sure that a start held down at the moment stop is released does not light the lamp again until start has \
         been let go and pressed once more by the operator standing at the panel";
    assert!(ask.chars().count() >= 280, "{} chars", ask.chars().count());
    assert!(!ask.contains(['.', ';', '\n']), "one part");
    ask.to_string()
}

/// [`LAMP`] padded with comment lines to `n` lines.
fn lamp_of(n: usize) -> String {
    let have = LAMP.lines().count();
    let pad = (have..n).fold(String::new(), |mut out, k| {
        use std::fmt::Write as _;
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    let code = LAMP.replace("END_PROGRAM\n", &format!("{pad}END_PROGRAM\n"));
    assert_eq!(code.lines().count(), n.max(have));
    code
}

/// `mine` with `main.st` [`lamp_of`] `n` lines.
fn mine_of(n: usize) -> PlaygroundView {
    let mut v = mine();
    v.proj.files.insert("main.st".into(), lamp_of(n));
    v.proj.save();
    v.proj.open_file("main.st");
    v
}

/// The three ways an ask is big (docs/help/agent.md: "A long
/// instruction, one in several parts or one on a long file is planned
/// first"), each on the page it is big on.
fn big_asks() -> Vec<(&'static str, PlaygroundView, String)> {
    vec![
        ("long", mine(), long_ask()),
        ("in parts", mine(), BIG.to_string()),
        (
            "on a long file",
            mine_of(160),
            "Rename the lamp to light.".to_string(),
        ),
    ]
}

/// Send pressed once on a big ask asks for its plan at once: one request,
/// the plan request, the run planning. Nothing is held, nothing else is
/// pressed, and no request goes in one go.
#[test]
fn one_send_of_a_big_ask_asks_for_its_plan_at_once() {
    for (why, mut v, ask) in big_asks() {
        let before = v.link.sent.len();
        send(&mut v, &ask);
        assert_eq!(v.link.sent.len(), before + 1, "{why}: one request at once");
        let run = v.instruct.run.as_ref().unwrap_or_else(|| panic!("{why}: a run"));
        assert_eq!(
            run.mode,
            Mode::Planning { cut_off: false },
            "{why}: planning, not one go"
        );
        let asked = last_user(&v);
        assert!(
            asked.contains("This instruction is big, so it is planned first"),
            "{why}: the plan request: {asked}"
        );
        assert!(
            asked.contains(ask.trim()),
            "{why}: it carries the instruction as typed: {asked}"
        );
        assert!(v.instruct.busy(), "{why}: under way");
        // A frame later nothing more has gone and nothing is waiting on
        // a pick.
        v.tick(&egui::Context::default());
        assert_eq!(v.link.sent.len(), before + 1, "{why}: no second request");
    }
}

/// The plan's step 1 follows the plan with no second Send and no click
/// (docs/help/agent.md: "The first step starts at once").
#[test]
fn a_big_asks_first_step_follows_its_plan_with_nothing_pressed() {
    for (why, mut v, ask) in big_asks() {
        send(&mut v, &ask);
        let n = v.link.sent.len();
        reply(&mut v, PLAN);
        assert_eq!(v.link.sent.len(), n + 1, "{why}: step 1 is asked by itself");
        assert_eq!(plan_state(&v), Some(PlanState::Running), "{why}");
        let asked = last_user(&v);
        assert!(asked.contains("Step 1 of 2"), "{why}: {asked}");
    }
}

/// A big ask over the longest instruction is refused, saying why, and
/// sends nothing: being big does not get it past the limit. At the limit
/// it goes, in steps.
#[test]
fn an_over_long_big_ask_is_refused_and_one_at_the_limit_is_planned() {
    let mut v = mine();
    let n = v.link.sent.len();
    let mut ask = BIG.repeat(crate::instruct::MAX_INSTRUCTION / BIG.len() + 1);
    ask.truncate(crate::instruct::MAX_INSTRUCTION + 1);
    assert!(big_ask(&ask, Some(9)));
    v.instruct.draft.clone_from(&ask);
    let why = v.instruct.refusal();
    assert!(
        why.as_deref().is_some_and(|w| w.contains("at most")),
        "says why: {why:?}"
    );
    v.send_instruction(&egui::Context::default());
    assert_eq!(v.link.sent.len(), n, "nothing sent");
    assert!(v.instruct.run.is_none(), "no run");
    ask.truncate(crate::instruct::MAX_INSTRUCTION);
    send(&mut v, &ask);
    assert_eq!(v.link.sent.len(), n + 1, "at the limit it goes");
    assert_eq!(
        v.instruct.run.as_ref().map(|r| r.mode.clone()),
        Some(Mode::Planning { cut_off: false })
    );
}

/// An empty or blank Send is refused as before and sends nothing.
#[test]
fn an_empty_send_is_refused_and_sends_nothing() {
    for draft in ["", "  \n\t "] {
        let mut v = mine();
        let n = v.link.sent.len();
        v.instruct.draft = draft.into();
        assert!(v.instruct.refusal().is_some(), "{draft:?}: says why");
        v.send_instruction(&egui::Context::default());
        assert_eq!(v.link.sent.len(), n, "{draft:?}: nothing sent");
        assert!(v.instruct.run.is_none(), "{draft:?}: no run");
    }
}

/// A small ask goes as typed, at once, in one request: no plan.
#[test]
fn a_small_ask_goes_at_once_as_one_request() {
    let mut v = mine();
    let ask = "Latch the lamp until stop.";
    assert!(!big_ask(ask, Some(LAMP.lines().count())));
    let before = v.link.sent.len();
    send(&mut v, ask);
    assert_eq!(v.link.sent.len(), before + 1, "sent at once");
    let asked = last_user(&v);
    assert!(!asked.contains("planned first"), "{asked}");
    assert!(asked.starts_with(ask), "{asked}");
    assert_eq!(
        v.instruct.run.as_ref().map(|r| r.mode.clone()),
        Some(Mode::Direct)
    );
}

/// Where the Agent answers in edits a long file is no reason to plan
/// (docs/ARCHITECTURE.md, `steps::big_ask`): a short ask on it goes as
/// one request; an ask in parts still goes in steps.
#[test]
fn on_a_relay_that_answers_in_edits_only_the_ask_itself_makes_it_big() {
    let free = |v: &mut PlaygroundView| {
        v.chat.receive(Incoming::Proxy(false));
        v.chat.set_free_base("https://relay.example");
        v.chat.receive(Incoming::Takes(crate::claude::Takes {
            thinking_off: true,
            agents: vec!["edits".into()],
        }));
        v.chat.receive(Incoming::Free(crate::claude::Free::Open));
    };
    let mut v = mine_of(160);
    free(&mut v);
    let n = v.link.sent.len();
    send(&mut v, "Rename the lamp to light.");
    assert_eq!(v.link.sent.len(), n + 1, "{:?}", v.instruct.outcome);
    assert_eq!(
        v.instruct.run.as_ref().map(|r| r.mode.clone()),
        Some(Mode::Direct),
        "a short ask on a long file, in edits: one request"
    );
    let mut v = mine_of(160);
    free(&mut v);
    send(&mut v, BIG);
    assert_eq!(
        v.instruct.run.as_ref().map(|r| r.mode.clone()),
        Some(Mode::Planning { cut_off: false }),
        "an ask in parts: in steps"
    );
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
/// step away, "I hate this so much"): the cap is lifted and a note says how
/// big it is. Only such a step: an ordinary change over the cap is still
/// refused, and a change whose effect cannot be worked out is refused,
/// whole or not. The unnamed-output warning is what it was.
mod a_whole_step {
    use proptest::prelude::*;

    use crate::change::{MAX_BLOCKS, MAX_LINES, Summary};

    /// The note, word for word, for a step of `size`.
    fn bigger(size: &str) -> String {
        format!(
            "This step is bigger than usual: {size} (a step is usually at most {MAX_BLOCKS} blocks or {MAX_LINES} lines). It could not be made smaller. Look it over before you apply."
        )
    }

    /// The note, word for word, for a step of `size` held because the
    /// request to split it failed `why` (round 5, under "Errors a user
    /// meets" in CLAUDE.md: it says what happened, not that it could not
    /// be made smaller).
    fn split_failed(size: &str, why: &str) -> String {
        format!(
            "This step is bigger than usual: {size} (a step is usually at most {MAX_BLOCKS} blocks or {MAX_LINES} lines). The request to split it into smaller steps failed: {why}. It is held as it came. Look it over before you apply."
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
    fn nicks_step_five_held_whole_is_not_refused_and_its_note_says_so_in_these_words() {
        let s = step_five(true);
        assert!(s.over_cap(), "{s:?}");
        assert_eq!(s.refusal(), None, "held whole, not refused: {s:?}");
        assert_eq!(
            s.whole_note().as_deref(),
            Some(
                "This step is bigger than usual: 10 blocks, 4 lines (a step is usually at most 8 blocks or 30 lines). It could not be made smaller. Look it over before you apply."
            )
        );
        assert_eq!(s.warning(), None, "no output it does not name: no warning");
    }

    /// Round 5: step 5 held because the request to split it failed says
    /// so, and why, in these words; it is still not refused, and not
    /// whole it is refused as before whatever the reason.
    #[test]
    fn nicks_step_five_held_after_its_split_failed_says_why_in_these_words() {
        let s = Summary {
            whole_why: Some("the relay answered 429".into()),
            ..step_five(true)
        };
        assert_eq!(s.refusal(), None, "{s:?}");
        assert_eq!(
            s.whole_note().as_deref(),
            Some(
                "This step is bigger than usual: 10 blocks, 4 lines (a step is usually at most 8 blocks or 30 lines). The request to split it into smaller steps failed: the relay answered 429. It is held as it came. Look it over before you apply."
            )
        );
        let not = Summary {
            whole: false,
            ..s.clone()
        };
        assert_eq!(not.whole_note(), None, "{not:?}");
        assert!(
            not.refusal()
                .is_some_and(|r| r.starts_with("Too big for one step")),
            "{not:?}"
        );
    }

    #[test]
    fn the_same_change_not_whole_is_still_refused_as_too_big_and_has_no_note() {
        let s = step_five(false);
        let why = s.refusal().expect("refused");
        assert!(
            why.starts_with("Too big for one step: 10 blocks, 4 lines"),
            "{why}"
        );
        assert_eq!(s.whole_note(), None);
    }

    #[test]
    fn within_the_cap_whole_changes_nothing_and_has_no_note() {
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
            let at = format!("{blocks} blocks, {lines} lines");
            assert!(!whole.over_cap(), "{at}");
            assert_eq!(whole.refusal(), None, "{at}");
            assert_eq!(whole.refusal(), not.refusal(), "{at}");
            assert_eq!(whole.warning(), not.warning(), "{at}");
            assert_eq!(whole.whole_note(), None, "{at}");
        }
    }

    #[test]
    fn one_past_either_cap_held_whole_has_the_note() {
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
            assert_eq!(s.whole_note(), Some(bigger(&s.size_line())), "{s:?}");
            assert_eq!(s.warning(), None, "{s:?}");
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
    fn an_unnamed_output_still_warns_as_it_did_and_the_note_stays_apart() {
        let s = Summary {
            outputs: vec!["VALVE".into(), "LAMP".into()],
            unnamed: vec!["VALVE".into()],
            ..step_five(true)
        };
        let not = Summary {
            whole: false,
            ..s.clone()
        };
        assert_eq!(s.refusal(), None);
        let w = s.warning().expect("the unnamed output warns");
        assert!(w.contains("VALVE"), "{w}");
        assert_eq!(Some(&w), not.warning().as_ref(), "the warning is what it was");
        assert!(
            !w.contains("bigger than usual"),
            "the size is not in the warning: {w}"
        );
        let note = s.whole_note().expect("the note");
        assert_eq!(note, bigger("10 blocks, 4 lines"));
        assert!(!note.contains("VALVE"), "the warning is not in the note: {note}");
    }

    #[test]
    fn a_file_that_did_not_compile_held_whole_over_the_line_cap_has_the_note_with_its_lines() {
        let s = Summary {
            lines_added: MAX_LINES + 3,
            old_broken: true,
            whole: true,
            ..Summary::default()
        };
        assert!(s.over_cap(), "{s:?}");
        assert_eq!(s.refusal(), None, "{s:?}");
        assert_eq!(s.whole_note(), Some(bigger(&s.size_line())), "{s:?}");
        let not = Summary {
            whole: false,
            ..s.clone()
        };
        assert!(
            not.refusal()
                .is_some_and(|r| r.starts_with("Too big for one step")),
            "not whole, it is refused: {not:?}"
        );
        assert_eq!(not.whole_note(), None);
    }

    fn summary() -> impl Strategy<Value = Summary> {
        (
            (0usize..12, 0usize..12, 0usize..12),
            (0usize..40, 0usize..40),
            prop::collection::vec("[A-Z]{1,6}", 0..3),
            any::<bool>(),
            any::<bool>(),
            any::<bool>(),
            prop::option::of("[a-z0-9(]([a-z0-9 ()]{0,22}[a-z0-9)])?"),
        )
            .prop_map(
                |((ba, bc, br), (la, lr), unnamed, unknown, old_broken, whole, whole_why)| Summary {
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
                    whole_why,
                },
            )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        /// Whatever the change: unknown is always refused; whole lifts the
        /// cap's refusal and nothing else; the warning is the same whole or
        /// not; the note is there exactly when whole and over the cap.
        #[test]
        fn whole_lifts_the_cap_and_only_adds_the_note(s in summary()) {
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
                prop_assert_eq!(
                    whole.whole_note(),
                    s.over_cap().then(|| s.whole_why.as_deref().map_or_else(
                        || bigger(&s.size_line()),
                        |why| split_failed(&s.size_line(), why),
                    )),
                    "{:?}", whole
                );
            }
            prop_assert_eq!(not.whole_note(), None, "{:?}", not);
            prop_assert_eq!(whole.warning(), not.warning(), "{:?}", s);
        }

        /// Why the split failed changes the note and nothing else: the
        /// refusal and the warning are what they are without it.
        #[test]
        fn why_the_split_failed_changes_only_the_note(s in summary()) {
            let without = Summary { whole_why: None, ..s.clone() };
            prop_assert_eq!(s.refusal(), without.refusal(), "{:?}", s);
            prop_assert_eq!(s.warning(), without.warning(), "{:?}", s);
            prop_assert_eq!(s.over_cap(), without.over_cap(), "{:?}", s);
        }
    }
}

// ---- The automatic retry, as an adversary meets it (Nick, 2026-12-05:
// "you should automatically try this step again and if it fails find a
// way to deploy what's been done with notes"; docs/UI.md, "One step is
// small": tried again by itself once; failing again, the plan ends) ----

/// How many requests asked for a step afresh: one user message that
/// starts with `step` ("Step 2 of 2"). A fix of a red answer goes on the
/// same conversation, so it is not counted.
fn fresh_asks(v: &PlaygroundView, step: &str) -> usize {
    v.link
        .sent
        .iter()
        .filter(|(_, req)| {
            let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
            let m = body["messages"].as_array().cloned().unwrap_or_default();
            m.len() == 1 && m[0]["content"].as_str().is_some_and(|c| c.starts_with(step))
        })
        .count()
}

/// [`PLAN`] sent and step 1 written as it came; step 2 asked once. The
/// versions in History before the plan.
fn step_two_asked(v: &mut PlaygroundView) -> usize {
    let revs = v.proj.revisions().len();
    send(v, "add a horn and latch the lamp");
    cut_off(v);
    reply(v, PLAN);
    reply(v, &answer(&horn(), &horn_follows()));
    assert_eq!(v.proj.files["main.st"], horn(), "step 1 written as it came");
    assert_eq!(fresh_asks(v, "Step 2 of 2"), 1, "step 2 asked once");
    revs
}

/// Step 2 changes the file but never latches: answered red, for its
/// failed check, on its ask and on every fix.
fn step_two_red(v: &mut PlaygroundView) {
    let red = answer(
        &horn().replace("END_PROGRAM\n", "(* step 2 *)\nEND_PROGRAM\n"),
        &latches(),
    );
    for _ in 0..=crate::verify::RETRIES {
        reply(v, &red);
    }
}

/// The answer in flight gets `text` until the plan ends (or `limit`
/// answers): how many it took.
fn answer_until_the_end(v: &mut PlaygroundView, text: &str, limit: usize) -> usize {
    let mut n = 0;
    while v.instruct.busy() && n < limit {
        reply(v, text);
        n += 1;
    }
    n
}

/// The plan ended with step 1 kept and step 2 not done: nothing paused,
/// held or running; the outcome names step 2 and why, and its notes have
/// one "Not done: step 2: ..." line, in the step's words, and none for
/// step 1 or a step 3 that does not exist.
fn assert_ended_keeping_step_one(v: &PlaygroundView, revs: usize, case: &str) {
    assert!(!v.instruct.busy(), "{case}: the plan ended: {:?}", plan_state(v));
    assert!(v.instruct.pending.is_none(), "{case}: nothing held");
    assert_eq!(v.proj.files["main.st"], horn(), "{case}: step 1 stays applied");
    assert!(
        v.proj.files.contains_key("test_horn.st"),
        "{case}: with its scenario"
    );
    assert!(
        !v.proj.files.contains_key("test_lamp_latches.st"),
        "{case}: nothing of step 2"
    );
    assert_eq!(
        v.proj.revisions().len(),
        revs + 1,
        "{case}: step 1's version only"
    );
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status.contains("step 2"),
        "{case}: names the step: {:?}",
        o.status
    );
    let not_done: Vec<&String> = o
        .problems
        .iter()
        .filter(|p| p.starts_with("Not done: "))
        .collect();
    assert_eq!(not_done.len(), 1, "{case}: one step not done: {:?}", o.problems);
    assert!(
        not_done[0].starts_with("Not done: step 2: ") && not_done[0].contains("Latch the lamp"),
        "{case}: the line names step 2 in its words: {:?}",
        o.problems
    );
    let all = format!("{} {}", o.status, o.problems.join(" "));
    assert!(
        !all.contains("Try this step again") && !all.to_lowercase().contains("or stop"),
        "{case}: the engineer is offered no choice: {all}"
    );
}

/// Red on every fix and red again on its retry: step 2 is asked afresh
/// exactly twice. Answers that come in after the end (a late copy of the
/// last) ask for nothing more.
#[test]
fn a_red_step_is_asked_afresh_exactly_twice_and_never_a_third_time() {
    let mut v = mine();
    let revs = step_two_asked(&mut v);
    step_two_red(&mut v);
    assert_eq!(fresh_asks(&v, "Step 2 of 2"), 2, "asked again by itself, once");
    step_two_red(&mut v);
    let sent = v.link.sent.len();
    reply(&mut v, &answer(&horn(), &latches()));
    reply(&mut v, &answer(&horn_latched(), &latches()));
    assert_eq!(v.link.sent.len(), sent, "nothing asked after the end");
    assert_eq!(fresh_asks(&v, "Step 2 of 2"), 2, "never a third time");
    assert_ended_keeping_step_one(&v, revs, "red twice");
    let o = v.instruct.outcome.clone().unwrap();
    assert!(
        o.status.contains("test_lamp_latches") || o.problems.iter().any(|p| p.contains("test_lamp_latches")),
        "and why: the check that failed: {o:?}"
    );
}

/// The retry is per step: step 1 red then green on its retry, step 2 red
/// then green on its own retry. Each step gets its one retry, both are
/// written, and the plan ends applied with no "Not done".
#[test]
fn every_step_gets_its_own_retry() {
    let mut v = mine();
    let revs = v.proj.revisions().len();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    let red_one = answer(&LAMP.replace("lamp := start;", "lamp := FALSE;"), &horn_follows());
    for _ in 0..=crate::verify::RETRIES {
        reply(&mut v, &red_one);
    }
    assert_eq!(fresh_asks(&v, "Step 1 of 2"), 2, "step 1 asked again by itself");
    assert_eq!(v.proj.files["main.st"], LAMP, "the red step 1 is not written");
    reply(&mut v, &answer(&horn(), &horn_follows()));
    assert_eq!(v.proj.files["main.st"], horn(), "step 1 written on its retry");
    assert_eq!(fresh_asks(&v, "Step 2 of 2"), 1, "step 2 asked");
    step_two_red(&mut v);
    assert_eq!(
        fresh_asks(&v, "Step 2 of 2"),
        2,
        "step 2 gets a retry of its own: {:?}",
        v.instruct.outcome
    );
    reply(&mut v, &answer(&horn_latched(), &latches()));
    assert!(!v.instruct.busy(), "the plan is done");
    assert_eq!(v.proj.files["main.st"], horn_latched());
    assert_eq!(v.proj.revisions().len(), revs + 2, "one version per step");
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert!(
        !o.problems.iter().any(|p| p.starts_with("Not done")),
        "{:?}",
        o.problems
    );
}

/// The retry answered with nothing usable (prose and no code, an empty
/// answer, or a plan of steps where code was asked): the step fails again
/// and the plan ends the same way, with no third ask and nothing written.
#[test]
fn a_retry_answered_with_garbage_ends_the_plan_keeping_what_was_done() {
    for (case, text) in [
        ("prose", "I would rather not change this program."),
        ("empty", ""),
        ("a plan", "1. Latch the lamp.\n2. Then test it.\n"),
        (
            "broken code",
            "Why: x.\n\n```st\nPROGRAM lamp\nlamp := := ;\n```\n",
        ),
    ] {
        let mut v = mine();
        let revs = step_two_asked(&mut v);
        step_two_red(&mut v);
        assert_eq!(fresh_asks(&v, "Step 2 of 2"), 2, "{case}: the retry");
        let n = answer_until_the_end(&mut v, text, 12);
        assert!(
            n <= 1 + usize::from(crate::verify::RETRIES),
            "{case}: {n} answers"
        );
        assert_eq!(fresh_asks(&v, "Step 2 of 2"), 2, "{case}: no third ask");
        assert_ended_keeping_step_one(&v, revs, case);
    }
}

/// The retry answered over the cap of one step (31 more lines) with its
/// checks passing: it is not a failure, so the size rule holds (split,
/// and a split that comes back as the one step is written whole with a
/// note); no third ask, and nothing is "Not done".
#[test]
fn a_retry_answered_over_the_cap_follows_the_size_rule_and_asks_no_third_time() {
    let mut v = mine();
    let revs = step_two_asked(&mut v);
    step_two_red(&mut v);
    assert_eq!(fresh_asks(&v, "Step 2 of 2"), 2);
    let notes = (0..31).fold(String::new(), |mut out, k| {
        use std::fmt::Write as _;
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    let big = horn_latched().replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"));
    reply(&mut v, &answer(&big, &latches()));
    if v.instruct.busy() {
        assert!(
            last_user(&v).contains("Do not write any code"),
            "only a split may follow: {}",
            last_user(&v)
        );
        reply(&mut v, "1. Latch the lamp until power off.");
    }
    assert!(!v.instruct.busy(), "the plan is done: {:?}", plan_state(&v));
    assert_eq!(fresh_asks(&v, "Step 2 of 2"), 2, "no third ask");
    assert_eq!(v.proj.files["main.st"], big, "written whole");
    assert_eq!(v.proj.revisions().len(), revs + 2);
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert!(
        !o.problems.iter().any(|p| p.starts_with("Not done")),
        "{:?}",
        o.problems
    );
    assert!(
        o.problems
            .iter()
            .any(|p| p.starts_with("Step 2: ") && p.contains("Look it over")),
        "the note of a step written whole: {:?}",
        o.problems
    );
}

/// Step 1 of 2 red twice: nothing was done. The file and History are as
/// they were, nothing is held, and both steps are "Not done", step 1 with
/// why.
#[test]
fn a_first_step_red_twice_ends_the_plan_with_nothing_done_and_every_step_not_done() {
    let mut v = mine();
    let revs = v.proj.revisions().len();
    send(&mut v, "add a horn and latch the lamp");
    cut_off(&mut v);
    reply(&mut v, PLAN);
    let red_one = answer(&LAMP.replace("lamp := start;", "lamp := FALSE;"), &horn_follows());
    let n = answer_until_the_end(&mut v, &red_one, 12);
    assert!(
        n <= 2 * (1 + usize::from(crate::verify::RETRIES)),
        "two asks and their fixes at most: {n}"
    );
    assert_eq!(fresh_asks(&v, "Step 1 of 2"), 2);
    assert_eq!(fresh_asks(&v, "Step 2 of 2"), 0, "step 2 is never asked");
    assert_eq!(v.proj.files["main.st"], LAMP, "nothing written");
    assert!(!v.proj.files.contains_key("test_horn.st"));
    assert_eq!(v.proj.revisions().len(), revs, "no version");
    assert!(v.instruct.pending.is_none(), "nothing held");
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, Kind::Failed, "{o:?}");
    for (k, words) in [(1, "horn"), (2, "Latch the lamp")] {
        assert!(
            o.problems
                .iter()
                .any(|p| p.starts_with(&format!("Not done: step {k}: ")) && p.contains(words)),
            "step {k} not done, in its words: {:?}",
            o.problems
        );
    }
    let all = format!("{} {}", o.status, o.problems.join(" ")).to_lowercase();
    for promise in ["already applied", "applied so far", "steps applied"] {
        assert!(!all.contains(promise), "nothing was applied: {all}");
    }
}

// ---- The retry is once per step per run (the coordinator's decision,
// 2026-12-06): the same instruction sent again is a new run whose steps
// each get their own retry ----

/// [`step_two_asked`]'s path for a run on whatever file is open: the
/// instruction sent, cut off, [`PLAN`], step 1 answered with `step_one`
/// (which passes), and step 2 answered red on its ask and every fix.
/// Step 2's fresh asks before and after.
fn a_run_to_step_two_red(v: &mut PlaygroundView, step_one: &str) -> (usize, usize) {
    send(v, "add a horn and latch the lamp");
    cut_off(v);
    reply(v, PLAN);
    reply(v, &answer(step_one, &horn_follows()));
    assert!(last_user(v).starts_with("Step 2 of 2"), "{}", last_user(v));
    let before = fresh_asks(v, "Step 2 of 2");
    step_two_red(v);
    (before, fresh_asks(v, "Step 2 of 2"))
}

/// Step 1's answer for a second run: [`horn`] with a comment, so that it
/// changes the file whatever the first run left.
fn horn_again() -> String {
    horn().replace("END_PROGRAM\n", "(* again *)\nEND_PROGRAM\n")
}

/// 2A: the first run's retry of step 2 goes out and the run ends there
/// (Stop, a relay error, a time-out). Its outcome does not say step 2 was
/// tried twice. The same instruction sent again is a new run: its step 2,
/// red on its first ask, is asked again by itself.
#[test]
fn a_run_ended_during_the_retry_leaves_the_next_run_its_own_retry() {
    for how in ["Stop", "500", "timed out"] {
        let mut v = mine();
        let (before, after) = a_run_to_step_two_red(&mut v, &horn());
        assert_eq!(after, before + 1, "{how}: run 1's retry of step 2 goes out");
        let (seq, _) = v.link.sent.last().cloned().expect("the retry");
        match how {
            "Stop" => v.stop_answer(),
            "500" => {
                v.link.inbox.push(Incoming::Status {
                    seq,
                    status: 500,
                    body: json!({"type": "error", "error": {"type": "relay_error", "message": "x", "retryable": true}}).to_string(),
                });
                v.tick(&egui::Context::default());
            }
            _ => {
                v.link.inbox.push(Incoming::Unreachable {
                    seq,
                    why: "timed out".into(),
                });
                v.tick(&egui::Context::default());
            }
        }
        assert!(!v.instruct.busy(), "{how}: run 1 ended");
        if let Some(o) = v.instruct.outcome.clone() {
            let all = format!("{} {}", o.status, o.problems.join(" ")).to_lowercase();
            assert!(
                !all.contains("tried twice"),
                "{how}: step 2 was tried once, its retry cut short: {o:?}"
            );
        }
        let (before, after) = a_run_to_step_two_red(&mut v, &horn_again());
        assert_eq!(
            after,
            before + 1,
            "{how}: run 2's step 2 is asked again by itself: {:?}",
            v.instruct.outcome
        );
        assert!(
            v.instruct.busy(),
            "{how}: run 2 goes on: {:?}",
            v.instruct.outcome
        );
        if let Some(o) = v.instruct.outcome.clone() {
            assert!(
                !o.problems.iter().any(|p| p.starts_with("Not done")),
                "{how}: run 2 has not ended: {o:?}"
            );
        }
    }
}

/// 2B: the first run's retry of step 2 passes and the plan completes. The
/// same instruction sent again (after Undo, or in another project) is a
/// new run: its step 2, red on its first ask, is asked again by itself.
#[test]
fn a_run_completed_by_its_retry_leaves_the_next_run_its_own_retry() {
    for how in ["after Undo", "in another project"] {
        let mut v = mine();
        let (before, after) = a_run_to_step_two_red(&mut v, &horn());
        assert_eq!(after, before + 1, "{how}: run 1's retry");
        reply(&mut v, &answer(&horn_latched(), &latches()));
        assert!(!v.instruct.busy(), "{how}: run 1 done");
        assert_eq!(v.proj.files["main.st"], horn_latched(), "{how}: run 1 written");
        if how == "after Undo" {
            v.undo_change();
        } else {
            v.proj.create("other", None);
            v.proj.files.insert("main.st".into(), LAMP.into());
            v.proj
                .add_file("test_lamp.st", crate::instruct_tests::FOLLOWS.into());
            v.proj.save();
            v.open_project("other");
            v.proj.open_file("main.st");
            v.tick(&egui::Context::default());
            assert_eq!(v.proj.open, "other");
        }
        let (before, after) = a_run_to_step_two_red(&mut v, &horn_again());
        assert_eq!(
            after,
            before + 1,
            "{how}: run 2's step 2 is asked again by itself: {:?}",
            v.instruct.outcome
        );
        assert!(
            v.instruct.busy(),
            "{how}: run 2 goes on: {:?}",
            v.instruct.outcome
        );
    }
}
