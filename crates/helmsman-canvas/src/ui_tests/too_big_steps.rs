//! A change over the cap of one step goes on in steps (Nick, 2026-12-02:
//! "the user needs to be able to advance rather than redo the entire
//! prompt ... just start a part of it and make it obvious what's coming
//! next"). An answer bigger than one step (8 blocks or 30 lines) is never
//! held refused: the page asks for a plan and then for each step by
//! itself. Each step that passes its checks is written as it comes, its
//! own version in History, and the next is asked for with no press (Nick,
//! 2026-12-05: "When it goes through the steps it should just
//! automatically add them and show them to the user with highlights as
//! they come and at the end all of the new ones should be highlighted. I
//! don't want them to have to hit enter a million times."). Driven through
//! the playground page as a person meets it, the Agent's answers
//! scripted. The box page's half is
//! `box_projects_tests/too_big_steps_tests.rs`.

use std::fmt::Write as _;

use eframe::egui::Event;

use super::{App, Harness};
use crate::instruct_tests::{FOLLOWS, LAMP, follows, reply};
use crate::playground_view::PlaygroundView;

/// What the engineer types: one instruction whose answer is 31 lines.
pub(super) const INSTRUCTION: &str = "add thirty-one notes before the end";

/// The plan the Agent answers with: three steps, each within the cap.
pub(super) const STEPS: [&str; 3] = [
    "Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.",
    "Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.",
    "Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.",
];

/// The words that name each step of [`STEPS`] wherever it is said.
pub(super) const NAMES: [&str; 3] = ["note 0 to note 9", "note 10 to note 19", "note 20 to note 30"];

/// The plan as the Agent writes it: numbered lines, no code.
pub(super) fn plan(steps: &[&str]) -> String {
    steps.iter().enumerate().fold(String::new(), |mut out, (k, s)| {
        let _ = writeln!(out, "{}. {s}", k + 1);
        out
    })
}

/// [`LAMP`] with `n` comment lines (`(* note 0 *)` ...) before
/// `END_PROGRAM`: 0 blocks and `n` lines changed against [`LAMP`].
pub(super) fn noted(n: usize) -> String {
    let notes = (0..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    LAMP.replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"))
}

/// An answer: a reason, the whole file `code`, and a scenario that holds.
pub(super) fn answer(code: &str) -> String {
    format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows())
}

/// The page on project `mine` (`main.st` is [`LAMP`], its requirement
/// test beside it), the Describe tab up in the right panel.
pub(super) fn page() -> Harness {
    let mut v = PlaygroundView::with_storage(Box::new(crate::sim_projects::MemStorage::default()));
    v.chat.receive(crate::claude::Incoming::Proxy(true));
    v.proj.create("mine", None);
    v.proj.files.insert("main.st".into(), LAMP.into());
    v.proj.add_file("test_lamp.st", FOLLOWS.into());
    v.proj.save();
    v.open_project("mine");
    v.proj.open_file("main.st");
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    if !h.has("agent instruction") {
        h.press("tab claude");
    }
    h.wait(0.2);
    h
}

pub(super) fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

pub(super) fn main_st(h: &Harness) -> String {
    h.app.sim.as_ref().unwrap().proj.files["main.st"].clone()
}

/// How many requests the page has sent the Agent.
pub(super) fn requests(h: &mut Harness) -> usize {
    sim(h).link.sent.len()
}

/// How many versions the project's History holds.
pub(super) fn versions(h: &mut Harness) -> usize {
    sim(h).proj.revisions().len()
}

/// What a request body asks in its messages: every string in them.
pub(super) fn said(body: &str) -> String {
    fn strings(v: &serde_json::Value, out: &mut String) {
        match v {
            serde_json::Value::String(s) => {
                out.push_str(s);
                out.push('\n');
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
            serde_json::Value::Object(o) => o.values().for_each(|v| strings(v, out)),
            _ => {}
        }
    }
    let body: serde_json::Value = serde_json::from_str(body).expect("a JSON body");
    let mut out = String::new();
    strings(&body["messages"], &mut out);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// What the last request the page sent asks.
pub(super) fn asked_last(h: &mut Harness) -> String {
    let (_, req) = sim(h).link.sent.last().cloned().expect("a request");
    said(&req.body)
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text the last frame drew inside the control `key`, white space
/// squashed to single spaces.
pub(super) fn text_of(h: &Harness, key: &str) -> String {
    fn walk(s: &eframe::egui::Shape, r: eframe::egui::Rect, out: &mut String) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            eframe::egui::Shape::Text(t) if r.expand(2.0).contains(t.visual_bounding_rect().center()) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            _ => {}
        }
    }
    let r = h.rect(key);
    let mut out = String::new();
    for c in &h.shapes {
        walk(&c.shape, r, &mut out);
    }
    squash(&out)
}

/// Every piece of text the last frame drew, squashed.
pub(super) fn screen_text(h: &Harness) -> String {
    fn walk(s: &eframe::egui::Shape, out: &mut String) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            eframe::egui::Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    squash(&out)
}

/// Types `instruction` into the box and presses Send.
pub(super) fn type_and_send(h: &mut Harness, instruction: &str) {
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![Event::Text(instruction.into())]);
    h.press("agent send");
    h.frame(vec![]);
}

/// The Agent answers the request in flight with `text`; frames until the
/// page has taken it in. How many requests the page sent after it.
pub(super) fn answered(h: &mut Harness, text: &str) -> usize {
    let n = requests(h);
    reply(sim(h), text);
    h.wait(0.3);
    requests(h) - n
}

/// No refusal of any kind is on the page, and nothing asks the engineer
/// to ask for part of it.
fn assert_no_refusal(h: &Harness, when: &str) {
    assert!(
        !h.has("agent pending refusal"),
        "{when}: no change is held refused: {}",
        screen_text(h)
    );
    assert!(
        !h.drew("Too big for one step") && !h.drew("Ask for part of it") && !h.drew("ask for this part"),
        "{when}: the page does not send the engineer back to ask for a part: {}",
        screen_text(h)
    );
}

/// The page with [`INSTRUCTION`] sent and answered over the cap, the plan
/// asked for and answered with `steps`, and step 1 asked for; the
/// requests sent before the plan's, after the over-cap answer.
pub(super) fn to_step_one_asked(h: &mut Harness, steps: &[&str]) {
    type_and_send(h, INSTRUCTION);
    assert_eq!(requests(h), 1, "Send asked the Agent once");
    let more = answered(h, &answer(&noted(31)));
    assert_eq!(
        more,
        1,
        "an answer over the cap (31 lines) is followed by a request for a plan, with nothing typed; the page shows: {}",
        screen_text(h)
    );
    assert_no_refusal(h, "after an answer over the cap");
    assert_eq!(main_st(h), LAMP, "nothing written while the plan is worked out");
    let more = answered(h, &plan(steps));
    assert_eq!(
        more, 1,
        "the plan is followed by a request for step 1, with no click"
    );
    let asked = asked_last(h);
    assert!(
        asked.contains(NAMES[0]),
        "the request is for step 1, in its words: {asked}"
    );
}

/// Nothing of a plan's step is held: no panel, no Apply, no Discard, no
/// note under buttons (Nick, 2026-12-05: the steps write themselves).
fn assert_nothing_held(h: &Harness, when: &str) {
    for key in [
        "agent pending",
        "agent apply",
        "agent discard",
        "agent pending whole",
        "agent pending step",
    ] {
        assert!(!h.has(key), "{when}: {key} is not there: {}", screen_text(h));
    }
}

/// [`to_step_one_asked`] with [`STEPS`], and step 1 answered within the
/// cap: written at once as its own version, and step 2 asked for with no
/// press (Nick, 2026-12-05: "I don't want them to have to hit enter a
/// million times").
pub(super) fn step_one_written(h: &mut Harness) {
    to_step_one_asked(h, &STEPS);
    let before = versions(h);
    let more = answered(h, &answer(&noted(10)));
    assert_eq!(
        more,
        1,
        "a step within the cap that passes is written and the next asked: {}",
        screen_text(h)
    );
    assert_eq!(main_st(h), noted(10), "step 1 is written");
    assert_eq!(versions(h), before + 1, "as its own version");
    assert_nothing_held(h, "step 1 written");
    assert!(
        asked_last(h).contains(NAMES[1]),
        "step 2 is asked: {}",
        asked_last(h)
    );
}

/// 1 to 4: an answer over the cap is not held refused and nobody is told
/// to ask for part of it. The page asks for a plan with nothing typed,
/// then for step 1. Each step that passes is written as it comes, its own
/// version in History, and the next is asked for with nothing pressed:
/// no Apply, no Discard, no held panel between steps, and Stop (the Agent
/// at work) the row's one button the whole way. After the last step
/// nothing is held or asked, and the outcome reads "All 3 steps applied.
/// Step 3 of 3: Updated ..." with no note.
#[test]
fn a_plan_writes_each_step_as_it_comes_with_no_press_until_it_is_done() {
    let mut h = page();
    let before = versions(&mut h);
    to_step_one_asked(&mut h, &STEPS);
    let files = [noted(10), noted(20), noted(31)];
    for k in 0..3 {
        let n = requests(&mut h);
        let more = answered(&mut h, &answer(&files[k]));
        assert_eq!(main_st(&h), files[k], "step {} is written as it comes", k + 1);
        assert_eq!(
            versions(&mut h),
            before + k + 1,
            "step {} is its own version in History",
            k + 1
        );
        assert_nothing_held(&h, &format!("step {} written", k + 1));
        if k == 2 {
            assert_eq!(more, 0, "nothing asked after the last step");
            break;
        }
        assert_eq!(more, 1, "step {} is asked for with nothing pressed", k + 2);
        assert_eq!(requests(&mut h), n + 1);
        let asked = asked_last(&mut h);
        assert!(
            asked.contains(NAMES[k + 1]),
            "the request is for step {}: {asked}",
            k + 2
        );
        assert!(
            asked.contains(&format!("(* note {} *)", (k + 1) * 10 - 1)),
            "and works on the file with step {} in it: {asked}",
            k + 1
        );
        assert!(
            h.has("agent stop") && !h.has("agent send") && !h.has("agent deploy"),
            "step {} on its way: Stop alone at the row's end, no arrow: {}",
            k + 2,
            screen_text(&h)
        );
    }
    h.wait(0.3);
    let n = requests(&mut h);
    h.wait(1.0);
    assert_eq!(requests(&mut h), n, "nothing more is asked");
    assert!(!h.has("agent run steps"), "nothing paused");
    assert!(h.has("agent result"), "the outcome is on the page");
    let result = text_of(&h, "agent result");
    assert!(
        !result.contains("Not changed") && !result.contains("Too big"),
        "the outcome reads as applied: {result:?}"
    );
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, crate::instruct::Kind::Applied, "{o:?}");
    assert!(
        o.status
            .starts_with("All 3 steps applied. Step 3 of 3: Updated main.st"),
        "the last step's status: {:?}",
        o.status
    );
    assert!(
        o.problems.is_empty(),
        "an ordinary plan carries no note: {:?}",
        o.problems
    );
}

/// 5: a step whose own answer is over the cap is split by a further
/// request, with no refusal; the plan carries on, the first part written
/// as it comes and the second asked for with nothing pressed.
#[test]
fn a_step_over_the_cap_is_split_and_its_first_part_is_written() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    let more = answered(&mut h, &answer(&noted(31)));
    assert_no_refusal(&h, "step 1 answered over the cap");
    assert_nothing_held(&h, "step 1 over the cap");
    assert_eq!(main_st(&h), LAMP, "nothing over the cap is written");
    assert_eq!(more, 1, "a request to split step 1 goes out with nothing typed");
    let asked = asked_last(&mut h);
    assert!(
        asked.contains(NAMES[0]),
        "the request names the step to split: {asked}"
    );
    let parts = [
        "Add notes 0 to 4, note 0 to note 4, as comment lines just before the end.",
        "Add notes 5 to 9, note 5 to note 9, as comment lines just before the end.",
    ];
    let more = answered(&mut h, &plan(&parts));
    assert_eq!(more, 1, "the split's first part is asked for at once");
    let asked = asked_last(&mut h);
    assert!(asked.contains("note 0 to note 4"), "{asked}");
    let more = answered(&mut h, &answer(&noted(5)));
    assert_eq!(more, 1, "the first part is written and the second asked");
    assert_eq!(main_st(&h), noted(5));
    assert_nothing_held(&h, "the first part written");
    assert!(
        asked_last(&mut h).contains("note 5 to note 9"),
        "then the second part"
    );
}

/// 5, as of Nick, 2026-12-05 ("Also you should automatically try this
/// step again and if it fails find a way to deploy what's been done with
/// notes"): a step that ran out of room (no checked answer of it) and
/// cannot be split (its split is one step) is asked for again at once,
/// with no press: no pause, no "Try this step again", step 1 kept. Its
/// answer this time is written as it comes and the plan goes on. (A step
/// whose checked answer was over the cap is written whole instead, Nick
/// 2026-12-04:
/// `a_checked_step_whose_split_comes_back_as_one_step_or_none_is_written_whole`.)
#[test]
fn a_step_that_cannot_be_split_is_tried_again_by_itself_with_no_press() {
    let mut h = page();
    step_one_written(&mut h);
    let after_one = versions(&mut h);
    // Step 2 runs out of room: no checked answer.
    let n = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    assert_no_refusal(&h, "step 2 cut off");
    assert_eq!(requests(&mut h) - n, 1, "a request to split step 2 goes out");
    // The split is the one step again: it cannot be split.
    let more = answered(&mut h, &plan(&STEPS[1..2]));
    assert_eq!(more, 1, "step 2 is asked for again at once, nothing pressed");
    let asked = asked_last(&mut h);
    assert!(
        asked.starts_with("Step 2 of 3 of a larger change") && asked.contains(NAMES[1]),
        "the request is step 2 itself again: {asked}"
    );
    assert!(
        !asked.contains("Do not write any code"),
        "not another request to split it: {asked}"
    );
    let page = screen_text(&h);
    assert!(!h.has("agent run steps"), "no Try this step again: {page}");
    assert!(
        !page.contains("Try this step again") && !page.to_lowercase().contains("or stop"),
        "nothing offers the engineer a choice: {page}"
    );
    assert_nothing_held(&h, "step 2 asked again");
    assert!(h.has("agent stop"), "Stop while step 2 is asked again: {page}");
    assert!(!h.has("agent deploy"), "no arrow while steps are to come");
    assert_eq!(main_st(&h), noted(10), "step 1 stays written");
    assert_eq!(versions(&mut h), after_one, "no version for the step not done");
    let more = answered(&mut h, &answer(&noted(20)));
    assert_eq!(more, 1, "step 2 is written and step 3 asked");
    assert_eq!(main_st(&h), noted(20));
    assert_eq!(versions(&mut h), after_one + 1);
}

/// Step 2 ran out of room, could not be split, and is asked for once
/// more. That answer runs out of room the same way. The [`plan`]'s
/// steps go on failing: cut off, its split the one step.
pub(super) fn step_two_fails_twice(h: &mut Harness) {
    let n = requests(h);
    crate::steps_tests::cut_off(sim(h));
    h.wait(0.3);
    assert_eq!(requests(h), n + 1, "step 2 is split");
    assert_eq!(answered(h, &plan(&STEPS[1..2])), 1, "and asked again by itself");
    let n = requests(h);
    crate::steps_tests::cut_off(sim(h));
    h.wait(0.3);
    if requests(h) > n {
        let asked = asked_last(h);
        assert!(
            asked.contains("Do not write any code"),
            "only a split may be asked: {asked}"
        );
        assert_eq!(answered(h, &plan(&STEPS[1..2])), 0, "no third try of step 2");
    }
}

/// Nick, 2026-12-05: "if it fails find a way to deploy what's been done
/// with notes". Step 2 fails on its automatic retry too: the plan ends.
/// Step 1 stays written and running, nothing is held or paused, nothing
/// more is asked, and the outcome says step 2 was not done and why,
/// with "Not done: step k: <its words>" for step 2 and step 3. On the
/// page the step written already runs, so the row shows Send.
#[test]
fn a_step_that_fails_again_ends_the_plan_with_what_was_done_and_what_was_not() {
    let mut h = page();
    step_one_written(&mut h);
    let after_one = versions(&mut h);
    step_two_fails_twice(&mut h);
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(!sim(&mut h).instruct.busy(), "the plan ended: {o:?}");
    assert!(
        o.status
            .starts_with("Step 1 of 3 applied; step 2 was not done and changed nothing"),
        "the outcome says what was done and which step was not: {:?}",
        o.status
    );
    assert_eq!(
        o.status.matches("changed nothing").count(),
        1,
        "\"changed nothing\" said once: {:?}",
        o.status
    );
    assert!(
        o.status.contains("too big for one answer and could not be split"),
        "and why: {:?}",
        o.status
    );
    assert!(o.status.contains("step 2"), "and names the step: {:?}", o.status);
    assert!(
        o.status.contains("The steps applied are kept"),
        "and what is kept: {:?}",
        o.status
    );
    assert!(
        o.status.contains("Send the instruction again for the rest"),
        "and what to do next: {:?}",
        o.status
    );
    let low = o.status.to_lowercase();
    assert!(
        !low.contains("arrow") && !low.contains("deploy"),
        "the playground has no box to deploy to and no arrow at the end: {:?}",
        o.status
    );
    assert_eq!(o.kind, crate::instruct::Kind::Failed, "the run failed: {o:?}");
    assert_eq!(
        o.problems,
        vec![
            format!("Not done: step 2: {}", STEPS[1]),
            format!("Not done: step 3: {}", STEPS[2]),
        ],
        "a line for the step not done and each after it"
    );
    assert_eq!(main_st(&h), noted(10), "step 1 stays written");
    assert_eq!(versions(&mut h), after_one, "nothing more written");
    assert_nothing_held(&h, "the plan ended");
    let page = screen_text(&h);
    assert!(!h.has("agent run steps"), "not paused: {page}");
    // At the default size the last line may sit below the fold: the
    // engineer reaches it by scrolling the outcome.
    assert!(
        scrolled_into_view(&mut h, "Not done: step 2", "Not done: step 3"),
        "the last line is reachable by scrolling at the default size: {}",
        screen_text(&h)
    );
    // The rest in a window taller than the default.
    h.size.y = 1600.0;
    h.wait(0.3);
    let page = screen_text(&h);
    assert!(
        page.contains("Not done: step 3"),
        "the lines are on the page: {page}"
    );
    assert!(
        h.has("agent send") && !h.has("agent stop") && !h.has("agent deploy"),
        "nothing waits to run on the page: Send: {page}"
    );
    let n = requests(&mut h);
    h.wait(1.0);
    assert_eq!(requests(&mut h), n, "nothing more asked");
}

/// Where the drawn text containing `needle` is, if it is drawn.
fn drawn_at(h: &Harness, needle: &str) -> Option<eframe::egui::Pos2> {
    fn walk(s: &eframe::egui::Shape, needle: &str, out: &mut Option<eframe::egui::Pos2>) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, needle, out)),
            eframe::egui::Shape::Text(t) if out.is_none() && squash(t.galley.text()).contains(needle) => {
                *out = Some(t.pos + t.galley.rect.center().to_vec2());
            }
            _ => {}
        }
    }
    let mut out = None;
    for c in &h.shapes {
        walk(&c.shape, needle, &mut out);
    }
    out
}

/// Turns the wheel over the drawn text `over`, a step at a time, until
/// `wanted` is drawn; whether it ever was.
fn scrolled_into_view(h: &mut Harness, over: &str, wanted: &str) -> bool {
    for _ in 0..20 {
        if screen_text(h).contains(wanted) {
            return true;
        }
        let Some(at) = drawn_at(h, over) else {
            return false;
        };
        h.frame(vec![
            Event::PointerMoved(at),
            Event::MouseWheel {
                unit: eframe::egui::MouseWheelUnit::Point,
                delta: eframe::egui::Vec2::new(0.0, -40.0),
                modifiers: eframe::egui::Modifiers::NONE,
                phase: eframe::egui::TouchPhase::Move,
                source: eframe::egui::MouseWheelSource::Wheel,
            },
        ]);
        h.wait(0.1);
    }
    screen_text(h).contains(wanted)
}

/// The end of a plan tried twice keeps the notes of the steps written:
/// step 2 written whole ("Step 2: This step is bigger than usual: ..."),
/// step 3 fails twice; the outcome has step 2's note and "Not done: step
/// 3: ...".
#[test]
fn the_end_of_a_plan_tried_twice_keeps_the_notes_of_the_steps_written() {
    let mut h = tall_page();
    step_two_over_the_cap(&mut h, &noted(41));
    assert_eq!(
        answered(&mut h, &plan(&STEPS[1..2])),
        1,
        "written whole, step 3 asked"
    );
    for _ in 0..2 {
        let n = requests(&mut h);
        crate::steps_tests::cut_off(sim(&mut h));
        h.wait(0.3);
        if requests(&mut h) > n && asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(&mut h, &plan(&STEPS[2..3]));
        }
    }
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(!sim(&mut h).instruct.busy(), "the plan ended: {o:?}");
    assert_eq!(main_st(&h), noted(41), "steps 1 and 2 stay written");
    assert!(o.status.contains("step 3 was not done"), "{:?}", o.status);
    assert!(
        whole_note(&mut h, 2).is_some(),
        "step 2's note stays: {:?}",
        o.problems
    );
    assert!(
        o.problems.contains(&format!("Not done: step 3: {}", STEPS[2])),
        "{:?}",
        o.problems
    );
}

/// An answer with `code` and a scenario of its own that never holds on
/// it (the lamp does not latch): the step fails its checks.
pub(super) fn red(code: &str) -> String {
    format!(
        "Why: as asked.\n\n```st\n{code}```\n\n{}",
        crate::instruct_tests::latches()
    )
}

/// Step 2 is answered red on its first request and on every fix the page
/// asks for after it. How many requests went out after the last red one.
pub(super) fn step_two_red_on_every_fix(h: &mut Harness) -> usize {
    let mut more = 0;
    for _ in 0..=crate::verify::RETRIES {
        more = answered(h, &red(&noted(20)));
    }
    more
}

/// Nick, 2026-12-05: "you should automatically try this step again". A
/// step that fails its checks (red after the fixes the page asks for) is
/// asked for again by itself at once: no pause, no "Try this step
/// again", nothing pressed, Stop the row's one button. Its new answer
/// passes, is written as it comes, and step 3 is asked.
#[test]
fn a_step_that_fails_its_checks_is_tried_again_by_itself_and_written_when_it_passes() {
    let mut h = page();
    step_one_written(&mut h);
    let after_one = versions(&mut h);
    assert_eq!(
        step_two_red_on_every_fix(&mut h),
        1,
        "step 2 is asked for again at once, nothing pressed: {}",
        screen_text(&h)
    );
    let asked = asked_last(&mut h);
    assert!(
        asked.starts_with("Step 2 of 3 of a larger change") && asked.contains(NAMES[1]),
        "the request is step 2 itself again: {asked}"
    );
    let page = screen_text(&h);
    assert!(!h.has("agent run steps"), "no pause: {page}");
    assert!(
        !page.contains("Try this step again") && !page.to_lowercase().contains("or stop"),
        "nothing offers the engineer a choice: {page}"
    );
    assert!(
        h.has("agent stop") && !h.has("agent deploy"),
        "Stop alone: {page}"
    );
    assert_nothing_held(&h, "step 2 asked again");
    assert_eq!(main_st(&h), noted(10), "the red step was not written");
    assert_eq!(versions(&mut h), after_one, "and made no version");
    let more = answered(&mut h, &answer(&noted(20)));
    assert_eq!(more, 1, "step 2 passes: written, and step 3 asked");
    assert_eq!(main_st(&h), noted(20));
    assert_eq!(versions(&mut h), after_one + 1);
    assert!(asked_last(&mut h).contains(NAMES[2]), "step 3 asked");
}

/// Nick, 2026-12-05: "... and if it fails find a way to deploy what's
/// been done with notes". Step 2 fails its checks on its automatic retry
/// too: the plan ends there, on a per-step plan with the run failed and a
/// message that says the step was tried twice. Step 1 stays written and
/// running; the outcome has "Not done: step 2: ..." and "Not done: step
/// 3: ...", on the page too; nothing is held or paused or asked again.
#[test]
fn a_step_that_fails_its_checks_twice_ends_the_plan_saying_it_was_tried_twice() {
    let mut h = tall_page();
    step_one_written(&mut h);
    let after_one = versions(&mut h);
    assert_eq!(step_two_red_on_every_fix(&mut h), 1, "step 2 asked again");
    let more = step_two_red_on_every_fix(&mut h);
    assert_eq!(more, 0, "no third try of step 2");
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(!sim(&mut h).instruct.busy(), "the plan ended: {o:?}");
    assert_eq!(o.kind, crate::instruct::Kind::Failed, "the run failed: {o:?}");
    assert!(
        o.status.contains("not done"),
        "the message says a step was not done: {:?}",
        o.status
    );
    assert!(o.status.contains("step 2"), "and names the step: {:?}", o.status);
    for k in [2, 3] {
        assert!(
            o.problems
                .iter()
                .any(|p| p.starts_with(&format!("Not done: step {k}: "))),
            "a \"Not done: step {k}\" line: {:?}",
            o.problems
        );
    }
    assert!(
        !o.problems.iter().any(|p| p.starts_with("Not done: step 1")),
        "step 1 was done: {:?}",
        o.problems
    );
    assert_eq!(main_st(&h), noted(10), "step 1 stays written");
    assert_eq!(versions(&mut h), after_one, "nothing more written");
    assert_nothing_held(&h, "the plan ended");
    let page = screen_text(&h);
    assert!(!h.has("agent run steps"), "not paused: {page}");
    assert!(
        page.contains("Not done: step 2") && page.contains("Not done: step 3"),
        "the lines are on the page: {page}"
    );
    assert!(!page.contains("Try this step again"), "{page}");
    let n = requests(&mut h);
    h.wait(1.0);
    assert_eq!(requests(&mut h), n, "nothing more asked");
}

/// A new project is built on a copy and written once. Step 1 of its plan
/// passes on the copy; then step 2 fails. `how` "checks": its checks fail
/// on every fix, and it is written with the failed check flagged and not
/// retried, as before this branch (decided 2026-12-06). `how` "cut off":
/// its answer runs out of room and its split is the one step, it is tried
/// again by itself and fails again; with the name asked the page says the
/// plan stopped at step 2, and then either the name is given (the files
/// as of step 1 are written, "Not done: step 2: ..." on the outcome and in
/// History) or, with `cancel`, the name is cancelled (no project, the
/// reason and the notes kept). Never paused, never "Try this step again".
fn new_project_step_two_fails_twice(how: &str, cancel: bool) {
    use crate::steps_tests::{PLAN, cut_off};
    let mut h = tall_page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    type_and_send(&mut h, "add a horn and latch the lamp");
    cut_off(sim(&mut h));
    h.wait(0.3);
    reply(sim(&mut h), PLAN);
    h.wait(0.3);
    assert!(
        asked_last(&mut h).contains("Step 1 of 2"),
        "{how}: {}",
        asked_last(&mut h)
    );
    // Step 1 passes on the copy: nothing is written yet.
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    let with = |scenario: String| format!("Why: as asked.\n\n```st\n{horn}```\n\n{scenario}");
    let more = answered(&mut h, &with(crate::instruct_tests::horn_follows()));
    assert_eq!(more, 1, "{how}: step 2 asked");
    assert!(sim(&mut h).program_name.is_none(), "{how}: no name asked yet");
    let fixes = usize::from(crate::verify::RETRIES) + 1;
    let mut tries = 0;
    if how == "checks" {
        // Step 2 changes the file but never latches: red on every fix and
        // on its retry, for its failed check.
        let red = format!(
            "Why: as asked.\n\n```st\n{}```\n\n{}",
            horn.replace("END_PROGRAM\n", "(* step 2 *)\nEND_PROGRAM\n"),
            crate::instruct_tests::latches()
        );
        for _ in 0..2 * fixes {
            reply(sim(&mut h), &red);
            h.wait(0.3);
        }
    } else {
        // Step 2 runs out of room on every try; each split is the one step.
        while sim(&mut h).instruct.busy() && !h.has("agent run steps") && tries < 8 {
            tries += 1;
            if asked_last(&mut h).contains("Do not write any code") {
                let _ = answered(&mut h, &plan(&["Latch the lamp until power off."]));
            } else {
                cut_off(sim(&mut h));
                h.wait(0.3);
            }
        }
    }
    // The plan has ended: what the tab shows now, before the program is
    // named, is checked once the rest is.
    let page = screen_text(&h);
    let paused =
        h.has("agent run steps") || page.contains("Try this step again") || page.contains("Paused at");
    if how == "checks" {
        // The coordinator's decision of 2026-12-06: a new project's step
        // that fails its checks stays as it was before the retry: written
        // with the failed check flagged, step 2 asked once (its fixes go
        // on the same conversation), no retry and no "Not done".
        if sim(&mut h).program_name.is_some() {
            sim(&mut h).program_name.as_mut().unwrap().input = "horned".into();
            h.frame(vec![]);
            h.press("program ok");
            h.wait(0.5);
        }
        assert!(!sim(&mut h).instruct.busy(), "{how}: the plan ended");
        assert_eq!(
            fresh_asks(&mut h, "Step 2 of 2"),
            1,
            "{how}: step 2 is not retried"
        );
        let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
        assert!(
            o.status.starts_with("Updated ")
                && o.status.contains(" in 2 steps")
                && o.status.contains("1 check did not pass"),
            "{how}: written with the failed check flagged: {:?}",
            o.status
        );
        assert!(
            !o.problems.iter().any(|p| p.starts_with("Not done")),
            "{how}: nothing is \"Not done\": {:?}",
            o.problems
        );
        assert!(
            sim(&mut h)
                .proj
                .files
                .values()
                .any(|f| f.contains("(* step 2 *)")),
            "{how}: step 2's code is written"
        );
        assert!(!paused, "{how}: no pause: {page}");
        return;
    }
    // A plan that ended early does not present itself as fully checked:
    // while the name is asked, the page says the plan stopped at step 2
    // and that step 2 was not done (the coordinator's decision of
    // 2026-12-06), and neither it nor the OK's tip says every check passed.
    assert!(
        sim(&mut h).program_name.is_some(),
        "{how}: the name of the new program is asked: {page}"
    );
    let low = page.to_lowercase();
    assert!(
        low.contains("step 2") && (low.contains("not done") || low.contains("stopped")),
        "{how}: with the name asked, the page says the plan stopped at step 2: {page}"
    );
    assert!(
        !low.contains("every check passed"),
        "{how}: the page does not say every check passed: {page}"
    );
    assert!(
        !screen_lines(&h)
            .iter()
            .any(|l| l.trim() == "checked." || l.trim() == "checked"),
        "{how}: no bare \"Checked.\": {page}"
    );
    let tip = tip_of(&mut h, "program ok");
    assert!(
        !tip.contains("every check passed") && tip.trim() != "checked.",
        "{how}: the OK's tip: {tip:?}"
    );
    if cancel {
        let files = sim(&mut h).proj.files.clone();
        h.press("program cancel");
        h.wait(0.5);
        assert!(sim(&mut h).program_name.is_none(), "the prompt closed");
        assert_eq!(sim(&mut h).proj.open, "blink", "no project was made");
        assert_eq!(sim(&mut h).proj.files, files, "nothing was written");
        let o = sim(&mut h)
            .instruct
            .outcome
            .clone()
            .expect("an outcome after Cancel");
        let all = format!("{} {}", o.status, o.problems.join(" "));
        let low = all.to_lowercase();
        assert!(
            low.contains("too big") || low.contains("could not be split"),
            "Cancel keeps why step 2 was not done: {o:?}"
        );
        assert!(
            o.problems.iter().any(|p| p.starts_with("Not done: step 2: ")),
            "Cancel keeps the \"Not done\" lines: {o:?}"
        );
        assert!(
            low.contains("no project")
                || low.contains("not made")
                || low.contains("not created")
                || low.contains("nothing was made")
                || low.contains("was not kept"),
            "Cancel says no project was made: {all}"
        );
        assert!(!paused, "no pause: {page}");
        return;
    }
    if sim(&mut h).program_name.is_some() {
        sim(&mut h).program_name.as_mut().unwrap().input = "horned".into();
        h.frame(vec![]);
        h.press("program ok");
        h.wait(0.5);
    }
    assert!(
        !sim(&mut h).instruct.busy(),
        "{how}: the plan ended ({tries} answers)"
    );
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    // The coordinator's contract of 2026-12-12: the end status reads like
    // the design batch's and the per-step one. It says what was written,
    // which step was not done, why, and what to do next; no "tried twice:"
    // chain and no "was not done:" colon form; and, step 1 being written,
    // never that nothing was changed.
    // "Steps 1 to k of n written to <file>"; with k = 1, "Step 1 of 2".
    assert!(
        o.status.starts_with("Steps 1 to 1 of 2 written to ")
            || o.status.starts_with("Step 1 of 2 written to "),
        "{how}: what was written: {:?}",
        o.status
    );
    let low = o.status.to_lowercase();
    assert!(
        low.contains("step 2 was not done"),
        "{how}: which step was not done: {:?}",
        o.status
    );
    assert!(
        low.contains("step 2 is too big for one answer"),
        "{how}: why step 2 was not done: {:?}",
        o.status
    );
    for wrong in ["tried twice:", "was not done:"] {
        assert!(!low.contains(wrong), "{how}: no {wrong:?} chain: {:?}", o.status);
    }
    for wrong in ["nothing was changed", "changed nothing"] {
        assert!(
            !low.contains(wrong),
            "{how}: step 1 was written, so not {wrong:?}: {:?}",
            o.status
        );
    }
    let last = o
        .status
        .trim_end()
        .trim_end_matches('.')
        .rsplit(". ")
        .next()
        .unwrap_or_default()
        .to_string();
    assert!(
        last.contains("again") && last.contains("Send"),
        "{how}: it ends with what to do next, naming Send: {:?}",
        o.status
    );
    // Send shows once something is typed; the box it sends from is there.
    assert!(
        h.has("agent instruction"),
        "{how}: the instruction box it sends from is on the page: {}",
        screen_text(&h)
    );
    assert!(
        o.problems.iter().any(|p| p.starts_with("Not done: step 2: ")),
        "{how}: the warnings carry the note: {:?}",
        o.problems
    );
    assert!(
        sim(&mut h)
            .proj
            .files
            .values()
            .any(|f| f.contains("horn := start;")),
        "{how}: the files as of step 1 are written"
    );
    let rev = sim(&mut h).proj.revisions().last().cloned().expect("a version");
    assert!(
        rev.files.values().any(|f| f.contains("horn := start;")),
        "{how}: the version is of the files as of step 1: {:?}",
        rev.files.keys()
    );
    assert!(
        !rev.files.values().any(|f| f.contains("lamp := start OR lamp")),
        "{how}: nothing of step 2"
    );
    let record = format!("{} {}", rev.what, rev.page.clone().unwrap_or_default());
    assert!(
        record.contains("Not done: step 2"),
        "{how}: the change's record in History keeps the note: {record}"
    );
    assert!(!h.has("agent apply"), "{how}: written, not held");
    assert!(
        !paused,
        "{how}: once the plan ended, the tab showed a pause and Try this step again: {page}"
    );
}

/// 8: a new project's step that fails its checks is written with the
/// failed check flagged and is not retried, as before this branch.
#[test]
fn a_new_projects_step_that_fails_its_checks_is_written_flagged_as_before_and_not_retried() {
    new_project_step_two_fails_twice("checks", false);
}

#[test]
fn a_new_projects_plan_whose_step_runs_out_of_room_twice_writes_the_steps_done_with_notes() {
    new_project_step_two_fails_twice("cut off", false);
}

/// 4: the name of a new project whose plan ended early is cancelled: the
/// outcome keeps why step 2 was not done, the "Not done" lines, and says
/// no project was made.
#[test]
fn cancelling_the_name_of_a_new_project_ended_early_keeps_the_reason_and_the_notes() {
    new_project_step_two_fails_twice("cut off", true);
}

/// How many requests asked for a step afresh: one user message that
/// starts with `step` ("Step 2 of 2").
fn fresh_asks(h: &mut Harness, step: &str) -> usize {
    sim(h)
        .link
        .sent
        .iter()
        .filter(|(_, req)| {
            let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
            let m = body["messages"].as_array().cloned().unwrap_or_default();
            m.len() == 1 && m[0]["content"].as_str().is_some_and(|c| c.starts_with(step))
        })
        .count()
}

/// 6: Stop while a step is asked for keeps the steps written, drops the
/// rest of the plan, asks nothing more, and says step 2 was not done. (A
/// held step's Discard was this path's other door; a step that passes is
/// no longer held, Nick 2026-12-05.) The Agent's answer arriving after
/// the Stop changes none of it.
#[test]
fn stop_while_a_step_is_asked_keeps_the_steps_written_and_drops_the_rest() {
    let mut h = page();
    step_one_written(&mut h);
    let n = requests(&mut h);
    let after_one = versions(&mut h);
    assert!(h.has("agent stop"), "Stop is offered while step 2 is asked");
    h.press("agent stop");
    h.wait(0.5);
    let check = |h: &mut Harness, when: &str| {
        assert_eq!(main_st(h), noted(10), "{when}: step 1 stays written");
        assert_eq!(versions(h), after_one, "{when}: no version added");
        assert_nothing_held(h, when);
        assert!(!h.has("agent run steps"), "{when}: no plan left to go on with");
        assert_eq!(requests(h), n, "{when}: the rest of the plan is not asked for");
        let page = screen_text(h);
        assert!(
            page.contains("Step 1 of 3 applied; step 2 was not done and changed nothing: stopped."),
            "{when}: the page says the plan stopped at step 2 with nothing changed: {page}"
        );
    };
    check(&mut h, "after Stop");
    reply(sim(&mut h), &answer(&noted(20)));
    h.wait(0.3);
    check(&mut h, "after a late answer");
}

// ---- the wait (Nick, 2026-12-04: "You don't need to show the continued
// steps during the question as its currently posed. The user purely is
// curious as to how long its currently expected to take.") ----

/// How many controls `key` the last frame drew.
fn count(h: &Harness, key: &str) -> usize {
    h.app.chrome.hits.iter().filter(|(k, _)| k == key).count()
}

/// Does `line` start with an inspired line, `tail`, and the clock?
fn starts_inspired(line: &str, tail: &str) -> bool {
    crate::instruct::INSPIRED
        .iter()
        .any(|l| line.starts_with(&format!("{l}{tail} · ")))
}

/// The page is waiting: one `agent working` line, inside the right panel
/// at its default width, that starts with `words` and the clock, and no
/// list of the plan's steps (no head, no rows, no step's own words).
fn assert_one_line_no_steps(h: &Harness, words: &str, when: &str) {
    assert_eq!(
        count(h, "agent working"),
        1,
        "{when}: one waiting line: {}",
        screen_text(h)
    );
    let line = text_of(h, "agent working");
    let ok = if words.starts_with(", step") || words.is_empty() {
        crate::instruct::INSPIRED
            .iter()
            .any(|l| line.starts_with(&format!("{l}{words} · ")))
    } else {
        line.starts_with(&format!("{words} · "))
    };
    assert!(ok, "{when}: the line is {words:?} and the clock: {line:?}");
    assert!(
        !h.has("agent plan steps"),
        "{when}: no list of steps while it runs: {}",
        screen_text(h)
    );
    for k in 1..=6 {
        assert!(
            !h.has(&format!("agent step {k}")),
            "{when}: no row for step {k}: {}",
            screen_text(h)
        );
    }
    let page = screen_text(h);
    for head in ["Doing this in", "being split into smaller steps", "Paused at"] {
        assert!(!page.contains(head), "{when}: no {head:?}: {page}");
    }
    for name in NAMES {
        assert!(
            !page.contains(name),
            "{when}: the steps' own words are not shown: {page}"
        );
    }
    let edge = h.size.x - crate::editor::RIGHT_W;
    let k = h.rect("agent working");
    assert!(
        k.left() >= edge - 1.0 && k.right() <= h.size.x + 1.0,
        "{when}: the waiting line {k:?} stays in the panel's {} pt default width",
        crate::editor::RIGHT_W
    );
}

/// The seconds a clock text (`4 s`, `2 min`, `2 min 5 s`) reads.
fn secs_of(span: &str) -> u64 {
    let w: Vec<&str> = span.split_whitespace().collect();
    match w.as_slice() {
        [s, "s"] => s.parse().unwrap(),
        [m, "min"] => m.parse::<u64>().unwrap() * 60,
        [m, "min", s, "s"] => m.parse::<u64>().unwrap() * 60 + s.parse::<u64>().unwrap(),
        _ => panic!("not a clock: {span:?}"),
    }
}

/// The waiting line's clock: the seconds since the wait began and the
/// bound it shows, `None` past it ("longer than the ... expected").
fn clock_of(h: &Harness) -> (u64, Option<u64>, String) {
    let line = text_of(h, "agent working");
    let parts: Vec<&str> = line.split(" · ").collect();
    assert!(parts.len() >= 2, "a clock on the line: {line:?}");
    let secs = secs_of(parts[1]);
    let most = parts.get(2).and_then(|p| p.strip_prefix("up to ")).map(secs_of);
    (secs, most, line)
}

/// The Agent answers the request in flight with `text`, taken in by the
/// page's own frames (page time runs on); how many requests followed.
fn in_frames(h: &mut Harness, text: &str) -> usize {
    let n = requests(h);
    let (seq, _) = sim(h).link.sent.last().cloned().expect("a request");
    sim(h).link.inbox.push(crate::claude::Incoming::Chunk {
        seq,
        text: crate::instruct_tests::stream(text),
    });
    sim(h).link.inbox.push(crate::claude::Incoming::End { seq });
    h.wait(0.3);
    requests(h) - n
}

/// Page time passes with the request in flight.
fn later(h: &mut Harness, secs: f64) {
    h.time += secs;
    h.frame(vec![]);
    h.wait(0.2);
}

// Dropped 2026-12-05 (auto-apply): "the step and what's next stay inside
// the panel's default width". It held the panel of a held step ("Step k
// of N", the steps to come, Apply); a step that passes is written as it
// comes and no page path holds one now. Since 2026-12-05 no plan pauses
// either (a failed step is asked again by itself), so no list of steps is
// left to hold to the width.

/// 1, 2: from Send to step 1, the page is one waiting line at a time,
/// never a list of steps, and neither panel grows.
#[test]
fn a_running_plan_is_one_waiting_line_and_no_list_of_steps_at_the_default_width() {
    let mut h = page();
    let (left, right) = (h.rect("left"), h.rect("right"));
    type_and_send(&mut h, INSTRUCTION);
    h.wait(0.2);
    assert_one_line_no_steps(&h, "", "one go");
    assert_eq!(answered(&mut h, &answer(&noted(31))), 1);
    assert_one_line_no_steps(&h, "Working out the steps", "planning");
    assert_eq!(answered(&mut h, &plan(&STEPS)), 1);
    assert_one_line_no_steps(&h, ", step 1 of 3", "step 1 in flight");
    // Step 1 over the cap: it is split, still one line.
    assert_eq!(answered(&mut h, &answer(&noted(31))), 1);
    assert_one_line_no_steps(
        &h,
        "Splitting step 1 of 3 into smaller steps",
        "step 1 being split",
    );
    let parts = [
        "Add notes 0 to 4, note 0 to note 4, as comment lines just before the end.",
        "Add notes 5 to 9, note 5 to note 9, as comment lines just before the end.",
    ];
    assert_eq!(answered(&mut h, &plan(&parts)), 1);
    assert_one_line_no_steps(&h, ", step 1 of 4", "the split's first part");
    assert!(!h.drew("note 0 to note 4"), "nor the split's own words");
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
}

/// 1, as of 2026-12-05: a step asked for again by itself is one waiting
/// line, an inspired line ", step 2 of 3" with its clock and bound; no list of
/// steps and no pause, inside the panel's default width. (Whether the
/// automatic retry keeps the step's clock or starts it again is not
/// specified: docs/FEATURES.md says a retry and the requests a plan makes
/// by itself keep it, and only named the press "Try this step again" as
/// starting it again.)
#[test]
fn the_automatic_retry_is_one_waiting_line_and_no_list_of_steps() {
    let mut h = page();
    let (left, right) = (h.rect("left"), h.rect("right"));
    step_one_written(&mut h);
    assert_one_line_no_steps(&h, ", step 2 of 3", "step 2 asked once step 1 was written");
    let n = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    assert_eq!(requests(&mut h), n + 1, "step 2 is split");
    assert_one_line_no_steps(
        &h,
        "Splitting step 2 of 3 into smaller steps",
        "step 2 being split, still one line",
    );
    later(&mut h, 30.0);
    assert_eq!(answered(&mut h, &plan(&STEPS[1..2])), 1, "and asked again");
    assert!(!h.has("agent run steps"), "no pause: {}", screen_text(&h));
    assert_one_line_no_steps(&h, ", step 2 of 3", "step 2 asked again");
    let (_, most, line) = clock_of(&h);
    assert!(most.is_some(), "the retry's line has its bound: {line:?}");
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
}

/// 4: a plan written a step at a time is one wait per step: the clock
/// counts page time, says "up to" the bound, says "longer than the ...
/// expected" once past it, and starts again with each step asked for as
/// the one before it is written, with nothing pressed.
#[test]
fn a_plan_written_by_step_starts_the_clock_again_with_each_step() {
    let mut h = page();
    type_and_send(&mut h, INSTRUCTION);
    assert_eq!(in_frames(&mut h, &answer(&noted(31))), 1, "a plan is asked for");
    assert_eq!(in_frames(&mut h, &plan(&STEPS)), 1, "then step 1");
    let (secs, most, line) = clock_of(&h);
    assert!(secs <= 1, "the wait's clock, no page time gone by: {line:?}");
    let most = most.unwrap_or_else(|| panic!("a bound, as \"up to\": {line:?}"));
    assert!(most >= 15, "{line:?}");
    later(&mut h, 7.0);
    let (secs, again, line) = clock_of(&h);
    assert!((7..=8).contains(&secs), "the clock counts page time: {line:?}");
    assert_eq!(
        again,
        Some(most),
        "the bound holds while nothing came back: {line:?}"
    );
    later(&mut h, (most - secs) as f64 + 2.0);
    let (secs, none, line) = clock_of(&h);
    assert!(secs > most && none.is_none(), "past the bound: {line:?}");
    assert!(
        line.ends_with(&format!(
            "longer than the {} expected",
            if most < 120 {
                format!("{most} s")
            } else {
                format!("{} min", most / 60)
            }
        )),
        "says so: {line:?}"
    );
    assert_eq!(
        in_frames(&mut h, &answer(&noted(10))),
        1,
        "step 1 written, step 2 asked"
    );
    let (secs, most2, line) = clock_of(&h);
    assert!(starts_inspired(&line, ", step 2 of 3"), "step 2's line: {line:?}");
    assert!(
        secs <= 1,
        "the clock starts again with step 2, not from step 1's wait: {line:?}"
    );
    assert!(most2.is_some(), "with a bound: {line:?}");
}

/// 4: a new project is built in steps and written once: the plan is not
/// listed while it runs, the line names the step, and the run's requests
/// still to come are every step not yet done.
#[test]
fn a_new_projects_plan_runs_as_one_line_and_counts_every_step_left() {
    use crate::steps_tests::{PLAN, cut_off};
    let mut h = page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    type_and_send(&mut h, "add a horn and latch the lamp");
    cut_off(sim(&mut h));
    h.wait(0.3);
    reply(sim(&mut h), PLAN);
    h.wait(0.3);
    assert_one_line_no_steps(&h, ", step 1 of 2", "a new project's step 1");
    let run = sim(&mut h).instruct.run.clone().expect("a run under way");
    assert_eq!(
        crate::instruct::requests_left(&run),
        2,
        "both steps are still to come: {:?}",
        run.mode
    );
}

/// 5 (review round 1): an answer in one go that passed its checks but is
/// over the cap is asked for again in steps with the wait's clock kept,
/// not back at 0 s, and the plan and step 1 after it are one wait: the
/// clock runs on to step 1 with no click, and while every request comes
/// back fast the bound shown never rises.
#[test]
fn an_answer_over_the_cap_asked_again_in_steps_keeps_the_waits_clock() {
    let mut h = page();
    type_and_send(&mut h, INSTRUCTION);
    h.wait(0.2);
    let (_, one_go, line) = clock_of(&h);
    let one_go = one_go.unwrap_or_else(|| panic!("a bound: {line:?}"));
    later(&mut h, 8.0);
    assert_eq!(in_frames(&mut h, &answer(&noted(31))), 1, "a plan is asked for");
    let (secs, planning, line) = clock_of(&h);
    assert!(line.starts_with("Working out the steps · "), "planning: {line:?}");
    assert!(secs >= 8, "the clock is kept, not back at 0 s: {line:?}");
    let planning = planning.unwrap_or_else(|| panic!("a bound: {line:?}"));
    later(&mut h, 5.0);
    assert_eq!(in_frames(&mut h, &plan(&STEPS)), 1, "then step 1");
    let (secs, step_one, line) = clock_of(&h);
    assert!(starts_inspired(&line, ", step 1 of 3"), "step 1: {line:?}");
    assert!(secs >= 13, "step 1 follows with no click: one wait: {line:?}");
    let step_one = step_one.unwrap_or_else(|| panic!("a bound: {line:?}"));
    assert!(
        planning >= secs && step_one <= planning,
        "fast answers never raise the bound: one go {one_go}, planning {planning}, step 1 {step_one}"
    );
}

/// 4, 6 (review round 1): from Send on a big ask for a new project in
/// steps, through the plan arriving and each step, the bound shown never
/// rises while every request comes back in under half its figure. A
/// two-step plan at step 1 is bounded at the time taken plus a new
/// project's figure (55 s) and half of it (30 s).
#[test]
fn a_new_projects_bound_never_rises_while_its_requests_come_back_fast() {
    use crate::instruct_tests::{horn_follows, latches};
    use crate::steps_tests::PLAN;
    let mut h = page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    sim(&mut h).instruct.draft =
        "Latch the lamp.\n- Start sets it\n- Stop resets it\n- A power cut resets it\n".into();
    let ctx = h.ctx.clone();
    // A big ask (four parts): Send once plans it.
    sim(&mut h).send_instruction(&ctx);
    h.wait(0.2);
    let mut shown: Vec<(String, u64, u64)> = Vec::new();
    let look = |h: &Harness, shown: &mut Vec<(String, u64, u64)>| {
        let (secs, most, line) = clock_of(h);
        let most = most.unwrap_or_else(|| panic!("within the bound: {line:?} after {shown:?}"));
        if let Some((_, _, before)) = shown.last() {
            assert!(most <= *before, "the bound rose to {line:?} after {shown:?}");
        }
        shown.push((line, secs, most));
    };
    look(&h, &mut shown);
    assert!(shown[0].0.starts_with("Working out the steps · "), "{shown:?}");
    // The plan, after 20 s (under half of 55 s).
    later(&mut h, 20.0);
    look(&h, &mut shown);
    assert_eq!(in_frames(&mut h, PLAN), 1, "step 1 goes by itself");
    look(&h, &mut shown);
    let (line, secs, most) = shown.last().cloned().unwrap();
    assert!(starts_inspired(&line, ", step 1 of 2"), "{line:?}");
    assert!((20..=21).contains(&secs), "one wait from Send: {line:?}");
    assert!(
        (secs + 85..=secs + 86).contains(&most),
        "the time taken, 55 s for step 1 and 30 s for step 2: {line:?}"
    );
    // Step 1, after 20 s more.
    later(&mut h, 20.0);
    look(&h, &mut shown);
    let horn = crate::instruct_tests::LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    assert_eq!(
        in_frames(
            &mut h,
            &format!("Why: step done.\n\n```st\n{horn}```\n\n{}", horn_follows())
        ),
        1,
        "step 2 goes by itself: {}",
        screen_text(&h)
    );
    look(&h, &mut shown);
    let (line, secs, _) = shown.last().cloned().unwrap();
    assert!(starts_inspired(&line, ", step 2 of 2"), "{line:?}");
    assert!((40..=42).contains(&secs), "still one wait: {line:?}");
    later(&mut h, 20.0);
    look(&h, &mut shown);
    let latched = horn.replace("lamp := start;\n", "lamp := start OR lamp;\n");
    in_frames(
        &mut h,
        &format!("Why: step done.\n\n```st\n{latched}```\n\n{}", latches()),
    );
    assert!(!h.has("agent working"), "the plan is back: {}", screen_text(&h));
}

/// The page with [`INSTRUCTION`] sent, answered over the cap, and the plan
/// asked for; then the plan request answered with `reply_text`. How many
/// requests the page sent after that reply.
fn plan_request_answered_with(h: &mut Harness, reply_text: &str) -> usize {
    type_and_send(h, INSTRUCTION);
    let more = answered(h, &answer(&noted(31)));
    assert_eq!(more, 1, "an answer over the cap asks for a plan");
    answered(h, reply_text)
}

/// Round 3, 1 and 2: the plan request answered with no plan of smaller
/// steps ends there. No further request, now or a second later; nothing
/// written or held; the engineer reads that the change is bigger than one
/// step, that no plan of smaller steps came back, and that nothing was
/// changed. Returns the outcome text for the caller's own checks.
fn assert_no_plan_ends_it(h: &mut Harness, more: usize, before: usize, case: &str) -> String {
    let page = screen_text(h);
    assert_eq!(
        more, 0,
        "{case}: the page stops; no further request is sent; the page shows: {page}"
    );
    let n = requests(h);
    h.wait(1.0);
    assert_eq!(requests(h), n, "{case}: nothing is asked a second later");
    assert_eq!(main_st(h), LAMP, "{case}: nothing written");
    assert_eq!(versions(h), before, "{case}: no version");
    assert!(
        !h.has("agent pending"),
        "{case}: nothing held: {}",
        screen_text(h)
    );
    assert!(!h.has("agent apply"), "{case}: no Apply");
    let page = screen_text(h);
    let low = page.to_lowercase();
    assert!(
        low.contains("one step"),
        "{case}: the engineer reads that the change is bigger than one step: {page}"
    );
    assert!(
        low.contains("plan") && (low.contains("smaller") || low.contains("steps")),
        "{case}: and that no plan of smaller steps came back: {page}"
    );
    assert!(
        low.contains("nothing") || low.contains("not changed") || low.contains("unchanged"),
        "{case}: and that nothing was changed: {page}"
    );
    page
}

/// Round 3, 1: the plan request answered with code again (31 lines, a
/// fenced block, no numbered list) never loops.
#[test]
fn a_plan_request_answered_with_code_stops_and_says_nothing_was_changed() {
    let mut h = page();
    let before = versions(&mut h);
    let more = plan_request_answered_with(&mut h, &answer(&noted(31)));
    assert_no_plan_ends_it(&mut h, more, before, "code for a plan");
}

/// Round 3, 1: the plan request answered with prose and no numbered lines
/// ends the same way.
#[test]
fn a_plan_request_answered_with_prose_stops_and_says_nothing_was_changed() {
    let mut h = page();
    let before = versions(&mut h);
    let prose = "This change is best made all at once: the notes belong together \
                 and splitting them would leave the program half commented.";
    let more = plan_request_answered_with(&mut h, prose);
    assert_no_plan_ends_it(&mut h, more, before, "prose for a plan");
}

/// Round 3, 2: the plan request answered with a one-step plan ends the
/// same way, and nothing on the page says the answer ran out of room
/// (nothing did: it was over the cap).
#[test]
fn a_one_step_plan_for_an_answer_over_the_cap_stops_without_saying_it_ran_out_of_room() {
    let mut h = page();
    let before = versions(&mut h);
    let more = plan_request_answered_with(&mut h, &plan(&STEPS[..1]));
    let page = assert_no_plan_ends_it(&mut h, more, before, "a one-step plan");
    let low = page.to_lowercase();
    for wrong in [
        "did not fit",
        "didn't fit",
        "ran out of room",
        "out of room",
        "cut off",
    ] {
        assert!(
            !low.contains(wrong),
            "a one-step plan for an answer over the cap does not say {wrong:?}: {page}"
        );
    }
}

/// Every piece of text the last frame drew, one line per piece, in lower
/// case.
pub(super) fn screen_lines(h: &Harness) -> Vec<String> {
    fn walk(s: &eframe::egui::Shape, out: &mut Vec<String>) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            eframe::egui::Shape::Text(t) => out.push(squash(t.galley.text()).to_lowercase()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// The text that appears, in lower case, with the pointer resting on
/// `key`: its tip, joined.
pub(super) fn tip_of(h: &mut Harness, key: &str) -> String {
    let away = eframe::egui::pos2(2.0, 2.0);
    h.frame(vec![Event::PointerMoved(away)]);
    h.wait(0.3);
    let before = screen_lines(h);
    let at = h.rect(key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.5);
    let tip: Vec<String> = screen_lines(h)
        .into_iter()
        .filter(|l| !l.trim().is_empty() && !before.contains(l))
        .collect();
    tip.join(" ")
}

/// Round 3, 4, as of 2026-12-05: while a step is asked again by itself,
/// Stop keeps the steps already applied and drops the rest, as its tip
/// says; the late answer to the retry changes nothing.
#[test]
fn stop_during_the_automatic_retry_keeps_the_applied_steps_as_its_tip_says() {
    let mut h = page();
    step_one_written(&mut h);
    let after_one = versions(&mut h);
    let n = requests(&mut h);
    crate::steps_tests::cut_off(sim(&mut h));
    h.wait(0.3);
    assert_eq!(requests(&mut h), n + 1, "step 2 cut off is split");
    assert_eq!(answered(&mut h, &plan(&STEPS[1..2])), 1, "and asked again");
    assert!(
        h.has("agent stop"),
        "Stop while it is asked again: {}",
        screen_text(&h)
    );
    let tip = tip_of(&mut h, "agent stop");
    assert!(
        tip.contains("keep") && tip.contains("applied"),
        "the Stop tip says it keeps the steps applied: {tip:?}"
    );
    assert!(
        tip.contains("rest")
            || tip.contains("drop")
            || tip.contains("the steps after")
            || tip.contains("not done"),
        "and that it drops the rest: {tip:?}"
    );
    h.press("agent stop");
    h.wait(0.3);
    let check = |h: &mut Harness, when: &str| {
        assert_eq!(main_st(h), noted(10), "{when}: step 1 kept");
        assert_eq!(versions(h), after_one, "{when}: no version added");
        assert!(!sim(h).instruct.busy(), "{when}: nothing runs");
        assert_nothing_held(h, when);
        assert!(!h.has("agent run steps"), "{when}: no plan left");
    };
    check(&mut h, "after Stop");
    let n = requests(&mut h);
    reply(sim(&mut h), &answer(&noted(20)));
    h.wait(0.3);
    check(&mut h, "after a late answer");
    assert_eq!(requests(&mut h), n, "nothing more asked");
}

/// Round 3, 5: a new project is built in steps on a copy and written once
/// (docs/help/agent.md), so nothing on its plan tells the engineer to
/// apply each step for the next to start.
#[test]
fn a_new_projects_plan_does_not_say_apply_each_step() {
    use crate::steps_tests::{PLAN, cut_off};
    let mut h = page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    type_and_send(&mut h, "add a horn and latch the lamp");
    cut_off(sim(&mut h));
    h.wait(0.3);
    let n = requests(&mut h);
    reply(sim(&mut h), PLAN);
    h.wait(0.3);
    assert_eq!(requests(&mut h), n + 1, "step 1 goes by itself");
    // Nick, 2026-12-04: no list of the steps while the plan runs, one
    // line that names the step; what is on the page still says nothing
    // about applying each step.
    assert!(
        !h.has("agent plan steps") && h.drew_inspired(", step 1 of 2", ""),
        "the plan runs as one waiting line: {}",
        screen_text(&h)
    );
    let mut said = vec![("page".to_string(), screen_text(&h).to_lowercase())];
    for key in ["agent plan steps", "agent step 1", "agent step 2", "agent stop"] {
        if h.has(key) {
            said.push((key.to_string(), tip_of(&mut h, key)));
        }
    }
    for (what, text) in said {
        assert!(
            !text.contains("apply each one") && !text.contains("the next starts"),
            "a new project is written once; {what} does not say to apply each step: {text:?}"
        );
    }
}

/// Round 4, 1, as of 2026-12-05: a new project is built on a copy and
/// written once. When step 1 of its plan runs out of room and fails its
/// automatic retry too, nothing was done: the outcome fails with "tried
/// twice: ...", lists every step not done, promises no steps "already
/// applied", and no file or version is written.
#[test]
fn a_new_projects_plan_that_fails_twice_with_nothing_done_writes_nothing() {
    use crate::steps_tests::{PLAN, cut_off};
    let mut h = page();
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    let before = sim(&mut h).proj.files.clone();
    let revs = versions(&mut h);
    type_and_send(&mut h, "add a horn and latch the lamp");
    cut_off(sim(&mut h));
    h.wait(0.3);
    let n = requests(&mut h);
    reply(sim(&mut h), PLAN);
    h.wait(0.3);
    assert_eq!(requests(&mut h), n + 1, "step 1 goes by itself");
    // Step 1 runs out of room on every try; each split is the one step.
    for _ in 0..6 {
        if !sim(&mut h).instruct.busy() {
            break;
        }
        assert!(!h.has("agent run steps"), "never paused: {}", screen_text(&h));
        if asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(&mut h, &plan(&["add the horn output"]));
        } else {
            cut_off(sim(&mut h));
            h.wait(0.3);
        }
    }
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(!sim(&mut h).instruct.busy(), "the plan ended: {o:?}");
    assert!(
        o.status.to_lowercase().contains("step 1"),
        "names the step: {:?}",
        o.status
    );
    assert!(
        o.problems.iter().any(|p| p.starts_with("Not done: step 1: ")),
        "{:?}",
        o.problems
    );
    assert!(!h.has("agent apply"), "nothing held to apply");
    let page = screen_text(&h);
    let low = page.to_lowercase();
    for promise in [
        "already applied",
        "keep the steps",
        "keeps the steps",
        "keep what is applied",
        "keeps what is applied",
        "steps applied",
        "applied so far",
    ] {
        assert!(
            !low.contains(promise),
            "a new project is written once; the end does not say {promise:?}: {page}"
        );
    }
    assert!(sim(&mut h).proj.files == before, "nothing written to a file");
    assert_eq!(versions(&mut h), revs, "no version in History");
}

// ---- a checked step over the cap that will not split is written whole
// (Nick, 2026-12-04, on the pause "Step 5 changes more than one step may
// ... and could not be split into smaller steps. Nothing was changed by
// this step.": "I hate this so much and wish it was banished from this
// earth"; since 2026-12-05 it is written as it comes, like any step, its
// note on the plan's outcome) ----

/// Step 2 split in two by the Agent: these are its parts.
const PARTS: [&str; 2] = [
    "Add notes 10 to 14, note 10 to note 14, as comment lines just before the end.",
    "Add notes 15 to 19, note 15 to note 19, as comment lines just before the end.",
];

/// The words of the pause that threw a checked step away.
const THE_OLD_PAUSE: [&str; 3] = [
    "could not be split into smaller steps",
    "changes more than one step may",
    "Nothing was changed by this step",
];

/// The note a step written whole over the cap carries on the outcome,
/// after its size.
const BIGGER_THAN_USUAL: &str = "(a step is usually at most 8 blocks or 30 lines). It could not be made smaller and was applied as it came. Look it over.";

/// Round 5: the note of a step written whole because the request to split
/// it failed, after its size, up to the reason ...
const SPLIT_FAILED: &str =
    "(a step is usually at most 8 blocks or 30 lines). The request to split it into smaller steps failed: ";

/// ... and after the reason (its own last period trimmed).
const APPLIED_AS_IT_CAME: &str = ". It was applied as it came. Look it over.";

/// The pause of a step that ran out of room and could not be split.
const OUT_OF_ROOM: &str = "is too big for one answer and could not be split";

/// Step 1 written and step 2 asked, with nothing pressed.
fn step_two_asked(h: &mut Harness) {
    step_one_written(h);
}

/// [`step_two_asked`], step 2 answered with `code` (over the cap, its
/// checks pass): the page asks for it as smaller steps.
fn step_two_over_the_cap(h: &mut Harness, code: &str) {
    step_two_over_the_cap_with(h, &answer(code));
}

/// [`step_two_over_the_cap`] with the whole answer `text` (code and
/// scenarios) given.
fn step_two_over_the_cap_with(h: &mut Harness, text: &str) {
    step_two_asked(h);
    let more = answered(h, text);
    assert_no_refusal(h, "step 2 answered over the cap");
    assert_eq!(more, 1, "step 2 over the cap is asked for as smaller steps first");
    let asked = asked_last(h);
    assert!(asked.contains(NAMES[1]), "the split names step 2: {asked}");
    assert!(
        !asked.contains("Answer again in full"),
        "it is a request to split, not a retry of a failed check: {asked}"
    );
}

/// Step 1 written; step 2 answered over the cap (31 lines more, its
/// checks pass), split in two by the Agent, and the first part answered
/// over the cap again (31 lines more): it is not split a second time but
/// written whole, and the second part is asked for with nothing pressed.
fn whole_step_answered(h: &mut Harness) {
    step_two_over_the_cap(h, &noted(41));
    let more = answered(h, &plan(&PARTS));
    assert_eq!(more, 1, "the split's first part is asked for at once");
    assert!(asked_last(h).contains("note 10 to note 14"), "{}", asked_last(h));
    let more = answered(h, &answer(&noted(41)));
    assert_eq!(
        more,
        1,
        "the part over the cap again is not split a second time: written whole, the next asked: {}",
        screen_text(h)
    );
    assert_eq!(main_st(h), noted(41), "written whole");
}

/// What a step written whole over the cap leaves when it could not be made
/// smaller: [`assert_written_whole_because`] with no failure.
fn assert_written_whole(h: &mut Harness, k: usize, size: &str) {
    assert_written_whole_because(h, k, size, None);
}

/// The note on the plan's outcome for step `k` written whole, if any.
fn whole_note(h: &mut Harness, k: usize) -> Option<String> {
    let prefix = format!("Step {k}: This step is bigger than usual: ");
    sim(h)
        .instruct
        .outcome
        .as_ref()
        .and_then(|o| o.problems.iter().find(|p| p.starts_with(&prefix)).cloned())
}

/// What a step written whole over the cap leaves: written as it came with
/// nothing held, nothing paused, no refusal and the old pause nowhere;
/// the plan's outcome carries "Step {k}: This step is bigger than usual:
/// {size} (a step is usually ...). ..." With `failed`, the request to
/// split it failed: the note says so and gives a reason with `failed` in
/// it, and never that it could not be made smaller; without, it says it
/// could not be made smaller and was applied as it came.
fn assert_written_whole_because(h: &mut Harness, k: usize, size: &str, failed: Option<&str>) {
    let page = screen_text(h);
    for old in THE_OLD_PAUSE {
        assert!(!page.contains(old), "the old pause {old:?} is gone: {page}");
    }
    assert!(
        !page.contains(OUT_OF_ROOM),
        "nothing says it ran out of room: {page}"
    );
    assert!(
        !h.has("agent run steps"),
        "the plan is not paused (no Try this step again): {page}"
    );
    assert_nothing_held(h, &format!("step {k} written whole"));
    assert!(!h.has("agent pending refusal"), "not held refused: {page}");
    assert!(
        !page.contains("Too big for one step") && !page.contains("Ask for part of it"),
        "nobody is sent to ask for a part: {page}"
    );
    let outcome = sim(h).instruct.outcome.clone();
    let Some(note) = whole_note(h, k) else {
        panic!("the outcome carries step {k}'s note: {outcome:?}")
    };
    let prefix = format!("Step {k}: This step is bigger than usual: ");
    let rest = &note[prefix.len()..];
    let Some(end) = rest.find(" (a step is usually") else {
        panic!("the note says how big a step usually is: {note:?}")
    };
    let said = &rest[..end];
    assert!(
        said.ends_with(size),
        "the note gives the step's size ({size}): {note:?}"
    );
    let tail = &rest[end..];
    if let Some(failed) = failed {
        let Some(why) = tail
            .strip_prefix(&format!(" {SPLIT_FAILED}"))
            .and_then(|t| t.strip_suffix(APPLIED_AS_IT_CAME))
        else {
            panic!("the note says the request to split it failed, and why: {note:?}")
        };
        assert!(
            why.contains(failed),
            "the reason is the failure's own ({failed:?}): {note:?}"
        );
        assert!(
            !why.is_empty() && !why.ends_with('.'),
            "the reason, its last period trimmed: {why:?}"
        );
        assert!(
            !note.contains("could not be made smaller"),
            "a failed split is not said to be one that could not be made smaller: {note:?}"
        );
        let low = note.to_lowercase();
        for part in ["ask for one part", "ask for part", "split the change in two"] {
            assert!(
                !low.contains(part),
                "the page is already working in steps: the note does not send the engineer to {part:?}: {note:?}"
            );
        }
    } else {
        assert_eq!(
            tail,
            format!(" {BIGGER_THAN_USUAL}"),
            "the note says it could not be made smaller and was applied as it came"
        );
    }
}

/// [`page`] in a window taller than the default.
pub(super) fn tall_page() -> Harness {
    let mut h = page();
    h.size.y = 1600.0;
    h.wait(0.3);
    h
}

/// Nick's case, 2026-12-04, as of 2026-12-05: a step whose checked answer
/// is over the cap and could not be made smaller is written as it came,
/// its own version in History, like any step; nothing is paused or thrown
/// away, the next step is asked for with nothing pressed, and the plan's
/// outcome carries "Step 2: This step is bigger than usual: ..." to the
/// end, beside "All 4 steps applied." The change names no output, so no
/// unnamed-output note comes with it.
#[test]
fn a_checked_step_over_the_cap_that_cannot_be_made_smaller_is_written_with_a_note() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    let before = versions(&mut h);
    let _ = answered(&mut h, &answer(&noted(10)));
    step_two_over_the_cap_tail(&mut h);
    assert_eq!(versions(&mut h), before + 2, "steps 1 and 2, a version each");
    assert_written_whole(&mut h, 2, "31 lines");
    let problems = sim(&mut h)
        .instruct
        .outcome
        .clone()
        .map(|o| o.problems)
        .unwrap_or_default();
    assert_eq!(problems.len(), 1, "the size note alone: {problems:?}");
    let asked = asked_last(&mut h);
    assert!(
        asked.contains("note 15 to note 19"),
        "the request is for the split's second part: {asked}"
    );
    assert!(
        asked.contains("(* note 40 *)"),
        "and works on the file with the step written whole in it: {asked}"
    );
    assert_eq!(
        answered(&mut h, &answer(&noted(42))),
        1,
        "part 2 written, step 4 asked"
    );
    assert!(
        whole_note(&mut h, 3).is_none(),
        "a step within the cap carries no note"
    );
    assert!(
        whole_note(&mut h, 2).is_some(),
        "step 2's note stays on the outcome"
    );
    assert!(asked_last(&mut h).contains(NAMES[2]), "{}", asked_last(&mut h));
    assert_eq!(
        answered(&mut h, &answer(&noted(53))),
        0,
        "the last step: nothing more asked"
    );
    assert_eq!(main_st(&h), noted(53));
    assert_eq!(versions(&mut h), before + 4, "four steps, four versions");
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status
            .starts_with("All 4 steps applied. Step 4 of 4: Updated main.st"),
        "{:?}",
        o.status
    );
    assert_written_whole(&mut h, 2, "31 lines");
}

/// [`step_two_over_the_cap`] from step 2 asked, then the split in
/// [`PARTS`] and part 1 over the cap again: written whole.
fn step_two_over_the_cap_tail(h: &mut Harness) {
    let more = answered(h, &answer(&noted(41)));
    assert_eq!(more, 1, "step 2 over the cap is asked for as smaller steps first");
    assert_eq!(answered(h, &plan(&PARTS)), 1, "part 1 asked");
    assert_eq!(
        answered(h, &answer(&noted(41))),
        1,
        "part 1 over the cap: written whole, part 2 asked"
    );
    assert_eq!(main_st(h), noted(41));
}

// Dropped 2026-12-05 (auto-apply), with the held panel they held: "an
// ordinary step has no note and its size is not in the warning ink",
// "Apply on a step held whole writes it and asks for the next step",
// "Discard of a step held whole drops the plan", "the note of a step held
// whole never pushes Apply out of view" and "the size tip of a step held
// whole". A step over the cap is written as it comes and its note is on
// the plan's outcome (above); no page path holds a plan's step now. That
// an ordinary plan has no note is in
// `a_plan_writes_each_step_as_it_comes_with_no_press_until_it_is_done`;
// Stop mid-plan in `stop_while_a_step_is_asked_keeps_the_steps_written_and_drops_the_rest`.

/// The plan's outcome with a step's note is laid out inside the right
/// panel at its default width, and neither panel grows.
#[test]
fn a_plans_outcome_with_a_note_stays_inside_the_panels_default_width() {
    let mut h = page();
    let (left, right) = (h.rect("left"), h.rect("right"));
    whole_step_answered(&mut h);
    assert_eq!(answered(&mut h, &answer(&noted(42))), 1);
    assert_eq!(answered(&mut h, &answer(&noted(53))), 0, "the plan is done");
    h.wait(0.3);
    assert!(whole_note(&mut h, 2).is_some(), "the note is on the outcome");
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    let edge = h.size.x - crate::editor::RIGHT_W;
    let k = h.rect("agent result");
    assert!(
        k.left() >= edge - 1.0 && k.right() <= h.size.x + 1.0,
        "the outcome {k:?} stays in the panel's {} pt default width",
        crate::editor::RIGHT_W
    );
    assert!(
        screen_text(&h).contains("Step 2: This step is bigger than usual"),
        "the note is on the page: {}",
        screen_text(&h)
    );
}

/// A step's checked answer over the cap is kept while the step is asked
/// for as smaller steps. A split that comes back as fewer than two steps
/// (the one step again, or prose with none) writes the kept answer whole:
/// no pause, its own version, and step 3 asked with nothing pressed.
#[test]
fn a_checked_step_whose_split_comes_back_as_one_step_or_none_is_written_whole() {
    for (what, split) in [
        ("the one step again", plan(&STEPS[1..2])),
        (
            "prose",
            "These notes belong together; I would not split them.".to_string(),
        ),
    ] {
        let mut h = tall_page();
        step_two_over_the_cap(&mut h, &noted(41));
        let before = versions(&mut h);
        let more = answered(&mut h, &split);
        assert_eq!(more, 1, "{what}: step 3 is asked: {}", screen_text(&h));
        assert_eq!(main_st(&h), noted(41), "{what}: the kept answer is written");
        assert_eq!(versions(&mut h), before + 1, "{what}: as its own version");
        assert_written_whole(&mut h, 2, "31 lines");
        let status = sim(&mut h)
            .instruct
            .outcome
            .clone()
            .map(|o| o.status)
            .unwrap_or_default();
        assert!(status.starts_with("Step 2 of 3"), "{what}: {status:?}");
        assert!(asked_last(&mut h).contains(NAMES[2]), "{what}");
    }
}

/// A step's checked answer over the cap is kept while the step is asked
/// for as smaller steps; when that request runs out of room, the kept
/// answer is written whole, never paused, and step 3 is asked.
#[test]
fn a_checked_step_whose_split_request_runs_out_of_room_is_written_whole() {
    use crate::steps_tests::cut_off;
    let mut h = tall_page();
    step_two_over_the_cap(&mut h, &noted(41));
    let n = requests(&mut h);
    cut_off(sim(&mut h));
    h.wait(0.3);
    assert_eq!(main_st(&h), noted(41), "the kept answer is written");
    assert_written_whole_because(
        &mut h,
        2,
        "31 lines",
        Some("the answer ran out of room before it was finished"),
    );
    assert_eq!(
        requests(&mut h),
        n + 1,
        "then step 3 is asked: {}",
        screen_text(&h)
    );
    assert!(asked_last(&mut h).contains(NAMES[2]));
}

/// A split into two or more steps drops the kept answer: the parts are
/// asked for and written with their own answers, and the kept answer
/// never comes back, not even when a later step with no checked answer
/// runs out of room and cannot be split (that one is asked for again by
/// itself, fails again, and ends the plan with step 3 not done; Nick,
/// 2026-12-05).
#[test]
fn a_split_into_parts_drops_the_kept_answer_for_good() {
    use crate::steps_tests::cut_off;
    for later_split_cut_off in [false, true] {
        let what = if later_split_cut_off {
            "step 3's split cut off"
        } else {
            "step 3's split one step"
        };
        let mut h = tall_page();
        step_two_over_the_cap(&mut h, &noted(41));
        assert_eq!(answered(&mut h, &plan(&PARTS)), 1, "{what}: part 1 asked");
        assert_eq!(
            answered(&mut h, &answer(&noted(15))),
            1,
            "{what}: part 1 written, part 2 asked"
        );
        assert_eq!(
            main_st(&h),
            noted(15),
            "{what}: part 1's own answer, not the kept one"
        );
        assert!(
            whole_note(&mut h, 2).is_none(),
            "{what}: part 1 is no step written whole"
        );
        assert!(asked_last(&mut h).contains("note 15 to note 19"), "{what}");
        assert_eq!(answered(&mut h, &answer(&noted(20))), 1, "{what}: part 2 written");
        assert_eq!(main_st(&h), noted(20), "{what}");
        assert!(asked_last(&mut h).contains(NAMES[2]), "{what}: step 3 asked");
        // Step 3 runs out of room: no checked answer of its own.
        let n = requests(&mut h);
        cut_off(sim(&mut h));
        h.wait(0.3);
        assert_eq!(
            requests(&mut h),
            n + 1,
            "{what}: step 3 is asked for as smaller steps"
        );
        if later_split_cut_off {
            cut_off(sim(&mut h));
            h.wait(0.3);
        } else {
            assert_eq!(answered(&mut h, &plan(&STEPS[2..3])), 1, "{what}: no loop");
        }
        // Step 3 (step 4 of 4 since step 2 became two parts) is asked
        // for again by itself, not split again, and fails the same way.
        let again = asked_last(&mut h);
        assert!(
            again.starts_with("Step 4 of 4")
                && again.contains(NAMES[2])
                && !again.contains("Do not write any code"),
            "{what}: the last step asked again by itself: {again}"
        );
        cut_off(sim(&mut h));
        h.wait(0.3);
        if sim(&mut h).instruct.busy() {
            let _ = answered(&mut h, &plan(&STEPS[2..3]));
        }
        let page = screen_text(&h);
        assert!(!sim(&mut h).instruct.busy(), "{what}: the plan ended: {page}");
        assert!(!h.has("agent run steps"), "{what}: not paused: {page}");
        assert_nothing_held(&h, what);
        assert!(page.contains("Not done: step 4"), "{what}: {page}");
        assert_eq!(main_st(&h), noted(20), "{what}: the kept answer never comes back");
        let n = requests(&mut h);
        h.wait(1.0);
        assert_eq!(requests(&mut h), n, "{what}: nothing more asked");
        assert_eq!(main_st(&h), noted(20), "{what}");
    }
}

/// An answer [`noted`]`(n)` that also adds a `horn` output following start:
/// the change moves an output the instruction does not name.
fn noted_with_horn(n: usize) -> String {
    noted(n)
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n")
}

/// A step written whole that also moves an output the instruction does not
/// name carries both on the plan's outcome: "Step 2: <the unnamed-output
/// warning>" and "Step 2: This step is bigger than usual: ...", the size
/// in the note and not the warning, the horn in the warning and not the
/// note. Both stay to the end of the plan.
#[test]
fn a_step_written_whole_with_an_unnamed_output_carries_the_warning_and_the_note() {
    let mut h = page();
    step_two_over_the_cap_with(
        &mut h,
        &format!(
            "Why: as asked.\n\n```st\n{}```\n\n{}",
            noted_with_horn(41),
            crate::instruct_tests::horn_follows()
        ),
    );
    let more = answered(&mut h, &plan(&STEPS[1..2]));
    assert_eq!(more, 1, "written whole, step 3 asked: {}", screen_text(&h));
    assert_eq!(main_st(&h), noted_with_horn(41));
    assert_written_whole(&mut h, 2, "lines");
    let warnings = |h: &mut Harness| -> Vec<String> {
        sim(h)
            .instruct
            .outcome
            .as_ref()
            .map(|o| {
                o.problems
                    .iter()
                    .filter(|p| p.starts_with("Step 2: ") && !p.contains("bigger than usual"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    let w = warnings(&mut h);
    assert!(
        w.len() == 1 && w[0].to_lowercase().contains("horn"),
        "the unnamed output warns, as step 2's: {w:?} in {:?}",
        sim(&mut h).instruct.outcome
    );
    assert!(!whole_note(&mut h, 2).unwrap().to_lowercase().contains("horn"));
    // The last step: both notes are still there.
    let more = answered(
        &mut h,
        &format!(
            "Why: as asked.\n\n```st\n{}```\n\n{}",
            noted_with_horn(52),
            follows()
        ),
    );
    assert_eq!(more, 0, "the plan is done: {}", screen_text(&h));
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(o.status.starts_with("All 3 steps applied."), "{:?}", o.status);
    assert_eq!(
        warnings(&mut h),
        w,
        "step 2's warning to the end: {:?}",
        o.problems
    );
    assert!(
        whole_note(&mut h, 2).is_some(),
        "and its size note: {:?}",
        o.problems
    );
}

/// The ways a request to the Agent can fail that the page's link can hand
/// back, short of the engineer's Stop: the relay's error answers
/// (docs/relay-protocol.md in the relay: 500 `relay_error`, 429
/// `rate_limited`, and 529 overloaded as the model API sends it), the
/// relay not reached at all or timed out, a stream cut off before its end,
/// and a `relay_error` event in the stream.
const FAILURES: [&str; 7] = [
    "500",
    "429",
    "529",
    "unreachable",
    "timed out",
    "stream dropped",
    "relay_error in the stream",
];

/// What of each of [`FAILURES`] the reason in the note carries: the
/// failure's own words as the page puts them (#736 words a 529 as the
/// service being busy, with no status).
fn reason_of(how: &str) -> &'static str {
    match how {
        "500" => "500",
        "429" => "429",
        "529" => "busy",
        "unreachable" => "network error",
        "timed out" => "timed out",
        "stream dropped" => "stopped",
        "relay_error in the stream" => "the relay stream failed",
        _ => unreachable!("{how}"),
    }
}

/// The request in flight fails `how` (one of [`FAILURES`]); the page
/// takes it in.
fn request_fails(h: &mut Harness, how: &str) {
    use crate::claude::Incoming;
    let ev = |name: &str, d: serde_json::Value| format!("event: {name}\ndata: {d}\n\n");
    let start = ev(
        "message_start",
        serde_json::json!({"type":"message_start","message":{"model":"m","id":"m","type":"message","role":"assistant","content":[],"stop_reason":null}}),
    );
    let v = sim(h);
    let (seq, _) = v.link.sent.last().cloned().expect("a request");
    let error = |kind: &str| {
        serde_json::json!({"type": "error", "error": {"type": kind, "message": "x", "retryable": true}})
            .to_string()
    };
    match how {
        "500" => v.link.inbox.push(Incoming::Status {
            seq,
            status: 500,
            body: error("relay_error"),
        }),
        "429" => v.link.inbox.push(Incoming::Status {
            seq,
            status: 429,
            body: error("rate_limited"),
        }),
        "529" => v.link.inbox.push(Incoming::Status {
            seq,
            status: 529,
            body: r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#.into(),
        }),
        "unreachable" => v.link.inbox.push(Incoming::Unreachable {
            seq,
            why: "network error".into(),
        }),
        "timed out" => v.link.inbox.push(Incoming::Unreachable {
            seq,
            why: "timed out".into(),
        }),
        "stream dropped" => {
            let text = [
                start,
                ev(
                    "content_block_start",
                    serde_json::json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                ),
                ev(
                    "content_block_delta",
                    serde_json::json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"1. Add note 10"}}),
                ),
            ]
            .concat();
            v.link.inbox.push(Incoming::Chunk { seq, text });
            v.link.inbox.push(Incoming::End { seq });
        }
        "relay_error in the stream" => {
            let text = [
                start,
                format!(
                "event: relay_error\ndata: {}\n\n",
                serde_json::json!({"type": "error", "error": {"type": "relay_error", "message": "the relay stream failed", "retryable": true}})
            ),
            ]
            .concat();
            v.link.inbox.push(Incoming::Chunk { seq, text });
            v.link.inbox.push(Incoming::End { seq });
        }
        _ => unreachable!("{how}"),
    }
    v.tick(&eframe::egui::Context::default());
}

/// Round 4 (coordinator's decision, 2026-12-04), as of 2026-12-05: on the
/// page, as on a box, a request to split a step whose checked answer is
/// over the cap that fails any way but the engineer's Stop writes the
/// kept answer whole as its own version, with the failure's reason in
/// its note, and asks for step 3: no "step 2 was not done".
#[test]
fn a_checked_step_whose_split_request_fails_is_written_whole() {
    for how in FAILURES {
        let mut h = tall_page();
        step_two_over_the_cap(&mut h, &noted(41));
        let n = requests(&mut h);
        let before = versions(&mut h);
        request_fails(&mut h, how);
        h.wait(0.3);
        let page = screen_text(&h);
        assert!(
            !page.contains("was not done and changed nothing"),
            "{how}: the plan did not stop: {page}"
        );
        assert_eq!(main_st(&h), noted(41), "{how}: the kept answer is written");
        assert_eq!(versions(&mut h), before + 1, "{how}: as its own version");
        assert_written_whole_because(&mut h, 2, "31 lines", Some(reason_of(how)));
        assert_eq!(requests(&mut h), n + 1, "{how}: and step 3 is asked: {page}");
        let asked = asked_last(&mut h);
        assert!(asked.contains(NAMES[2]), "{how}: for step 3: {asked}");
    }
}

/// Round 4: Stop pressed on the page while a step's checked answer over the
/// cap is asked for as smaller steps writes nothing and stops the plan as it
/// always has: nothing held, no note, step 1 kept, nothing more asked, and the
/// page says step 2 was not done and changed nothing. The Agent's answer
/// to the split arriving after the Stop changes none of it.
#[test]
fn stop_during_the_split_holds_nothing() {
    let mut h = tall_page();
    step_two_over_the_cap(&mut h, &noted(41));
    let n = requests(&mut h);
    let before = versions(&mut h);
    assert!(h.has("agent stop"), "Stop is offered while the split is asked");
    h.press("agent stop");
    h.wait(0.3);
    let check = |h: &mut Harness, when: &str| {
        let page = screen_text(h);
        assert_nothing_held(h, when);
        assert!(!h.has("agent run steps"), "{when}: not paused: {page}");
        assert!(
            !page.contains("This step is bigger than usual"),
            "{when}: no note of a step held whole: {page}"
        );
        assert!(
            page.contains("Step 1 of 3 applied; step 2 was not done and changed nothing: stopped."),
            "{when}: the page says the plan stopped at step 2 with nothing changed: {page}"
        );
        assert_eq!(main_st(h), noted(10), "{when}: step 1 kept, step 2 not written");
        assert_eq!(versions(h), before, "{when}: no version added");
        assert_eq!(requests(h), n, "{when}: nothing more asked");
    };
    check(&mut h, "after Stop");
    reply(sim(&mut h), &plan(&PARTS));
    h.wait(0.3);
    check(&mut h, "after a late answer");
}

/// The size line's tip of a change held outside any plan is the ordinary
/// one; a plan's steps have no held panel to carry one (the round-4 and 5
/// tips of a step held whole went with it on 2026-12-05).
#[test]
fn a_change_held_outside_any_plan_keeps_the_ordinary_size_tip() {
    let ordinary = "how much it changes. one step is at most 8 blocks or 30 lines.";
    let mut h = tall_page();
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    let _ = crate::instruct_tests::instruct(sim(&mut h), "invert the lamp", &[&answer(&inverted)]);
    h.wait(0.5);
    assert!(h.has("agent pending"), "a change outside any plan is held");
    let tip: String = tip_of(&mut h, "agent pending size")
        .split_whitespace()
        .filter(|w| {
            !w.strip_suffix('s')
                .is_some_and(|n| !n.is_empty() && n.parse::<f64>().is_ok())
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(tip, ordinary, "a change outside any plan");
}

/// Round 5: the reason a step's split failed belongs to that step. Step 2's
/// split fails (the relay answers 500) and step 2 is written whole with
/// the reason in its note; step 3's checked answer is over the cap and its
/// split comes back as the one step: step 3 is written whole as one that
/// could not be made smaller, with no word of step 2's failure in its
/// note. Both notes are on the plan's final outcome.
#[test]
fn a_reason_from_one_steps_failed_split_never_shows_on_a_later_step_written_whole() {
    let mut h = tall_page();
    step_two_over_the_cap(&mut h, &noted(41));
    request_fails(&mut h, "500");
    h.wait(0.3);
    assert_written_whole_because(&mut h, 2, "31 lines", Some("500"));
    assert_eq!(main_st(&h), noted(41), "step 2 written");
    assert!(asked_last(&mut h).contains(NAMES[2]), "step 3 asked");
    // 34 lines more than step 2: over the cap.
    let more = answered(&mut h, &answer(&noted(75)));
    assert_eq!(more, 1, "step 3 over the cap is asked for as smaller steps");
    let more = answered(&mut h, &plan(&STEPS[2..3]));
    assert_eq!(more, 0, "its split is the one step: written whole, the plan done");
    assert_eq!(main_st(&h), noted(75));
    assert_written_whole_because(&mut h, 3, "34 lines", None);
    let note = whole_note(&mut h, 3).unwrap();
    for stale in ["500", "failed", "relay_error"] {
        assert!(
            !note.contains(stale),
            "step 2's failure {stale:?} is not in step 3's note: {note:?}"
        );
    }
    assert_written_whole_because(&mut h, 2, "31 lines", Some("500"));
    let status = sim(&mut h)
        .instruct
        .outcome
        .clone()
        .map(|o| o.status)
        .unwrap_or_default();
    assert!(
        status.starts_with("All 3 steps applied. Step 3 of 3:"),
        "{status:?}"
    );
}

/// A step within the cap that moves an output the instruction does not
/// name is written like any step, and its warning is on the plan's
/// outcome as "Step 1: <warning>" to the end of the plan, beside "All 3
/// steps applied." (Nick, 2026-12-05: the notes stay on the outcome, all
/// steps' notes together.)
#[test]
fn a_steps_unnamed_output_warning_stays_on_the_outcome_to_the_end_of_the_plan() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    let more = answered(
        &mut h,
        &format!(
            "Why: as asked.\n\n```st\n{}```\n\n{}",
            noted_with_horn(10),
            crate::instruct_tests::horn_follows()
        ),
    );
    assert_eq!(more, 1, "step 1 written, step 2 asked: {}", screen_text(&h));
    assert_eq!(main_st(&h), noted_with_horn(10));
    let step_one = |h: &mut Harness| -> Vec<String> {
        sim(h)
            .instruct
            .outcome
            .as_ref()
            .map(|o| {
                o.problems
                    .iter()
                    .filter(|p| p.starts_with("Step 1: "))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    let w = step_one(&mut h);
    assert!(
        w.len() == 1 && w[0].to_lowercase().contains("horn"),
        "step 1's unnamed output warns, as step 1's: {w:?} in {:?}",
        sim(&mut h).instruct.outcome
    );
    for n in [20, 31] {
        let _ = answered(
            &mut h,
            &format!(
                "Why: as asked.\n\n```st\n{}```\n\n{}",
                noted_with_horn(n),
                follows()
            ),
        );
    }
    assert_eq!(main_st(&h), noted_with_horn(31), "{}", screen_text(&h));
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(o.status.starts_with("All 3 steps applied."), "{:?}", o.status);
    assert_eq!(
        step_one(&mut h),
        w,
        "step 1's warning to the end: {:?}",
        o.problems
    );
}

/// A plan Stopped after a step was written whole ends with that step's
/// note still on the outcome: the step stays written (Stop keeps the
/// steps already written), so the engineer is still told to look it over
/// (the notes stay on the outcome to the end of the plan, 2026-12-05).
#[test]
fn stop_after_a_step_written_whole_keeps_its_note_on_the_outcome() {
    let mut h = tall_page();
    step_two_over_the_cap(&mut h, &noted(41));
    assert_eq!(
        answered(&mut h, &plan(&STEPS[1..2])),
        1,
        "written whole, step 3 asked"
    );
    assert!(whole_note(&mut h, 2).is_some(), "the note is on the outcome");
    h.press("agent stop");
    h.wait(0.5);
    assert_eq!(main_st(&h), noted(41), "Stop keeps the steps written");
    let page = screen_text(&h);
    assert!(
        page.contains("step 3 was not done and changed nothing"),
        "the plan stopped at step 3: {page}"
    );
    let outcome = sim(&mut h).instruct.outcome.clone();
    assert!(
        whole_note(&mut h, 2).is_some(),
        "step 2's note is still on the outcome the plan ended with: {outcome:?}"
    );
}

// ---- marks (Nick, 2026-12-05: "show them to the user with highlights as
// they come and at the end all of the new ones should be highlighted") ----

/// After each step the code's marks are every line the plan has added so
/// far, marked against main.st as it was before step 1: they grow step by
/// step, and after the last they show everything the plan added.
#[test]
fn the_marks_grow_with_each_step_and_end_on_everything_the_plan_added() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    for (n, more) in [(10_u32, 1), (20, 1), (31, 0)] {
        assert_eq!(
            answered(&mut h, &answer(&noted(n as usize))),
            more,
            "{}",
            screen_text(&h)
        );
        h.wait(0.2);
        let Some(m) = h.app.chrome.st_marks.clone() else {
            panic!("after the step up to note {}: the plan's lines are marked", n - 1)
        };
        assert!(m.applies(&main_st(&h)), "the marks are of the file shown: {m:?}");
        assert_eq!(
            m.added,
            (9..9 + n).collect::<Vec<_>>(),
            "after the step up to note {}: every line the plan added so far",
            n - 1
        );
        assert!(m.removed.is_empty(), "nothing removed: {m:?}");
    }
}

/// The diagram's marks grow the same way: step 1 adds the horn, step 2
/// and step 3 only notes; after each step the horn's blocks are still
/// marked new, against the diagram as it was before step 1.
#[test]
fn the_diagram_marks_what_the_whole_plan_added_after_each_step() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    let horn = |n: usize, scenario: String| {
        format!("Why: as asked.\n\n```st\n{}```\n\n{scenario}", noted_with_horn(n))
    };
    let marked = |h: &mut Harness| -> (Vec<String>, usize) {
        let v = sim(h).viewer.as_mut().expect("a diagram");
        let (added, removed) = v.agent_change();
        let labels = added
            .iter()
            .map(|id| v.module.pous[0].diagram.node(*id).label.to_ascii_lowercase())
            .collect();
        (labels, removed.len())
    };
    assert_eq!(
        answered(&mut h, &horn(10, crate::instruct_tests::horn_follows())),
        1,
        "{}",
        screen_text(&h)
    );
    h.wait(0.2);
    let (first, gone) = marked(&mut h);
    assert!(
        first.iter().any(|l| l.contains("horn")),
        "step 1's horn is marked: {first:?}"
    );
    assert_eq!(gone, 0, "nothing left the diagram");
    for (n, more) in [(20, 1), (31, 0)] {
        assert_eq!(answered(&mut h, &horn(n, follows())), more, "{}", screen_text(&h));
        h.wait(0.2);
        let (now, gone) = marked(&mut h);
        assert_eq!(
            now,
            first,
            "after the step up to note {}: the horn added by step 1 is still marked",
            n - 1
        );
        assert_eq!(gone, 0);
    }
    assert_eq!(main_st(&h), noted_with_horn(31));
}

/// A change that is no plan's step marks against its own before, as it
/// always has: after a plan, a one-go change applied by the arrow marks
/// only its own line.
#[test]
fn a_change_after_a_plan_marks_against_its_own_before() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    for n in [10, 20, 31] {
        let _ = answered(&mut h, &answer(&noted(n)));
    }
    assert_eq!(main_st(&h), noted(31));
    type_and_send(&mut h, "add one more note");
    let more = answered(&mut h, &answer(&noted(32)));
    assert_eq!(more, 0);
    assert!(
        h.has("agent pending"),
        "a one-go change waits for Apply: {}",
        screen_text(&h)
    );
    assert_eq!(main_st(&h), noted(31), "not written before the engineer says so");
    h.apply_by_arrow();
    h.wait(0.3);
    assert_eq!(main_st(&h), noted(32));
    let m = h.app.chrome.st_marks.clone().expect("the change is marked");
    assert_eq!(m.added, vec![40], "only the note it added: {m:?}");
}

/// 1, 2: each of the sixteen waiting lines, in its longest form (a
/// two-digit step count, then the clock and the bound, then "longer than
/// the ... expected"), drawn at the panel's default width leaves both
/// panels where they were, and page time laps every line.
#[test]
fn every_inspired_waiting_line_at_step_twelve_of_sixteen_leaves_the_panels_their_width() {
    let mut h = page();
    let (left, right) = (h.rect("left"), h.rect("right"));
    type_and_send(&mut h, INSTRUCTION);
    assert_eq!(in_frames(&mut h, &answer(&noted(31))), 1, "a plan is asked for");
    // A plan has at most six steps; a step over the cap is split, and each
    // split adds to the count, so the count reaches two digits that way.
    let texts: Vec<String> = (1..=16)
        .map(|k| format!("Add note {k}, note {k}, as a comment line just before the end."))
        .collect();
    let all: Vec<&str> = texts.iter().map(String::as_str).collect();
    assert_eq!(in_frames(&mut h, &plan(&all[..6])), 1, "then step 1");
    // Step 1 is over the cap: split into six parts (eleven steps).
    assert_eq!(in_frames(&mut h, &answer(&noted(31))), 1, "step 1 split");
    assert_eq!(in_frames(&mut h, &plan(&all[6..12])), 1, "six parts");
    // Its six parts are small and written as they come; then step 7 (the
    // plan's second) is over the cap and is split into six too (sixteen).
    for k in 1..=6 {
        assert_eq!(
            in_frames(&mut h, &answer(&noted(k))),
            1,
            "part {k} is written and the next asked: {}",
            screen_text(&h)
        );
    }
    assert_eq!(in_frames(&mut h, &answer(&noted(40))), 1, "step 7 split");
    assert_eq!(in_frames(&mut h, &plan(&all[10..16])), 1, "six parts of it");
    // Steps 7 to 11 are small and written as they come; step 12 is asked.
    for k in 7..12 {
        assert_eq!(
            in_frames(&mut h, &answer(&noted(k))),
            1,
            "step {k} is written and the next asked: {}",
            screen_text(&h)
        );
    }
    let of = text_of(&h, "agent working");
    let total: usize = of
        .split(", step 12 of ")
        .nth(1)
        .and_then(|t| t.split(' ').next())
        .and_then(|t| t.parse().ok())
        .unwrap_or_else(|| panic!("step 12 of a long plan: {of:?}"));
    let words = format!(", step 12 of {total}");
    let mut seen = std::collections::BTreeSet::new();
    for tick in 0..crate::instruct::INSPIRED.len() {
        assert_one_line_no_steps(&h, &words, "step 12 in flight");
        let (_, _, line) = clock_of(&h);
        let words = line.split(" · ").next().unwrap_or_default().to_string();
        seen.insert(words);
        let (l, r) = (
            h.rect("left").right() - left.right(),
            right.left() - h.rect("right").left(),
        );
        assert!(
            l.abs() <= 8.0 && r.abs() <= 8.0,
            "tick {tick}, {line:?}: left grew {l}, right grew {r}"
        );
        later(&mut h, crate::instruct::INSPIRED_SECS);
    }
    assert_eq!(
        seen.len(),
        crate::instruct::INSPIRED.len(),
        "page time laps every line: {seen:?}"
    );
}

// ---- Stop and the keyboard around the automatic retry (Nick,
// 2026-12-05; docs/UI.md "One button": Stop while the Agent works) ----

fn key_event(key: eframe::egui::Key, pressed: bool, modifiers: eframe::egui::Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

fn tap_key(h: &mut Harness, key: eframe::egui::Key) {
    let none = eframe::egui::Modifiers::NONE;
    h.frame(vec![key_event(key, true, none)]);
    h.frame(vec![key_event(key, false, none)]);
}

/// The rect of the widget with the keyboard focus, if any.
fn focused_rect(h: &Harness) -> Option<eframe::egui::Rect> {
    let id = h.ctx.memory(eframe::egui::Memory::focused)?;
    h.ctx.read_response(id).map(|r| r.rect)
}

/// The page's control keys under the focused widget.
fn focused_keys(h: &Harness) -> Vec<String> {
    let Some(r) = focused_rect(h) else {
        return Vec::new();
    };
    h.app
        .chrome
        .hits
        .iter()
        .filter(|(_, k)| k.contains(r.center()) && r.contains(k.center()))
        .map(|(key, _)| key.clone())
        .collect()
}

/// Shift+Tab from nothing focused until `key` has the focus (forward Tab
/// is the code editor's).
fn shift_tab_onto(h: &mut Harness, key: &str) {
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(eframe::egui::Id::NULL)));
    h.frame(vec![]);
    let shift = eframe::egui::Modifiers::SHIFT;
    for _ in 0..60 {
        if focused_keys(h).iter().any(|k| k == key) {
            return;
        }
        h.frame(vec![
            key_event(eframe::egui::Key::Tab, true, shift),
            key_event(eframe::egui::Key::Tab, false, shift),
        ]);
        h.frame(vec![]);
    }
    panic!("Shift+Tab reached {key}: {}", screen_text(h));
}

/// Step 2 has failed every fix but the last; its last red answer arrives
/// and, in the frames that take it in, the engineer stops: by a click on
/// Stop where it stood, or with Stop already focused, Enter or Space.
/// Whether the retry went out first or not, the plan ends there: step 1
/// stays written, nothing is held or paused, nothing more is asked, and
/// the retry's answer, arriving late and passing, writes nothing.
#[test]
fn stop_as_a_step_fails_before_its_retry_ends_the_plan_and_no_late_answer_lands() {
    for how in ["click", "Enter", "Space"] {
        let mut h = page();
        step_one_written(&mut h);
        let after_one = versions(&mut h);
        for _ in 0..crate::verify::RETRIES {
            assert_eq!(answered(&mut h, &red(&noted(20))), 1, "{how}: a fix asked");
        }
        assert!(h.has("agent stop"), "{how}: Stop: {}", screen_text(&h));
        let stop_at = h.rect("agent stop").center();
        if how != "click" {
            shift_tab_onto(&mut h, "agent stop");
        }
        let n = requests(&mut h);
        let (seq, _) = sim(&mut h).link.sent.last().cloned().expect("a request");
        sim(&mut h).link.inbox.push(crate::claude::Incoming::Chunk {
            seq,
            text: crate::instruct_tests::stream(&red(&noted(20))),
        });
        sim(&mut h).link.inbox.push(crate::claude::Incoming::End { seq });
        match how {
            "click" => h.click(stop_at),
            "Enter" => tap_key(&mut h, eframe::egui::Key::Enter),
            _ => tap_key(&mut h, eframe::egui::Key::Space),
        }
        h.wait(0.5);
        let check = |h: &mut Harness, when: &str| {
            assert!(
                !sim(h).instruct.busy(),
                "{how}, {when}: the plan ended: {}",
                screen_text(h)
            );
            assert_eq!(main_st(h), noted(10), "{how}, {when}: step 1 kept");
            assert_eq!(versions(h), after_one, "{how}, {when}: no version added");
            assert_nothing_held(h, when);
            assert!(!h.has("agent run steps"), "{how}, {when}: not paused");
            assert!(
                requests(h) <= n + 1,
                "{how}, {when}: no more than the retry went out: {} after {n}",
                requests(h)
            );
            assert!(
                !h.has("agent deploy") && h.app.chrome.rect("deploy sheet").is_none(),
                "{how}, {when}: no deploy offered on the playground: {}",
                screen_text(h)
            );
        };
        check(&mut h, "after Stop");
        let after_stop = requests(&mut h);
        reply(sim(&mut h), &answer(&noted(20)));
        h.wait(1.0);
        check(&mut h, "after the retry's late answer");
        assert_eq!(requests(&mut h), after_stop, "{how}: nothing more asked");
    }
}

/// Once a plan ends on a step that failed twice, nothing on the page is a
/// way to try that step again: no control at any Shift+Tab stop names a
/// retry or a run of steps, nothing drawn says "Try this step again", and
/// Enter on each stop around the row (the box, the one button) asks the
/// Agent nothing.
#[test]
fn no_retry_control_is_left_to_the_keyboard_once_the_plan_ends() {
    let mut h = tall_page();
    step_one_written(&mut h);
    step_two_fails_twice(&mut h);
    assert!(
        !sim(&mut h).instruct.busy(),
        "the plan ended: {}",
        screen_text(&h)
    );
    let n = requests(&mut h);
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(eframe::egui::Id::NULL)));
    h.frame(vec![]);
    let shift = eframe::egui::Modifiers::SHIFT;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..80 {
        h.frame(vec![
            key_event(eframe::egui::Key::Tab, true, shift),
            key_event(eframe::egui::Key::Tab, false, shift),
        ]);
        h.frame(vec![]);
        for k in focused_keys(&h) {
            seen.insert(k);
        }
        let page = screen_text(&h);
        assert!(
            !h.has("agent run steps") && !page.contains("Try this step again"),
            "no retry on the page: {page}"
        );
    }
    for k in &seen {
        let low = k.to_lowercase();
        assert!(
            !low.contains("run steps") && !low.contains("retry") && !low.contains("again"),
            "a retry control is reachable by Tab: {k} (all: {seen:?})"
        );
    }
    // Enter on the row's one button: the instruction still in the box may
    // be sent again as a whole (that is Send), but never step 2 by itself.
    shift_tab_onto(&mut h, "agent send");
    tap_key(&mut h, eframe::egui::Key::Enter);
    h.wait(0.5);
    if requests(&mut h) > n {
        let asked = asked_last(&mut h);
        assert!(
            !asked.starts_with("Step 2 of 3") && asked.contains(INSTRUCTION),
            "Enter on Send sends the instruction, not a retry of step 2: {asked}"
        );
    }
    assert_eq!(main_st(&h), noted(10), "Enter on Send writes nothing by itself");
}

// ---- A design batch that ends early, on the Design card (the
// coordinator's decisions, 2026-12-06) ----

/// 1 and 5 on the page: Build on a three-step design; step 1 passes on
/// the copy, step 2 runs out of room on its ask and on its retry. The end
/// is held: the arrow applies it. The design card then reads "Built 1 of
/// 3" and offers "Build steps 2 to 3 of 3", never steps 2 and 3 as built,
/// and its Build asks for design step 2.
#[test]
fn a_design_batch_ended_early_shows_only_its_finished_step_as_built() {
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
    assert!(
        h.has("design build"),
        "the kept design offers Build: {}",
        screen_text(&h)
    );
    assert!(h.drew("Built 0 of 3"), "{}", screen_text(&h));
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    h.press("design build");
    h.wait(0.3);
    assert_eq!(
        answered(
            &mut h,
            &format!(
                "Why: as asked.\n\n```st\n{horn}```\n\n{}",
                crate::instruct_tests::horn_follows()
            )
        ),
        1,
        "step 2 asked"
    );
    for _ in 0..2 {
        crate::steps_tests::cut_off(sim(&mut h));
        h.wait(0.3);
    }
    assert!(
        !sim(&mut h).instruct.busy(),
        "the batch ended: {}",
        screen_text(&h)
    );
    assert!(sim(&mut h).instruct.pending.is_some(), "held for Apply");
    assert_eq!(main_st(&h), LAMP, "nothing written before Apply");
    assert!(h.has("agent deploy"), "the arrow applies it: {}", screen_text(&h));
    h.press("agent deploy");
    h.wait(0.5);
    assert_eq!(main_st(&h), horn, "Apply wrote the files as of step 1");
    let page = screen_text(&h);
    assert!(h.drew("Built 1 of 3"), "only step 1 counts as built: {page}");
    assert!(
        !h.drew("Built 3 of 3") && !h.drew("Built 2 of 3"),
        "steps 2 and 3 are not shown as built: {page}"
    );
    assert!(
        h.drew("Build steps 2 to 3 of 3"),
        "Build offers steps 2 to 3: {page}"
    );
    let n = requests(&mut h);
    h.press("design build");
    h.wait(0.3);
    assert_eq!(requests(&mut h), n + 1, "Build asks");
    assert!(
        asked_last(&mut h).contains("Build step 2 of 3"),
        "the next Build is design step 2: {}",
        asked_last(&mut h)
    );
}

/// C: in a later batch the reason uses the design's step number too. A
/// six-step design with steps 1 to 3 built; Build is steps 4 to 6. Steps
/// 4 and 5 pass; the batch's third step, design step 6, runs out of room
/// twice. Held and after Apply, the status, the reason and the "Not done"
/// lines say step 6 and never the batch's "step 3"; the status says
/// "changed nothing" / "Nothing was changed" at most once, chains no
/// "tried twice:", and closes with what to do next, naming a control the
/// page shows then ("Build again for the rest." with Build on the page,
/// or "Send the instruction again for the rest." with Send).
#[test]
fn a_later_design_batch_ended_early_names_the_designs_step_in_its_reason_and_says_what_to_do_next() {
    let mut h = tall_page();
    sim(&mut h).proj.files.insert(
        crate::design_step::DESIGN_FILE.into(),
        crate::design_page_tests::six_step_design(),
    );
    sim(&mut h).proj.save();
    sim(&mut h).design_built_for_test(3);
    sim(&mut h).design.set_base("https://design.example");
    sim(&mut h)
        .design_link
        .inbox
        .push(crate::claude::Incoming::DesignStatus(
            r#"{"open": true, "agents": ["design"], "design": {"open": true}}"#.into(),
        ));
    h.wait(0.3);
    assert!(
        h.drew("Build steps 4 to 6 of 6"),
        "Build offers steps 4 to 6: {}",
        screen_text(&h)
    );
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    let latched = horn.replace("lamp := start;\n", "lamp := start OR lamp;\n");
    h.press("design build");
    h.wait(0.3);
    assert_eq!(
        answered(
            &mut h,
            &format!(
                "Why: as asked.\n\n```st\n{horn}```\n\n{}",
                crate::instruct_tests::horn_follows()
            )
        ),
        1,
        "design step 5 asked"
    );
    assert_eq!(
        answered(
            &mut h,
            &format!(
                "Why: as asked.\n\n```st\n{latched}```\n\n{}",
                crate::instruct_tests::latches()
            )
        ),
        1,
        "design step 6 asked"
    );
    let mut tries = 0;
    while sim(&mut h).instruct.busy() && tries < 8 {
        tries += 1;
        if asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(
                &mut h,
                "1. lamp_control: give every lighting a full 10 minutes. Requirements 9.\n",
            );
        } else {
            crate::steps_tests::cut_off(sim(&mut h));
            h.wait(0.3);
        }
    }
    assert!(
        !sim(&mut h).instruct.busy(),
        "the batch ended: {}",
        screen_text(&h)
    );
    let check = |o: &crate::instruct::Outcome, when: &str| {
        let low = o.status.to_lowercase();
        assert!(
            low.contains("step 6"),
            "{when}: the status names design step 6: {o:?}"
        );
        assert!(
            low.contains("step 6 is too big"),
            "{when}: the reason names design step 6: {o:?}"
        );
        for wrong in ["step 3 is too big", "step 3 was not done", "step 3 of 3"] {
            assert!(!low.contains(wrong), "{when}: the batch's count {wrong:?}: {o:?}");
        }
        assert!(
            o.problems.iter().any(|p| p.starts_with("Not done: step 6: ")),
            "{when}: \"Not done: step 6\": {o:?}"
        );
        assert!(
            !o.problems.iter().any(
                |p| p.starts_with("Not done: step 3: ") || p.to_lowercase().contains("step 3 is too big")
            ),
            "{when}: no line in the batch's count: {o:?}"
        );
        assert!(
            low.matches("changed nothing").count() + low.matches("nothing was changed").count() <= 1,
            "{when}: says it changed nothing at most once: {o:?}"
        );
        assert!(
            !low.contains("tried twice:"),
            "{when}: no \"tried twice:\" chain: {o:?}"
        );
        assert!(
            o.status.contains("Build again for the rest.")
                || o.status.contains("Send the instruction again for the rest."),
            "{when}: says what to do next: {o:?}"
        );
    };
    let held = sim(&mut h).instruct.outcome.clone();
    if let Some(o) = &held {
        check(o, "held");
    }
    assert!(
        !screen_text(&h).contains("Step 3 is too big"),
        "held: nowhere \"Step 3 is too big\": {}",
        screen_text(&h)
    );
    assert!(sim(&mut h).instruct.pending.is_some(), "held for Apply");
    h.press("agent deploy");
    h.wait(0.5);
    let o = sim(&mut h)
        .instruct
        .outcome
        .clone()
        .expect("an outcome after Apply");
    check(&o, "applied");
    let page = screen_text(&h);
    assert!(
        !page.contains("Step 3 is too big"),
        "applied: nowhere \"Step 3 is too big\": {page}"
    );
    if o.status.contains("Build again for the rest.") {
        assert!(
            h.has("design build"),
            "it names Build: Build is on the page: {page}"
        );
    }
    if o.status.contains("Send the instruction again for the rest.") {
        assert!(h.has("agent send"), "it names Send: Send is on the page: {page}");
    }
}

/// A drawn piece of text in the last frame: its words, where it is, how
/// many rows it was laid out in, and whether it was cut short.
fn drawn_texts(h: &Harness) -> Vec<(String, eframe::egui::Rect, usize, bool)> {
    fn walk(s: &eframe::egui::Shape, out: &mut Vec<(String, eframe::egui::Rect, usize, bool)>) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            eframe::egui::Shape::Text(t) => out.push((
                t.galley.text().to_string(),
                t.galley.rect.translate(t.pos.to_vec2()),
                t.galley.rows.len(),
                t.galley.elided,
            )),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, &mut out);
    }
    out
}

/// D: a new project's plan ends early with a long step 2; while its name
/// is asked, at the default window size and the right panel's default
/// width, the panels keep their width, the lines that say the plan
/// stopped and which step was not done are on the page (scrolled to if
/// need be), nothing in the right panel is cut short or reaches past it,
/// and the long line wraps.
#[test]
fn a_new_projects_name_prompt_after_a_plan_ended_early_fits_the_right_panel_at_its_default_width() {
    use crate::steps_tests::cut_off;
    const LONG: &str = "Latch the lamp until power off, keep it latched through a stop press, and release it only when the power input goes false, so that an operator who walks away from the panel still sees the lamp lit until the line is powered down.";
    let mut h = page();
    let (left, right) = (h.rect("left"), h.rect("right"));
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    type_and_send(&mut h, "add a horn and latch the lamp");
    cut_off(sim(&mut h));
    h.wait(0.3);
    reply(sim(&mut h), &plan(&["Add a horn that sounds with start.", LONG]));
    h.wait(0.3);
    assert!(
        asked_last(&mut h).contains("Step 1 of 2"),
        "{}",
        asked_last(&mut h)
    );
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    let more = answered(
        &mut h,
        &format!(
            "Why: as asked.\n\n```st\n{horn}```\n\n{}",
            crate::instruct_tests::horn_follows()
        ),
    );
    assert_eq!(more, 1, "step 2 asked");
    let mut tries = 0;
    while sim(&mut h).instruct.busy() && tries < 8 {
        tries += 1;
        if asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(&mut h, &plan(&[LONG]));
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
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    let low = screen_text(&h).to_lowercase();
    assert!(
        low.contains("step 2") && (low.contains("not done") || low.contains("stopped")),
        "the page says the plan stopped at step 2: {}",
        screen_text(&h)
    );
    let long_start = "Latch the lamp until power off, keep it latched";
    if !screen_text(&h).contains(long_start) {
        assert!(
            scrolled_into_view(&mut h, "step 2", long_start),
            "the step not done is on the page, scrolled to at the default size: {}",
            screen_text(&h)
        );
    }
    // The key "right" is the panel's toggle tab, a small control on its
    // inner edge (the width checks above read its left edge); the panel
    // runs from that edge to the window's right edge, full height.
    let panel = eframe::egui::Rect::from_min_max(
        eframe::egui::pos2(h.rect("right").left(), 0.0),
        eframe::egui::pos2(h.size.x, h.size.y),
    );
    let inside: Vec<_> = drawn_texts(&h)
        .into_iter()
        .filter(|(_, at, _, _)| panel.contains(at.center()))
        .collect();
    for (text, at, _, elided) in &inside {
        assert!(!elided, "cut short in the right panel: {text:?} at {at:?}");
        assert!(
            at.right() <= panel.right() + 1.0 && at.left() >= panel.left() - 1.0,
            "reaches past the right panel {panel:?}: {text:?} at {at:?}"
        );
    }
    let long: Vec<_> = inside
        .iter()
        .filter(|(text, ..)| text.contains(long_start))
        .collect();
    assert!(!long.is_empty(), "the long step is drawn in the right panel");
    for (text, at, rows, _) in long {
        assert!(
            *rows > 1,
            "the long line wraps: {text:?} at {at:?} in {rows} row(s)"
        );
    }
    let edge = h.size.x - crate::editor::RIGHT_W;
    assert!(
        panel.left() >= edge - 8.0,
        "the right panel {panel:?} is at its {} pt default width",
        crate::editor::RIGHT_W
    );
}

// ---- The head line of a plan that ended early (the reviewer, 2026-12-12,
// Important). Once the steps written are in the program (a new project
// named after an early end, a design batch ended early and applied), the
// head line the page DRAWS says which step was not done and what to do
// next, in the warning tone; it never says a check did not pass for a
// step that was not done, and no count of checks includes the "Not done"
// lines; real check warnings still show as check warnings. ----

/// Every piece of text drawn inside the control `key` in the last frame:
/// its words, the colours it was drawn in, whether it was cut short.
pub(super) fn drawn_in(h: &Harness, key: &str) -> Vec<(String, Vec<eframe::egui::Color32>, bool)> {
    use eframe::egui::{Color32, Rect, Shape};
    type Drawn = Vec<(String, Vec<Color32>, bool)>;
    fn walk(s: &Shape, r: Rect, out: &mut Drawn) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            Shape::Text(t) if r.expand(2.0).contains(t.visual_bounding_rect().center()) => {
                let colors = t
                    .galley
                    .job
                    .sections
                    .iter()
                    .map(|s| {
                        if s.format.color == Color32::PLACEHOLDER {
                            t.fallback_color
                        } else {
                            s.format.color
                        }
                    })
                    .collect();
                out.push((t.galley.text().to_string(), colors, t.galley.elided));
            }
            _ => {}
        }
    }
    let r = h.rect(key);
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, r, &mut out);
    }
    out
}

/// Whether `c` is the warning ink, on the dark page or the light one.
pub(super) fn is_warn(c: eframe::egui::Color32) -> bool {
    let warn = crate::st_view::brand::WARN;
    [true, false]
        .into_iter()
        .any(|dark| crate::theme::Theme::for_mode(dark).ink(warn) == c)
}

/// The drawn head line ("agent result") of an outcome whose plan ended
/// early with its written steps in the program: it says step `step` was
/// not done and `next`, in the warning ink, whole; it says a check did
/// not pass only for the `checks` real check warnings, counted without
/// the "Not done" lines.
pub(super) fn assert_head_ended_early(
    head: &[(String, Vec<eframe::egui::Color32>, bool)],
    step: usize,
    next: &str,
    checks: usize,
    when: &str,
) {
    let text = squash(
        &head
            .iter()
            .map(|(t, ..)| t.as_str())
            .collect::<Vec<_>>()
            .join(" "),
    );
    let low = text.to_lowercase();
    assert!(!text.is_empty(), "{when}: a head line is drawn");
    if checks == 0 {
        assert!(
            !low.contains("did not pass") && !low.contains("check failed") && !low.contains("checks failed"),
            "{when}: no check failed, so the head does not say one did not pass: {text:?}"
        );
    } else {
        let want = if checks == 1 {
            "1 check did not pass".to_string()
        } else {
            format!("{checks} checks did not pass")
        };
        assert!(
            low.contains(&want),
            "{when}: the real check warnings show as such, counted without the \"Not done\" lines ({want:?}): {text:?}"
        );
        for more in checks + 1..checks + 5 {
            assert!(
                !low.contains(&format!("{more} checks did not pass")),
                "{when}: the count of checks takes in the \"Not done\" lines ({more}): {text:?}"
            );
        }
    }
    assert!(
        low.contains(&format!("step {step} was not done")),
        "{when}: the head says step {step} was not done: {text:?}"
    );
    assert!(
        text.contains(next),
        "{when}: the head says what to do next ({next:?}): {text:?}"
    );
    assert!(
        head.iter().all(|(.., elided)| !elided),
        "{when}: the head is whole, not cut short: {text:?}"
    );
    assert!(
        head.iter()
            .all(|(_, colors, _)| colors.iter().all(|c| is_warn(*c))),
        "{when}: the head is in the warning ink, not as plain success: {:?}",
        head.iter().map(|(t, c, _)| (t, c)).collect::<Vec<_>>()
    );
}

/// What the engineer typed for the new project in these tests.
const NEW_PROJECT_INSTRUCTION: &str = "add a horn and latch the lamp";

/// A new project (the example `blink`) whose plan `plan_text` has its
/// steps before `stop_at` answered with `step_answers` (one answer each,
/// repeated while that step is still asked for), and step `stop_at` run
/// out of room on every try (its split being the one step), so the plan
/// ends early; the program is then named "horned" and the name taken.
fn new_project_ended_early_and_named(
    h: &mut Harness,
    plan_text: &str,
    step_answers: &[String],
    total: usize,
) {
    use crate::steps_tests::cut_off;
    sim(h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(h).scope(), crate::scope::Scope::NewProject);
    type_and_send(h, NEW_PROJECT_INSTRUCTION);
    cut_off(sim(h));
    h.wait(0.3);
    reply(sim(h), plan_text);
    h.wait(0.3);
    for (k, a) in step_answers.iter().enumerate() {
        let now = format!("Step {} of {total}", k + 1);
        let next = format!("Step {} of {total}", k + 2);
        assert!(asked_last(h).contains(&now), "{now} asked: {}", asked_last(h));
        let mut tries = 0;
        while !asked_last(h).starts_with(&next) && tries < 12 {
            reply(sim(h), a);
            h.wait(0.3);
            tries += 1;
        }
        assert!(
            asked_last(h).starts_with(&next),
            "{next} asked after step {}: {}",
            k + 1,
            asked_last(h)
        );
    }
    let mut tries = 0;
    while sim(h).instruct.busy() && tries < 8 {
        tries += 1;
        if asked_last(h).contains("Do not write any code") {
            let _ = answered(h, &plan(&["Latch the lamp until power off."]));
        } else {
            cut_off(sim(h));
            h.wait(0.3);
        }
    }
    h.wait(0.3);
    assert!(
        sim(h).program_name.is_some(),
        "the name of the new program is asked: {}",
        screen_text(h)
    );
    sim(h).program_name.as_mut().unwrap().input = "horned".into();
    h.frame(vec![]);
    h.press("program ok");
    h.wait(0.5);
    assert!(sim(h).program_name.is_none(), "the name was taken");
    assert!(!sim(h).instruct.busy(), "the plan ended");
}

/// Step 1 of a new project's plan, the horn, answered whole with a
/// scenario that holds.
pub(super) fn horn_step() -> String {
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    format!(
        "Why: as asked.\n\n```st\n{horn}```\n\n{}",
        crate::instruct_tests::horn_follows()
    )
}

/// Page, a new project: step 1 of 2 passes, step 2 runs out of room twice
/// and could not be split; once named, the drawn head says step 2 was not
/// done and to send the instruction again, in the warning ink, and no
/// check did not pass (none failed).
#[test]
fn a_new_project_named_after_its_plan_ended_early_heads_with_the_step_not_done_not_a_failed_check() {
    let mut h = tall_page();
    new_project_ended_early_and_named(&mut h, crate::steps_tests::PLAN, &[horn_step()], 2);
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(
        o.problems.iter().any(|p| p.starts_with("Not done: step 2: ")),
        "the plan ended early at step 2: {o:?}"
    );
    let head = drawn_in(&h, "agent result");
    assert_head_ended_early(&head, 2, "Send the instruction again", 0, "new project");
}

/// Page, a new project with a real check warning beside two steps not
/// done: step 1 of 3 fails its check on every fix and is written flagged
/// (as a new project's failed step is), step 2 runs out of room twice and
/// could not be split, so steps 2 and 3 are not done. Once named, the
/// drawn head says 1 check did not pass (not 3), that step 2 was not
/// done and to send the instruction again, in the warning ink.
#[test]
fn a_new_project_ended_early_with_a_real_failed_check_counts_only_that_check_in_its_head() {
    let mut h = tall_page();
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    // The horn, checked against a scenario that wants the lamp latched:
    // red on every fix.
    let red = format!(
        "Why: as asked.\n\n```st\n{horn}```\n\n{}",
        crate::instruct_tests::latches()
    );
    let three = plan(&[
        "Add a horn that sounds with start.",
        "Latch the lamp until power off.",
        "Sound the horn for two seconds at power on.",
    ]);
    new_project_ended_early_and_named(&mut h, &three, &[red], 3);
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    let not_done = o.problems.iter().filter(|p| p.starts_with("Not done: ")).count();
    assert_eq!(not_done, 2, "steps 2 and 3 were not done: {o:?}");
    let head = drawn_in(&h, "agent result");
    assert_head_ended_early(
        &head,
        2,
        "Send the instruction again",
        1,
        "a real check and two not done",
    );
}

/// The reviewer's nit: after a new project whose plan ended early is
/// named, the instruction box holds the instruction again, as on the
/// per-step end path, so "Send the instruction again" can be done.
#[test]
fn after_a_new_project_ended_early_is_named_the_instruction_box_holds_the_instruction_again() {
    let mut h = tall_page();
    new_project_ended_early_and_named(&mut h, crate::steps_tests::PLAN, &[horn_step()], 2);
    let o = sim(&mut h).instruct.outcome.clone().expect("an outcome");
    assert!(
        o.status.contains("Send the instruction again"),
        "the status asks for the instruction again: {o:?}"
    );
    let drawn = text_of(&h, "agent instruction");
    assert!(
        drawn.contains(NEW_PROJECT_INSTRUCTION),
        "the box shows the instruction again: {drawn:?} (draft {:?})",
        sim(&mut h).instruct.draft
    );
    assert!(
        h.has("agent send"),
        "Send is offered with it: {}",
        screen_text(&h)
    );
}

/// Page, a design batch ended early and applied: steps 4 to 6 of a
/// six-step design, step 6 runs out of room twice and could not be split;
/// after Apply the drawn head says step 6 was not done and to build again,
/// in the warning ink, and no check did not pass.
#[test]
fn a_design_batch_ended_early_and_applied_heads_with_the_step_not_done_not_a_failed_check() {
    let mut h = tall_page();
    sim(&mut h).proj.files.insert(
        crate::design_step::DESIGN_FILE.into(),
        crate::design_page_tests::six_step_design(),
    );
    sim(&mut h).proj.save();
    sim(&mut h).design_built_for_test(3);
    sim(&mut h).design.set_base("https://design.example");
    sim(&mut h)
        .design_link
        .inbox
        .push(crate::claude::Incoming::DesignStatus(
            r#"{"open": true, "agents": ["design"], "design": {"open": true}}"#.into(),
        ));
    h.wait(0.3);
    assert!(h.drew("Build steps 4 to 6 of 6"), "{}", screen_text(&h));
    let horn = LAMP
        .replace("  lamp : BOOL;\n", "  lamp : BOOL;\n  horn : BOOL;\n")
        .replace("lamp := start;\n", "lamp := start;\nhorn := start;\n");
    let latched = horn.replace("lamp := start;\n", "lamp := start OR lamp;\n");
    h.press("design build");
    h.wait(0.3);
    assert_eq!(answered(&mut h, &horn_step()), 1, "design step 5 asked");
    assert_eq!(
        answered(
            &mut h,
            &format!(
                "Why: as asked.\n\n```st\n{latched}```\n\n{}",
                crate::instruct_tests::latches()
            )
        ),
        1,
        "design step 6 asked"
    );
    let mut tries = 0;
    while sim(&mut h).instruct.busy() && tries < 8 {
        tries += 1;
        if asked_last(&mut h).contains("Do not write any code") {
            let _ = answered(
                &mut h,
                "1. lamp_control: give every lighting a full 10 minutes. Requirements 9.\n",
            );
        } else {
            crate::steps_tests::cut_off(sim(&mut h));
            h.wait(0.3);
        }
    }
    assert!(sim(&mut h).instruct.pending.is_some(), "held for Apply");
    h.press("agent deploy");
    h.wait(0.5);
    assert!(sim(&mut h).instruct.pending.is_none(), "applied");
    let head = drawn_in(&h, "agent result");
    assert_head_ended_early(&head, 6, "Build again for the rest.", 0, "design batch applied");
}

// ---- a big ask goes in steps with nothing to pick (Nick, 2026-12-13:
// "Whenever the prompt creates a long enough workflow that it gives the
// option to do it at once or in steps it should always do it in steps
// rather than giving the user an option. Doing it at once doesn't seem to
// be able to pass all of the tests.") ----

/// Nothing on the page offers a way to send a big ask: no big-change
/// notice, no "Split into steps", no "Send in one go".
fn assert_nothing_to_pick(h: &Harness, when: &str) {
    for key in ["agent big ask", "agent split", "agent one go"] {
        assert!(!h.has(key), "{when}: no {key:?}: {}", screen_text(h));
    }
    let page = screen_text(h);
    for words in [
        "Split into steps",
        "Send in one go",
        "This is a big change",
        "faster to get right",
    ] {
        assert!(!page.contains(words), "{when}: no {words:?} on the page: {page}");
    }
}

/// One sentence over 280 characters: big by its length alone.
const LONG_ASK: &str = "Latch the lamp when start is pressed and keep it lit through every scan until stop is pressed or the power is cut, and make sure that a start held down at the moment stop is released does not light the lamp again until start has been let go and pressed once more by the operator at the panel";

/// Four parts of three words or more, on one line: big by its parts.
const PARTS_ASK: &str = "Latch the lamp. Start sets it. Stop resets it. A power cut resets it.";

/// [`page`] with `main.st` padded to `n` lines by comment lines.
fn page_of(n: usize) -> Harness {
    let mut h = page();
    let pad = (LAMP.lines().count()..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "(* line {k} *)");
        out
    });
    let code = LAMP.replace("END_PROGRAM\n", &format!("{pad}END_PROGRAM\n"));
    assert_eq!(code.lines().count(), n);
    {
        let v = sim(&mut h);
        v.proj.files.insert("main.st".into(), code);
        v.proj.save();
        v.proj.open_file("main.st");
    }
    h.wait(0.2);
    h
}

/// Docs/help/agent.md: "A long instruction, one in several parts or one
/// on a long file is planned first ... The first step starts at once."
/// Each kind of big ask, typed into the Describe tab at the right panel's
/// default width and sent once by Send or by Enter: no notice and nothing
/// to pick before or after, one request at once and it is the plan
/// request, the one line says it is working out the steps, nothing more
/// goes with no click, and the plan's step 1 follows by itself. The panel
/// keeps its width throughout.
#[test]
fn a_big_ask_sent_once_by_send_or_enter_is_planned_with_nothing_to_pick() {
    use eframe::egui::{Key, Modifiers};
    for (why, lines, ask) in [
        ("long", 0, LONG_ASK),
        ("in parts", 0, PARTS_ASK),
        ("on a long file", 160, "Rename the lamp to light."),
    ] {
        for by_enter in [false, true] {
            let when = format!("{why}, by {}", if by_enter { "Enter" } else { "Send" });
            let mut h = if lines > 0 { page_of(lines) } else { page() };
            let width = h.rect("right").width();
            let n = requests(&mut h);
            let at = h.rect("agent instruction").center();
            h.click(at);
            h.frame(vec![Event::Text(ask.into())]);
            h.wait(0.2);
            assert_eq!(sim(&mut h).instruct.draft, ask, "{when}: typed");
            assert_eq!(requests(&mut h), n, "{when}: typing sends nothing");
            assert_nothing_to_pick(&h, &format!("{when}, typed"));
            if by_enter {
                h.key(Modifiers::NONE, Key::Enter);
            } else {
                h.press("agent send");
            }
            h.wait(0.3);
            assert_eq!(
                requests(&mut h),
                n + 1,
                "{when}: one request at once: {}",
                screen_text(&h)
            );
            let asked = asked_last(&mut h);
            assert!(
                asked.contains("This instruction is big, so it is planned first"),
                "{when}: the plan request: {asked}"
            );
            assert_eq!(
                sim(&mut h).instruct.run.as_ref().map(|r| r.mode.clone()),
                Some(crate::instruct::Mode::Planning { cut_off: false }),
                "{when}: planning"
            );
            assert_one_line_no_steps(&h, "Working out the steps", &when);
            assert_nothing_to_pick(&h, &format!("{when}, sent"));
            later(&mut h, 2.0);
            assert_eq!(requests(&mut h), n + 1, "{when}: nothing more with no click");
            assert_nothing_to_pick(&h, &format!("{when}, planning"));
            assert_eq!(in_frames(&mut h, &plan(&STEPS)), 1, "{when}: step 1 follows");
            assert_one_line_no_steps(&h, ", step 1 of 3", &when);
            assert_nothing_to_pick(&h, &format!("{when}, step 1"));
            assert!(
                (h.rect("right").width() - width).abs() < 1.0,
                "{when}: the panel keeps its {width} pt width: {}",
                h.rect("right").width()
            );
        }
    }
}

/// A small ask typed and sent goes as typed in one request, no plan, and
/// no notice is drawn.
#[test]
fn a_small_ask_sent_goes_as_one_request_with_nothing_to_pick() {
    let mut h = page();
    let n = requests(&mut h);
    type_and_send(&mut h, "Latch the lamp until stop.");
    h.wait(0.2);
    assert_eq!(requests(&mut h), n + 1, "one request");
    let asked = asked_last(&mut h);
    assert!(!asked.contains("planned first"), "{asked}");
    assert_eq!(
        sim(&mut h).instruct.run.as_ref().map(|r| r.mode.clone()),
        Some(crate::instruct::Mode::Direct)
    );
    assert_nothing_to_pick(&h, "a small ask");
}

/// A big ask typed and sent again, by Send or by Enter, while its plan is
/// being worked out is a note (docs/UI.md "One button"): no request goes,
/// no second plan is asked, nothing is offered to pick, and the plan goes
/// on to step 1 by itself. Sending it again is no way to have it in one go.
#[test]
fn a_big_ask_sent_again_while_the_plan_is_asked_sends_no_request() {
    use eframe::egui::{Key, Modifiers};
    let mut h = page();
    type_and_send(&mut h, PARTS_ASK);
    h.wait(0.2);
    let n = requests(&mut h);
    assert!(sim(&mut h).instruct.busy(), "planning");
    for by_enter in [false, true] {
        let at = h.rect("agent instruction").center();
        h.click(at);
        h.frame(vec![Event::Text(LONG_ASK.into())]);
        h.wait(0.1);
        assert_nothing_to_pick(&h, &format!("by Enter {by_enter}, typed"));
        if by_enter {
            h.key(Modifiers::NONE, Key::Enter);
        } else {
            h.press("agent send");
        }
        h.wait(0.2);
        assert_eq!(requests(&mut h), n, "by Enter {by_enter}: no request");
        assert_eq!(
            sim(&mut h).instruct.run.as_ref().map(|r| r.mode.clone()),
            Some(crate::instruct::Mode::Planning { cut_off: false }),
            "by Enter {by_enter}: the plan goes on"
        );
        assert_nothing_to_pick(&h, &format!("by Enter {by_enter}, sent"));
    }
    assert_eq!(in_frames(&mut h, &plan(&STEPS)), 1, "step 1 follows, once");
    assert_one_line_no_steps(&h, ", step 1 of 3", "step 1 after the notes");
}

/// A big ask over the longest instruction is refused and sends nothing,
/// Send's tooltip saying why; being big gives no way to send it anyway.
#[test]
fn an_over_long_big_ask_is_refused_on_the_page_and_sends_nothing() {
    let mut h = page();
    let n = requests(&mut h);
    let mut ask = PARTS_ASK.repeat(crate::instruct::MAX_INSTRUCTION / PARTS_ASK.len() + 2);
    ask.truncate(crate::instruct::MAX_INSTRUCTION + 1);
    type_and_send(&mut h, &ask);
    h.wait(0.2);
    assert_eq!(requests(&mut h), n, "nothing sent");
    assert!(sim(&mut h).instruct.run.is_none(), "no run");
    assert_nothing_to_pick(&h, "over-long, sent");
    let at = h.rect("agent send").center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.2);
    let page = screen_text(&h);
    assert!(
        page.contains("at most") && page.contains(&crate::instruct::MAX_INSTRUCTION.to_string()),
        "Send's tip says why: {page}"
    );
    assert_eq!(requests(&mut h), n, "still nothing sent");
}
