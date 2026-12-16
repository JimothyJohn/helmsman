//! A change over the cap of one step goes on in steps on the box page
//! too (Nick, 2026-12-02). On a box the Agent works on the box's own copy
//! of the project, so each step is saved to the box before the next is
//! asked. Since 2026-12-05 each step that passes its checks is saved as it
//! comes, with nothing pressed (Nick: "When it goes through the steps it
//! should just automatically add them and show them to the user with
//! highlights as they come and at the end all of the new ones should be
//! highlighted. I don't want them to have to hit enter a million
//! times."); nothing is deployed until the engineer says so. The
//! playground's half is `ui_tests/too_big_steps.rs`.

use super::*;
use crate::instruct_tests::{LAMP, follows};

pub(super) const INSTRUCTION: &str = "add thirty-one notes before the end";

pub(super) const STEPS: [&str; 3] = [
    "Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.",
    "Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.",
    "Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.",
];

pub(super) const NAMES: [&str; 3] = ["note 0 to note 9", "note 10 to note 19", "note 20 to note 30"];

pub(super) fn plan(steps: &[&str]) -> String {
    steps.iter().enumerate().fold(String::new(), |mut out, (k, s)| {
        let _ = writeln!(out, "{}. {s}", k + 1);
        out
    })
}

/// [`LAMP`] with `n` comment lines before `END_PROGRAM`.
pub(super) fn noted(n: usize) -> String {
    let notes = (0..n).fold(String::new(), |mut out, k| {
        let _ = writeln!(out, "(* note {k} *)");
        out
    });
    LAMP.replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"))
}

pub(super) fn answer(code: &str) -> String {
    format!("Why: as asked.\n\n```st\n{code}```\n\n{}", follows())
}

pub(super) fn has(h: &Harness, key: &str) -> bool {
    h.app.chrome.rect(key).is_some()
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How many messages the page has sent the box's Agent.
pub(super) fn asked(h: &mut Harness) -> usize {
    h.bv().chat_sent.len()
}

/// The words of the last message the page sent the box's Agent.
pub(super) fn asked_last(h: &mut Harness) -> String {
    let req = h.bv().chat_sent.last().expect("a message");
    let body: Json = serde_json::from_str(&req.body).expect("a JSON body");
    body["message"].as_str().unwrap_or_default().to_string()
}

/// Every piece of text the last frame drew, squashed.
pub(super) fn screen_text(h: &Harness) -> String {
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
pub(super) fn box_page(b: &Bench, jar: &Jar) -> Harness {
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
pub(super) fn answered(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>, text: &str) -> usize {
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

/// Nothing is held for Apply: no held panel, no Apply, no Discard.
fn assert_nothing_held(h: &Harness, when: &str) {
    for key in ["agent pending", "agent apply", "agent discard"] {
        assert!(!has(h, key), "{when}: {key} is not there: {}", screen_text(h));
    }
}

/// The row's one button while steps are still to come: never the green
/// arrow (docs/UI.md: a plan with steps still to come shows no arrow).
fn assert_no_arrow(h: &Harness, when: &str) {
    assert!(
        !has(h, "agent deploy"),
        "{when}: no green arrow while steps are to come: {}",
        screen_text(h)
    );
}

/// The page with [`INSTRUCTION`] sent, answered over the cap and the plan
/// answered with [`STEPS`]: step 1 asked, nothing typed.
pub(super) fn box_step_one_asked(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) {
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
}

/// [`box_step_one_asked`], then step 1 answered within the cap: saved to
/// the box with nothing pressed, and step 2 asked.
pub(super) fn box_step_two_asked(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) {
    box_step_one_asked(b, jar, h, sent);
    let more = answered(b, jar, h, sent, &answer(&noted(10)));
    assert_eq!(
        more,
        1,
        "step 1 is saved and step 2 asked, nothing pressed: {}",
        screen_text(h)
    );
    assert_eq!(on_box(b, "line", "main.st"), noted(10), "step 1 is on the box");
    assert_eq!(saves(sent), 1, "one save");
    assert!(asked_last(h).contains(NAMES[1]), "step 2 asked");
    assert_nothing_held(h, "step 1 saved");
}

pub(super) fn saves(sent: &[PReq]) -> usize {
    sent.iter()
        .filter(|q| q.method == "PUT" && q.url.ends_with("/files/main.st"))
        .count()
}

/// The outcome's status line, if any.
pub(super) fn status(h: &mut Harness) -> String {
    h.bv()
        .instruct
        .outcome
        .as_ref()
        .map(|o| o.status.clone())
        .unwrap_or_default()
}

/// 1, 2, 3, 9 on a box: no refusal, a plan and step 1 asked with nothing
/// typed, step 1 answered within the cap is saved to the box at once and
/// step 2 asked: nothing held, no Apply, no green arrow while steps are
/// to come, the outcome "Step 1 of 3", the panels at their width.
#[test]
fn on_a_box_an_answer_over_the_cap_goes_on_in_steps_and_step_one_is_saved_with_no_press() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let (left, right) = (h.rect("left"), h.rect("right"));
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_no_arrow(&h, "step 2 asked");
    let s = status(&mut h);
    assert!(s.starts_with("Step 1 of 3: Updated main.st"), "{s:?}");
    assert_eq!(deploys(&sent), 0, "saved, not deployed");
    h.wait(0.3);
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
}

/// The page's save of the step answered with `text`, taken off the wire
/// as soon as it goes out, so the box has not had it yet; the page's other
/// calls go on to the box.
pub(super) fn answer_and_hold_the_save(b: &Bench, jar: &Jar, h: &mut Harness, text: &str) -> Vec<PReq> {
    box_answer(h, text);
    let mut held = Vec::new();
    for _ in 0..20 {
        h.frame(vec![]);
        let out = std::mem::take(&mut h.bv().psent);
        let (mine, other): (Vec<PReq>, Vec<PReq>) = out.into_iter().partition(|q| q.method == "PUT");
        held.extend(mine);
        if !other.is_empty() {
            deliver(b, jar, h, other);
        }
        if saves(&held) > 0 {
            return held;
        }
    }
    panic!(
        "the step's save never went out: {} {:?}",
        screen_text(h),
        h.bv().instruct.outcome
    );
}

/// 4, 7 on a box: each step is saved to the box as it comes, and only
/// once it is saved is the next step asked; each step is its own save;
/// after the last nothing is held, nothing is deployed, the outcome says
/// "All 3 steps applied." and the green arrow offers the deploy.
#[test]
fn on_a_box_each_step_is_saved_before_the_next_is_asked() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let files = [noted(10), noted(20), noted(31)];
    for k in 0..3 {
        let n = asked(&mut h);
        let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&files[k]));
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
        assert_nothing_held(&h, &format!("step {} saving", k + 1));
        sent.extend(held.iter().cloned());
        deliver(&b, &jar, &mut h, held);
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.2);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(
            on_box(&b, "line", "main.st"),
            files[k],
            "step {} saved to the box, and no more",
            k + 1
        );
        assert_eq!(saves(&sent), k + 1, "each step is its own save");
        assert_nothing_held(&h, &format!("step {} saved", k + 1));
        if k == 2 {
            assert_eq!(asked(&mut h), n, "nothing asked after the last step");
            break;
        }
        assert_no_arrow(&h, &format!("step {} saved", k + 1));
        assert_eq!(
            asked(&mut h),
            n + 1,
            "then step {} is asked, nothing typed",
            k + 2
        );
        let msg = asked_last(&mut h);
        assert!(msg.contains(NAMES[k + 1]), "for step {}: {msg}", k + 2);
    }
    assert!(!has(&h, "agent run steps"), "nothing paused");
    assert_eq!(deploys(&sent), 0, "steps are saved, not deployed");
    let s = status(&mut h);
    assert!(
        s.starts_with("All 3 steps applied. Step 3 of 3: Updated main.st"),
        "{s:?}"
    );
    assert!(
        has(&h, "agent deploy") && !has(&h, "agent send") && !has(&h, "agent stop"),
        "after the last step the row's one button is the green arrow: {}",
        screen_text(&h)
    );
    let tip = box_tip(&mut h, "agent deploy");
    assert!(
        tip.starts_with("deploy (enter)"),
        "the arrow deploys the saved steps (nothing is held to apply): {tip:?}"
    );
}

/// On a box the line marks grow with the plan: after each step they are
/// every line the plan has added so far, marked against main.st as it
/// was before step 1 (Nick, 2026-12-05: "show them to the user with
/// highlights as they come and at the end all of the new ones should be
/// highlighted").
#[test]
fn on_a_box_the_marks_grow_with_each_step_and_end_on_everything_the_plan_added() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    for (n, more) in [(10_u32, 1), (20, 1), (31, 0)] {
        assert_eq!(
            answered(&b, &jar, &mut h, &mut sent, &answer(&noted(n as usize))),
            more
        );
        h.wait(0.2);
        let Some(m) = h.app.chrome.st_marks.clone() else {
            panic!("after the step up to note {}: the plan's lines are marked", n - 1)
        };
        assert!(
            m.applies(&noted(n as usize)),
            "the marks are of the file on the page: {m:?}"
        );
        assert_eq!(
            m.added,
            (9..9 + n).collect::<Vec<_>>(),
            "after the step up to note {}: every line the plan added so far",
            n - 1
        );
        assert!(m.removed.is_empty(), "nothing removed: {m:?}");
    }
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
/// is the one step again is saved whole (Nick, 2026-12-04, as of
/// 2026-12-05): no pause, nothing held, its note on the outcome, and step
/// 3 asked. (A step cut off on a box is split first like on the page:
/// `on_a_box_a_step_cut_off_that_cannot_be_split_is_tried_again_by_itself_and_cut_off_again_ends_with_notes`.)
#[test]
fn on_a_box_a_checked_step_whose_split_is_the_one_step_is_saved_whole_not_paused() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
    assert_no_refusal(&h, "step 2 answered over the cap");
    assert_eq!(more, 1, "a request to split step 2 goes out");
    let file = on_box(&b, "line", "main.st");
    assert_eq!(file, noted(10), "not saved while the split is asked");
    let more = answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[1..2]));
    assert_eq!(more, 1, "saved whole, then step 3 asked: {}", screen_text(&h));
    assert_box_written_whole(&mut h, 2);
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "step 2 saved whole");
    assert_eq!(saves(&sent), 2);
    let msg = asked_last(&mut h);
    assert!(msg.contains(NAMES[2]), "for step 3: {msg}");
    assert_eq!(deploys(&sent), 0, "saved, not deployed");
}

/// 6 on a box: Stop while a step is asked ends the plan; the box keeps the
/// steps saved, nothing more is asked or saved, nothing is held, and a
/// late answer to the step changes nothing.
#[test]
fn on_a_box_stop_while_a_step_is_asked_keeps_the_saved_steps_on_the_box() {
    use crate::box_agent::Incoming;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let n = asked(&mut h);
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    assert!(has(&h, "agent stop"), "Stop is offered while step 2 is asked");
    h.press("agent stop");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    sent.extend(settle_box(&b, &jar, &mut h));
    let check = |h: &mut Harness, sent: &[PReq], when: &str| {
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(10),
            "{when}: the box keeps step 1"
        );
        assert_eq!(saves(sent), 1, "{when}: nothing more saved");
        assert_eq!(deploys(sent), 0, "{when}: nothing deployed");
        assert_nothing_held(h, when);
        assert!(!has(h, "agent run steps"), "{when}: no plan left");
        assert_eq!(asked(h), n, "{when}: the rest of the plan is not asked for");
        let page = screen_text(h);
        assert!(
            page.contains("Step 1 of 3 applied") && page.contains("stopped"),
            "{when}: the page says the plan stopped after step 1: {page}"
        );
    };
    check(&mut h, &sent, "after Stop");
    let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
    let late = [
        ev("session", serde_json::json!({"id": "s1"})),
        ev("text", serde_json::json!({ "delta": answer(&noted(20)) })),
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

/// The saves taken off the wire reach the box and its answers reach the
/// page.
pub(super) fn deliver(b: &Bench, jar: &Jar, h: &mut Harness, held: Vec<PReq>) {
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
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    // A second page saves main.st while step 1 is asked.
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
    let _ = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(10)));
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
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let n = asked(&mut h);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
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

/// The words of every message the page sent the box's Agent from `from`.
fn messages_from(h: &mut Harness, from: usize) -> Vec<String> {
    h.bv().chat_sent[from..]
        .iter()
        .map(|q| {
            let body: Json = serde_json::from_str(&q.body).unwrap_or_default();
            body["message"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

/// The text of each save of main.st the page sent, in the order sent.
fn saved_texts(sent: &[PReq]) -> Vec<String> {
    sent.iter()
        .filter(|q| q.method == "PUT" && q.url.ends_with("/files/main.st"))
        .map(|q| String::from_utf8_lossy(q.body.as_deref().unwrap_or_default()).into_owned())
        .collect()
}

/// Round 3, 7, as decided 2026-12-12 (the coordinator, for Nick: "while
/// a plan is under way, including the moment a step is being saved,
/// typed text sent is a note; the plan goes on and the next step carries
/// it. A new instruction is Stop, then Send."). Text sent while a step's
/// save is on its way starts no second run and does not drop the plan:
/// once the save lands, step 2 is asked once, with the note, and each
/// step is saved once, in order.
#[test]
fn on_a_box_text_sent_while_a_step_saves_is_a_note_and_the_plan_goes_on() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    h.bv().instruct.draft = "comment it".into();
    h.frame(vec![]);
    assert!(
        has(&h, "agent send") && !has(&h, "agent stop"),
        "with something typed while the step saves, the one button is Send: {}",
        screen_text(&h)
    );
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(
        asked(&mut h),
        n,
        "no new run is started: {:?}",
        messages_from(&mut h, n)
    );
    assert_eq!(
        h.bv().instruct.notes,
        vec!["comment it".to_string()],
        "what was sent is a note"
    );
    assert_eq!(h.bv().instruct.draft, "", "the box is emptied");
    sent.extend(held.iter().cloned());
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    let after = messages_from(&mut h, n);
    assert_eq!(
        after.len(),
        1,
        "once the save lands, one request: step 2: {after:?}"
    );
    assert!(
        after[0].contains(NAMES[1]) && after[0].contains("comment it"),
        "step 2 is asked, with the note: {}",
        after[0]
    );
    assert!(h.bv().instruct.busy(), "the plan goes on: {}", screen_text(&h));
    assert_eq!(on_box(&b, "line", "main.st"), noted(10), "step 1 is on the box");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
    assert_eq!(more, 1, "step 2 saved and step 3 asked: {}", screen_text(&h));
    assert!(
        asked_last(&mut h).contains(NAMES[2]) && asked_last(&mut h).contains("comment it"),
        "step 3 carries the note too"
    );
    let saves = saved_texts(&sent);
    assert_eq!(saves.len(), 2, "each step saved once");
    assert!(
        saves[0].contains("(* note 9 *)") && !saves[0].contains("(* note 10 *)"),
        "step 1's save first: {}",
        saves[0]
    );
    assert!(saves[1].contains("(* note 19 *)"), "then step 2's: {}", saves[1]);
    assert_eq!(on_box(&b, "line", "main.st"), noted(20));
    assert_eq!(deploys(&sent), 0, "nothing deployed");
}

/// Round 3, 7, the other order, as decided 2026-12-12: the note is sent
/// while the step's save is on its way, and the page goes on drawing
/// frames before the save lands. Nothing is asked until it lands, then
/// step 2 once, with the note; the save is not sent again.
#[test]
fn on_a_box_a_note_sent_before_the_steps_save_lands_waits_for_it_and_goes_with_step_two() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    let n = asked(&mut h);
    h.bv().instruct.draft = "comment it".into();
    h.frame(vec![]);
    h.press("agent send");
    for f in 0..30 {
        h.frame(vec![]);
        assert_eq!(
            asked(&mut h),
            n,
            "frame {f}: nothing is asked before the save lands"
        );
        let out = std::mem::take(&mut h.bv().psent);
        assert_eq!(saves(&out), 0, "frame {f}: the save is not sent again");
        if !out.is_empty() {
            deliver(&b, &jar, &mut h, out);
        }
    }
    sent.extend(held.iter().cloned());
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    let after = messages_from(&mut h, n);
    assert_eq!(after.len(), 1, "step 2 once: {after:?}");
    assert!(
        after[0].contains(NAMES[1]) && after[0].contains("comment it"),
        "{}",
        after[0]
    );
    assert_eq!(saved_texts(&sent).len(), 1, "step 1 saved once");
    assert!(!has(&h, "agent pending step"), "nothing of the plan is held");
}

/// The way to a new instruction during a plan (decided 2026-12-12):
/// Stop, then Send. While step 2 is asked: Stop ends the plan, keeping
/// step 1 on the box; the instruction then sent is a new run, with none
/// of the old plan's words or notes; the old plan is never asked again;
/// its answer is held and Apply saves it.
#[test]
fn on_a_box_stop_then_send_during_a_plan_drops_it_and_starts_the_new_instruction() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    h.bv().instruct.draft = "old plan note".into();
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert_stop_only(&h, "the note sent, step 2 out");
    h.press("agent stop");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    assert!(!h.bv().instruct.busy(), "stopped: {}", screen_text(&h));
    let n = asked(&mut h);
    h.bv().instruct.draft = "comment it".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(asked(&mut h), n + 1, "the new instruction is sent");
    let msg = asked_last(&mut h);
    assert!(msg.contains("comment it"), "{msg}");
    assert!(
        !msg.contains(NAMES[1]) && !msg.contains("Step 2") && !msg.contains("old plan note"),
        "nothing of the old plan or its note: {msg}"
    );
    assert!(h.bv().instruct.notes.is_empty(), "the new run has no notes");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(12)));
    assert_eq!(more, 0, "the new instruction's answer asks nothing more");
    for m in messages_from(&mut h, n) {
        assert!(
            !m.contains(NAMES[1]) && !m.contains(NAMES[2]),
            "the old plan is never asked: {m}"
        );
    }
    assert!(
        has(&h, "agent pending"),
        "the new change is held: {}",
        screen_text(&h)
    );
    assert_eq!(saved_texts(&sent).len(), 1, "only step 1 was saved");
    apply_on_box(h.bv());
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    if has(&h, "deploy sheet cancel") {
        h.press("deploy sheet cancel");
        h.wait(0.2);
    }
    assert_eq!(
        on_box(&b, "line", "main.st"),
        noted(12),
        "the new change is saved"
    );
    assert_eq!(saved_texts(&sent).len(), 2, "step 1, then the new change");
}

/// Stop, then Send, in the moment a step's save is on its way: Stop is
/// the one button there with the box empty; pressed, the plan ends with
/// the save still landing; what is sent next is a new instruction, the
/// old plan's step 2 is never asked, and step 1 is saved once.
#[test]
fn on_a_box_stop_then_send_while_a_step_saves_drops_the_plan_and_starts_the_new_instruction() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(10)));
    assert_stop_only(&h, "the save on its way, the box empty");
    h.press("agent stop");
    h.frame(vec![]);
    sent.extend(held.iter().cloned());
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "stopped");
    let n = asked(&mut h);
    h.bv().instruct.draft = "comment it".into();
    h.frame(vec![]);
    assert!(
        has(&h, "agent send") && !has(&h, "agent stop"),
        "after Stop, what is typed is sent by Send: {}",
        screen_text(&h)
    );
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(asked(&mut h), n + 1, "the new instruction is sent");
    let msg = asked_last(&mut h);
    assert!(msg.contains("comment it") && !msg.contains(NAMES[1]), "{msg}");
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(12)));
    assert_eq!(more, 0);
    for m in messages_from(&mut h, n) {
        assert!(!m.contains(NAMES[1]), "step 2 is never asked: {m}");
    }
    assert_eq!(saved_texts(&sent).len(), 1, "step 1 saved once, nothing else yet");
    assert_eq!(on_box(&b, "line", "main.st"), noted(10), "step 1 is on the box");
    assert!(has(&h, "agent pending"), "the new change is held");
}

/// Step 2 split in two by the box's Agent: its parts.
const PARTS: [&str; 2] = [
    "Add notes 10 to 14, note 10 to note 14, as comment lines just before the end.",
    "Add notes 15 to 19, note 15 to note 19, as comment lines just before the end.",
];

/// The note a step saved whole carries on the outcome, after its size.
const BIGGER_THAN_USUAL: &str = "(a step is usually at most 8 blocks or 30 lines). It could not be made smaller and was applied as it came. Look it over.";

/// The note on the outcome for step `k` saved whole, if any.
fn whole_note(h: &mut Harness, k: usize) -> Option<String> {
    let prefix = format!("Step {k}: This step is bigger than usual: ");
    h.bv()
        .instruct
        .outcome
        .as_ref()
        .and_then(|o| o.problems.iter().find(|p| p.starts_with(&prefix)).cloned())
}

/// A step saved whole on a box: nothing held, not paused, the old pause
/// nowhere, and the plan's outcome carries "Step {k}: This step is bigger
/// than usual: ... It could not be made smaller and was applied as it
/// came. Look it over."
fn assert_box_written_whole(h: &mut Harness, k: usize) {
    assert_box_written_whole_because(h, k, None);
}

/// [`assert_box_written_whole`]; with `failed`, the request to split the
/// step failed (round 5): the note says so with a reason that has
/// `failed` in it, its last period trimmed, and never that it could not
/// be made smaller.
fn assert_box_written_whole_because(h: &mut Harness, k: usize, failed: Option<&str>) {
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
    assert_nothing_held(h, &format!("step {k} saved whole"));
    assert_no_refusal(h, &format!("step {k} saved whole"));
    let outcome = h.bv().instruct.outcome.clone();
    let Some(note) = whole_note(h, k) else {
        panic!("the outcome carries step {k}'s note: {outcome:?}")
    };
    let rest = &note[format!("Step {k}: This step is bigger than usual: ").len()..];
    let Some(end) = rest.find(" (a step is usually") else {
        panic!("the note says how big a step usually is: {note:?}")
    };
    assert!(
        rest[..end].ends_with(" lines"),
        "the note gives the size: {note:?}"
    );
    let tail = &rest[end + 1..];
    if let Some(failed) = failed {
        let Some(why) = tail
            .strip_prefix(
                "(a step is usually at most 8 blocks or 30 lines). The request to split it into smaller steps failed: ",
            )
            .and_then(|t| t.strip_suffix(". It was applied as it came. Look it over."))
        else {
            panic!("the note says the split failed, and why: {note:?}")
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
        assert_eq!(tail, BIGGER_THAN_USUAL, "{note:?}");
    }
}

/// Nick's case on a box (2026-12-04, as of 2026-12-05): step 2's checked
/// answer over the cap, split once, and its first part over the cap again
/// is saved whole like any step, nothing pressed, its note on the
/// outcome; the old pause never shows. Only once it is saved is the next
/// step asked; the note stays on the outcome to the end of the plan.
#[test]
fn on_a_box_a_checked_step_over_the_cap_that_cannot_be_made_smaller_is_saved_with_a_note() {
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
    let n = asked(&mut h);
    let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(&noted(41)));
    for _ in 0..10 {
        h.frame(vec![]);
    }
    assert_eq!(asked(&mut h), n, "the next step waits for the save");
    sent.extend(held.iter().cloned());
    deliver(&b, &jar, &mut h, held);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.2);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(
        on_box(&b, "line", "main.st"),
        noted(41),
        "the step over the cap is saved whole"
    );
    assert_eq!(saves(&sent), 2, "as its own save");
    assert_box_written_whole(&mut h, 2);
    assert_eq!(asked(&mut h), n + 1, "then the next step is asked, nothing typed");
    let msg = asked_last(&mut h);
    assert!(
        msg.contains("note 15 to note 19"),
        "for the split's second part: {msg}"
    );
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(42))), 1);
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(53))), 0);
    assert_eq!(on_box(&b, "line", "main.st"), noted(53), "every step saved");
    assert_eq!(saves(&sent), 4);
    let s = status(&mut h);
    assert!(s.starts_with("All 4 steps applied. Step 4 of 4:"), "{s:?}");
    assert_box_written_whole(&mut h, 2);
    assert!(whole_note(&mut h, 3).is_none() && whole_note(&mut h, 4).is_none());
    assert_eq!(deploys(&sent), 0, "saved, not deployed");
}

/// Round 6: why a split that ran out of room failed, in the page's words on
/// both pages; never the raw stop code (reviewer, round 3: a plant engineer
/// reads this note).
const RAN_OUT: &str = "the answer ran out of room before it was finished";

/// The note of the step saved whole names no raw stop code.
fn assert_no_stop_code(h: &mut Harness, k: usize) {
    let note = whole_note(h, k).unwrap_or_default();
    for code in ["budget", "max_tokens"] {
        assert!(!note.contains(code), "no {code:?} in the note: {note:?}");
    }
}

/// On a box, a step's checked answer over the cap is kept while the step
/// is asked for as smaller steps; when that request runs out of room (the
/// box ends the turn on its budget), the kept answer is saved whole: no
/// pause and nothing thrown away, and step 3 is asked.
#[test]
fn on_a_box_a_checked_step_whose_split_request_runs_out_of_room_is_saved_whole() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
    assert_eq!(more, 1, "a request to split step 2 goes out");
    let more = box_cut_off(&b, &jar, &mut h, &mut sent);
    assert_eq!(more, 1, "saved whole and step 3 asked: {}", screen_text(&h));
    assert_box_written_whole_because(&mut h, 2, Some(RAN_OUT));
    assert_no_stop_code(&mut h, 2);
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
/// counts): the kept answer is saved whole as its own save, the failure's
/// reason in its note, nothing deployed, and step 3 is asked.
#[test]
fn on_a_box_a_checked_step_whose_split_request_fails_is_saved_whole() {
    for how in ["failed", "status", "max_tokens"] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41)));
        assert_eq!(more, 1, "{how}: a request to split step 2 goes out");
        let more = box_split_ends(&b, &jar, &mut h, &mut sent, how);
        assert_eq!(
            more,
            1,
            "{how}: saved whole and step 3 asked: {}",
            screen_text(&h)
        );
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
        assert_box_written_whole_because(&mut h, 2, Some(reason));
        if how == "max_tokens" {
            assert_no_stop_code(&mut h, 2);
        }
        assert_eq!(on_box(&b, "line", "main.st"), noted(41), "{how}: saved whole");
        assert_eq!(saves(&sent), 2, "{how}: as its own save");
        let msg = asked_last(&mut h);
        assert!(msg.contains(NAMES[2]), "{how}: step 3 asked: {msg}");
        assert_eq!(deploys(&sent), 0, "{how}: saved, not deployed");
    }
}

/// On a box, the engineer presses Stop while a step's checked answer over
/// the cap is being asked for as smaller steps: the plan stops as it does
/// today, nothing is held or saved, no note, the box keeps step 1 alone,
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
        assert_nothing_held(h, when);
        assert!(!has(h, "agent run steps"), "{when}: not paused: {page}");
        assert!(
            !page.contains("This step is bigger than usual") && whole_note(h, 2).is_none(),
            "{when}: no note of a step saved whole: {page}"
        );
        assert!(
            page.contains("Step 1 of 3 applied")
                && page.contains("step 2 was not done and changed nothing")
                && page.contains("stopped"),
            "{when}: the page says the plan stopped at step 2 with nothing changed: {page}"
        );
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(10),
            "{when}: the box keeps step 1 alone"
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

/// Round 4: on a box, a request to split that cannot be sent at all saves
/// the kept answer whole. Step 2's answer over the cap arrives with the
/// box's `status` event saying it has no relay any more, so the page
/// cannot send the split: the plan does not stop for it, the step is saved
/// whole with the reason in its note, nothing is deployed.
#[test]
fn on_a_box_a_checked_step_whose_split_cannot_be_sent_is_saved_whole() {
    use crate::box_agent::Incoming;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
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
    assert!(
        !page.contains("step 2 was not done"),
        "the plan did not stop at step 2: {page}"
    );
    // Step 3 cannot be asked either: the plan stops there and says why,
    // with steps 1 and 2 applied.
    assert!(
        page.contains("Steps 1 to 2 of 3 applied; step 3 was not done and changed nothing")
            && page.contains("no relay on this box"),
        "the page says step 3 could not be asked, and why: {page}"
    );
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "saved whole");
    assert_eq!(saves(&sent), 2, "as its own save");
    assert_eq!(deploys(&sent), 0, "saved, not deployed");
    // The plan ended at step 3, and the notes of its steps stay on the
    // outcome to the end of the plan (the contract of 2026-12-05): step 2
    // was saved as it came, and the engineer is still told to look it over.
    let note = whole_note(&mut h, 2);
    assert!(
        note.as_deref()
            .is_some_and(|n| n.contains("no relay on this box")),
        "step 2's note, with the box's reason, is still on the outcome the plan ended with: {note:?} {:?}",
        h.bv().instruct.outcome
    );
}

/// The tip of `key` on a box, in lower case, with the pointer resting on
/// it: the lines that came up with the pointer, the first that starts
/// like a tip of the row's buttons, else all of them.
fn box_tip(h: &mut Harness, key: &str) -> String {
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
    let at = h.rect(key).center();
    h.frame(vec![egui::Event::PointerMoved(at)]);
    h.wait(1.5);
    let new: Vec<String> = lines(h)
        .into_iter()
        .filter(|l| !l.trim().is_empty() && !before.contains(l))
        .collect();
    // The bench is not served while the pointer rests, so the page's
    // connection banner may come up beside the tip: read the tip alone.
    new.iter()
        .find(|l| l.contains("(enter)"))
        .cloned()
        .unwrap_or_else(|| new.join(" | "))
}

// Dropped 2026-12-05 (auto-apply): "the size tip of a step held whole
// says it could not be made smaller" (round 4 and 5). A plan's step is
// never held now, so there is no held panel or size line to carry that
// tip; what the tip said is in the note on the outcome, pinned by
// `assert_box_written_whole_because`.

/// Round 5 on a box: the reason a step's split failed belongs to that step.
/// Step 2's split runs out of room and step 2 is saved with the reason;
/// step 3's checked answer is over the cap and its split comes back as the
/// one step: step 3 is saved whole as one that could not be made smaller,
/// with no word of step 2's failure. Both notes are on the final outcome.
#[test]
fn on_a_box_a_reason_from_one_steps_failed_split_never_shows_on_a_later_step_saved_whole() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_eq!(answered(&b, &jar, &mut h, &mut sent, &answer(&noted(41))), 1);
    assert_eq!(box_cut_off(&b, &jar, &mut h, &mut sent), 1);
    assert_box_written_whole_because(&mut h, 2, Some(RAN_OUT));
    assert_eq!(on_box(&b, "line", "main.st"), noted(41), "step 2 saved");
    assert!(asked_last(&mut h).contains(NAMES[2]), "step 3 asked");
    // 34 lines more than step 2: over the cap.
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(75)));
    assert_eq!(more, 1, "step 3 over the cap is asked for as smaller steps");
    let more = answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[2..3]));
    assert_eq!(more, 0, "its split is the one step: saved whole, the plan done");
    assert_eq!(on_box(&b, "line", "main.st"), noted(75));
    assert_box_written_whole(&mut h, 3);
    let note = whole_note(&mut h, 3).unwrap_or_default();
    assert!(note.contains("34 lines"), "{note:?}");
    for stale in ["budget", "failed", "ran out of room"] {
        assert!(
            !note.contains(stale),
            "step 2's failure {stale:?} is not in step 3's note: {note:?}"
        );
    }
    assert_box_written_whole_because(&mut h, 2, Some(RAN_OUT));
    let s = status(&mut h);
    assert!(s.starts_with("All 3 steps applied. Step 3 of 3:"), "{s:?}");
}

/// Round 6 on a box: a split turn that ends on a stop other than
/// `end_turn`, `budget` or `max_tokens` saves the step whole with "the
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
            n + 1,
            "{reason}: saved whole and step 3 asked: {}",
            screen_text(&h)
        );
        assert_box_written_whole_because(&mut h, 2, Some(reason));
        if why.is_some() {
            let note = whole_note(&mut h, 2).unwrap_or_default();
            assert!(
                !note.contains("(refusal)"),
                "the box's why wins over the stop: {note:?}"
            );
        }
        assert_eq!(saves(&sent), 2, "{reason}: saved whole");
    }
}

// ---- A failed step is tried again by itself; failing twice, the plan ends
// with what was done and notes (Nick, 2026-12-05: "you should
// automatically try this step again and if it fails find a way to deploy
// what's been done with notes") ----

/// An answer whose code does not compile (an unknown variable): the step
/// fails its checks.
fn broken() -> String {
    format!(
        "Why: a comment.\n\n```st\nPROGRAM lamp_p\nlamp := ghost;\nEND_PROGRAM\n```\n\n{}",
        follows()
    )
}

/// Step 2 answered [`broken`] on its first request and on every fix the
/// page asks for after it; how many messages went out after the last.
fn box_step_two_broken_on_every_fix(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>) -> usize {
    let mut more = 0;
    for _ in 0..=crate::verify::RETRIES {
        more = answered(b, jar, h, sent, &broken());
    }
    more
}

/// On a box, a step that fails its checks is asked for again by itself:
/// no pause, no "Try this step again", nothing pressed, nothing saved or
/// deployed for it, no arrow while steps are to come. Its new answer
/// passes, is saved, and step 3 is asked.
#[test]
fn on_a_box_a_step_that_fails_its_checks_is_tried_again_by_itself_and_saved_when_it_passes() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let more = box_step_two_broken_on_every_fix(&b, &jar, &mut h, &mut sent);
    assert_eq!(
        more,
        1,
        "step 2 asked again, nothing pressed: {}",
        screen_text(&h)
    );
    let msg = asked_last(&mut h);
    assert!(msg.contains(NAMES[1]), "for step 2: {msg}");
    let page = screen_text(&h);
    assert!(!has(&h, "agent run steps"), "no pause: {page}");
    assert!(!page.contains("Try this step again"), "{page}");
    assert_nothing_held(&h, "step 2 asked again");
    assert_no_arrow(&h, "step 2 asked again");
    assert_eq!(
        on_box(&b, "line", "main.st"),
        noted(10),
        "the red step is not saved"
    );
    assert_eq!(saves(&sent), 1);
    let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
    assert_eq!(more, 1, "step 2 passes: saved, step 3 asked");
    assert_eq!(on_box(&b, "line", "main.st"), noted(20));
    assert!(asked_last(&mut h).contains(NAMES[2]), "step 3 asked");
    assert_eq!(deploys(&sent), 0, "saved, not deployed");
}

/// On a box, step 2 fails its checks on its automatic retry too: the plan
/// ends. The box keeps step 1, nothing more is asked or saved, nothing is
/// held or paused, and the outcome says step 2 was tried twice with "Not
/// done: step 2: ..." and "Not done: step 3: ..." on the page. Nothing is
/// deployed by itself: the green arrow offers the deploy of what was
/// saved, and only its press (and the sheet's Deploy) deploys it.
#[test]
fn on_a_box_a_step_that_fails_twice_ends_the_plan_and_only_the_arrow_deploys_what_was_saved() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_eq!(box_step_two_broken_on_every_fix(&b, &jar, &mut h, &mut sent), 1);
    let n = asked(&mut h);
    box_step_two_broken_on_every_fix(&b, &jar, &mut h, &mut sent);
    assert_eq!(
        asked(&mut h),
        n + usize::from(crate::verify::RETRIES),
        "its fixes, then no third try"
    );
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(
        asked(&mut h),
        n + usize::from(crate::verify::RETRIES),
        "nothing more asked"
    );
    assert!(!h.bv().instruct.busy(), "the plan ended");
    assert_eq!(on_box(&b, "line", "main.st"), noted(10), "the box keeps step 1");
    assert_eq!(saves(&sent), 1, "nothing more saved");
    assert_eq!(deploys(&sent), 0, "nothing deployed by itself");
    assert_nothing_held(&h, "the plan ended");
    let page = screen_text(&h);
    assert!(!has(&h, "agent run steps"), "not paused: {page}");
    assert!(!page.contains("Try this step again"), "{page}");
    let s = status(&mut h);
    assert!(s.contains("was not done"), "{s:?}");
    assert!(s.contains("step 2"), "{s:?}");
    let problems = h
        .bv()
        .instruct
        .outcome
        .as_ref()
        .map(|o| o.problems.clone())
        .unwrap_or_default();
    for k in [2, 3] {
        assert!(
            problems
                .iter()
                .any(|p| p.starts_with(&format!("Not done: step {k}: "))),
            "a \"Not done: step {k}\" line: {problems:?}"
        );
    }
    assert!(
        page.contains("Not done: step 2"),
        "the notes are on the page: {page}"
    );
    assert!(
        has(&h, "agent deploy"),
        "the arrow offers the deploy of the steps saved: {page}"
    );
    h.press("agent deploy");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.6);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(
        deploys(&sent),
        0,
        "the arrow opens the sheet; nothing deployed yet"
    );
    assert!(has(&h, "deploy sheet deploy"), "the sheet: {}", screen_text(&h));
    h.press("deploy sheet deploy");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(deploys(&sent), 1, "deployed once, on the engineer's press");
}

// ---- Stop stays Stop for the whole plan (docs/UI.md "One button") ----
//
// Between a step's save going out and the box answering it, nothing is
// asked and nothing is held; the row's one button is still Stop, and a
// click, an Enter or a Tab-then-Enter/Space meant for it never opens
// "What changes on the machine".

fn gap_key(key: egui::Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn gap_tap(h: &mut Harness, key: egui::Key) {
    h.frame(vec![gap_key(key, true)]);
    h.frame(vec![gap_key(key, false)]);
}

pub(super) fn gap_focused_on(h: &Harness, key: &str) -> bool {
    let Some(id) = h.ctx.memory(egui::Memory::focused) else {
        return false;
    };
    let Some(r) = h.ctx.read_response(id).map(|r| r.rect) else {
        return false;
    };
    h.app
        .chrome
        .rect(key)
        .is_some_and(|k| k.contains(r.center()) && r.contains(k.center()))
}

pub(super) fn gap_tab_onto(h: &mut Harness, key: &str) {
    // Shift+Tab from nothing focused, the path the box's keyboard tests
    // pin: forward Tab is kept by the page's code editor.
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    let shift = |pressed| Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    };
    for _ in 0..60 {
        if gap_focused_on(h, key) {
            break;
        }
        h.frame(vec![shift(true), shift(false)]);
        h.frame(vec![]);
    }
    assert!(
        gap_focused_on(h, key),
        "Shift+Tab reached {key}: {}",
        screen_text(h)
    );
}

/// The row's one button is Stop, never the arrow or Send.
pub(super) fn assert_stop_only(h: &Harness, when: &str) {
    assert!(
        has(h, "agent stop") && !has(h, "agent deploy") && !has(h, "agent send"),
        "{when}: the row's one button is Stop (stop {}, arrow {}, send {}): {}",
        has(h, "agent stop"),
        has(h, "agent deploy"),
        has(h, "agent send"),
        screen_text(h)
    );
}

/// Step 1 answered and its save taken off the wire, the box not having
/// answered it: the page's calls so far, the save, and where Stop was.
fn in_the_save_gap(b: &Bench, jar: &Jar, h: &mut Harness) -> (Vec<PReq>, Vec<PReq>, Rect) {
    let mut sent = Vec::new();
    box_step_one_asked(b, jar, h, &mut sent);
    assert_stop_only(h, "step 1 asked");
    let stop_at = h.rect("agent stop");
    let held = answer_and_hold_the_save(b, jar, h, &answer(&noted(10)));
    (sent, held, stop_at)
}

/// The held save reaches the box, and the page goes on until quiet.
pub(super) fn gap_ends(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>, held: Vec<PReq>) {
    sent.extend(held.iter().cloned());
    deliver(b, jar, h, held);
    sent.extend(settle_box(b, jar, h));
    h.wait(0.6);
    sent.extend(settle_box(b, jar, h));
    h.wait(0.6);
    sent.extend(settle_box(b, jar, h));
}

fn assert_stopped_without_a_sheet(h: &mut Harness, sent: &[PReq], n: usize, how: &str) {
    assert!(
        h.app.chrome.rect("deploy sheet").is_none(),
        "{how}: What changes on the machine did not open: {}",
        screen_text(h)
    );
    assert_eq!(deploys(sent), 0, "{how}: nothing deployed");
    assert_eq!(asked(h), n, "{how}: the plan asked for nothing more");
    assert!(
        screen_text(h).to_lowercase().contains("stopped"),
        "{how}: the page says the plan stopped: {}",
        screen_text(h)
    );
}

/// Every frame from the first step until the plan ends, while a step's
/// save waits for the box's reply, the row's one button is Stop.
#[test]
fn on_a_box_the_button_is_stop_at_every_frame_while_a_steps_save_waits_for_its_reply() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_one_asked(&b, &jar, &mut h, &mut sent);
    let files = [noted(10), noted(20)];
    for (k, file) in files.iter().enumerate() {
        assert_stop_only(&h, &format!("step {} asked", k + 1));
        let held = answer_and_hold_the_save(&b, &jar, &mut h, &answer(file));
        assert_stop_only(&h, &format!("step {} save sent", k + 1));
        for f in 0..10 {
            h.frame(vec![]);
            assert_stop_only(&h, &format!("step {} save waiting, frame {f}", k + 1));
        }
        gap_ends(&b, &jar, &mut h, &mut sent, held);
        assert_stop_only(&h, &format!("step {} saved, step {} asked", k + 1, k + 2));
    }
}

/// A click on Stop where it was, in the gap, stops the plan.
#[test]
fn on_a_box_a_click_on_stop_while_a_steps_save_waits_stops_the_plan_and_opens_no_sheet() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let (mut sent, held, stop_at) = in_the_save_gap(&b, &jar, &mut h);
    let n = asked(&mut h);
    h.click(stop_at.center());
    h.frame(vec![]);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    assert_stopped_without_a_sheet(&mut h, &sent, n, "a click on Stop");
}

/// Enter in the box in the gap is not the deploy arrow's.
#[test]
fn on_a_box_enter_while_a_steps_save_waits_opens_no_sheet() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let (mut sent, held, _) = in_the_save_gap(&b, &jar, &mut h);
    let n = asked(&mut h);
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![]);
    gap_tap(&mut h, egui::Key::Enter);
    gap_ends(&b, &jar, &mut h, &mut sent, held);
    assert!(
        h.app.chrome.rect("deploy sheet").is_none(),
        "Enter in the gap: What changes on the machine did not open: {}",
        screen_text(&h)
    );
    assert_eq!(deploys(&sent), 0, "Enter in the gap: nothing deployed");
    assert!(asked(&mut h) <= n + 1, "Enter in the gap asked for nothing odd");
}

/// Tab to the button, then Enter or Space, in the gap: Stop.
#[test]
fn on_a_box_tab_then_enter_or_space_on_the_button_while_a_steps_save_waits_stops_the_plan() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let (mut sent, held, _) = in_the_save_gap(&b, &jar, &mut h);
        let n = asked(&mut h);
        assert_stop_only(&h, "the save waiting");
        gap_tab_onto(&mut h, "agent stop");
        gap_tap(&mut h, key);
        gap_ends(&b, &jar, &mut h, &mut sent, held);
        assert_stopped_without_a_sheet(&mut h, &sent, n, &format!("Tab then {key:?}"));
    }
}

// ---- Stop during the automatic retry on a box (Nick, 2026-12-05) ----

/// Step 2 fails its checks on every fix and is asked again by itself; the
/// engineer stops while that retry is out (a click on Stop, or Shift+Tab
/// onto it then Enter or Space). The plan ends: the box keeps step 1,
/// nothing more is asked, saved or deployed, no sheet opens, nothing is
/// held, and the retry's answer arriving late changes none of it.
#[test]
fn on_a_box_stop_during_the_automatic_retry_keeps_the_saved_steps_and_nothing_lands_late() {
    use crate::box_agent::Incoming;
    for how in ["click", "Enter", "Space"] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        assert_eq!(
            box_step_two_broken_on_every_fix(&b, &jar, &mut h, &mut sent),
            1,
            "{how}: step 2 asked again by itself"
        );
        assert!(
            asked_last(&mut h).contains(NAMES[1]),
            "{how}: the retry is step 2"
        );
        let n = asked(&mut h);
        let seq = h.bv().chat_sent.last().expect("a message").seq;
        assert_stop_only(&h, &format!("{how}: the retry out"));
        match how {
            "click" => h.press("agent stop"),
            "Enter" => {
                gap_tab_onto(&mut h, "agent stop");
                gap_tap(&mut h, egui::Key::Enter);
            }
            _ => {
                gap_tab_onto(&mut h, "agent stop");
                gap_tap(&mut h, egui::Key::Space);
            }
        }
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.5);
        sent.extend(settle_box(&b, &jar, &mut h));
        let check = |h: &mut Harness, sent: &[PReq], when: &str| {
            assert!(!h.bv().instruct.busy(), "{how}, {when}: the plan ended");
            assert_eq!(
                on_box(&b, "line", "main.st"),
                noted(10),
                "{how}, {when}: the box keeps step 1"
            );
            assert_eq!(saves(sent), 1, "{how}, {when}: nothing more saved");
            assert_eq!(deploys(sent), 0, "{how}, {when}: nothing deployed");
            assert!(
                h.app.chrome.rect("deploy sheet").is_none(),
                "{how}, {when}: no sheet: {}",
                screen_text(h)
            );
            assert_nothing_held(h, when);
            assert!(!has(h, "agent run steps"), "{how}, {when}: not paused");
            assert_eq!(asked(h), n, "{how}, {when}: nothing more asked");
            let page = screen_text(h);
            assert!(
                page.contains("Step 1 of 3 applied") && page.contains("stopped"),
                "{how}, {when}: the page says the plan stopped after step 1: {page}"
            );
        };
        check(&mut h, &sent, "after Stop");
        let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
        let late = [
            ev("session", serde_json::json!({"id": "s1"})),
            ev("text", serde_json::json!({ "delta": answer(&noted(20)) })),
            ev("done", serde_json::json!({"stop": "end_turn", "why": null})),
        ]
        .concat();
        h.bv().agent.apply(Incoming::Chunk { seq, text: late });
        h.bv().agent.apply(Incoming::End { seq });
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.3);
        sent.extend(settle_box(&b, &jar, &mut h));
        check(&mut h, &sent, "after the retry's late answer");
    }
}

/// On a box, the retry of the last step fails too: steps 1 and 2 stay on
/// the box and the plan ends with one "Not done: step 3: ..." line, in its
/// words, and none for the steps saved; the arrow offers their deploy.
#[test]
fn on_a_box_the_last_step_failing_twice_keeps_every_step_before_it() {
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
    let n = asked(&mut h);
    let mut fresh = 0;
    for _ in 0..2 * (usize::from(crate::verify::RETRIES) + 1) {
        if !h.bv().instruct.busy() {
            break;
        }
        answered(&b, &jar, &mut h, &mut sent, &broken());
        if asked(&mut h) > n && asked_last(&mut h).contains(NAMES[2]) {
            fresh += 1;
        }
    }
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
    assert!(fresh >= 1, "step 3 was asked again by itself");
    assert_eq!(
        on_box(&b, "line", "main.st"),
        noted(20),
        "the box keeps steps 1 and 2"
    );
    assert_eq!(saves(&sent), 2);
    assert_eq!(deploys(&sent), 0, "nothing deployed by itself");
    let problems = h
        .bv()
        .instruct
        .outcome
        .as_ref()
        .map(|o| o.problems.clone())
        .unwrap_or_default();
    let not_done: Vec<&String> = problems.iter().filter(|p| p.starts_with("Not done")).collect();
    assert_eq!(not_done.len(), 1, "{problems:?}");
    assert!(
        not_done[0].starts_with("Not done: step 3: ") && not_done[0].contains(NAMES[2]),
        "{problems:?}"
    );
    assert!(status(&mut h).contains("step 3"), "{:?}", status(&mut h));
    assert!(
        has(&h, "agent deploy"),
        "the arrow offers the steps saved: {}",
        screen_text(&h)
    );
}

// ---- A step cut off on a box is retried too; nothing of a retry is left
// to reach once a plan ends (the coordinator's decisions, 2026-12-06) ----

/// The box's Agent ends the turn in flight early with `stop` halfway
/// through the code. How many messages the page sent after it.
fn box_cut_off_with(b: &Bench, jar: &Jar, h: &mut Harness, sent: &mut Vec<PReq>, stop: &str) -> usize {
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
        ev("done", serde_json::json!({"stop": stop, "why": null})),
    ]
    .concat();
    h.bv().agent.apply(Incoming::Chunk { seq, text: body });
    h.bv().agent.apply(Incoming::End { seq });
    sent.extend(settle_box(b, jar, h));
    h.wait(0.2);
    sent.extend(settle_box(b, jar, h));
    asked(h) - n
}

/// 6 on a box, as on the page (the coordinator, 2026-12-06: "a box
/// behaves like the page"): step 2's answer runs out of room (`budget`,
/// and separately `max_tokens`). It is first asked to be split; its split
/// is the one step, so it cannot be, and step 2 is asked for again by
/// itself, once, with nothing pressed. Out of room again, the plan ends:
/// the box keeps step 1, nothing more is saved or deployed, the outcome
/// names step 2 and why with "Not done" lines for steps 2 and 3, and the
/// arrow offers the deploy of step 1.
#[test]
fn on_a_box_a_step_cut_off_that_cannot_be_split_is_tried_again_by_itself_and_cut_off_again_ends_with_notes() {
    for stop in ["budget", "max_tokens"] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = box_cut_off_with(&b, &jar, &mut h, &mut sent, stop);
        assert_eq!(
            more,
            1,
            "{stop}: a request to split step 2 goes out: {:?}",
            h.bv().instruct.outcome.as_ref().map(|o| o.status.clone())
        );
        let msg = asked_last(&mut h);
        assert!(
            msg.contains(NAMES[1]) && msg.contains("Do not write any code"),
            "{stop}: the request splits step 2: {msg}"
        );
        assert_no_refusal(&h, "step 2 cut off");
        assert_nothing_held(&h, "step 2 being split");
        assert_eq!(saves(&sent), 1, "{stop}: nothing of step 2 saved");
        // The split is the one step again: it cannot be split.
        let more = answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[1..2]));
        assert_eq!(
            more, 1,
            "{stop}: step 2 is asked again by itself, nothing pressed"
        );
        let msg = asked_last(&mut h);
        assert!(msg.contains(NAMES[1]), "{stop}: the retry is step 2: {msg}");
        assert!(
            !msg.contains("Do not write any code"),
            "{stop}: the retry is step 2 itself, not another split: {msg}"
        );
        let page = screen_text(&h);
        assert!(!has(&h, "agent run steps"), "{stop}: no pause: {page}");
        assert!(!page.contains("Try this step again"), "{stop}: {page}");
        assert_nothing_held(&h, "step 2 asked again");
        assert_no_arrow(&h, "step 2 asked again");
        assert_eq!(saves(&sent), 1, "{stop}: still nothing of step 2 saved");
        // Out of room again: at most one more split is asked, never a
        // third try of step 2.
        let n = asked(&mut h);
        box_cut_off_with(&b, &jar, &mut h, &mut sent, stop);
        if asked(&mut h) > n {
            let msg = asked_last(&mut h);
            assert!(
                msg.contains("Do not write any code"),
                "{stop}: only a split may be asked: {msg}"
            );
            assert_eq!(
                answered(&b, &jar, &mut h, &mut sent, &plan(&STEPS[1..2])),
                0,
                "{stop}: no third try of step 2"
            );
        }
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(1.0);
        sent.extend(settle_box(&b, &jar, &mut h));
        let n = asked(&mut h);
        assert!(!h.bv().instruct.busy(), "{stop}: the plan ended");
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(10),
            "{stop}: the box keeps step 1"
        );
        assert_eq!(saves(&sent), 1, "{stop}: nothing more saved");
        assert_eq!(deploys(&sent), 0, "{stop}: nothing deployed by itself");
        let o = h.bv().instruct.outcome.clone().expect("an outcome");
        assert!(
            o.status
                .starts_with("Step 1 of 3 applied; step 2 was not done and changed nothing"),
            "{stop}: what was done and which step was not: {o:?}"
        );
        assert!(
            o.status.contains("too big for one answer and could not be split"),
            "{stop}: and why: {o:?}"
        );
        assert!(!o.status.contains(stop), "{stop}: no raw stop code: {o:?}");
        assert_eq!(
            o.problems
                .iter()
                .filter(|p| p.starts_with("Not done"))
                .cloned()
                .collect::<Vec<_>>(),
            vec![
                format!("Not done: step 2: {}", STEPS[1]),
                format!("Not done: step 3: {}", STEPS[2]),
            ],
            "{stop}: a line for the step not done and each after it"
        );
        let page = screen_text(&h);
        assert!(!has(&h, "agent run steps"), "{stop}: not paused: {page}");
        assert!(
            page.contains("Not done: step 3"),
            "{stop}: the lines are on the page: {page}"
        );
        assert!(
            has(&h, "agent deploy"),
            "{stop}: the arrow offers step 1's deploy: {page}"
        );
        h.wait(1.0);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(asked(&mut h), n, "{stop}: nothing more asked");
        assert_eq!(deploys(&sent), 0, "{stop}: still nothing deployed");
    }
}

/// 6 on a box, the split that works: step 2's answer runs out of room
/// (`budget`, and separately `max_tokens`), it is asked to be split, and
/// the split comes back as two parts. Each part is asked for and saved as
/// it comes, with nothing pressed, then step 3; the plan completes with
/// every note on the box, nothing deployed by itself and nothing "Not
/// done".
#[test]
fn on_a_box_a_step_cut_off_that_splits_saves_its_parts_and_the_plan_goes_on() {
    let parts = [
        "Add notes 10 to 14, note 10 to note 14, as comment lines just before the end of the program.",
        "Add notes 15 to 19, note 15 to note 19, as comment lines just before the end of the program.",
    ];
    for stop in ["budget", "max_tokens"] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = box_cut_off_with(&b, &jar, &mut h, &mut sent, stop);
        assert_eq!(more, 1, "{stop}: a request to split step 2 goes out");
        let msg = asked_last(&mut h);
        assert!(
            msg.contains(NAMES[1]) && msg.contains("Do not write any code"),
            "{stop}: the request splits step 2: {msg}"
        );
        let more = answered(&b, &jar, &mut h, &mut sent, &plan(&parts));
        assert_eq!(more, 1, "{stop}: the first part is asked at once");
        assert!(
            asked_last(&mut h).contains("note 10 to note 14"),
            "{stop}: the first part"
        );
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(15)));
        assert_eq!(more, 1, "{stop}: the first part saved, the second asked");
        assert_eq!(on_box(&b, "line", "main.st"), noted(15), "{stop}: part 1 saved");
        assert!(
            asked_last(&mut h).contains("note 15 to note 19"),
            "{stop}: the second part"
        );
        assert_nothing_held(&h, "the first part saved");
        assert_no_arrow(&h, "the first part saved");
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(20)));
        assert_eq!(more, 1, "{stop}: the second part saved, step 3 asked");
        assert_eq!(on_box(&b, "line", "main.st"), noted(20), "{stop}: part 2 saved");
        assert!(asked_last(&mut h).contains(NAMES[2]), "{stop}: step 3 asked");
        let more = answered(&b, &jar, &mut h, &mut sent, &answer(&noted(31)));
        assert_eq!(more, 0, "{stop}: the plan is done");
        sent.extend(settle_box(&b, &jar, &mut h));
        assert!(!h.bv().instruct.busy(), "{stop}: the plan ended");
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(31),
            "{stop}: every step saved"
        );
        assert_eq!(saves(&sent), 4, "{stop}: step 1, two parts, step 3");
        assert_eq!(deploys(&sent), 0, "{stop}: nothing deployed by itself");
        let o = h.bv().instruct.outcome.clone().expect("an outcome");
        assert!(
            !o.problems.iter().any(|p| p.starts_with("Not done")),
            "{stop}: nothing Not done: {o:?}"
        );
        assert!(!o.status.contains("not done"), "{stop}: {o:?}");
    }
}

// ---- On a box only running out of room is "too big" (the coordinator,
// 2026-12-06, the reviewer's second round). The box's Agent ends a turn
// with stop `budget` for four limits, and its `why` says which
// (`done {"stop", "why", ...}`, docs/ARCHITECTURE.md "event: done"): the
// time, the model turns, the relay steps or the output tokens. ----

/// The box's Agent ends the turn in flight with `stop` and `why` halfway
/// through the code. How many messages the page sent after it.
pub(super) fn box_stopped(
    b: &Bench,
    jar: &Jar,
    h: &mut Harness,
    sent: &mut Vec<PReq>,
    stop: &str,
    why: &str,
) -> usize {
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
        ev("done", serde_json::json!({"stop": stop, "why": why})),
    ]
    .concat();
    h.bv().agent.apply(Incoming::Chunk { seq, text: body });
    h.bv().agent.apply(Incoming::End { seq });
    sent.extend(settle_box(b, jar, h));
    h.wait(0.2);
    sent.extend(settle_box(b, jar, h));
    asked(h) - n
}

/// A: step 2's answer stops at the box's time budget (and separately its
/// model turns, its relay steps). That is no answer out of room: no split
/// is asked and step 2 is not retried as too big. The plan ends there
/// saying in plain words which limit it hit, which step was not done and
/// that the steps applied are kept; never that step 2 is too big. The box
/// keeps step 1, nothing more is saved or deployed, the arrow offers its
/// deploy.
#[test]
fn on_a_box_a_step_stopped_by_the_time_turn_or_step_budget_ends_the_plan_saying_so_not_too_big() {
    for (limit, why, says) in [
        (
            "time",
            "stopped at the time budget; send another message to continue",
            &["timed out", "time budget", "time limit"][..],
        ),
        (
            "model turns",
            "stopped at the 24 model turns budget; send another message to continue",
            &["most back-and-forth one answer may take (24 rounds)"][..],
        ),
        (
            "relay steps",
            "stopped at the 24 relay steps budget; send another message to continue",
            &["most back-and-forth one answer may take (24 rounds)"][..],
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = box_stopped(&b, &jar, &mut h, &mut sent, "budget", why);
        let status_now = status(&mut h);
        assert_eq!(
            more,
            0,
            "{limit}: no split and no retry as too big: {:?} {status_now:?}",
            h.bv().chat_sent.last().map(|m| m.body.clone())
        );
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(1.0);
        sent.extend(settle_box(&b, &jar, &mut h));
        assert!(!h.bv().instruct.busy(), "{limit}: the plan ended");
        assert_eq!(
            on_box(&b, "line", "main.st"),
            noted(10),
            "{limit}: the box keeps step 1"
        );
        assert_eq!(saves(&sent), 1, "{limit}: nothing more saved");
        assert_eq!(deploys(&sent), 0, "{limit}: nothing deployed by itself");
        let o = h.bv().instruct.outcome.clone().expect("an outcome");
        assert!(
            o.status
                .starts_with("Step 1 of 3 applied; step 2 was not done and changed nothing"),
            "{limit}: what was done and which step was not: {o:?}"
        );
        let low = o.status.to_lowercase();
        assert!(
            says.iter().any(|w| low.contains(w)),
            "{limit}: says which limit it hit ({says:?}): {o:?}"
        );
        // Describe-limit-words (2026-12-14): no word of the box's inside.
        for internal in ["relay", "model turns", "send another message"] {
            assert!(
                !low.contains(internal),
                "{limit}: no internal word {internal:?}: {o:?}"
            );
        }
        for wrong in ["too big", "could not be split", "out of room", "cut off"] {
            assert!(
                !low.contains(wrong),
                "{limit}: not a step too big ({wrong:?}): {o:?}"
            );
        }
        assert!(
            o.status.contains("The steps applied are kept"),
            "{limit}: says what is kept: {o:?}"
        );
        assert!(
            !o.problems.iter().any(|p| p.to_lowercase().contains("too big")),
            "{limit}: no line calls it too big: {o:?}"
        );
        assert!(
            has(&h, "agent deploy"),
            "{limit}: the arrow offers step 1's deploy: {}",
            screen_text(&h)
        );
    }
}

/// A, the other side: the box's output-token budget is an answer out of
/// room, as `max_tokens` is: step 2 is asked to be split.
#[test]
fn on_a_box_a_step_stopped_at_the_output_token_budget_is_split_like_any_answer_out_of_room() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    let more = box_stopped(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "budget",
        "stopped at the 200000 output tokens budget; send another message to continue",
    );
    assert_eq!(
        more,
        1,
        "a request to split step 2 goes out: {:?}",
        status(&mut h)
    );
    let msg = asked_last(&mut h);
    assert!(
        msg.contains(NAMES[1]) && msg.contains("Do not write any code"),
        "the request splits step 2: {msg}"
    );
    assert_eq!(saves(&sent), 1, "nothing of step 2 saved");
}

/// A, what has not changed (the coordinator, 2026-12-12): a `budget` stop
/// whose `why` names no limit the page knows (an unknown limit, words that
/// are no limit at all, an empty `why`, none) is read as before: an answer
/// out of room, so step 2 is asked to be split.
#[test]
fn on_a_box_a_budget_stop_whose_why_cannot_be_read_still_splits_the_step() {
    for why in [
        Some("stopped at the 3 widgets budget; send another message to continue"),
        Some("the box gave up on this one"),
        Some(""),
        None,
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        let mut sent = Vec::new();
        box_step_two_asked(&b, &jar, &mut h, &mut sent);
        let more = if let Some(why) = why {
            box_stopped(&b, &jar, &mut h, &mut sent, "budget", why)
        } else {
            use crate::box_agent::Incoming;
            let n = asked(&mut h);
            let seq = h.bv().chat_sent.last().expect("a message").seq;
            let ev = |name: &str, d: Json| format!("event: {name}\ndata: {d}\n\n");
            let body = [
                ev("session", serde_json::json!({"id": "s1"})),
                ev(
                    "text",
                    serde_json::json!({ "delta": "Why: x.\n\n```st\nPROGRAM lamp\n" }),
                ),
                ev("done", serde_json::json!({"stop": "budget"})),
            ]
            .concat();
            h.bv().agent.apply(Incoming::Chunk { seq, text: body });
            h.bv().agent.apply(Incoming::End { seq });
            sent.extend(settle_box(&b, &jar, &mut h));
            h.wait(0.2);
            sent.extend(settle_box(&b, &jar, &mut h));
            asked(&mut h) - n
        };
        assert_eq!(
            more,
            1,
            "{why:?}: a request to split step 2 goes out: {:?}",
            status(&mut h)
        );
        let msg = asked_last(&mut h);
        assert!(
            msg.contains(NAMES[1]) && msg.contains("Do not write any code"),
            "{why:?}: the request splits step 2: {msg}"
        );
        assert_eq!(saves(&sent), 1, "{why:?}: nothing of step 2 saved");
    }
}

/// A, outside a plan (the coordinator, 2026-12-12): one instruction, not
/// over the cap, whose answer stops at the box's time budget halfway
/// through the code. The page says the answer timed out, in plain words;
/// it is not called too big and nothing is split; and since nothing was
/// changed, nothing claims a change: the box keeps its file, nothing is
/// saved or deployed, and the status does not say the file was updated,
/// written to or saved to.
#[test]
fn on_a_box_one_instruction_stopped_at_the_time_budget_says_it_timed_out_and_claims_no_change() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    h.bv().instruct.draft = "latch the lamp".into();
    h.frame(vec![]);
    h.press("agent send");
    sent.extend(settle_box(&b, &jar, &mut h));
    assert_eq!(asked(&mut h), 1, "Send asked the box's Agent once");
    let more = box_stopped(
        &b,
        &jar,
        &mut h,
        &mut sent,
        "budget",
        "stopped at the time budget; send another message to continue",
    );
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(1.0);
    sent.extend(settle_box(&b, &jar, &mut h));
    let page = screen_text(&h);
    assert_eq!(more, 0, "nothing more is asked, no split: {page}");
    assert!(!h.bv().instruct.busy(), "the instruction ended: {page}");
    assert_eq!(on_box(&b, "line", "main.st"), LAMP, "the box keeps its file");
    assert_eq!(saves(&sent), 0, "nothing saved");
    assert_eq!(deploys(&sent), 0, "nothing deployed");
    let o = h.bv().instruct.outcome.clone();
    let said = format!(
        "{} {} {page}",
        o.as_ref().map(|o| o.status.clone()).unwrap_or_default(),
        o.as_ref().map(|o| o.problems.join(" ")).unwrap_or_default()
    );
    let low = said.to_lowercase();
    assert!(
        ["timed out", "time budget", "time limit"]
            .iter()
            .any(|w| low.contains(w)),
        "says it timed out: {o:?} {page}"
    );
    for wrong in ["too big", "could not be split", "out of room", "cut off"] {
        assert!(
            !low.contains(wrong),
            "not a step too big ({wrong:?}): {o:?} {page}"
        );
    }
    let status = o.map(|o| o.status).unwrap_or_default();
    let st = status.to_lowercase();
    for claim in ["updated ", "written to", "saved to"] {
        assert!(
            !st.contains(claim),
            "nothing was changed, so no {claim:?}: {status:?}"
        );
    }
    assert!(
        !has(&h, "agent deploy") && !has(&h, "agent apply"),
        "nothing to deploy or apply: {page}"
    );
}

/// The page's control keys under the focused widget.
fn focused_keys(h: &Harness) -> Vec<String> {
    let Some(id) = h.ctx.memory(egui::Memory::focused) else {
        return Vec::new();
    };
    let Some(r) = h.ctx.read_response(id).map(|r| r.rect) else {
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

/// 7 on a box: once a plan ends on a step that failed twice, nothing on
/// the page offers or mentions trying the step again: no control at any
/// Shift+Tab stop names a retry or a run of steps, nothing drawn says "Try
/// this step again", and Enter on the row's one button (the arrow) opens
/// the deploy sheet, never a new ask for step 2.
#[test]
fn on_a_box_no_retry_is_left_to_reach_once_the_plan_ends() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    let mut sent = Vec::new();
    box_step_two_asked(&b, &jar, &mut h, &mut sent);
    assert_eq!(box_step_two_broken_on_every_fix(&b, &jar, &mut h, &mut sent), 1);
    box_step_two_broken_on_every_fix(&b, &jar, &mut h, &mut sent);
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.5);
    assert!(!h.bv().instruct.busy(), "the plan ended: {}", screen_text(&h));
    let n = asked(&mut h);
    let page = screen_text(&h);
    assert!(!page.contains("Try this step again"), "{page}");
    assert!(!page.to_lowercase().contains("try again"), "{page}");
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(egui::Id::NULL)));
    h.frame(vec![]);
    let shift = |pressed| Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::SHIFT,
    };
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..80 {
        h.frame(vec![shift(true), shift(false)]);
        h.frame(vec![]);
        seen.extend(focused_keys(&h));
        let page = screen_text(&h);
        assert!(
            !has(&h, "agent run steps") && !page.contains("Try this step again"),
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
    if has(&h, "agent deploy") {
        gap_tab_onto(&mut h, "agent deploy");
        gap_tap(&mut h, egui::Key::Enter);
        sent.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.3);
    }
    assert_eq!(asked(&mut h), n, "nothing asks step 2 again");
}
