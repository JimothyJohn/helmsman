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

/// 5 on a box: a step whose split is the one step again pauses the plan
/// with words that say it was not done and nothing changed by it; the box
/// keeps step 1; "Try this step again" asks for step 2 once more.
#[test]
fn on_a_box_a_step_that_cannot_be_split_pauses_and_try_this_step_again_asks_again() {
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
    assert_eq!(more, 0, "no loop: the plan pauses");
    assert_no_refusal(&h, "paused");
    assert!(!has(&h, "agent apply"), "nothing held to apply");
    assert!(
        has(&h, "agent run steps"),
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
    let file = on_box(&b, "line", "main.st");
    assert!(
        file.contains("(* note 9 *)") && !file.contains("(* note 10 *)"),
        "the box keeps step 1 alone: {file}"
    );
    assert_eq!(saves(&sent), 1);
    let n = asked(&mut h);
    h.press("agent run steps");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    assert_eq!(asked(&mut h), n + 1, "Try this step again asks again");
    let msg = asked_last(&mut h);
    assert!(msg.contains(NAMES[1]), "for step 2: {msg}");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
    assert_eq!(more, 0);
    assert_step_held(&h, 2, 3, NAMES[1]);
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
