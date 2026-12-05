//! A change over the cap of one step goes on in steps on the box page
//! too (Nick, 2026-12-02). On a box the Agent works on the box's own copy
//! of the project, so each step is saved to the box before the next is
//! asked. The playground's half is `ui_tests/too_big_steps.rs`.

use super::*;
use crate::instruct_tests::{LAMP, follows};

const INSTRUCTION: &str = "add thirty-one notes before the end";

const STEPS: [&str; 3] = [
    "Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.",
    "Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.",
    "Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.",
];

const NAMES: [&str; 3] = ["note 0 to note 9", "note 10 to note 19", "note 20 to note 30"];

fn plan(steps: &[&str]) -> String {
    steps.iter().enumerate().fold(String::new(), |mut out, (k, s)| {
        let _ = writeln!(out, "{}. {s}", k + 1);
        out
    })
}

/// [`LAMP`] with `n` comment lines before `END_PROGRAM`.
fn noted(n: usize) -> String {
    let notes = (0..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    LAMP.replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"))
}

fn answer(code: &str) -> String {
    format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows())
}

fn has(h: &Harness, key: &str) -> bool {
    h.app.chrome.rect(key).is_some()
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How many messages the page has sent the box's Agent.
fn asked(h: &mut Harness) -> usize {
    h.bv().chat_sent.len()
}

/// The words of the last message the page sent the box's Agent.
fn asked_last(h: &mut Harness) -> String {
    let req = h.bv().chat_sent.last().expect("a message");
    let body: Json = serde_json::from_str(&req.body).expect("a JSON body");
    body["message"].as_str().unwrap_or_default().to_string()
}

/// Every piece of text the last frame drew, squashed.
fn screen_text(h: &Harness) -> String {
    fn walk(s: &egui::Shape, out: &mut String) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => {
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

/// Alice's page with `line` on [`LAMP`], the Describe tab up.
fn box_page(b: &Bench, jar: &Jar) -> Harness {
    let mut h = sheet_page(b, jar, LAMP);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if !has(&h, "agent instruction") {
        h.press("tab claude");
    }
    h
}

/// The box's Agent answers the last message with `text`, the page's
/// calls to the box carried out until it is quiet; how many messages the
/// page sent after it.
fn answered(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>, text: &str) -> usize {
    let n = asked(h);
    box_answer(h, text);
    sent.extend(settle_box(b, jar, h));
    h.wait(0.2);
    sent.extend(settle_box(b, jar, h));
    asked(h) - n
}

fn assert_no_refusal(h: &Harness, when: &str) {
    assert!(
        !has(h, "agent pending refusal"),
        "{when}: no change is held refused: {}",
        screen_text(h)
    );
    assert!(
        !h.drew("Too big for one step") && !h.drew("Ask for part of it") && !h.drew("ask for this part"),
        "{when}: the page does not send the engineer back to ask for a part: {}",
        screen_text(h)
    );
}

fn assert_step_held(h: &Harness, k: usize, n: usize, name: &str) {
    assert!(has(h, "agent pending"), "step {k} is held: {}", screen_text(h));
    assert!(has(h, "agent apply"), "step {k}: Apply is there");
    assert_no_refusal(h, &format!("step {k} held"));
    let step = squash(&text_in(h, "agent pending step"));
    assert!(
        step.starts_with(&format!("Step {k} of {n}")),
        "the panel says which step this is: {step:?}"
    );
    assert!(step.contains(name), "and the step's words: {step:?}");
}

fn assert_next(h: &Harness, coming: &[&str], done: &[&str]) {
    let next = squash(&text_in(h, "agent pending next"));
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

/// The page with [`INSTRUCTION`] sent, answered over the cap, the plan
/// answered with [`STEPS`] and step 1 answered within the cap: held.
fn box_step_one_held(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) {
    h.bv().instruct.draft = INSTRUCTION.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(b, jar, h));
    assert_eq!(asked(h), 1, "Send asked the box's Agent once");
    let more = answered(b, jar, h, sent, &answer(&noted(31)));
    assert_no_refusal(h, "after an answer over the cap");
    assert_eq!(
        more,
        1,
        "an answer over the cap is followed by a request for a plan, with nothing typed: {}",
        screen_text(h)
    );
    assert_eq!(
        on_box(b, "line", "main.st"),
        LAMP,
        "nothing saved while the plan is worked out"
    );
    let more = answered(b, jar, h, sent, &plan(&STEPS));
    assert_eq!(
        more, 1,
        "the plan is followed by a request for step 1, with no click"
    );
    let msg = asked_last(h);
    assert!(
        msg.contains(NAMES[0]),
        "the request is for step 1, in its words: {msg}"
    );
    let more = answered(b, jar, h, sent, &answer(&noted(10)));
    assert_eq!(more, 0, "step 1 within the cap is held: nothing more asked");
}

fn saves(sent: &[PReq]) -> usize {
    sent.iter()
        .filter(|q| q.method == "PUT" && q.url.ends_with("/files/main.st"))
        .count()
}

/// 1, 2, 3, 9 on a box: no refusal, a plan and step 1 asked with nothing
/// typed, step 1 held alone with Apply on, "Step 1 of 3" and the steps to
/// come in the panel, inside its default width; the box keeps its file.
#[test]
fn on_a_box_an_answer_over_the_cap_goes_on_in_steps_and_step_one_is_held() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let (left, right) = (h.rect("left"), h.rect("right"));
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    assert_step_held(&h, 1, 3, NAMES[0]);
    assert_next(&h, &NAMES[1..], &NAMES[..1]);
    assert_eq!(on_box(&b, "line", "main.st"), LAMP, "held, not saved");
    assert_eq!(saves(&sent), 0);
    h.wait(0.3);
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    let edge = 1400.0 - crate::editor::RIGHT_W;
    for key in ["agent pending step", "agent pending next"] {
        let k = h.rect(key);
        assert!(
            k.left() >= edge - 1.0 && k.right() <= 1401.0,
            "{key} {k:?} stays in the panel's {} pt default width",
            crate::editor::RIGHT_W
        );
    }
}

/// 4, 7 on a box: Apply saves the step to the box, and only once it is
/// saved is the next step asked; each step is its own save; after the
/// last nothing is held and nothing is deployed.
#[test]
fn on_a_box_each_step_is_saved_before_the_next_is_asked() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    let files = [noted(10), noted(20), noted(31)];
    for k in 0..3 {
        assert_step_held(&h, k + 1, 3, NAMES[k]);
        let n = asked(&mut h);
        h.press("agent apply");
        // The save is on its way and the box has not answered it yet.
        for _ in 0..10 {
            h.frame(vec![]);
        }
        assert_eq!(
            asked(&mut h),
            n,
            "step {} is not asked before step {} is saved to the box",
            k + 2,
            k + 1
        );
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.2);
        sent.extend(settle_box(&b, &jar, &mut h));
        let file = on_box(&b, "line", "main.st");
        assert!(
            file.contains(&format!("(* note {} *)", files[k].matches("(* note").count() - 1)),
            "step {} saved to the box: {file}",
            k + 1
        );
        assert!(
            !file.contains(&format!("(* note {} *)", files[k].matches("(* note").count())),
            "and no more than step {}: {file}",
            k + 1
        );
        assert_eq!(saves(&sent), k + 1, "each step is its own save");
        if k == 2 {
            assert_eq!(asked(&mut h), n, "nothing asked after the last step");
            break;
        }
        assert_eq!(
            asked(&mut h),
            n + 1,
            "then step {} is asked, nothing typed",
            k + 2
        );
        let msg = asked_last(&mut h);
        assert!(msg.contains(NAMES[k + 1]), "for step {}: {msg}", k + 2);
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&files[k + 1]));
        assert_eq!(more, 0);
    }
    assert!(!has(&h, "agent pending"), "nothing held after the last step");
    assert!(!has(&h, "agent apply"));
    assert!(!has(&h, "agent run steps"), "nothing paused");
    assert_eq!(deploys(&sent), 0, "steps are saved, not deployed");
}

/// The box's Agent ends the turn in flight early (`budget`) halfway
/// through the code: the answer ran out of room. The page's calls to the
/// box carried out; how many messages the page sent after it.
fn box_cut_off(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) -> usize {
    use crate::box_agent::Incoming;
    let n = asked(h);
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
    let body = [
        ev("session", serde_json::json!({"id": "s1"})),
        ev(
            "text",
            serde_json::json!({ "delta": "Why: x.\n\n```st\nPROGRAM lamp\n" }),
        ),
        ev("done", serde_json::json!({"stop": "budget", "why": null})),
    ]
    .concat();
    h.bv().agent.apply(Incoming::Chunk { seq, text: body });
    h.bv().agent.apply(Incoming::End { seq });
    sent.extend(settle_box(b, jar, h));
    h.wait(0.2);
    sent.extend(settle_box(b, jar, h));
    asked(h) - n
}

/// 5 on a box: a step whose checked answer is over the cap and whose split
/// is the one step again was paused, its answer thrown away; it is held
/// whole now (Nick, 2026-12-04): no pause, Apply on, the note under the
/// buttons; Apply saves step 2 to the box and asks for step 3. (The box
/// page does not split a step that runs out of room, so the pause of an
/// unsplittable step cut off has no box half:
/// `ui_tests::too_big_steps::a_step_that_cannot_be_split_pauses_and_try_again_asks_for_it`.)
#[test]
fn on_a_box_a_checked_step_whose_split_is_the_one_step_is_held_whole_not_paused() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(asked_last(&mut h).contains(NAMES[1]), "step 2 asked");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
    assert_no_refusal(&h, "step 2 answered over the cap");
    assert_eq!(more, 1, "a request to split step 2 goes out");
    let more = answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[1..2]));
    assert_eq!(more, 0, "no loop: nothing more asked");
    assert_box_held_whole(&h, 2, 3, NAMES[1]);
    let file = on_box(&b, "line", "main.st");
    assert!(
        file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
        "the box keeps step 1 alone until Apply: {file}"
    );
    assert_eq!(saves(&sent), 1);
    let n = asked(&mut h);
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "step 2 saved whole");
    assert_eq!(saves(&sent), 2);
    assert_eq!(asked(&mut h), n + 1, "then step 3 is asked");
    let msg = asked_last(&mut h);
    assert!(msg.contains(NAMES[2]), "for step 3: {msg}");
}

/// 6 on a box: Discard of a held step drops the plan; the box keeps the
/// saved step; nothing more is asked or saved; the instruction is back in
/// the box.
#[test]
fn on_a_box_discard_of_a_held_step_keeps_the_saved_steps_on_the_box() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
    assert_eq!(more, 0);
    assert_step_held(&h, 2, 3, NAMES[1]);
    let n = asked(&mut h);
    h.press("agent discard");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    let file = on_box(&b, "line", "main.st");
    assert!(
        file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
        "the box keeps step 1, step 2 is dropped: {file}"
    );
    assert_eq!(saves(&sent), 1, "nothing more saved");
    assert!(!has(&h, "agent pending"), "nothing held");
    assert!(!has(&h, "agent run steps"), "no plan left");
    assert_eq!(asked(&mut h), n, "the rest of the plan is not asked for");
    let field = squash(&text_in(&h, "agent instruction"));
    assert!(
        field.contains(INSTRUCTION),
        "the instruction is back in the box: {field:?}"
    );
}

/// What the page says of the last instruction: its outcome line, if any,
/// and everything drawn, in lower case.
fn told(h: &mut Harness) -> String {
    let outcome = h
        .bv()
        .instruct
        .outcome
        .as_ref()
        .map(|o| format!("{o:?}"))
        .unwrap_or_default();
    format!("{outcome} {}", screen_text(h)).to_lowercase()
}

/// Apply pressed on the step held and one frame drawn: the page's save of
/// the step, taken off the wire so the box has not had it yet.
fn apply_and_hold_the_save(h: &mut Harness) -> Vec<PReq> {
    h.press("agent apply");
    h.frame(vec![]);
    let held = std::mem::take(&mut h.bv().psent);
    assert_eq!(
        saves(&held),
        1,
        "Apply sends the step's save: {:?}",
        held.iter()
            .map(|q| format!("{} {}", q.method, q.url))
            .collect::<Vec<_>>()
    );
    held
}

/// The saves taken off the wire reach the box and its answers reach the
/// page.
fn deliver(b: &Bench, jar: &Jar, h: &mut Harness, held: Vec<PReq>) {
    let answers = held
        .into_iter()
        .map(|q| {
            let a = b.send(jar, &q);
            (q.call, a)
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, vec![], answers, now);
}

/// Round 3, 6 (review of PR #717): a step's save the box refuses (a second
/// page saved `main.st` in between: a version conflict) stops the plan.
/// The page says the step was not saved and the plan stopped, and never
/// "once the box answers" (it did answer). Step 2 is not asked.
#[test]
fn on_a_box_a_steps_save_refused_says_not_saved_and_the_plan_stopped() {
    let b = Bench::new();
    let (jar, jb) = (Jar::default(), Jar::default());
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    // A second page saves main.st under the held step.
    let mut c = page(&b, &jb, Some(("alice", ALICE)));
    c.projects.open_project("line");
    settle(&b, &jb, &mut c.projects);
    c.projects.open_file("main.st");
    settle(&b, &jb, &mut c.projects);
    let theirs = format!("(* theirs *)\n{LAMP}");
    c.projects.current_mut().unwrap().text.clone_from(&theirs);
    c.projects.save();
    settle(&b, &jb, &mut c.projects);
    assert_eq!(on_box(&b, "line", "main.st"), theirs, "their save landed");
    let n = asked(&mut h);
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(
        on_box(&b, "line", "main.st"),
        theirs,
        "the step did not overwrite theirs"
    );
    assert_eq!(asked(&mut h), n, "step 2 is not asked after a refused save");
    let said = told(&mut h);
    assert!(
        said.contains("not saved"),
        "the page says the step was not saved: {said}"
    );
    assert!(said.contains("stopped"), "and that the plan stopped: {said}");
    assert!(
        !said.contains("once the box answers"),
        "the box did answer; nothing says to wait for it: {said}"
    );
}

/// Round 3, 6: the project switched while a step's save is on its way.
/// The save lands, the plan ends, and an outcome line says the plan
/// stopped and which steps were applied. Step 2 is never asked.
#[test]
fn on_a_box_a_plan_ended_by_a_project_switch_mid_save_says_it_stopped_and_claims_no_save() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    make(&b, &jar, &mut h.bv().projects, "second", &[("main.st", LAMP)]);
    settle_box(&b, &jar, &mut h);
    open_line(&b, &jar, &mut h);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    let n = asked(&mut h);
    let held = apply_and_hold_the_save(&mut h);
    h.bv().projects.open_project("second");
    sent.extend(settle_box(&b, &jar, &mut h));
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    let file = on_box(&b, "line", "main.st");
    assert!(
        file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
        "step 1's save reached the box: {file}"
    );
    assert_eq!(asked(&mut h), n, "step 2 is never asked");
    let outcome = h
        .bv()
        .instruct
        .outcome
        .as_ref()
        .map(|o| format!("{o:?}").to_lowercase());
    let Some(outcome) = outcome else {
        panic!(
            "an outcome line says the plan stopped; there is none: {}",
            screen_text(&h)
        )
    };
    assert!(
        outcome.contains("stopped") && outcome.contains("step 1"),
        "the outcome says the plan stopped and names step 1: {outcome}"
    );
    // Round 4, 2: the page cannot know whether the box saved the step of
    // a project no longer open, so it claims no save and says where to
    // look before sending the instruction again.
    assert!(
        outcome.contains("no longer open"),
        "the outcome says the project is no longer open: {outcome}"
    );
    assert!(
        outcome.contains("not known") || outcome.contains("not know"),
        "the outcome says it is not known whether the box saved the step: {outcome}"
    );
    assert!(
        outcome.contains("history"),
        "the outcome says to look at History before sending it again: {outcome}"
    );
    for claim in ["updated main.st", "was saved", "saved to the box", "was applied"] {
        assert!(
            !outcome.contains(claim),
            "the outcome does not claim the box saved it ({claim:?}): {outcome}"
        );
    }
}

/// Round 3, 7: a new instruction sent while a held step's save is on its
/// way drops the old plan: once the save lands, the old plan's next step
/// is never asked, and nothing of it is held.
#[test]
fn on_a_box_a_new_instruction_while_a_step_saves_drops_the_old_plan() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    let held = apply_and_hold_the_save(&mut h);
    let n = asked(&mut h);
    h.bv().instruct.draft = "comment it".into();
    assert!(
        has(&h, "agent send"),
        "Send is offered while the step saves: {}",
        screen_text(&h)
    );
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(asked(&mut h), n + 1, "the new instruction is sent");
    assert!(asked_last(&mut h).contains("comment it"));
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    let after: Vec<String> = h.bv().chat_sent[n + 1..]
        .iter()
        .map(|q| {
            let body: Json = serde_json::from_str(&q.body).unwrap_or_default();
            body["message"].as_str().unwrap_or_default().to_string()
        })
        .collect();
    for m in &after {
        assert!(
            !m.contains(NAMES[1]) && !m.contains("Step 2"),
            "the old plan's step 2 is never asked after a new instruction: {m}"
        );
    }
    // The new instruction answered (two notes more than the box holds, a
    // change within the cap): still nothing of the old plan.
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(12)));
    let last = asked_last(&mut h);
    assert!(
        !last.contains(NAMES[1]) && !last.contains("Step 2"),
        "the old plan's step 2 is never asked: {last}"
    );
    assert_eq!(more, 0, "the new instruction's answer asks nothing more: {last}");
    assert!(
        !has(&h, "agent pending step"),
        "nothing of the old plan is held: {}",
        screen_text(&h)
    );
    // Its change held and applied: the old plan does not come back.
    assert!(
        has(&h, "agent apply"),
        "the new change is held: {}",
        screen_text(&h)
    );
    let n = asked(&mut h);
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(
        on_box(&b, "line", "main.st"),
        noted(12),
        "the new change is saved"
    );
    assert_eq!(
        asked(&mut h),
        n,
        "nothing is asked after the new change is applied: {}",
        if asked(&mut h) > n {
            asked_last(&mut h)
        } else {
            String::new()
        }
    );
    assert!(!has(&h, "agent run steps"), "no old plan left to go on with");
}

/// Round 3, 7, the other order: the new instruction is answered while the
/// old step's save is still on its way, and then the save lands. The old
/// plan's next step is never asked, and the new change stays the one held.
#[test]
fn on_a_box_a_new_instruction_answered_before_the_steps_save_lands_drops_the_old_plan() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    let held = apply_and_hold_the_save(&mut h);
    let n = asked(&mut h);
    h.bv().instruct.draft = "comment it".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(asked(&mut h), n + 1, "the new instruction is sent");
    box_answer(&mut h, &answer(&noted(12)));
    h.frame(vec![]);
    h.frame(vec![]);
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    let later: Vec<String> = h.bv().chat_sent[n + 1..]
        .iter()
        .map(|q| {
            let body: Json = serde_json::from_str(&q.body).unwrap_or_default();
            body["message"].as_str().unwrap_or_default().to_string()
        })
        .collect();
    for m in &later {
        assert!(
            !m.contains(NAMES[1]) && !m.contains("Step 2"),
            "the old plan's step 2 is never asked after a new instruction: {m}"
        );
    }
    assert!(
        !has(&h, "agent pending step"),
        "nothing of the old plan is held: {}",
        screen_text(&h)
    );
    let file = on_box(&b, "line", "main.st");
    assert!(
        file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
        "the old step's save landed: {file}"
    );
}

/// Step 2 split in two by the box's Agent: its parts.
const PARTS: [&str; 2] = [
    "Add notes 10 to 14, note 10 to note 14, as comment lines just before the end.",
    "Add notes 15 to 19, note 15 to note 19, as comment lines just before the end.",
];

/// The note a step held whole carries, after its size.
const BIGGER_THAN_USUAL: &str = "(a step is usually at most 8 blocks or 30 lines). It could not be made smaller. Look it over before you apply.";

/// The ink of the size line ("... lines") drawn in `agent pending size`.
fn size_ink(h: &Harness) -> egui::Color32 {
    fn walk(s: &egui::Shape, r: egui::Rect, out: &mut Option<egui::Color32>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            egui::Shape::Text(t)
                if r.contains(t.visual_bounding_rect().center()) && t.galley.text().contains(" line") =>
            {
                let ink = t
                    .galley
                    .job
                    .sections
                    .first()
                    .map_or(t.fallback_color, |s| s.format.color);
                *out = Some(if ink == egui::Color32::PLACEHOLDER {
                    t.fallback_color
                } else {
                    ink
                });
            }
            _ => {}
        }
    }
    let r = h.rect("agent pending size").expand(2.0);
    let mut out = None;
    for c in &h.shapes {
        walk(&c.shape, r, &mut out);
    }
    out.expect("a size line is drawn")
}

/// Amber, the warning ink (as `ui_tests::enter_deploy::is_amber`).
fn is_amber(c: egui::Color32) -> bool {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    r >= 180 && (90..=200).contains(&g) && b < 110 && r - g >= 40
}

/// A step held whole on a box: held like any step (`Step {k} of {n}`),
/// Apply on, not paused, the old pause nowhere; the note under the
/// buttons with the size as the panel shows it; no warning above them
/// (the change names no output); the size line in the warning ink; Apply
/// and Discard in view, inside the panel's default width.
fn assert_box_held_whole(h: &Harness, k: usize, n: usize, name: &str) {
    assert_box_held_whole_because(h, k, n, name, None);
}

/// [`assert_box_held_whole`]; with `failed`, the request to split the step
/// failed (round 5): the note says so with a reason that has `failed` in
/// it, its last period trimmed, and never that it could not be made
/// smaller.
fn assert_box_held_whole_because(h: &Harness, k: usize, n: usize, name: &str, failed: Option<&str>) {
    let page = screen_text(h);
    for old in [
        "could not be split into smaller steps",
        "changes more than one step may",
        "Nothing was changed by this step",
        "is too big for one answer",
    ] {
        assert!(!page.contains(old), "{old:?} is not on the page: {page}");
    }
    assert!(!has(h, "agent run steps"), "not paused: {page}");
    assert_step_held(h, k, n, name);
    assert!(has(h, "agent pending whole"), "the note is there: {page}");
    assert!(
        !has(h, "agent pending warning"),
        "no warning above the buttons: {page}"
    );
    let note = squash(&text_in(h, "agent pending whole"));
    let shown = squash(&text_in(h, "agent pending size"));
    let size = shown.find("31 lines").map(|k| &shown[..k + "31 lines".len()]);
    assert!(size.is_some(), "the size held: {shown:?}");
    let size = size.unwrap_or_default();
    if let Some(failed) = failed {
        let Some(why) = note
            .strip_prefix(&format!(
                "This step is bigger than usual: {size} (a step is usually at most 8 blocks or 30 lines). The request to split it into smaller steps failed: "
            ))
            .and_then(|t| t.strip_suffix(". It is held as it came. Look it over before you apply."))
        else {
            panic!("the note gives the size as the panel shows it ({shown:?}) and says the split failed, and why: {note:?}")
        };
        assert!(
            why.contains(failed),
            "the reason is the failure's own ({failed:?}): {note:?}"
        );
        assert!(
            !why.is_empty() && !why.ends_with('.'),
            "the reason, its last period trimmed: {why:?}"
        );
        assert!(!note.contains("could not be made smaller"), "{note:?}");
    } else {
        assert_eq!(
            note,
            format!("This step is bigger than usual: {size} {BIGGER_THAN_USUAL}"),
            "the note gives the size as the panel shows it ({shown:?})"
        );
    }
    let w = h.rect("agent pending whole");
    for key in ["agent show changes", "agent apply", "agent discard"] {
        if has(h, key) {
            let b = h.rect(key);
            assert!(w.top() >= b.bottom() - 1.0, "the note {w:?} is under {key} {b:?}");
        }
    }
    if has(h, "agent pending next") {
        let b = h.rect("agent pending next");
        assert!(
            w.bottom() <= b.top() + 1.0,
            "the note {w:?} is above the steps to come {b:?}"
        );
    }
    let ink = size_ink(h);
    assert!(is_amber(ink), "the size line is in the warning ink: {ink:?}");
    let area = h.rect("agent answer area");
    let edge = 1400.0 - crate::editor::RIGHT_W;
    for key in ["agent apply", "agent discard", "agent pending whole"] {
        let r = h.rect(key);
        assert!(
            r.left() >= edge - 1.0 && r.right() <= 1401.0,
            "{key} {r:?} stays in the panel's default width"
        );
    }
    for key in ["agent apply", "agent discard"] {
        let r = h.rect(key);
        assert!(
            area.contains_rect(r),
            "{key} {r:?} is in view in the answer area {area:?}"
        );
    }
}

/// Step 1 held and applied on a box; step 2 asked.
fn box_step_two_asked(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) {
    box_step_one_held(b, jar, h, sent);
    h.press("agent apply");
    sent.extend(settle_box(b, jar, h));
    h.wait(0.2);
    sent.extend(settle_box(b, jar, h));
    assert!(asked_last(h).contains(NAMES[1]), "step 2 asked");
}

/// Nick's case on a box (2026-12-04): step 2's checked answer over the cap,
/// split once, and its first part over the cap again is held whole like
/// any step, Apply on, with the note under the buttons; the old pause
/// never shows. Apply saves it to the box, and only then is the next step
/// asked. Discard of it keeps step 1 on the box and asks nothing.
#[test]
fn on_a_box_a_checked_step_over_the_cap_that_cannot_be_made_smaller_is_held_and_applies() {
    for discard in [false, true] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let (left, right) = (h.rect("left"), h.rect("right"));
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
        assert_no_refusal(&h, "step 2 answered over the cap");
        assert_eq!(more, 1, "step 2 over the cap is asked for as smaller steps first");
        let more = answered(&b, &jar, &mut h, &mut sent, &plan(&PARTS));
        assert_eq!(more, 1, "the split's first part is asked at once");
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
        assert_eq!(more, 0, "not split a second time: {}", screen_text(&h));
        assert_box_held_whole(&h, 2, 4, "note 10 to note 14");
        let (l, r) = (
            h.rect("left").right() - left.right(),
            right.left() - h.rect("right").left(),
        );
        assert!(
            l.abs() <= 8.0 && r.abs() <= 8.0,
            "the panels kept their width: left grew {l}, right grew {r}"
        );
        let file = on_box(&b, "line", "main.st");
        assert!(
            file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
            "held, not saved: {file}"
        );
        assert_eq!(saves(&sent), 1);
        let n = asked(&mut h);
        if discard {
            h.press("agent discard");
            sent.extend(settle_box(&b, &jar, &mut h));
            h.wait(0.5);
            sent.extend(settle_box(&b, &jar, &mut h));
            let file = on_box(&b, "line", "main.st");
            assert!(
                file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
                "the box keeps step 1, the step held whole is dropped: {file}"
            );
            assert_eq!(saves(&sent), 1, "nothing more saved");
            assert!(!has(&h, "agent pending"), "nothing held");
            assert!(!has(&h, "agent run steps"), "no plan left");
            assert_eq!(asked(&mut h), n, "the rest of the plan is not asked for");
            continue;
        }
        h.press("agent apply");
        for _ in 0..10 {
            h.frame(vec![]);
        }
        assert_eq!(asked(&mut h), n, "the next step waits for the save");
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.2);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(41),
            "the step held whole is saved"
        );
        assert_eq!(saves(&sent), 2, "as its own save");
        assert_eq!(asked(&mut h), n + 1, "then the next step is asked, nothing typed");
        let msg = asked_last(&mut h);
        assert!(
            msg.contains("note 15 to note 19"),
            "for the split's second part: {msg}"
        );
        assert_eq!(deploys(&sent), 0, "saved, not deployed");
    }
}

/// Round 6: why a split that ran out of room failed, in the page's words on
/// both pages; never the raw stop code (reviewer, round 3: a plant engineer
/// reads this note).
const RAN_OUT: &str = "the answer ran out of room before it was finished";

/// The note of the step held whole names no raw stop code.
fn assert_no_stop_code(h: &Harness) {
    let note = squash(&text_in(h, "agent pending whole"));
    for code in ["budget", "max_tokens"] {
        assert!(!note.contains(code), "no {code:?} in the note: {note:?}");
    }
}

/// On a box, a step's checked answer over the cap is kept while the step
/// is asked for as smaller steps; when that request runs out of room (the
/// box ends the turn on its budget), the kept answer is held whole: no
/// pause and nothing thrown away, Apply on, and Apply saves it and asks
/// for step 3.
#[test]
fn on_a_box_a_checked_step_whose_split_request_runs_out_of_room_is_held_whole() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
    assert_eq!(more, 1, "a request to split step 2 goes out");
    let more = box_cut_off(&b, &jar, &mut h, &mut sent);
    assert_eq!(more, 0, "nothing more asked: {}", screen_text(&h));
    assert_box_held_whole_because(&h, 2, 3, NAMES[1], Some(RAN_OUT));
    assert_no_stop_code(&h);
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "saved");
    assert!(asked_last(&mut h).contains(NAMES[2]), "step 3 asked");
}

/// The box's Agent ends the turn in flight `how`: `"failed"` (the request
/// broke, its reason ending in a period), `"status"` (the box answered 500)
/// or `"max_tokens"` (the answer was cut off at the model's limit). The
/// page's calls to the box carried out; how many messages the page sent
/// after it.
fn box_split_ends(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>, how: &str) -> usize {
    use crate::box_agent::Incoming;
    let n = asked(h);
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
    match how {
        "failed" => h.bv().agent.apply(Incoming::Failed {
            seq,
            why: "connection reset by peer.".into(),
        }),
        "status" => h.bv().agent.apply(Incoming::Status {
            seq,
            status: 500,
            body: r#"{"type":"error","error":{"type":"relay_error","message":"x","retryable":true}}"#.into(),
        }),
        "max_tokens" => {
            let body = [
                ev("session", serde_json::json!({"id": "s1"})),
                ev("text", serde_json::json!({ "delta": "1. Add note 10 to no" })),
                ev("done", serde_json::json!({"stop": "max_tokens", "why": null})),
            ]
            .concat();
            h.bv().agent.apply(Incoming::Chunk { seq, text: body });
            h.bv().agent.apply(Incoming::End { seq });
        }
        _ => unreachable!("{how}"),
    }
    sent.extend(settle_box(b, jar, h));
    h.wait(0.2);
    sent.extend(settle_box(b, jar, h));
    asked(h) - n
}

/// On a box, the request to split a step whose checked answer is over the
/// cap fails outright, is refused by the box, or is cut off at the model's
/// limit (coordinator's decision, 2026-12-04: any ending but `end_turn`
/// counts): the kept answer is held whole, nothing more asked, the box
/// keeps step 1 alone, and Apply saves it and asks for step 3.
#[test]
fn on_a_box_a_checked_step_whose_split_request_fails_is_held_whole() {
    for how in ["failed", "status", "max_tokens"] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
        assert_eq!(more, 1, "{how}: a request to split step 2 goes out");
        let more = box_split_ends(&b, &jar, &mut h, &mut sent, how);
        assert_eq!(more, 0, "{how}: nothing more asked: {}", screen_text(&h));
        let page = screen_text(&h);
        assert!(
            !page.contains("was not done and changed nothing"),
            "{how}: the plan did not stop: {page}"
        );
        let reason = match how {
            "failed" => "connection reset by peer",
            "status" => "500",
            _ => RAN_OUT,
        };
        assert_box_held_whole_because(&h, 2, 3, NAMES[1], Some(reason));
        if how == "max_tokens" {
            assert_no_stop_code(&h);
        }
        let file = on_box(&b, "line", "main.st");
        assert!(
            file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
            "{how}: held, not saved: {file}"
        );
        assert_eq!(saves(&sent), 1, "{how}");
        h.press("agent apply");
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.2);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(on_box(&b, "line", "main.st"), noted(41), "{how}: saved whole");
        assert_eq!(saves(&sent), 2, "{how}: as its own save");
        let msg = asked_last(&mut h);
        assert!(msg.contains(NAMES[2]), "{how}: step 3 asked: {msg}");
        assert_eq!(deploys(&sent), 0, "{how}: saved, not deployed");
    }
}

/// On a box, the engineer presses Stop while a step's checked answer over
/// the cap is being asked for as smaller steps: the plan stops as it does
/// today, nothing is held (no Apply, no note), the box keeps step 1 alone,
/// the page says step 2 was not done and changed nothing, and the box's
/// answer to the split arriving after the Stop asks nothing and holds
/// nothing.
#[test]
fn on_a_box_stop_during_the_split_holds_nothing() {
    use crate::box_agent::Incoming;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
    assert_eq!(more, 1, "a request to split step 2 goes out");
    let n = asked(&mut h);
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    assert!(has(&h, "agent stop"), "Stop is offered while the split is asked");
    h.press("agent stop");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    let check = |h: &mut Harness, sent: &[PReq], when: &str| {
        let page = screen_text(h);
        for key in [
            "agent pending",
            "agent pending whole",
            "agent apply",
            "agent run steps",
        ] {
            assert!(!has(h, key), "{when}: {key} is not there: {page}");
        }
        assert!(
            !page.contains("This step is bigger than usual"),
            "{when}: no note of a step held whole: {page}"
        );
        assert!(
            page.contains("Step 1 of 3 applied")
                && page.contains("step 2 was not done and changed nothing")
                && page.contains("stopped"),
            "{when}: the page says the plan stopped at step 2 with nothing changed: {page}"
        );
        let file = on_box(&b, "line", "main.st");
        assert!(
            file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
            "{when}: the box keeps step 1 alone: {file}"
        );
        assert_eq!(saves(sent), 1, "{when}: nothing more saved");
        assert_eq!(deploys(sent), 0, "{when}: nothing deployed");
        assert_eq!(asked(h), n, "{when}: nothing more asked");
    };
    check(&mut h, &sent, "after Stop");
    // The box's answer to the split lands after the Stop.
    let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
    let late = [
        ev("session", serde_json::json!({"id": "s1"})),
        ev("text", serde_json::json!({ "delta": plan(&PARTS) })),
        ev("done", serde_json::json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    h.bv().agent.apply(Incoming::Chunk { seq, text: late });
    h.bv().agent.apply(Incoming::End { seq });
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    check(&mut h, &sent, "after a late answer");
}

/// Round 4: on a box, a request to split that cannot be sent at all holds
/// the kept answer whole. Step 2's answer over the cap arrives with the
/// box's `status` event saying it has no relay any more, so the page
/// cannot send the split: nothing more asked, the plan does not stop, the
/// step is held whole with step 1 alone on the box, and once the box has
/// its relay again Apply saves it and asks for step 3.
#[test]
fn on_a_box_a_checked_step_whose_split_cannot_be_sent_is_held_whole() {
    use crate::box_agent::{Incoming, Status};
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let n = asked(&mut h);
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
    let body = [
        ev("session", serde_json::json!({"id": "s1"})),
        ev("text", serde_json::json!({ "delta": answer(&noted(41)) })),
        ev(
            "status",
            serde_json::json!({"state": "unconfigured", "message": "no relay on this box"}),
        ),
        ev("done", serde_json::json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    h.bv().agent.apply(Incoming::Chunk { seq, text: body });
    h.bv().agent.apply(Incoming::End { seq });
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(
        h.bv().agent.refusal("split it").is_some(),
        "the box has no relay now: the split cannot be sent"
    );
    let page = screen_text(&h);
    assert_eq!(asked(&mut h), n, "nothing could be asked: {page}");
    assert!(
        !page.contains("was not done and changed nothing"),
        "the plan did not stop: {page}"
    );
    assert_box_held_whole_because(&h, 2, 3, NAMES[1], Some("no relay on this box"));
    let file = on_box(&b, "line", "main.st");
    assert!(
        file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
        "held, not saved: {file}"
    );
    assert_eq!(saves(&sent), 1);
    h.bv().agent.status = Status::Online;
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "saved whole");
    assert_eq!(saves(&sent), 2, "as its own save");
    assert_eq!(asked(&mut h), n + 1, "then step 3 is asked");
    let msg = asked_last(&mut h);
    assert!(msg.contains(NAMES[2]), "for step 3: {msg}");
}

/// The size line's tip on a box, in lower case, with the pointer resting
/// on it.
fn box_size_tip(h: &mut Harness) -> String {
    fn lines(h: &Harness) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::Text(t) => out.push(squash(t.galley.text()).to_lowercase()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for c in &h.shapes {
            walk(&c.shape, &mut out);
        }
        out
    }
    h.frame(vec![egui::Event::PointerMoved(egui::pos2(2.0, 2.0))]);
    h.wait(0.3);
    let before = lines(h);
    let at = h.rect("agent pending size").center();
    h.frame(vec![egui::Event::PointerMoved(at)]);
    h.wait(1.5);
    let new: Vec<String> = lines(h)
        .into_iter()
        .filter(|l| !l.trim().is_empty() && !before.contains(l))
        .collect();
    // The bench is not served while the pointer rests, so the page's
    // connection banner may come up beside the tip: read the tip alone.
    new.iter()
        .find(|l| l.starts_with("how much it changes"))
        .cloned()
        .unwrap_or_else(|| new.join(" | "))
}

/// Round 4 on a box: the size line's tip on a step held whole reads "How
/// much it changes. A step is usually at most 8 blocks or 30 lines. This
/// one could not be made smaller."; round 5: held because its split ran
/// out of room, it leaves the last sentence out. An ordinary step's is as
/// it was.
#[test]
fn on_a_box_the_size_tip_of_a_step_held_whole_says_it_could_not_be_made_smaller() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_held(&b, &jar, &mut h, &mut sent);
    assert_eq!(
        box_size_tip(&mut h),
        "how much it changes. one step is at most 8 blocks or 30 lines.",
        "an ordinary step"
    );
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41))), 1);
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[1..2])), 0);
    assert!(has(&h, "agent pending whole"), "{}", screen_text(&h));
    assert_eq!(
        box_size_tip(&mut h),
        "how much it changes. a step is usually at most 8 blocks or 30 lines. this one could not be made smaller.",
        "a step held whole, its split the one step"
    );
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41))), 1);
    assert_eq!(box_cut_off(&b, &jar, &mut h, &mut sent), 0);
    assert!(has(&h, "agent pending whole"), "{}", screen_text(&h));
    assert_eq!(
        box_size_tip(&mut h),
        "how much it changes. a step is usually at most 8 blocks or 30 lines.",
        "a step held whole after its split ran out of room"
    );
}

/// Round 5 on a box: the reason a step's split failed belongs to that step.
/// Step 2's split runs out of room and step 2 is held with the reason;
/// after Apply, step 3's checked answer is over the cap and its split comes
/// back as the one step: step 3 is held whole as one that could not be
/// made smaller, with no word of step 2's failure.
#[test]
fn on_a_box_a_reason_from_one_steps_failed_split_never_shows_on_a_later_step_held_whole() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41))), 1);
    assert_eq!(box_cut_off(&b, &jar, &mut h, &mut sent), 0);
    assert_box_held_whole_because(&h, 2, 3, NAMES[1], Some(RAN_OUT));
    h.press("agent apply");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "step 2 saved");
    assert!(asked_last(&mut h).contains(NAMES[2]), "step 3 asked");
    // 34 lines more than step 2: over the cap.
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(75)));
    assert_eq!(more, 1, "step 3 over the cap is asked for as smaller steps");
    let more = answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[2..3]));
    assert_eq!(more, 0, "its split is the one step: held whole");
    let note = squash(&text_in(&h, "agent pending whole"));
    for stale in ["budget", "failed", "ran out of room", "held as it came"] {
        assert!(
            !note.contains(stale),
            "step 2's failure {stale:?} is not in step 3's note: {note:?}"
        );
    }
    let shown = squash(&text_in(&h, "agent pending size"));
    assert!(shown.contains("34 lines"), "{shown:?}");
    assert!(
        note.ends_with("It could not be made smaller. Look it over before you apply."),
        "step 3 is one that could not be made smaller: {note:?}"
    );
    assert_eq!(
        box_size_tip(&mut h),
        "how much it changes. a step is usually at most 8 blocks or 30 lines. this one could not be made smaller.",
        "and its tip says so"
    );
}

/// Round 6 on a box: a split turn that ends on a stop other than
/// `end_turn`, `budget` or `max_tokens` holds the step whole with "the
/// answer stopped (<stop>)", unless the box gave a `why` with it, which
/// is the reason then.
#[test]
fn on_a_box_a_split_that_stops_any_other_way_gives_the_stop_or_the_boxs_why() {
    use crate::box_agent::Incoming;
    for (why, reason) in [
        (None, "the answer stopped (refusal)"),
        (
            Some("the model would not write this change"),
            "the model would not write this change",
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41))), 1);
        let n = asked(&mut h);
        let seq = h.bv().chat_sent.last().expect("a message").seq;
        let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
        let body = [
            ev("session", serde_json::json!({"id": "s1"})),
            ev("done", serde_json::json!({"stop": "refusal", "why": why})),
        ]
        .concat();
        h.bv().agent.apply(Incoming::Chunk { seq, text: body });
        h.bv().agent.apply(Incoming::End { seq });
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.2);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(
            asked(&mut h),
            n,
            "{reason}: nothing more asked: {}",
            screen_text(&h)
        );
        assert_box_held_whole_because(&h, 2, 3, NAMES[1], Some(reason));
        if why.is_some() {
            let note = squash(&text_in(&h, "agent pending whole"));
            assert!(
                !note.contains("(refusal)"),
                "the box's why wins over the stop: {note:?}"
            );
        }
        assert_eq!(saves(&sent), 1, "{reason}: held, not saved");
    }
}
