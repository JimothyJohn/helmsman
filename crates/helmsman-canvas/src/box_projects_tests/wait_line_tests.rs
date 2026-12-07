//! The wait on a box's Describe tab (Nick, 2026-12-04: the same waiting
//! line as the playground's, docs/FEATURES.md "The wait is one line and
//! the most it should take"): one `agent working` line with the clock and
//! the most it should take while an instruction runs; the clock runs on
//! through a retry and through the requests a plan makes with nothing from
//! the engineer; it starts again on Send, on the step after Apply and on
//! "Try this step again"; nothing of it is shown once nothing runs. A real
//! box on the bench, the Agent's turns scripted, page time only.

use super::*;
use crate::instruct_tests::{LAMP, follows, is_inspired};

const INSTRUCTION: &str = "add thirty-one notes before the end";

const STEPS: [&str; 3] = [
    "Add the first ten notes, note 0 to note 9, as comment lines just before the end of the program.",
    "Add the next ten notes, note 10 to note 19, as comment lines just before the end of the program.",
    "Add the last eleven notes, note 20 to note 30, as comment lines just before the end of the program.",
];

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

/// How many messages the page has sent the box's Agent.
fn asked(h: &mut Harness) -> usize {
    h.bv().chat_sent.len()
}

/// Alice's page with `line` on [`LAMP`] (9 lines: 30 s a request), the
/// Describe tab up.
fn box_page(b: &Bench, jar: &Jar) -> Harness {
    let mut h = sheet_page(b, jar, LAMP);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if !has(&h, "agent instruction") {
        h.press("tab claude");
    }
    h
}

fn send(b: &Bench, jar: &Jar, h: &mut Harness, instruction: &str) {
    h.bv().instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    settle_box(b, jar, h);
}

/// The box's Agent answers the last message with `text`, taken in by the
/// page's own frames; how many messages the page sent after it.
fn answered(b: &Bench, jar: &Jar, h: &mut Harness, text: &str) -> usize {
    let n = asked(h);
    box_answer(h, text);
    settle_box(b, jar, h);
    h.wait(0.2);
    settle_box(b, jar, h);
    asked(h) - n
}

/// Page time passes with the request in flight.
fn later(h: &mut Harness, secs: f64) {
    h.time += secs;
    h.frame(vec![]);
    h.wait(0.2);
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

/// The one waiting line: its words, the seconds since the wait began and
/// the bound it shows (`None` once past it).
fn clock_of(h: &Harness) -> (String, u64, Option<u64>) {
    let n = h
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k == "agent working")
        .count();
    assert_eq!(n, 1, "one waiting line: {}", screen_text(h));
    let line = squash(&text_in(h, "agent working"));
    let parts: Vec<&str> = line.split(" · ").collect();
    assert!(
        parts.len() >= 2,
        "the line carries the clock: {line:?} on {}",
        screen_text(h)
    );
    let most = parts.get(2).and_then(|p| p.strip_prefix("up to ")).map(secs_of);
    (parts[0].to_string(), secs_of(parts[1]), most)
}

/// Nothing waits: no line, no clock, no bound anywhere on the page.
fn assert_nothing_waits(h: &Harness, when: &str) {
    assert!(!has(h, "agent working"), "{when}: {}", screen_text(h));
    let page = screen_text(h);
    assert!(
        !page.contains(" · up to ") && !page.contains(" expected"),
        "{when}: no clock left on the page: {page}"
    );
}

/// The line, the clock and the bound while one go runs: 30 s for the
/// 9-line file, counting page time, "longer than the 30 s expected" once
/// past it; nothing once the answer is held.
#[test]
fn on_a_box_the_describe_tab_waits_in_one_line_with_the_clock_and_the_bound() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    assert_nothing_waits(&h, "before Send");
    send(&b, &jar, &mut h, "invert the lamp");
    let (words, secs, most) = clock_of(&h);
    assert!(is_inspired(&words, ""), "an inspired line, one go: {words:?}");
    assert!(secs <= 1, "the clock starts on Send: {secs}");
    assert_eq!(most, Some(30), "one request on a 9-line file");
    later(&mut h, 7.0);
    let (_, secs, most) = clock_of(&h);
    assert!((7..=8).contains(&secs), "page time: {secs}");
    assert_eq!(most, Some(30));
    later(&mut h, 25.0);
    let line = squash(&text_in(&h, "agent working"));
    assert!(
        line.ends_with("longer than the 30 s expected"),
        "past the bound: {line:?}"
    );
    assert!(
        crate::instruct::INSPIRED
            .iter()
            .any(|l| line.starts_with(&format!("{l} · 32 s"))),
        "an inspired line, one go (no step count), then the clock: {line:?}"
    );
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    for _ in 0..3 {
        let more = answered(&b, &jar, &mut h, &answer(&inverted));
        if more == 0 {
            break;
        }
    }
    assert!(
        h.bv().instruct.pending.is_some(),
        "held: {:?}",
        h.bv().instruct.outcome
    );
    assert_nothing_waits(&h, "the answer held");
}

/// A retry is the same wait: the clock runs on from Send, against the
/// same bound, and the line says what it is fixing.
#[test]
fn on_a_box_the_clock_runs_on_through_a_retry() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    send(&b, &jar, &mut h, "comment it");
    later(&mut h, 4.0);
    let broken = format!(
        "Why: a comment.\n\n```st\nPROGRAM lamp_p\nlamp := ;\nEND_PROGRAM\n```\n\n{}",
        follows()
    );
    assert_eq!(answered(&b, &jar, &mut h, &broken), 1, "a retry goes out");
    let (words, secs, most) = clock_of(&h);
    assert_eq!(words, "Fixing what failed, try 2 of 3");
    assert!((4..=5).contains(&secs), "the clock runs on from Send: {secs}");
    assert_eq!(most, Some(30), "a retry does not move the bound");
}

/// An answer over the cap is asked again in steps with nothing typed,
/// and the plan and step 1 after it are the same wait: the clock runs on
/// from Send through them, and with every request back fast the bound
/// never rises.
#[test]
fn on_a_box_the_clock_runs_on_through_the_requests_a_plan_makes_by_itself() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    send(&b, &jar, &mut h, INSTRUCTION);
    let (_, _, one_go) = clock_of(&h);
    let one_go = one_go.expect("a bound");
    later(&mut h, 6.0);
    assert_eq!(
        answered(&b, &jar, &mut h, &answer(&noted(31))),
        1,
        "over the cap: a plan is asked for"
    );
    let (words, secs, planning) = clock_of(&h);
    assert_eq!(words, "Working out the steps");
    assert!(secs >= 6, "the clock is kept, not back at 0 s: {secs}");
    let planning = planning.expect("a bound");
    later(&mut h, 6.0);
    assert_eq!(
        answered(&b, &jar, &mut h, &plan(&STEPS)),
        1,
        "then step 1, no click"
    );
    let (words, secs, step_one) = clock_of(&h);
    assert!(is_inspired(&words, ", step 1 of 3"), "{words:?}");
    assert!(secs >= 12, "one wait from Send: {secs}");
    let step_one = step_one.expect("a bound");
    assert!(
        planning <= one_go + 6 + 15 + 1 && step_one <= planning,
        "fast answers never raise the bound: one go {one_go}, planning {planning}, step 1 {step_one}"
    );
    assert!(!has(&h, "agent plan steps"), "no list while it runs");
}

/// The clock starts again on Send (a new instruction after a plan), on
/// each step asked once the one before is saved, and on "Try this step
/// again".
#[test]
fn on_a_box_the_clock_starts_again_on_send_on_the_next_step_and_on_try_again() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar);
    send(&b, &jar, &mut h, INSTRUCTION);
    assert_eq!(answered(&b, &jar, &mut h, &answer(&noted(31))), 1);
    assert_eq!(answered(&b, &jar, &mut h, &plan(&STEPS)), 1);
    later(&mut h, 9.0);
    // Step 1 saved as it comes (Nick, 2026-12-05), then step 2 asked.
    assert_eq!(
        answered(&b, &jar, &mut h, &answer(&noted(10))),
        1,
        "step 1 saved, step 2 asked"
    );
    let (words, secs, most) = clock_of(&h);
    assert!(is_inspired(&words, ", step 2 of 3"), "{words:?}");
    assert!(secs <= 1, "the clock starts again with step 2: {secs}");
    assert!(most.is_some());
    // Step 2 fails its checks on every try: paused. (A checked answer over
    // the cap whose split is the one step is held whole, not paused (Nick,
    // 2026-12-04), and on a box a step that runs out of room is not split:
    // docs/FEATURES.md, the steps row.)
    // (Its error names an unknown variable: a compiler's "expected ..."
    // would read as a clock left on the page.)
    let broken = format!(
        "Why: a comment.\n\n```st\nPROGRAM lamp_p\nlamp := ghost;\nEND_PROGRAM\n```\n\n{}",
        follows()
    );
    assert_eq!(answered(&b, &jar, &mut h, &broken), 1, "try 2");
    assert_eq!(answered(&b, &jar, &mut h, &broken), 1, "try 3");
    assert_eq!(answered(&b, &jar, &mut h, &broken), 0, "no more tries");
    assert!(has(&h, "agent run steps"), "paused: {}", screen_text(&h));
    assert_nothing_waits(&h, "paused");
    later(&mut h, 30.0);
    h.press("agent run steps");
    settle_box(&b, &jar, &mut h);
    h.wait(0.2);
    let (words, secs, most) = clock_of(&h);
    assert!(is_inspired(&words, ", step 2 of 3"), "{words:?}");
    assert!(secs <= 1, "Try this step again starts the clock again: {secs}");
    assert!(most.is_some());
    // Step 2 saved, step 3 asked: the clock starts again with it.
    later(&mut h, 20.0);
    assert_eq!(answered(&b, &jar, &mut h, &answer(&noted(20))), 1);
    let (words, secs, _) = clock_of(&h);
    assert!(is_inspired(&words, ", step 3 of 3"), "{words:?}");
    assert!(secs <= 1, "the clock starts again with step 3: {secs}");
    // The plan done; a new instruction on Send, a minute later: from 0.
    assert_eq!(answered(&b, &jar, &mut h, &answer(&noted(31))), 0);
    assert_nothing_waits(&h, "the plan done");
    later(&mut h, 60.0);
    send(&b, &jar, &mut h, "invert the lamp");
    let (words, secs, most) = clock_of(&h);
    assert!(is_inspired(&words, ""), "{words:?}");
    assert!(secs <= 1, "Send starts the clock again: {secs}");
    assert!(most.is_some());
}

/// The panel's line moves as the wait goes on (Nick, 2026-12-05: "make it
/// seem like you're moving heaven and earth"): one inspired line, the
/// same for the same instruction on every run, a new one after 4 s of
/// page time, with the clock still beside it.
#[test]
fn on_a_box_the_waiting_line_moves_on_every_four_seconds_and_starts_the_same_each_run() {
    let first_line = |instruction: &str| {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar);
        send(&b, &jar, &mut h, instruction);
        let (words, _, _) = clock_of(&h);
        (words, b, jar, h)
    };
    let (a, _b, _jar, mut h) = first_line("invert the lamp");
    assert!(is_inspired(&a, ""), "{a:?}");
    let (again, ..) = first_line("invert the lamp");
    assert_eq!(a, again, "the same instruction starts on the same line");
    later(&mut h, 1.0);
    let (still, ..) = clock_of(&h);
    assert_eq!(a, still, "a line stands for 4 s");
    let mut seen = vec![a.clone()];
    for _ in 0..5 {
        later(&mut h, 4.0);
        let (words, secs, most) = clock_of(&h);
        assert!(is_inspired(&words, ""), "{words:?}");
        assert!(secs >= 5 && most.is_some(), "the clock stays beside it: {secs}");
        assert_ne!(&words, seen.last().unwrap(), "a new line every 4 s");
        seen.push(words);
    }
    let starts: std::collections::HashSet<String> = [
        "invert the lamp",
        "comment it",
        "start the pump",
        "stop the belt",
        "add a timer",
    ]
    .iter()
    .map(|i| first_line(i).0)
    .collect();
    assert!(
        starts.len() > 1,
        "different instructions start differently: {starts:?}"
    );
}
