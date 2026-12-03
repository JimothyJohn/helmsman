//! A change over the cap of one step goes on in steps (Nick, 2026-12-02:
//! "the user needs to be able to advance rather than redo the entire
//! prompt ... just start a part of it and make it obvious what's coming
//! next"). An answer bigger than one step (8 blocks or 30 lines) is never
//! held refused: the page asks for a plan and then for step 1 by itself,
//! holds that step with Apply on, says which step it is and lists the ones
//! to come. Apply writes the step and asks for the next; Discard drops the
//! rest of the plan. Driven through the playground page as a person meets
//! it, the Agent's answers scripted. The box page's half is
//! `box_projects_tests/too_big_steps_tests.rs`.

use std::fmt::Write as _;

use eframe::egui::Event;

use super::{App, Harness};
use crate::instruct_tests::{FOLLOWS, LAMP, follows, reply};
use crate::playground_view::PlaygroundView;

/// What the engineer types: one instruction whose answer is 31 lines.
const INSTRUCTION: &str = "add thirty-one notes before the end";

/// The plan the Agent answers with: three steps, each within the cap.
const STEPS: [&str; 3] = [
    "Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.",
    "Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.",
    "Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.",
];

/// The words that name each step of [`STEPS`] wherever it is said.
const NAMES: [&str; 3] = ["note 0 to note 9", "note 10 to note 19", "note 20 to note 30"];

/// The plan as the Agent writes it: numbered lines, no code.
fn plan(steps: &[&str]) -> String {
    steps.iter().enumerate().fold(String::new(), |mut out, (k, s)| {
        let _ = writeln!(out, "{}. {s}", k + 1);
        out
    })
}

/// [`LAMP`] with `n` comment lines (`(* note 0 *)` ...) before
/// `END_PROGRAM`: 0 blocks and `n` lines changed against [`LAMP`].
fn noted(n: usize) -> String {
    let notes = (0..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    LAMP.replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"))
}

/// An answer: a reason, the whole file `code`, and a scenario that holds.
fn answer(code: &str) -> String {
    format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows())
}

/// The page on project `mine` (`main.st` is [`LAMP`], its requirement
/// test beside it), the Describe tab up in the right panel.
fn page() -> Harness {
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

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

fn main_st(h: &Harness) -> String {
    h.app.sim.as_ref().unwrap().proj.files["main.st"].clone()
}

/// How many requests the page has sent the Agent.
fn requests(h: &mut Harness) -> usize {
    sim(h).link.sent.len()
}

/// How many versions the project's History holds.
fn versions(h: &mut Harness) -> usize {
    sim(h).proj.revisions().len()
}

/// What a request body asks in its messages: every string in them.
fn said(body: &str) -> String {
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
fn asked_last(h: &mut Harness) -> String {
    let (_, req) = sim(h).link.sent.last().cloned().expect("a request");
    said(&req.body)
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text the last frame drew inside the control `key`, white space
/// squashed to single spaces.
fn text_of(h: &Harness, key: &str) -> String {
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
fn screen_text(h: &Harness) -> String {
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
fn type_and_send(h: &mut Harness, instruction: &str) {
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![Event::Text(instruction.into())]);
    h.press("agent send");
    h.frame(vec![]);
}

/// The Agent answers the request in flight with `text`; frames until the
/// page has taken it in. How many requests the page sent after it.
fn answered(h: &mut Harness, text: &str) -> usize {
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
fn to_step_one_asked(h: &mut Harness, steps: &[&str]) {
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

/// [`to_step_one_asked`] with [`STEPS`], and step 1 answered within the
/// cap: held.
fn step_one_held(h: &mut Harness) {
    to_step_one_asked(h, &STEPS);
    let more = answered(h, &answer(&noted(10)));
    assert_eq!(
        more, 0,
        "a step within the cap that passes is held: nothing more asked"
    );
}

/// The step held says `Step {k} of {n}` and names `name`.
fn assert_step_held(h: &Harness, k: usize, n: usize, name: &str) {
    assert!(h.has("agent pending"), "step {k} is held: {}", screen_text(h));
    assert!(h.has("agent apply"), "step {k}: Apply is there");
    assert_no_refusal(h, &format!("step {k} held"));
    let step = text_of(h, "agent pending step");
    assert!(
        step.starts_with(&format!("Step {k} of {n}")),
        "the panel says which step this is: {step:?}"
    );
    assert!(step.contains(name), "and the step's words: {step:?}");
}

/// The steps still to come are listed in order, and none other.
fn assert_next(h: &Harness, coming: &[&str], done: &[&str]) {
    if coming.is_empty() {
        let next = if h.has("agent pending next") {
            text_of(h, "agent pending next")
        } else {
            String::new()
        };
        for d in done {
            assert!(!next.contains(d), "nothing to come after the last step: {next:?}");
        }
        return;
    }
    let next = text_of(h, "agent pending next");
    let mut at = 0;
    for c in coming {
        let Some(k) = next[at..].find(c) else {
            panic!("the steps to come list {c:?}, in order: {next:?}")
        };
        at += k + c.len();
    }
    for d in done {
        assert!(!next.contains(d), "{d:?} is not still to come: {next:?}");
    }
}

/// 1, 2, 3: an answer over the cap is not held refused and nobody is
/// told to ask for part of it. The page asks for a plan with nothing
/// typed, then for step 1, and holds step 1 alone with Apply on. The
/// panel says "Step 1 of 3" with its words and lists steps 2 and 3.
#[test]
fn an_answer_over_the_cap_goes_on_in_steps_and_holds_step_one_with_apply_on() {
    let mut h = page();
    let before = versions(&mut h);
    step_one_held(&mut h);
    assert_step_held(&h, 1, 3, NAMES[0]);
    assert_next(&h, &NAMES[1..], &NAMES[..1]);
    let size = text_of(&h, "agent pending size");
    assert!(
        size.contains("10 lines"),
        "the change held is step 1 alone, 10 lines: {size:?}"
    );
    assert_eq!(main_st(&h), LAMP, "held, not written");
    assert_eq!(versions(&mut h), before, "no version until Apply");
}

/// 4: Apply writes the step held, one version, and asks for the next with
/// nothing typed; its answer is held in turn. After the last step nothing
/// is held, nothing more is asked, and the page reads as applied. Each
/// step is its own version in History.
#[test]
fn apply_writes_the_step_and_asks_for_the_next_until_the_plan_is_done() {
    let mut h = page();
    let before = versions(&mut h);
    step_one_held(&mut h);
    let files = [noted(10), noted(20), noted(31)];
    for k in 0..3 {
        assert_step_held(&h, k + 1, 3, NAMES[k]);
        assert_next(&h, &NAMES[k + 1..], &NAMES[..=k]);
        let n = requests(&mut h);
        h.press("agent apply");
        h.wait(0.3);
        assert_eq!(main_st(&h), files[k], "Apply wrote step {}", k + 1);
        assert_eq!(
            versions(&mut h),
            before + k + 1,
            "step {} is its own version",
            k + 1
        );
        if k == 2 {
            assert_eq!(requests(&mut h), n, "nothing asked after the last step");
            break;
        }
        assert_eq!(
            requests(&mut h),
            n + 1,
            "Apply on step {} asks for step {} with nothing typed",
            k + 1,
            k + 2
        );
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
        let more = answered(&mut h, &answer(&files[k + 1]));
        assert_eq!(more, 0, "step {} within the cap is held", k + 2);
    }
    h.wait(0.3);
    assert!(!h.has("agent pending"), "nothing held after the last step");
    assert!(!h.has("agent apply"), "no Apply left");
    assert!(!h.has("agent run steps"), "nothing paused");
    assert!(h.has("agent result"), "the outcome is on the page");
    let result = text_of(&h, "agent result");
    assert!(
        !result.contains("Not changed") && !result.contains("Too big"),
        "the outcome reads as applied: {result:?}"
    );
}

/// 5: a step whose own answer is over the cap is split by a further
/// request, with no refusal; the plan carries on with the first part held.
#[test]
fn a_step_over_the_cap_is_split_and_its_first_part_is_held() {
    let mut h = page();
    to_step_one_asked(&mut h, &STEPS);
    let more = answered(&mut h, &answer(&noted(31)));
    assert_no_refusal(&h, "step 1 answered over the cap");
    assert!(!h.has("agent apply"), "nothing over the cap is held to apply");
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
    assert_eq!(more, 0);
    assert_step_held(&h, 1, 4, "note 0 to note 4");
    assert_next(
        &h,
        &["note 5 to note 9", NAMES[1], NAMES[2]],
        &["note 0 to note 4"],
    );
    h.press("agent apply");
    h.wait(0.3);
    assert_eq!(main_st(&h), noted(5));
    assert!(
        asked_last(&mut h).contains("note 5 to note 9"),
        "then the second part"
    );
}

/// 5: a step that cannot be split (its split is one step) pauses the plan:
/// the page says the step was not done and nothing was changed by it,
/// keeps what earlier steps wrote, and "Try this step again" asks for it
/// once more.
#[test]
fn a_step_that_cannot_be_split_pauses_and_try_again_asks_for_it() {
    let mut h = page();
    step_one_held(&mut h);
    h.press("agent apply");
    h.wait(0.3);
    assert_eq!(main_st(&h), noted(10), "step 1 applied");
    let after_one = versions(&mut h);
    // Step 2 answered with 31 lines more: over the cap.
    let more = answered(&mut h, &answer(&noted(41)));
    assert_no_refusal(&h, "step 2 answered over the cap");
    assert_eq!(more, 1, "a request to split step 2 goes out");
    // The split is the one step again: it cannot be split.
    let more = answered(&mut h, &plan(&STEPS[1..2]));
    assert_eq!(more, 0, "no loop: the plan pauses");
    assert_no_refusal(&h, "paused");
    assert!(!h.has("agent apply"), "nothing held to apply");
    assert!(
        h.has("agent run steps"),
        "Try this step again: {}",
        screen_text(&h)
    );
    let page = screen_text(&h);
    let low = page.to_lowercase();
    assert!(
        low.contains("step 2"),
        "the pause names the step not done: {page}"
    );
    assert!(
        low.contains("nothing") || low.contains("not changed") || low.contains("unchanged"),
        "and says nothing was changed by it: {page}"
    );
    assert_eq!(main_st(&h), noted(10), "step 1 stays written");
    assert_eq!(versions(&mut h), after_one, "no version for the step not done");
    let n = requests(&mut h);
    h.press("agent run steps");
    h.wait(0.3);
    assert_eq!(requests(&mut h), n + 1, "Try this step again asks again");
    let asked = asked_last(&mut h);
    assert!(asked.contains(NAMES[1]), "for step 2: {asked}");
    let more = answered(&mut h, &answer(&noted(20)));
    assert_eq!(more, 0);
    assert_step_held(&h, 2, 3, NAMES[1]);
}

/// 6: Discard of a held step drops it and the rest of the plan; the file
/// keeps the steps applied; nothing more is asked; the instruction goes
/// back in the box.
#[test]
fn discard_of_a_held_step_drops_the_plan_and_keeps_the_steps_applied() {
    let mut h = page();
    step_one_held(&mut h);
    h.press("agent apply");
    h.wait(0.3);
    let more = answered(&mut h, &answer(&noted(20)));
    assert_eq!(more, 0);
    assert_step_held(&h, 2, 3, NAMES[1]);
    let n = requests(&mut h);
    let after_one = versions(&mut h);
    h.press("agent discard");
    h.wait(0.5);
    assert_eq!(main_st(&h), noted(10), "step 1 stays written, step 2 is dropped");
    assert_eq!(versions(&mut h), after_one);
    assert!(!h.has("agent pending"), "nothing held");
    assert!(!h.has("agent run steps"), "no plan left to go on with");
    assert_eq!(requests(&mut h), n, "the rest of the plan is not asked for");
    let field = text_of(&h, "agent instruction");
    assert!(
        field.contains(INSTRUCTION),
        "the instruction is back in the box: {field:?}"
    );
}

/// 9: the step and the steps to come are laid out inside the right panel
/// at its default width, and neither panel grows.
#[test]
fn the_step_and_whats_next_stay_inside_the_panels_default_width() {
    let mut h = page();
    let (left, right) = (h.rect("left"), h.rect("right"));
    step_one_held(&mut h);
    h.wait(0.3);
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    let edge = h.size.x - crate::editor::RIGHT_W;
    for key in ["agent pending step", "agent pending next", "agent apply"] {
        let k = h.rect(key);
        assert!(
            k.left() >= edge - 1.0 && k.right() <= h.size.x + 1.0,
            "{key} {k:?} stays in the panel's {} pt default width",
            crate::editor::RIGHT_W
        );
    }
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
fn screen_lines(h: &Harness) -> Vec<String> {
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
fn tip_of(h: &mut Harness, key: &str) -> String {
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

/// Round 3, 4: on a plan paused at a step that cannot be split, the pause
/// and the Stop tip say the same thing (docs/help/agent.md: "Try this step
/// again, or Stop to keep what is applied so far"): Stop keeps the steps
/// already applied and drops the rest.
#[test]
fn a_paused_plans_text_and_its_stop_tip_agree_stop_keeps_the_applied_steps() {
    let mut h = page();
    step_one_held(&mut h);
    h.press("agent apply");
    h.wait(0.3);
    assert_eq!(
        answered(&mut h, &answer(&noted(41))),
        1,
        "step 2 over the cap is split"
    );
    assert_eq!(
        answered(&mut h, &plan(&STEPS[1..2])),
        0,
        "its split is one step: paused"
    );
    assert!(h.has("agent run steps"), "paused: {}", screen_text(&h));
    assert!(
        h.has("agent stop"),
        "a paused plan offers Stop: {}",
        screen_text(&h)
    );
    let page = screen_text(&h).to_lowercase();
    assert!(
        page.contains("keep") && page.contains("applied"),
        "the pause says Stop keeps the steps applied: {page}"
    );
    let tip = tip_of(&mut h, "agent stop");
    assert!(
        tip.contains("keep") && tip.contains("applied"),
        "the Stop tip says it keeps the steps applied, as the pause does: {tip:?}"
    );
    assert!(
        tip.contains("rest")
            || tip.contains("drop")
            || tip.contains("the steps after")
            || tip.contains("not done"),
        "and that it drops the rest: {tip:?}"
    );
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
    assert!(
        h.has("agent plan steps"),
        "the plan is listed: {}",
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

/// Round 4, 1: a new project is built on a copy and written once, so when
/// a step of its plan runs out of room and the plan pauses, nothing has
/// been applied to a file. The pause promises no steps "already applied";
/// it agrees with the Stop and "Try this step again" tooltips, which say
/// Stop drops the plan and leaves the file as it is; and the file is
/// unchanged.
#[test]
fn a_new_projects_paused_plan_promises_no_steps_already_applied() {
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
    // Step 1 runs out of room; a split that comes back as the one step
    // again cannot be split, and the plan pauses.
    for _ in 0..3 {
        if h.has("agent run steps") {
            break;
        }
        let n = requests(&mut h);
        cut_off(sim(&mut h));
        h.wait(0.3);
        if requests(&mut h) > n && !h.has("agent run steps") {
            let more = answered(&mut h, &plan(&["add the horn output"]));
            assert!(more <= 1, "no loop while splitting: {more} requests");
        }
    }
    assert!(
        h.has("agent run steps"),
        "the plan pauses with Try this step again: {}",
        screen_text(&h)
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
            "a new project is written once; the pause does not say {promise:?}: {page}"
        );
    }
    let stop = tip_of(&mut h, "agent stop");
    let again = tip_of(&mut h, "agent run steps");
    for (what, tip) in [("Stop", &stop), ("Try this step again", &again)] {
        assert!(
            !tip.contains("already applied") && !tip.contains("keeps the steps"),
            "the {what} tip promises no applied steps either: {tip:?}"
        );
    }
    assert!(
        stop.contains("as it is") || stop.contains("unchanged") || stop.contains("nothing"),
        "the Stop tip says the file is left as it is: {stop:?}"
    );
    assert!(sim(&mut h).proj.files == before, "nothing written to a file");
    assert_eq!(versions(&mut h), revs, "no version in History");
}
