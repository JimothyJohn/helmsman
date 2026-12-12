//! Show Changes in the simulation (docs/UI.md "Show Changes", Nick
//! 2026-11-27): a described change is held, never written on arrival;
//! Show Changes puts it on screen while the current program runs on;
//! Apply writes it, Discard drops it; one step is small. Driven through
//! the page as a person meets it, the Agent's answers scripted.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::rc::Rc;

use eframe::egui::Event;
use helmsman_iec::Value;

use super::{App, Harness};
use crate::instruct_tests::{FOLLOWS, LAMP, follows, reply};
use crate::playground_view::PlaygroundView;
use crate::scope::Files;

/// A projects store whose text the test can read: what the page saved.
#[derive(Clone, Default)]
struct Store(Rc<RefCell<Option<String>>>);

impl crate::sim_projects::Storage for Store {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.borrow().clone())
    }
    fn save(&mut self, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.to_string());
        Ok(())
    }
}

/// The page on project `mine` (`main.st` is `main`, its requirement test
/// beside it), the Describe tab up, start pressed and the lamp lit.
fn page_with(main: &str) -> (Harness, Store) {
    page_of(&[("main.st", main), ("test_lamp.st", FOLLOWS)])
}

/// The page on project `mine` made of `files` (the first is the one
/// open), the Describe tab up.
fn page_of(files: &[(&str, &str)]) -> (Harness, Store) {
    let store = Store::default();
    let mut v = PlaygroundView::with_storage(Box::new(store.clone()));
    v.chat.receive(crate::claude::Incoming::Proxy(true));
    v.proj.create("mine", None);
    let (open, text) = files[0];
    v.proj.files.insert(open.into(), text.into());
    for (name, text) in &files[1..] {
        v.proj.add_file(name, (*text).into());
    }
    v.proj.save();
    v.open_project("mine");
    v.proj.open_file(open);
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    if !h.has("agent instruction") {
        h.press("tab claude");
    }
    h.wait(0.2);
    (h, store)
}

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

/// The instruction of the change held, if one is.
fn held_instruction(h: &mut Harness) -> Option<String> {
    sim(h)
        .instruct
        .pending
        .as_ref()
        .map(|p| p.apply.instruction.clone())
}

fn main_st(h: &Harness) -> String {
    h.app.sim.as_ref().unwrap().proj.files["main.st"].clone()
}

/// Types `instruction`, presses Send, and the Agent answers with `code`
/// (the whole file) and a scenario that holds on it.
fn ask(h: &mut Harness, instruction: &str, code: &str, scenario: &str) {
    sim(h).instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    let answer = format!("Why: as asked.\n\n```st\n{code}```\n\n{scenario}");
    // Answered the same each time it is sent back, as `instruct` does,
    // until it asks nothing more.
    for _ in 0..5 {
        let n = sim(h).link.sent.len();
        reply(sim(h), &answer);
        h.wait(0.2);
        if !sim(h).instruct.busy() || sim(h).link.sent.len() == n {
            return;
        }
    }
    panic!("the instruction never settled: {:?}", sim(h).instruct.outcome);
}

/// The text the last frame drew inside the control `key`.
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
    out
}

/// The lamp, inverted: what the scripted Agent proposes in most of these.
fn inverted() -> String {
    LAMP.replace("lamp := start;", "lamp := NOT start;")
}

/// A scenario that fails on [`LAMP`] and holds on [`inverted`].
fn lamp_inverted() -> String {
    "```st scenario\n(* The lamp is off while start is pressed. *)\nPROGRAM test_lamp_inverted\nVAR_INPUT\n  lamp : BOOL;\nEND_VAR\nVAR_OUTPUT\n  start : BOOL;\n  done : BOOL;\nEND_VAR\nVAR\n  n : INT;\n  lamp_off : ASSERT;\nEND_VAR\nstart := TRUE;\nn := n + 1;\nIF n > 3 THEN\n  lamp_off(COND := NOT lamp);\n  done := TRUE;\nEND_IF;\nEND_PROGRAM\n```\n".into()
}

/// What the simulation runs, and the lamp it drives (start is not
/// pressed: [`LAMP`] keeps it off, [`inverted`] on).
fn running(h: &mut Harness) -> (Option<String>, Option<Value>) {
    h.wait(0.3);
    let v = sim(h);
    (
        v.session.build.as_ref().map(|b| b.src.clone()),
        v.session.value("lamp"),
    )
}

/// The page with a change held: `mine` on [`LAMP`], asked to invert the
/// lamp, answered with [`inverted`].
fn held() -> (Harness, Store) {
    let (mut h, store) = page_with(LAMP);
    assert_eq!(running(&mut h), (Some(LAMP.into()), Some(Value::Bool(false))));
    ask(&mut h, "invert the lamp", &inverted(), &lamp_inverted());
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    (h, store)
}

/// Docs/UI.md "Show Changes": a green answer is held, never written on
/// arrival: nothing is written, saved, run or deployed; the tab shows its
/// size and the outputs it changes by name, then Show Changes and Discard,
/// the green arrow by Send applying it (Nick 2026-12-05). The arrow writes
/// it as Apply did, one revision that runs at once. A reload drops what
/// was held.
#[test]
fn a_green_answer_is_held_and_nothing_is_written_saved_or_run_until_apply() {
    let (mut h, store) = page_with(LAMP);
    let saved = store.0.borrow().clone();
    let revs = sim(&mut h).proj.revisions().len();
    assert_eq!(running(&mut h), (Some(LAMP.into()), Some(Value::Bool(false))));
    ask(&mut h, "invert the lamp", &inverted(), &lamp_inverted());

    // Held: the file, the store, the history and the scan are as they were.
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    assert_eq!(main_st(&h), LAMP, "nothing written");
    assert!(!sim(&mut h).proj.dirty(), "nothing unsaved either");
    assert_eq!(*store.0.borrow(), saved, "nothing saved");
    assert_eq!(sim(&mut h).proj.revisions().len(), revs, "no revision");
    assert_eq!(
        running(&mut h),
        (Some(LAMP.into()), Some(Value::Bool(false))),
        "the current program runs on, the lamp still off"
    );
    for k in [
        "agent pending",
        "agent pending size",
        "agent pending outputs",
        "agent show changes",
        "agent discard",
        "agent deploy",
    ] {
        assert!(h.has(k), "{k} in the tab");
    }
    // The green arrow applies it; no Apply tick beside it and no Send
    // with it (docs/UI.md, Nick 2026-12-05: "even having 2 to me is tacky").
    assert!(!h.has("agent apply"), "no Apply tick while the arrow can apply");
    assert!(!h.has("agent send"), "the arrow, not Send");
    let size = text_of(&h, "agent pending size");
    assert!(
        size.contains("2 blocks") || size.contains("1 block"),
        "its size in blocks: {size}"
    );
    assert!(size.contains("2 lines"), "and lines: {size}");
    let outputs = text_of(&h, "agent pending outputs");
    assert!(
        outputs.contains("LAMP"),
        "the output it switches by name: {outputs}"
    );
    assert!(
        !h.has("agent pending refusal"),
        "a small named change may be applied"
    );

    // A reload drops it: the page read back from the store has the file as
    // it was and nothing held.
    {
        let mut again = PlaygroundView::with_storage(Box::new(store.clone()));
        again.open_project("mine");
        assert_eq!(again.proj.files["main.st"], LAMP);
        assert!(again.instruct.pending.is_none());
    }

    // Apply: written, saved, one revision, run at once.
    h.apply_by_arrow();
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none());
    assert_eq!(main_st(&h), inverted());
    assert!(!sim(&mut h).proj.dirty(), "saved");
    assert_ne!(*store.0.borrow(), saved, "the store has it");
    assert_eq!(sim(&mut h).proj.revisions().len(), revs + 1, "one revision");
    assert_eq!(
        running(&mut h),
        (Some(inverted()), Some(Value::Bool(true))),
        "the change runs at once"
    );
}

/// Every piece of text the last frame drew, one a line.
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
    out
}

/// The lines drawn with the pointer over Send (its tip) that hold
/// "replac", in lower case.
fn send_tip_replaces(h: &mut Harness) -> Vec<String> {
    let at = h.rect("agent send").center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.5);
    screen_text(h)
        .to_lowercase()
        .lines()
        .filter(|l| l.contains("replac"))
        .map(str::to_string)
        .collect()
}

/// What a request body asks in its messages (the system prompt left
/// out): every string in them, JSON read and the tags' escapes undone.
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

/// What the last request the page sent asks ([`said`]).
fn asked_last(h: &mut Harness) -> String {
    let (_, req) = sim(h).link.sent.last().cloned().expect("a request");
    said(&req.body)
}

/// `text` with every run of white space one space.
fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of the text drawn in `key` worth looking for elsewhere: with
/// a letter in them and more than a glyph.
fn words_in(h: &Harness, key: &str) -> Vec<String> {
    text_of(h, key)
        .lines()
        .map(squash)
        .filter(|l| l.chars().filter(char::is_ascii_alphabetic).count() >= 4)
        .collect()
}

/// Sends `instruction` with Send, as a person presses it, and answers
/// every request it makes with `answer` until it settles.
fn send_and_answer(h: &mut Harness, instruction: &str, answer: &str) {
    sim(h).instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    answer_until_settled(h, answer);
}

/// Answers every request in flight with `answer` until the run settles.
fn answer_until_settled(h: &mut Harness, answer: &str) {
    for _ in 0..5 {
        if !sim(h).instruct.busy() {
            return;
        }
        let n = sim(h).link.sent.len();
        reply(sim(h), answer);
        h.wait(0.2);
        if !sim(h).instruct.busy() || sim(h).link.sent.len() == n {
            return;
        }
    }
    panic!("the instruction never settled: {:?}", sim(h).instruct.outcome);
}

/// The entry a request carries for the held change that `instruction`
/// made, in lower case: the line that names it and the lines after it, up
/// to the next entry (`- `), a closing tag or a blank line.
fn held_entry(asked: &str, instruction: &str) -> String {
    let low = asked.to_lowercase();
    let lines: Vec<&str> = low.lines().collect();
    let Some(at) = lines.iter().position(|l| l.contains(instruction)) else {
        return String::new();
    };
    let mut out = vec![lines[at]];
    for l in &lines[at + 1..] {
        let t = l.trim_start();
        if t.is_empty() || t.starts_with("- ") || t.starts_with("</") || t.starts_with('<') {
            break;
        }
        out.push(l);
    }
    out.join("\n")
}

/// The entry for the held change says it was proposed and not applied,
/// and puts nothing the page wrote in the model's mouth: no "You
/// answered:", no "nothing was changed" as though the model declined.
fn assert_held_entry(asked: &str, instruction: &str, way: &str) {
    let entry = held_entry(asked, instruction);
    assert!(
        !entry.is_empty(),
        "{way}: the request carries the instruction {instruction:?} of the held change: {asked}"
    );
    assert!(
        entry.contains("propos") && entry.contains("not applied"),
        "{way}: the entry says it was proposed and not applied: {entry:?}"
    );
    assert!(
        !entry.contains("you answered"),
        "{way}: the entry does not say the model answered what the page wrote: {entry:?}"
    );
    assert!(
        !entry.contains("nothing was changed"),
        "{way}: the entry does not say nothing was changed as if the model declined: {entry:?}"
    );
}

/// Docs/UI.md "Show Changes" (Nick, 2026-11-29: the held proposal was
/// lost when the engineer had to Discard it to say more; he wants to "add
/// on top"): with a change held, Send is on and its tip says a new change
/// will replace the held one. Send (or Enter) sends the new instruction
/// and the request carries the held change: the instruction that made
/// it, and that it was proposed and not applied. The held change stays
/// held while the answer comes; the new change, once answered, takes its
/// place, and Apply writes that one.
#[test]
fn send_with_a_change_held_replaces_it_and_the_request_carries_it() {
    use crate::instruct_tests::st;
    use crate::verify_tests::commented;

    // The same instruction with nothing held before it, for comparison.
    let (mut fresh, _) = page_with(LAMP);
    let tip_fresh = send_tip_replaces(&mut fresh);
    sim(&mut fresh).instruct.draft = "comment it".into();
    fresh.press("agent send");
    fresh.frame(vec![]);
    let plain = asked_last(&mut fresh).to_lowercase();
    assert!(
        !plain.contains("invert the lamp") && !plain.contains("not applied"),
        "nothing held, nothing carried: {plain}"
    );

    for enter in [false, true] {
        let way = if enter { "Enter" } else { "Send" };
        let (mut h, _) = held();
        let n = sim(&mut h).link.sent.len();
        sim(&mut h).instruct.draft = "comment it".into();
        h.frame(vec![]);
        assert!(h.has("agent send"), "{way}: Send is on screen with a change held");
        assert_eq!(
            sim(&mut h).instruct.refusal(),
            None,
            "{way}: a held change does not stop the instruction"
        );
        let tip: Vec<String> = send_tip_replaces(&mut h)
            .into_iter()
            .filter(|l| !tip_fresh.contains(l))
            .collect();
        assert!(
            !h.drew("Apply or Discard the change first"),
            "{way}: the old reason is gone"
        );
        assert!(
            !tip.is_empty(),
            "{way}: Send's tip says that sending replaces the held change: {:?}",
            screen_text(&h)
        );
        if enter {
            let field = h.rect("agent instruction");
            h.click(field.center());
            h.key(eframe::egui::Modifiers::NONE, eframe::egui::Key::Enter);
        } else {
            h.press("agent send");
        }
        h.frame(vec![]);
        assert_eq!(
            sim(&mut h).link.sent.len(),
            n + 1,
            "{way}: the instruction is sent with a change held: {:?}",
            sim(&mut h).instruct.outcome
        );
        assert_eq!(
            held_instruction(&mut h).as_deref(),
            Some("invert the lamp"),
            "{way}: the held change stays held until a new change takes its place"
        );
        assert_eq!(main_st(&h), LAMP, "{way}: nothing of it written");
        let asked = asked_last(&mut h).to_lowercase();
        assert!(asked.contains("comment it"), "{way}: {asked}");
        assert_held_entry(&asked, "invert the lamp", way);

        // Answered: the new change is held in the old one's place.
        answer_until_settled(&mut h, &st(&commented()));
        let p = sim(&mut h)
            .instruct
            .pending
            .as_ref()
            .map(|p| p.apply.instruction.clone());
        assert_eq!(
            p.as_deref(),
            Some("comment it"),
            "{way}: the new change is held: {:?}",
            sim(&mut h).instruct.outcome
        );
        assert_eq!(main_st(&h), LAMP);
        h.apply_by_arrow();
        h.wait(0.2);
        assert_eq!(main_st(&h), commented(), "{way}: Apply writes the new change");
    }
}

// Dropped 2026-12-02 (too-big-advance): "a held change past the cap goes
// with the next instruction with its refusal". A change over the cap is no
// longer held refused: it goes on in steps with nothing typed (docs/UI.md
// "One step is small", Nick 2026-12-02), so no page path holds a refusal
// to carry. The warning half is pinned by the test below.

/// A held change with an output the instruction does not name: the next
/// instruction carries the warning the tab showed for it.
#[test]
fn a_held_change_with_a_warning_goes_with_the_next_instruction_with_it() {
    let (mut h, _) = page_with(TWO);
    ask(&mut h, "run it faster with start", &faster(), &follows());
    assert!(
        h.has("agent pending warning"),
        "the unnamed output is a warning: {:?}",
        sim(&mut h).instruct.outcome
    );
    let warning = words_in(&h, "agent pending warning");
    assert!(!warning.is_empty(), "the warning has words");
    let n = sim(&mut h).link.sent.len();
    send_and_answer(&mut h, "and only while start is held", &faster_answer());
    assert!(
        sim(&mut h).link.sent.len() > n,
        "sent: {:?}",
        sim(&mut h).instruct.outcome
    );
    let first = sim(&mut h).link.sent[n].1.body.clone();
    assert_held_entry(&said(&first), "run it faster with start", "with a warning");
    let asked = squash(&said(&first));
    assert!(asked.contains("run it faster with start"), "{asked}");
    for line in &warning {
        assert!(
            asked.contains(line.as_str()),
            "the warning {line:?} goes with it: {asked}"
        );
    }
}

/// With a change held, an instruction that is empty, only white space or
/// too long is still refused as before, and the refused Send leaves the
/// held change where it was.
#[test]
fn a_refused_send_leaves_the_held_change_held() {
    let (mut h, _) = held();
    let n = sim(&mut h).link.sent.len();
    for (draft, why) in [
        (String::new(), "Type an instruction first."),
        (" \n\t  ".to_string(), "Type an instruction first."),
        ("x".repeat(crate::instruct::MAX_INSTRUCTION + 1), "at most"),
    ] {
        sim(&mut h).instruct.draft.clone_from(&draft);
        h.frame(vec![]);
        let refusal = sim(&mut h).instruct.refusal();
        assert!(
            refusal.as_deref().is_some_and(|r| r.contains(why)),
            "{} chars: {refusal:?}",
            draft.len()
        );
        sim(&mut h).send_instruction(&eframe::egui::Context::default());
        h.frame(vec![]);
        assert_eq!(
            sim(&mut h).link.sent.len(),
            n,
            "{} chars: nothing sent",
            draft.len()
        );
        assert!(
            sim(&mut h).instruct.pending.is_some(),
            "{} chars: the held change stays held",
            draft.len()
        );
    }
    assert_eq!(main_st(&h), LAMP);
}

/// Show Changes: the proposed file in the Code tab, read-only and marked
/// as a diff; the proposed diagram on the canvas under the banner; the
/// machine runs the current program the whole time. Show current goes
/// back, and Apply on the banner writes it as the tab's does.
#[test]
fn show_changes_draws_the_proposal_while_the_current_program_runs_on() {
    let (mut h, store) = held();
    let saved = store.0.borrow().clone();
    h.press("agent show changes");
    h.app.chrome.show_code();
    h.wait(0.3);
    for k in [
        "changes banner",
        "changes show current",
        "changes apply",
        "changes discard",
        "st proposed",
    ] {
        assert!(h.has(k), "{k} on screen");
    }
    assert!(
        h.drew(crate::change_ui::BANNER),
        "the banner says the machine runs the current program"
    );
    assert!(
        h.drew("Proposed change, not applied: the machine runs the current program"),
        "in the spec's words"
    );
    assert!(h.drew("lamp := NOT start;"), "the proposed line is on screen");
    // The machine runs the current program while the proposal is shown.
    let scans = sim(&mut h).session.scans;
    assert_eq!(
        running(&mut h),
        (Some(LAMP.into()), Some(Value::Bool(false))),
        "the old program drives the lamp"
    );
    assert!(sim(&mut h).session.scans > scans, "and it keeps scanning");
    assert_eq!(main_st(&h), LAMP);
    assert_eq!(*store.0.borrow(), saved);

    // Read-only: typing into the proposed file changes nothing.
    let at = h.rect("st proposed").center();
    h.click(at);
    h.frame(vec![Event::Text("zzz".into())]);
    h.wait(0.1);
    assert_eq!(main_st(&h), LAMP, "the file is untouched");
    assert!(!h.drew("zzz"), "nothing typed lands in the proposal");
    // The tab's Apply lands exactly what was shown.
    h.apply_by_arrow();
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none());
    assert!(
        !h.has("changes banner") && !h.has("st proposed"),
        "the banner goes with it"
    );
    assert_eq!(main_st(&h), inverted());
    assert_eq!(running(&mut h), (Some(inverted()), Some(Value::Bool(true))));
}

/// The banner's own buttons answer a click where they are drawn: Show
/// current goes back to the current file (still held), Apply writes the
/// change as the tab's does, Discard drops it. Nothing else on the canvas
/// (the run controls float there) takes the click.
#[test]
fn the_banners_show_current_apply_and_discard_answer_a_click() {
    let (mut h, store) = held();
    let saved = store.0.borrow().clone();
    h.press("agent show changes");
    h.app.chrome.show_code();
    h.wait(0.3);
    for k in ["changes show current", "changes apply", "changes discard"] {
        let r = h.rect(k);
        let over: Vec<&String> = h
            .app
            .chrome
            .hits
            .iter()
            .filter(|(o, b)| {
                o != k && !o.starts_with("changes") && b.intersects(r.shrink(1.0)) && b.area() < 200_000.0
            })
            .map(|(o, _)| o)
            .collect();
        assert!(over.is_empty(), "{k} {r:?} is under {over:?}");
    }
    // Show current: the file as it is, no banner, still held.
    h.press("changes show current");
    h.wait(0.2);
    assert!(
        !h.has("changes banner") && !h.has("st proposed"),
        "back to the current file"
    );
    assert!(sim(&mut h).instruct.pending.is_some(), "still held");
    assert_eq!(main_st(&h), LAMP);

    // Shown again, the banner's Discard drops it and changes nothing.
    h.press("agent show changes");
    h.wait(0.2);
    h.press("changes discard");
    h.wait(0.2);
    assert!(
        sim(&mut h).instruct.pending.is_none(),
        "the banner's Discard drops it"
    );
    assert_eq!(main_st(&h).as_bytes(), LAMP.as_bytes());
    assert_eq!(*store.0.borrow(), saved);
    // A change held and shown again: the banner's Apply writes it.
    ask(&mut h, "invert the lamp", &inverted(), &lamp_inverted());
    h.press("agent show changes");
    h.wait(0.2);
    h.press("changes apply");
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none());
    assert!(!h.has("changes banner"), "the banner goes with it");
    assert_eq!(main_st(&h), inverted());
    assert_eq!(running(&mut h), (Some(inverted()), Some(Value::Bool(true))));
}

/// Discard in the tab, the change shown or not, drops the held change and changes
/// nothing: the file byte for byte, the store, the history, the scan; and
/// Send works again.
#[test]
fn discard_from_the_tab_shown_or_not_leaves_everything_as_it_was() {
    // The banner's Discard: `the_banners_show_current_apply_and_discard_answer_a_click`.
    for (shown, key) in [(false, "agent discard"), (true, "agent discard")] {
        let (mut h, store) = held();
        let saved = store.0.borrow().clone();
        let revs = sim(&mut h).proj.revisions().len();
        let files = sim(&mut h).proj.files.clone();
        if shown {
            h.press("agent show changes");
            h.wait(0.2);
        }
        h.press(key);
        h.wait(0.2);
        assert!(sim(&mut h).instruct.pending.is_none(), "{key}: dropped");
        assert_eq!(sim(&mut h).proj.files, files, "{key}: every file byte for byte");
        assert_eq!(main_st(&h).as_bytes(), LAMP.as_bytes());
        assert_eq!(*store.0.borrow(), saved, "{key}: nothing saved");
        assert_eq!(sim(&mut h).proj.revisions().len(), revs, "{key}: no revision");
        assert!(!h.has("changes banner"), "{key}: no banner");
        assert_eq!(running(&mut h), (Some(LAMP.into()), Some(Value::Bool(false))));
        // Send is on again.
        let n = sim(&mut h).link.sent.len();
        sim(&mut h).instruct.draft = "comment it".into();
        // Typed: the row's one button is Send again.
        h.frame(vec![]);
        h.press("agent send");
        h.frame(vec![]);
        assert_eq!(sim(&mut h).link.sent.len(), n + 1, "{key}: Send works again");
    }
}

/// Apply refuses when the file changed since Send: an edit by hand,
/// saved or not, is never written over.
#[test]
fn apply_after_an_edit_by_hand_since_send_is_refused_and_writes_nothing() {
    for save in [false, true] {
        let (mut h, store) = held();
        let edited = format!("{LAMP}(* mine *)\n");
        {
            let v = sim(&mut h);
            v.proj.current_text_mut().unwrap().clone_from(&edited);
            if save {
                v.proj.save();
            }
        }
        h.wait(0.2);
        let saved = store.0.borrow().clone();
        let revs = sim(&mut h).proj.revisions().len();
        h.apply_by_arrow();
        h.wait(0.2);
        assert_eq!(main_st(&h), edited, "saved={save}: the edit stands");
        assert!(
            !main_st(&h).contains("NOT start"),
            "saved={save}: nothing of the change"
        );
        assert_eq!(*store.0.borrow(), saved, "saved={save}: nothing saved");
        assert_eq!(
            sim(&mut h).proj.revisions().len(),
            revs,
            "saved={save}: no revision"
        );
    }
}

/// `n` flags, each read from start: two blocks and two lines each, in a
/// VAR block of its own (two lines more).
fn flags(n: usize) -> (String, String) {
    let decl = (0..n).fold(String::new(), |mut s, k| {
        let _ = writeln!(s, "  x{k} : BOOL;");
        s
    });
    let body = (0..n).fold(String::new(), |mut s, k| {
        let _ = writeln!(s, "x{k} := start;");
        s
    });
    (decl, body)
}

/// [`LAMP`] with `decl` in a VAR block, `body` after the lamp's line and
/// `notes` comment lines before `END_PROGRAM`.
fn grown(decl: &str, body: &str, notes: usize) -> String {
    let notes = (0..notes).fold(String::new(), |mut s, k| {
        let _ = writeln!(s, "(* note {k} *)");
        s
    });
    let vars = if decl.is_empty() {
        String::new()
    } else {
        format!("VAR\n{decl}END_VAR\n")
    };
    LAMP.replace("VAR_OUTPUT\n", &format!("{vars}VAR_OUTPUT\n"))
        .replace("lamp := start;\n", &format!("lamp := start;\n{body}"))
        .replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"))
}

/// Types `instruction`, presses Send, and the Agent answers once with
/// `answer`. How many requests the page sent after that answer, with
/// nothing more typed.
fn ask_once(h: &mut Harness, instruction: &str, answer: &str) -> usize {
    sim(h).instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    let n = sim(h).link.sent.len();
    reply(sim(h), answer);
    h.wait(0.2);
    sim(h).link.sent.len() - n
}

/// An answer that passes its checks with `code` (the whole file) and
/// `scenario`; `unchanged` says the lamp does as before, for a change of
/// flags and notes the scenario cannot tell from the old file.
fn green(code: &str, scenario: &str, unchanged: bool) -> String {
    let keep = if unchanged {
        "\nUnchanged behaviour: only flags and notes are added, the lamp does as before."
    } else {
        ""
    };
    format!("Why: as asked.{keep}\n\n```st\n{code}```\n\n{scenario}")
}

/// After an answer over the cap (`more` requests followed it): it goes on
/// in steps (docs/UI.md "One step is small", Nick 2026-12-02). Nothing is
/// held, refused or written, nobody is told to ask for a part, and the
/// page asked for a plan by itself; answered with a plan of two, it asks
/// for step 1 of 2 with no click.
fn assert_goes_in_steps(
    h: &mut Harness,
    more: usize,
    before: &str,
    store: &Store,
    saved: Option<&str>,
    case: &str,
) {
    assert_eq!(
        more,
        1,
        "{case}: one request by itself after the answer: {:?}",
        sim(h).instruct.outcome
    );
    assert!(
        sim(h).instruct.pending.is_none(),
        "{case}: nothing held in one go"
    );
    assert!(!h.has("agent pending refusal"), "{case}: no refusal");
    assert!(
        !h.drew("Too big for one step") && !h.drew("Ask for part of it"),
        "{case}: nobody is told to ask for a part"
    );
    assert_eq!(main_st(h), before, "{case}: nothing written");
    assert_eq!(store.0.borrow().as_deref(), saved, "{case}: nothing saved");
    let n = sim(h).link.sent.len();
    reply(sim(h), "1. Add the first half.\n2. Add the second half.\n");
    h.wait(0.2);
    assert_eq!(
        sim(h).link.sent.len(),
        n + 1,
        "{case}: the first request was for a plan, and step 1 follows it: {:?}",
        sim(h).instruct.outcome
    );
    let asked = asked_last(h);
    assert!(asked.contains("Step 1 of 2"), "{case}: {asked}");
    assert_eq!(main_st(h), before, "{case}: still nothing written");
}

/// One step is at most 8 blocks or 30 lines (docs/UI.md "Show Changes",
/// "One step is small"): exactly 8 blocks and exactly 30 lines are held,
/// show their size and apply; 9 blocks or 31 lines go on in steps with
/// nothing typed (Nick, 2026-12-02), where they used to be held with
/// Apply off and "Too big for one step ... Ask for part of it."
#[test]
fn exactly_eight_blocks_and_thirty_lines_apply_nine_or_thirty_one_go_in_steps() {
    let (decl4, body4) = flags(4);
    let nine = (format!("{decl4}  y : BOOL;\n"), format!("{body4}y := x0;\n"));
    // (file, blocks, lines, within one step)
    let cases: Vec<(String, usize, usize, bool)> = vec![
        // 4 flags: 8 blocks, 10 lines; 20 notes more: 30 lines.
        (grown(&decl4, &body4, 20), 8, 30, true),
        (grown(&decl4, &body4, 0), 8, 10, true),
        (grown(&nine.0, &nine.1, 0), 9, 12, false),
        (grown("", "", 30), 0, 30, true),
        (grown("", "", 31), 0, 31, false),
        (grown(&decl4, &body4, 21), 8, 31, false),
    ];
    for (code, blocks, lines, ok) in cases {
        let case = format!("{blocks} blocks, {lines} lines");
        let (mut h, store) = page_with(LAMP);
        let saved = store.0.borrow().clone();
        let more = ask_once(&mut h, "add the flags and notes", &green(&code, &follows(), true));
        if !ok {
            assert_goes_in_steps(&mut h, more, LAMP, &store, saved.as_deref(), &case);
            continue;
        }
        assert_eq!(more, 0, "{case}: nothing more asked");
        assert!(
            sim(&mut h).instruct.pending.is_some(),
            "{case}: held {:?}",
            sim(&mut h).instruct.outcome
        );
        assert!(!h.has("agent pending refusal"), "{case}: not refused");
        let size = text_of(&h, "agent pending size");
        assert!(
            size.contains(&format!("{blocks} blocks"))
                || (blocks == 0 && !size.contains("block"))
                || size.contains(&format!("{blocks} block,")),
            "{case}: {size}"
        );
        assert!(size.contains(&format!("{lines} lines")), "{case}: {size}");
        h.apply_by_arrow();
        h.wait(0.2);
        assert_eq!(main_st(&h), code, "{case}: applied");
    }
}

/// Two outputs: the lamp and the motor's speed.
const TWO: &str = "PROGRAM lamp\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\n  motor_speed : INT;\nEND_VAR\nlamp := start;\nmotor_speed := 0;\nEND_PROGRAM\n";

/// The lines that appear, in lower case, with the pointer resting on
/// `key`: its tip.
fn tip_of(h: &mut Harness, key: &str) -> Vec<String> {
    let away = eframe::egui::pos2(2.0, 2.0);
    h.frame(vec![Event::PointerMoved(away)]);
    h.wait(0.3);
    let before = screen_text(h).to_lowercase();
    let at = h.rect(key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.5);
    let after = screen_text(h).to_lowercase();
    let before: Vec<&str> = before.lines().collect();
    after
        .lines()
        .filter(|l| !l.trim().is_empty() && !before.contains(l))
        .map(str::to_string)
        .collect()
}

/// [`held`], then "comment it" sent over it and not answered yet.
fn held_and_asked() -> (Harness, Store) {
    held_and_asked_shown(false)
}

/// [`held_and_asked`], with Show Changes opened before the Send when
/// `shown`.
fn held_and_asked_shown(shown: bool) -> (Harness, Store) {
    let (mut h, store) = held();
    if shown {
        h.press("agent show changes");
        h.wait(0.3);
        assert!(h.has("changes apply"), "the banner is up");
    }
    sim(&mut h).instruct.draft = "comment it".into();
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert!(
        sim(&mut h).instruct.busy(),
        "sent over the held change: {:?}",
        sim(&mut h).instruct.outcome
    );
    (h, store)
}

/// Apply waits for the answer (Nick's review, 2026-11-29: Apply while a
/// second instruction ran wrote the held change and threw the answer
/// away). While a request is in flight, Apply for the held change is off
/// in the tab and on the banner, its tip says it waits for the answer;
/// pressing it writes nothing and the request goes on. The answer then
/// arrives and is held, and Apply is on again for it.
#[test]
fn apply_waits_for_the_answer_while_an_instruction_is_in_flight() {
    use crate::instruct_tests::st;
    use crate::verify_tests::commented;
    let (mut h, store) = held_and_asked_shown(true);
    let saved = store.0.borrow().clone();
    let n = sim(&mut h).link.sent.len();
    let mut wrong = Vec::new();
    // The banner first (open since before the Send), then the tab.
    for key in ["changes apply", "agent apply"] {
        if !h.has(key) {
            wrong.push(format!("{key}: not on screen while the answer comes"));
            continue;
        }
        let tip = tip_of(&mut h, key).join(" ");
        if !tip.contains("answer") || tip.contains("agent") {
            wrong.push(format!(
                "{key}: the tip says it waits for the answer, in plain words: {tip:?}"
            ));
        }
        h.press(key);
        h.wait(0.2);
        if main_st(&h) != LAMP || *store.0.borrow() != saved {
            wrong.push(format!(
                "{key}: pressed while the answer comes, it wrote the held change"
            ));
        }
        if !sim(&mut h).instruct.busy() || sim(&mut h).link.sent.len() != n {
            wrong.push(format!(
                "{key}: the request in flight was disturbed: busy {} sent {} (was {n})",
                sim(&mut h).instruct.busy(),
                sim(&mut h).link.sent.len()
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(held_instruction(&mut h).as_deref(), Some("invert the lamp"));
    // The answer arrives: held in the old one's place, and Apply is on.
    answer_until_settled(&mut h, &st(&commented()));
    assert_eq!(held_instruction(&mut h).as_deref(), Some("comment it"));
    h.apply_by_arrow();
    h.wait(0.2);
    assert_eq!(main_st(&h), commented(), "Apply is on again once it answered");
}

/// Discard stays on while the answer comes, and discarding leaves the
/// request in flight alone: its answer still arrives and is held.
#[test]
fn discard_while_the_answer_comes_leaves_the_request_alone() {
    use crate::instruct_tests::st;
    use crate::verify_tests::commented;
    let (mut h, _) = held_and_asked();
    let n = sim(&mut h).link.sent.len();
    h.press("agent discard");
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none(), "discarded");
    assert!(
        sim(&mut h).instruct.busy() && sim(&mut h).link.sent.len() == n,
        "the request goes on: {:?}",
        sim(&mut h).instruct.outcome
    );
    assert_eq!(main_st(&h), LAMP);
    answer_until_settled(&mut h, &st(&commented()));
    assert_eq!(
        held_instruction(&mut h).as_deref(),
        Some("comment it"),
        "its answer is held: {:?}",
        sim(&mut h).instruct.outcome
    );
}

/// Stop, then Apply at once: the run is over, Apply is on, and it writes
/// the held change.
#[test]
fn stop_then_apply_at_once_writes_the_held_change() {
    let (mut h, _) = held_and_asked();
    h.press("agent stop");
    h.frame(vec![]);
    h.apply_by_arrow();
    h.wait(0.2);
    assert_eq!(main_st(&h), inverted(), "{:?}", sim(&mut h).instruct.outcome);
    assert!(sim(&mut h).instruct.pending.is_none());
}

/// Apply on the banner pressed in the very frame the answer arrives: the
/// answer is never thrown away. Either the new change is held or it is
/// the one written; the old change is never written over the answer.
#[test]
fn apply_in_the_frame_the_answer_arrives_loses_nothing() {
    use crate::claude::Incoming;
    use crate::instruct_tests::{st, stream};
    use crate::verify_tests::commented;
    let (mut h, _) = held_and_asked_shown(true);
    let at = h.rect("changes apply").center();
    h.frame(vec![Event::PointerMoved(at)]);
    let (seq, _) = sim(&mut h).link.sent.last().cloned().expect("a request");
    sim(&mut h).link.inbox.push(Incoming::Chunk {
        seq,
        text: stream(&st(&commented())),
    });
    sim(&mut h).link.inbox.push(Incoming::End { seq });
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: eframe::egui::PointerButton::Primary,
        pressed,
        modifiers: eframe::egui::Modifiers::NONE,
    };
    h.frame(vec![button(true), button(false)]);
    h.wait(0.3);
    answer_until_settled(&mut h, &st(&commented()));
    let kept = held_instruction(&mut h).as_deref() == Some("comment it");
    assert!(
        kept || main_st(&h) == commented(),
        "the answer is held or written, never lost: file {:?}, held {:?}, {:?}",
        main_st(&h),
        held_instruction(&mut h),
        sim(&mut h).instruct.outcome
    );
    assert_ne!(
        main_st(&h),
        inverted(),
        "the old change is not written over the answer"
    );
}

/// Two Sends in a row over a held change: the second, while the first is
/// in flight, is refused as busy, as before; the held change stays.
#[test]
fn a_second_send_while_the_first_is_in_flight_is_refused_as_busy() {
    let (mut h, _) = held_and_asked();
    let n = sim(&mut h).link.sent.len();
    sim(&mut h).instruct.draft = "and latch it".into();
    h.frame(vec![]);
    assert!(sim(&mut h).instruct.refusal().is_some(), "busy");
    sim(&mut h).send_instruction(&eframe::egui::Context::default());
    h.frame(vec![]);
    assert_eq!(sim(&mut h).link.sent.len(), n, "nothing more sent");
    assert_eq!(held_instruction(&mut h).as_deref(), Some("invert the lamp"));
}

/// [`held`] in `mine`, then project `other` (its own LAMP) open.
fn held_then_other() -> (Harness, Store) {
    let (mut h, store) = held();
    {
        let v = sim(&mut h);
        v.proj.create("other", None);
        v.proj.files.insert("main.st".into(), LAMP.into());
        v.proj.save();
        v.open_project("other");
        v.proj.open_file("main.st");
    }
    h.wait(0.3);
    assert_eq!(sim(&mut h).proj.open, "other");
    assert_eq!(
        held_instruction(&mut h).as_deref(),
        Some("invert the lamp"),
        "mine's change is still held with other open"
    );
    (h, store)
}

/// A held change belongs to its project (Nick's review, 2026-11-29). With
/// `mine`'s change held and `other` open, Send in `other` is refused and
/// the reason names `mine` (the page holds one change: a new one answered
/// in `other` would replace `mine`'s without a word). Nothing is sent and
/// `mine`'s change stays held. Once it is discarded, Send in `other` goes,
/// and its request carries nothing of `mine`'s change.
#[test]
fn a_held_change_is_not_carried_into_another_project() {
    let (mut h, _) = held_then_other();
    let n = sim(&mut h).link.sent.len();
    sim(&mut h).instruct.draft = "comment it".into();
    h.frame(vec![]);
    let why = sim(&mut h).instruct.refusal();
    let low = why.clone().unwrap_or_default().to_lowercase();
    assert!(
        low.contains("mine") && !low.contains("agent"),
        "Send in other is refused, naming mine: {why:?}"
    );
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(sim(&mut h).link.sent.len(), n, "nothing sent from other");
    assert_eq!(held_instruction(&mut h).as_deref(), Some("invert the lamp"));
    assert_eq!(sim(&mut h).instruct.draft, "comment it", "the draft is kept");

    h.press("agent discard");
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none(), "discarded from other");
    sim(&mut h).instruct.draft = "comment it".into();
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(
        sim(&mut h).link.sent.len(),
        n + 1,
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    let asked = asked_last(&mut h).to_lowercase();
    assert!(
        !asked.contains("invert the lamp") && !asked.contains("not applied"),
        "mine's change is not carried into other: {asked}"
    );
}

/// With `mine`'s change held and `other` open, Apply is off in the tab
/// and on the banner, its tip naming `mine` (the project to open), never
/// "agent"; pressing it writes nothing in either project, keeps the change
/// held and leaves `other`'s box as it was. Opened again, `mine` applies.
#[test]
fn apply_from_another_project_is_off_and_names_the_project_to_open() {
    let (mut h, store) = held();
    h.press("agent show changes");
    h.wait(0.3);
    {
        let v = sim(&mut h);
        v.proj.create("other", None);
        v.proj.files.insert("main.st".into(), LAMP.into());
        v.proj.save();
        v.open_project("other");
        v.proj.open_file("main.st");
    }
    h.wait(0.3);
    let saved = store.0.borrow().clone();
    sim(&mut h).instruct.draft = "my own words".into();
    h.frame(vec![]);
    let mut wrong = Vec::new();
    for key in ["agent apply", "changes apply"] {
        if !h.has(key) {
            if key == "agent apply" {
                wrong.push(format!("{key}: the held change is not shown with other open"));
            }
            continue;
        }
        let tip = tip_of(&mut h, key).join(" ");
        if !tip.contains("mine") || tip.contains("agent") {
            wrong.push(format!("{key}: the tip names the project to open: {tip:?}"));
        }
        h.press(key);
        h.wait(0.2);
        if main_st(&h) != LAMP || *store.0.borrow() != saved {
            wrong.push(format!("{key}: something was written"));
        }
        if held_instruction(&mut h).as_deref() != Some("invert the lamp") {
            wrong.push(format!(
                "{key}: the held change is gone: {:?}",
                sim(&mut h).instruct.outcome
            ));
        }
        if sim(&mut h).instruct.draft != "my own words" {
            wrong.push(format!(
                "{key}: other's box became {:?}",
                sim(&mut h).instruct.draft
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    sim(&mut h).open_project("mine");
    sim(&mut h).proj.open_file("main.st");
    // The words typed in other are still in the box: Send, until cleared.
    h.wait(0.3);
    sim(&mut h).instruct.draft.clear();
    h.wait(0.3);
    h.apply_by_arrow();
    h.wait(0.2);
    assert_eq!(main_st(&h), inverted(), "applied in its own project");
}

/// Discard from another project discards, and does not put `mine`'s
/// instruction into `other`'s box.
#[test]
fn discard_from_another_project_keeps_its_box() {
    let (mut h, _) = held_then_other();
    sim(&mut h).instruct.draft.clear();
    h.frame(vec![]);
    h.press("agent discard");
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none(), "discarded");
    assert_ne!(
        sim(&mut h).instruct.draft,
        "invert the lamp",
        "mine's instruction is not put into other's box"
    );
    assert_eq!(main_st(&h), LAMP);
}

/// A new program from an example (not held: it is written once named)
/// leaves the tab ready for the next instruction (Nick's review,
/// 2026-11-29): Send is back and Stop gone, the outcome says it was
/// written (never "stopped"), and the next instruction goes. Cancel on the
/// name question leaves it ready too.
#[test]
fn a_new_program_from_an_example_leaves_the_tab_ready() {
    let mut all = Vec::new();
    for cancel in [false, true] {
        let way = if cancel { "Cancel" } else { "named" };
        let (mut h, _) = page_with(LAMP);
        sim(&mut h).open_project("blink");
        h.wait(0.2);
        assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
        ask(&mut h, "make a lamp that follows start", LAMP, &follows());
        assert!(
            sim(&mut h).program_name.is_some(),
            "{way}: asked for its name: {:?}",
            sim(&mut h).instruct.outcome
        );
        if cancel {
            h.press("program cancel");
        } else {
            sim(&mut h).program_name.as_mut().unwrap().input = "follower".into();
            h.frame(vec![]);
            h.press("program ok");
        }
        h.wait(0.3);
        let mut wrong = Vec::new();
        if sim(&mut h).instruct.busy() {
            wrong.push("the tab is still working".to_string());
        }
        // Ready: Stop gone, and the row's one button is Send, or the green
        // arrow while the box is empty and the program waits to run
        // (docs/UI.md, Nick 2026-12-05); typing below must bring Send.
        if h.has("agent stop") || !(h.has("agent send") ^ h.has("agent deploy")) {
            wrong.push(format!(
                "Stop shown {} / Send shown {} / arrow shown {}",
                h.has("agent stop"),
                h.has("agent send"),
                h.has("agent deploy")
            ));
        }
        let status = sim(&mut h)
            .instruct
            .outcome
            .as_ref()
            .map(|o| o.status.clone())
            .unwrap_or_default();
        if status.contains("stopped") {
            wrong.push(format!("the outcome says stopped: {status:?}"));
        }
        if !cancel
            && sim(&mut h).instruct.outcome.as_ref().map(|o| o.kind) != Some(crate::instruct::Kind::Applied)
        {
            wrong.push(format!("not written: {:?}", sim(&mut h).instruct.outcome));
        }
        let n = sim(&mut h).link.sent.len();
        sim(&mut h).instruct.draft = "comment it".into();
        h.frame(vec![]);
        if let Some(r) = sim(&mut h).instruct.refusal() {
            wrong.push(format!("the next instruction is refused: {r:?}"));
        }
        if h.has("agent send") && !h.has("agent deploy") {
            h.press("agent send");
            h.frame(vec![]);
        } else {
            wrong.push("typing did not bring Send back alone".to_string());
        }
        if sim(&mut h).link.sent.len() != n + 1 {
            wrong.push("the next instruction was not sent".to_string());
        }
        all.extend(wrong.into_iter().map(|w| format!("{way}: {w}")));
    }
    assert!(all.is_empty(), "{all:#?}");
}

/// Discard gives back the held change's own instruction (Nick's review,
/// 2026-11-29): a reply in words to a second instruction, then Discard,
/// puts "invert the lamp" in the empty box, not the second instruction.
/// The same when Apply refuses a held change whose file moved.
#[test]
fn discard_gives_back_the_held_changes_instruction() {
    for moved in [false, true] {
        let way = if moved { "a moved file" } else { "Discard" };
        let (mut h, _) = held();
        sim(&mut h).instruct.draft = "why does it use start?".into();
        h.frame(vec![]);
        h.press("agent send");
        h.frame(vec![]);
        answer_until_settled(&mut h, "It uses start because the lamp follows the start button.");
        assert_eq!(
            held_instruction(&mut h).as_deref(),
            Some("invert the lamp"),
            "{way}: still held after a reply in words"
        );
        sim(&mut h).instruct.draft.clear();
        h.frame(vec![]);
        if moved {
            let edited = format!("{LAMP}(* mine *)\n");
            sim(&mut h).proj.current_text_mut().unwrap().clone_from(&edited);
            h.wait(0.2);
            h.apply_by_arrow();
        } else {
            h.press("agent discard");
        }
        h.wait(0.2);
        assert!(sim(&mut h).instruct.pending.is_none(), "{way}: dropped");
        assert_eq!(
            sim(&mut h).instruct.draft,
            "invert the lamp",
            "{way}: the box gets the held change's instruction back"
        );
    }
}

/// What may end an instruction sent over a held change without a new
/// change to hold.
#[derive(Clone, Copy, Debug)]
enum Ends {
    Stop,
    Unreachable,
    Status,
    Refused,
    Question,
    Explanation,
    Offer,
}

/// A held change stays until a new change takes its place (Nick,
/// 2026-11-29: "add on top", not "throwing it all away"). An instruction
/// sent over it that ends with no change to hold (Stop, a request that
/// fails, an answer refused, an answer that is only words) leaves the
/// held change held, the green arrow still writes it, and the tab shows
/// the reply.
#[test]
fn a_held_change_stays_when_the_next_instruction_holds_no_change() {
    use crate::claude::Incoming;
    let broken = format!(
        "Why: x.\n\n```st\n{}```\n\n{}",
        LAMP.replace("lamp := start;", "lamp := start +;"),
        follows()
    );
    let mut wrong = Vec::new();
    for end in [
        Ends::Stop,
        Ends::Unreachable,
        Ends::Status,
        Ends::Refused,
        Ends::Question,
        Ends::Explanation,
        Ends::Offer,
    ] {
        let (mut h, _) = held();
        sim(&mut h).instruct.draft = "make it latch".into();
        h.frame(vec![]);
        h.press("agent send");
        h.frame(vec![]);
        assert!(sim(&mut h).instruct.busy(), "{end:?}: sent");
        let seq = sim(&mut h)
            .link
            .sent
            .last()
            .map(|(seq, _)| *seq)
            .expect("a request");
        let shown = match end {
            Ends::Stop => {
                h.press("agent stop");
                None
            }
            Ends::Unreachable => {
                sim(&mut h).link.inbox.push(Incoming::Unreachable {
                    seq,
                    why: "connection reset".into(),
                });
                None
            }
            Ends::Status => {
                sim(&mut h).link.inbox.push(Incoming::Status {
                    seq,
                    status: 502,
                    body: "bad gateway".into(),
                });
                None
            }
            Ends::Refused => {
                answer_until_settled(&mut h, &broken);
                None
            }
            Ends::Question => {
                answer_until_settled(
                    &mut h,
                    "Which do you mean: latch on start, or keep it on until a stop button?",
                );
                Some("Which do you mean")
            }
            Ends::Explanation => {
                answer_until_settled(
                    &mut h,
                    "It turns the lamp on while start is pressed and off when it is released.",
                );
                Some("It turns the lamp on while start is pressed")
            }
            Ends::Offer => {
                answer_until_settled(
                    &mut h,
                    "The program has no input to latch the lamp off with.\nOffer: instead latch the lamp on with start",
                );
                Some("The program has no input to latch the lamp off with")
            }
        };
        sim(&mut h).tick(&eframe::egui::Context::default());
        h.wait(0.3);
        if sim(&mut h).instruct.busy() {
            wrong.push(format!("{end:?}: still busy"));
            continue;
        }
        if held_instruction(&mut h).as_deref() != Some("invert the lamp") {
            wrong.push(format!(
                "{end:?}: the held change is gone: {:?}",
                sim(&mut h).instruct.outcome
            ));
            continue;
        }
        if let Some(reply) = shown
            && !h.drew(reply)
        {
            wrong.push(format!("{end:?}: the reply {reply:?} is not shown"));
        }
        // The green arrow applies it, the box empty or holding only the
        // instruction put back (docs/UI.md, Nick 2026-12-05).
        if !h.has("agent deploy") || h.has("agent apply") || h.has("agent send") {
            wrong.push(format!(
                "{end:?}: arrow {} / Apply tick {} / Send {}, the box holding {:?}",
                h.has("agent deploy"),
                h.has("agent apply"),
                h.has("agent send"),
                sim(&mut h).instruct.draft
            ));
            continue;
        }
        h.apply_by_arrow();
        h.wait(0.2);
        if main_st(&h) != inverted() {
            wrong.push(format!(
                "{end:?}: Apply did not write the held change: {:?}",
                sim(&mut h).instruct.outcome
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// Dropped 2026-12-02 (too-big-advance): "a held change with a refusal and
// a warning goes with both". Past the cap nothing is held refused any more
// (docs/UI.md "One step is small", Nick 2026-12-02); the warning alone
// going with the next instruction is
// `a_held_change_with_a_warning_goes_with_the_next_instruction_with_it`,
// and the cap with a warning is
// `past_the_cap_goes_in_steps_whatever_the_instruction_names`.

/// The warning is where Apply is (Nick, 2026-11-29): with Show Changes
/// open, the banner over the canvas, whose Apply is on, says the warning
/// beside it (`changes warning`), inside the banner, as the Describe tab
/// does; a long output name keeps both panels where they were.
#[test]
fn the_banner_shows_the_warning_beside_its_apply() {
    let main = format!(
        "PROGRAM main\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  {ALARM} : BOOL;\nEND_VAR\n{ALARM} := FALSE;\nEND_PROGRAM\n"
    );
    let raised = main.replace(&format!("{ALARM} := FALSE;"), &format!("{ALARM} := start;"));
    let scenario = format!(
        "```st scenario\n(* The alarm is raised with start. *)\nPROGRAM test_alarm\nVAR_INPUT\n  {ALARM} : BOOL;\nEND_VAR\nVAR_OUTPUT\n  start : BOOL;\n  done : BOOL;\nEND_VAR\nVAR\n  n : INT;\n  raised : ASSERT;\nEND_VAR\nstart := TRUE;\nn := n + 1;\nIF n > 5 THEN\n  raised(COND := {ALARM});\n  done := TRUE;\nEND_IF;\nEND_PROGRAM\n```\n"
    );
    let (mut h, _) = page_of(&[("main.st", &main)]);
    let (left, right) = (h.rect("left"), h.rect("right"));
    ask(&mut h, "raise it with start", &raised, &scenario);
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    h.press("agent show changes");
    h.wait(0.3);
    assert!(
        h.has("changes banner") && h.has("changes apply"),
        "the banner is up"
    );
    assert!(h.has("agent pending warning"), "the tab still warns");
    assert!(h.has("changes warning"), "the banner warns beside its Apply");
    let banner = h.rect("changes banner");
    let w = h.rect("changes warning");
    assert!(
        banner.expand(1.0).contains_rect(w),
        "the warning {w:?} is inside the banner {banner:?}"
    );
    for k in ["changes show current", "changes apply", "changes discard"] {
        assert!(
            !h.rect(k).shrink(1.0).intersects(w),
            "the warning is clear of {k}"
        );
    }
    let low = text_of(&h, "changes warning").to_lowercase();
    assert!(low.contains(ALARM), "it names the output: {low:?}");
    assert!(!low.contains("agent"), "{low:?}");
    let (l, r) = (
        h.rect("left").right() - left.right(),
        right.left() - h.rect("right").left(),
    );
    assert!(
        l.abs() <= 8.0 && r.abs() <= 8.0,
        "the panels kept their width: left grew {l}, right grew {r}"
    );
    h.press("changes apply");
    h.wait(0.2);
    assert_eq!(main_st(&h), raised, "the banner's Apply is on");
}

/// [`TWO`] with the motor's speed set to 10 while start is pressed.
fn faster() -> String {
    TWO.replace(
        "motor_speed := 0;",
        "IF start THEN\n  motor_speed := 10;\nELSE\n  motor_speed := 0;\nEND_IF;",
    )
}

/// The scripted answer for [`faster`], as [`ask`] gives it.
fn faster_answer() -> String {
    format!("Why: as asked.\n\n```st\n{}```\n\n{}", faster(), follows())
}

/// An output the instruction does not name never stops Apply (Nick,
/// 2026-11-29: "I want to turn on the motor" changed the drive's ENABLE
/// and Apply was locked): the tab shows it as a warning, not as the
/// refusal, and Apply writes the change. Named in any case, with `_` as a
/// space, or in a simple inflection (plural, -ed, -ing), there is no
/// warning. A word that is only part of the name, or a longer name with
/// it inside, does not name it, and only warns.
#[test]
fn an_output_the_instruction_does_not_name_is_a_warning_and_applies() {
    let faster = faster();
    let cases = [
        ("run it faster with start", false),
        ("set the motor to 10 with start", false),
        ("set motor_speed_limit to 10", false),
        ("set the motorspeed to 10", false),
        ("set motor_speed to 10 with start", true),
        ("set MOTOR_SPEED to 10 with start", true),
        ("set Motor_Speed to 10 with start", true),
        ("set the motor speed to 10 with start", true),
        ("set the Motor Speed to 10 with start", true),
        ("set motor_speed, to 10", true),
        ("set the motor speeds to 10 with start", true),
        ("set MOTOR_SPEEDS to 10 with start", true),
    ];
    let mut wrong = Vec::new();
    for (instruction, named) in cases {
        let (mut h, store) = page_with(TWO);
        let saved = store.0.borrow().clone();
        ask(&mut h, instruction, &faster, &follows());
        assert!(sim(&mut h).instruct.pending.is_some(), "{instruction}: held");
        let outputs = text_of(&h, "agent pending outputs");
        assert!(outputs.contains("MOTOR_SPEED"), "{instruction}: {outputs}");
        assert!(
            !outputs.contains("LAMP"),
            "{instruction}: the lamp is unchanged: {outputs}"
        );
        if h.has("agent pending refusal") {
            wrong.push(format!(
                "{instruction:?}: Apply is refused: {:?}",
                text_of(&h, "agent pending refusal").replace('\n', " ")
            ));
        }
        let warned = h.has("agent pending warning");
        if named && warned {
            wrong.push(format!(
                "{instruction:?} names motor_speed but warns: {:?}",
                text_of(&h, "agent pending warning").replace('\n', " ")
            ));
        }
        if !named {
            if warned {
                let said = text_of(&h, "agent pending warning").replace('\n', " ");
                let low = said.to_lowercase();
                if !(low.contains("motor_speed") || low.contains("motor speed")) {
                    wrong.push(format!("{instruction:?}: the warning names no output: {said:?}"));
                }
                if low.contains("agent") {
                    wrong.push(format!("{instruction:?}: the warning says agent: {said:?}"));
                }
            } else {
                wrong.push(format!(
                    "{instruction:?} does not name motor_speed and shows no warning"
                ));
            }
        }
        h.apply_by_arrow();
        h.wait(0.2);
        if main_st(&h) == faster {
            assert_ne!(*store.0.borrow(), saved, "{instruction:?}: saved");
            assert!(sim(&mut h).instruct.pending.is_none(), "{instruction:?}");
        } else {
            wrong.push(format!(
                "{instruction:?} (named: {named}) was not applied: {:?}",
                sim(&mut h).instruct.outcome
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The Skipper's drive as the bench has it (Nick's recording, 2026-11-29):
/// the outputs `enable`, `vmax`, `current` and `slew`, and a light switch.
pub(crate) const MDRIVE: &str = "PROGRAM main\nVAR_INPUT\n  light_switch : BOOL;\nEND_VAR\nVAR_OUTPUT\n  enable : BOOL;\n  vmax : INT;\n  current : INT;\n  slew : INT;\nEND_VAR\nenable := FALSE;\nvmax := 0;\ncurrent := 0;\nslew := 0;\nEND_PROGRAM\n";

/// [`MDRIVE`] with the drive enabled while the light switch is on.
pub(crate) fn enabled() -> String {
    MDRIVE.replace("enable := FALSE;", "enable := light_switch;")
}

/// The io.map: the drive's outputs on a device called `device`, the light
/// switch on another device, `panel`.
pub(crate) fn mdrive_map(device: &str) -> String {
    format!(
        "device {device} enip-io 192.168.33.1 config=1\nout enable bool {device} out:0.0\nout vmax int {device} out:8:u32\nout current int {device} out:12:u32\nout slew int {device} out:16:u32\ndevice panel modbus-tcp 10.0.0.9:502 unit=1\nin light_switch bool panel di:0\n"
    )
}

/// A scenario that fails on [`MDRIVE`] and holds on [`enabled`].
pub(crate) fn enables() -> String {
    "```st scenario\n(* The drive is enabled while the light switch is on. *)\nPROGRAM test_enable\nVAR_INPUT\n  enable : BOOL;\nEND_VAR\nVAR_OUTPUT\n  light_switch : BOOL;\n  done : BOOL;\nEND_VAR\nVAR\n  n : INT;\n  enabled_on : ASSERT;\nEND_VAR\nlight_switch := TRUE;\nn := n + 1;\nIF n > 5 THEN\n  enabled_on(COND := enable);\n  done := TRUE;\nEND_IF;\nEND_PROGRAM\n```\n".into()
}

/// An instruction names an output when it names the device the output
/// belongs to in the project's io.map (Nick, 2026-11-29: "I want to turn
/// on the motor" set the motor's `enable`). Another device's name, a name
/// that is not a device, or the device's name inside a longer identifier,
/// does not: those only warn. Apply writes the change every time.
#[test]
fn a_device_the_instruction_names_names_its_outputs() {
    // (instruction, the drive's name in io.map, whether ENABLE is named)
    let cases = [
        ("I want to turn on the motor", "motor", true),
        (
            "When the light switch is active the motor should enable",
            "motor",
            true,
        ),
        ("turn on the Drive with the light switch", "drive", true),
        ("turn on the drive with the light switch", "motor", false),
        ("turn on the panel", "motor", false),
        ("turn on motor_2 with the light switch", "motor", false),
    ];
    let mut wrong = Vec::new();
    for (instruction, device, named) in cases {
        let map = mdrive_map(device);
        let (mut h, _) = page_of(&[("main.st", MDRIVE), ("io.map", &map)]);
        ask(&mut h, instruction, &enabled(), &enables());
        assert!(
            sim(&mut h).instruct.pending.is_some(),
            "{instruction:?}: held {:?}",
            sim(&mut h).instruct.outcome
        );
        let outputs = text_of(&h, "agent pending outputs").to_lowercase();
        assert!(outputs.contains("enable"), "{instruction:?}: {outputs}");
        if h.has("agent pending refusal") {
            wrong.push(format!(
                "{instruction:?} ({device}): refused: {:?}",
                text_of(&h, "agent pending refusal").replace('\n', " ")
            ));
        }
        let warned = h.has("agent pending warning");
        if warned == named {
            wrong.push(format!(
                "{instruction:?} ({device}): named {named} but warning shown {warned}"
            ));
        }
        h.apply_by_arrow();
        h.wait(0.2);
        if main_st(&h) != enabled() {
            wrong.push(format!(
                "{instruction:?} ({device}): not applied: {:?}",
                sim(&mut h).instruct.outcome
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An output with a long name, for the panel's width.
const ALARM: &str = "conveyor_infeed_photo_eye_blocked_for_too_long_alarm";

/// The warning is new panel content (CLAUDE.md, "A panel is only ever laid
/// out at the width something forces"): at the right panel's default
/// width, with an output name longer than the panel, it stays inside the
/// panel, says the whole name, and both panels keep their width.
#[test]
fn the_warning_stays_inside_the_panels_default_width() {
    let main = format!(
        "PROGRAM main\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  {ALARM} : BOOL;\nEND_VAR\n{ALARM} := FALSE;\nEND_PROGRAM\n"
    );
    let raised = main.replace(&format!("{ALARM} := FALSE;"), &format!("{ALARM} := start;"));
    let scenario = format!(
        "```st scenario\n(* The alarm is raised with start. *)\nPROGRAM test_alarm\nVAR_INPUT\n  {ALARM} : BOOL;\nEND_VAR\nVAR_OUTPUT\n  start : BOOL;\n  done : BOOL;\nEND_VAR\nVAR\n  n : INT;\n  raised : ASSERT;\nEND_VAR\nstart := TRUE;\nn := n + 1;\nIF n > 5 THEN\n  raised(COND := {ALARM});\n  done := TRUE;\nEND_IF;\nEND_PROGRAM\n```\n"
    );
    let (mut h, _) = page_of(&[("main.st", &main)]);
    let (left, right) = (h.rect("left"), h.rect("right"));
    ask(&mut h, "raise it with start", &raised, &scenario);
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "held: {:?}",
        sim(&mut h).instruct.outcome
    );
    assert!(h.has("agent pending warning"), "the unnamed output warns");
    assert!(!h.has("agent pending refusal"), "and refuses nothing");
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
    let w = h.rect("agent pending warning");
    assert!(
        w.left() >= edge - 1.0 && w.right() <= h.size.x + 1.0,
        "the warning {w:?} stays in the pane's {} pt default width",
        crate::editor::RIGHT_W
    );
    let upper = ALARM.to_uppercase();
    let shown = if h.drew(&upper) { upper } else { ALARM.to_string() };
    assert!(h.drew(&shown), "the warning says the whole name");
    assert!(!h.elided(&shown), "the name is not cut short");
    h.apply_by_arrow();
    h.wait(0.2);
    assert_eq!(main_st(&h), raised, "Apply is on");
}

/// Past the cap the change goes on in steps whether or not the instruction
/// names what it changes, and nothing is written: the warning never stands
/// in for the cap (docs/UI.md "One step is small", Nick 2026-12-02; it
/// used to be held with Apply off).
#[test]
fn past_the_cap_goes_in_steps_whatever_the_instruction_names() {
    let code = grown("", "", 31).replace("lamp := start;", "lamp := NOT start;");
    // The lamp's requirement test is replaced, so the answer is green.
    let scenario = lamp_inverted().replacen("```st scenario", "```st scenario replaces test_lamp", 1);
    for instruction in ["add the notes", "invert the lamp and add the notes"] {
        let (mut h, store) = page_with(LAMP);
        let saved = store.0.borrow().clone();
        let more = ask_once(&mut h, instruction, &green(&code, &scenario, false));
        assert_goes_in_steps(&mut h, more, LAMP, &store, saved.as_deref(), instruction);
    }
}

/// A current file that does not compile has no diagram to count blocks
/// on: the change is held to the line cap alone, and the tab says so.
/// Within 30 lines it is held and applies; past it, its size is still
/// known in lines, so it goes on in steps as any change over the cap
/// does (docs/UI.md "One step is small", Nick 2026-12-02), where it used
/// to be held refused.
#[test]
fn a_broken_current_file_is_held_to_the_line_cap_with_a_note() {
    let broken = LAMP.replace("lamp := start;", "lamp := ;");
    for (notes, ok) in [(0, true), (40, false)] {
        let (mut h, store) = page_with(&broken);
        let saved = store.0.borrow().clone();
        // The page keeps the broken file as it reads it.
        let broken = main_st(&h);
        assert!(broken.contains("lamp :="), "{broken}");
        let fixed = grown("", "", notes);
        let more = ask_once(&mut h, "fix the lamp", &green(&fixed, &follows(), false));
        if !ok {
            assert_goes_in_steps(
                &mut h,
                more,
                &broken,
                &store,
                saved.as_deref(),
                "40 lines on a broken file",
            );
            continue;
        }
        assert_eq!(more, 0, "nothing more asked");
        assert!(
            sim(&mut h).instruct.pending.is_some(),
            "held even when the file was broken: {:?}",
            sim(&mut h).instruct.outcome
        );
        assert!(h.has("agent pending note"), "the tab says only the lines count");
        assert_eq!(main_st(&h), broken, "nothing written");
        h.apply_by_arrow();
        h.wait(0.2);
        assert_eq!(main_st(&h), fixed, "within the line cap: applied");
    }
}

/// A new project (nothing of the engineer's open) is not held: it
/// becomes a project of its own as before, under the name asked for,
/// whatever its size.
#[test]
fn a_new_project_is_not_held() {
    let (mut h, _) = page_with(LAMP);
    sim(&mut h).open_project("blink");
    h.wait(0.2);
    assert_eq!(sim(&mut h).scope(), crate::scope::Scope::NewProject);
    let big = grown(&flags(10).0, &flags(10).1, 40);
    ask(&mut h, "make a lamp with flags", &big, &follows());
    let v = sim(&mut h);
    assert!(v.instruct.pending.is_none(), "not held: {:?}", v.instruct.outcome);
    assert!(
        v.program_name.is_some(),
        "asked for its name: {:?}",
        v.instruct.outcome
    );
    v.program_name.as_mut().unwrap().input = "flags".into();
    v.confirm_program_name();
    h.wait(0.2);
    let v = sim(&mut h);
    assert_eq!(v.proj.open, "flags");
    assert!(
        v.proj.files.values().any(|t| *t == big),
        "{:?}",
        v.proj.files.keys()
    );
}

/// Deploy in the simulation is unchanged: the page's own program takes
/// the edit at once, with no sheet.
#[test]
fn deploy_in_the_simulation_takes_the_edit_with_no_sheet() {
    let (mut h, _) = page_with(LAMP);
    h.app.chrome.show_code();
    h.wait(0.2);
    sim(&mut h)
        .proj
        .current_text_mut()
        .unwrap()
        .clone_from(&inverted());
    h.frame(vec![]);
    h.press("code deploy");
    h.wait(0.3);
    assert!(!h.has("deploy sheet"), "no sheet in the simulation");
    assert_eq!(running(&mut h), (Some(inverted()), Some(Value::Bool(true))));
}

mod naming {
    use proptest::prelude::*;

    use crate::change::named;

    /// Whether `more` after `name` may be read as an inflection of it.
    fn inflection_like(name: &str, more: &str) -> bool {
        let _ = name;
        ["s", "es", "d", "ed", "ing"].contains(&more)
    }

    /// The owner's own words (Nick, 2026-11-29): the forms of `enable`,
    /// and a plural, name it; another word or a longer identifier does
    /// not.
    #[test]
    fn the_forms_of_a_word_name_it_and_other_words_do_not() {
        for (text, name) in [
            ("the motor should enable", "enable"),
            ("the drive is enabled with the switch", "enable"),
            ("the switch enables the drive", "enable"),
            ("Enabling the drive", "enable"),
            ("ENABLED", "enable"),
            ("turn on the motors", "motor"),
            ("set the motor speeds to 10", "motor_speed"),
            ("set motor_speeds to 10", "MOTOR_SPEED"),
            ("open the valves", "valve"),
            ("latch the lamps", "lamp"),
            ("both boxes", "box"),
        ] {
            assert!(named(text, name), "{text:?} names {name:?}");
        }
        for (text, name) in [
            ("set motor_speed_limit to 10", "motor_speed"),
            ("re_enable it", "enable"),
            ("enable2 it", "enable"),
            ("enable_x it", "enable"),
            ("the lampshade", "lamp"),
            ("the motorway", "motor"),
            ("the servomotor", "motor"),
            ("set the motorspeed", "motor_speed"),
            ("set the speed", "motor_speed"),
            ("the motör", "motor"),
            ("the drives stopped", "stop"),
            ("it is running", "run"),
            ("the runner", "run"),
            ("the enabler", "enable"),
            ("both enablers", "enable"),
            ("the enablings", "enable"),
            ("the faster one", "fast"),
            ("the fastest one", "fast"),
            ("the larger tank", "large"),
            ("the largest tank", "large"),
            ("", "enable"),
            ("   \n\t ", "enable"),
            ("anything", ""),
        ] {
            assert!(!named(text, name), "{text:?} does not name {name:?}");
        }
    }

    /// A very long instruction is read whole, at once, either way.
    #[test]
    fn a_very_long_instruction_is_read_whole() {
        let long = "keep it as it is ".repeat(2000);
        assert!(named(&format!("{long} and enable it"), "enable"));
        assert!(named(&format!("enabled, {long}"), "enable"));
        assert!(!named(&long, "enable"));
        assert!(!named(&"x".repeat(100_000), "x"));
    }

    /// An output's name: one to three lower-case words joined by `_`.
    fn name() -> impl Strategy<Value = String> {
        proptest::collection::vec("[a-z]{1,6}", 1..=3).prop_map(|w| w.join("_"))
    }

    /// Every word the sentences of the properties below are built from
    /// (the `before` and `after` fragments and the fixed words around the
    /// name). A name or a part of it that is one of these really is in the
    /// sentence, so the properties that say a name is NOT in the sentence
    /// never generate it.
    const TEMPLATE_WORDS: [&str; 7] = ["set", "make", "the", "please", "now", "to", "faster"];

    /// A word of a name: one to six lower-case letters, none of
    /// [`TEMPLATE_WORDS`].
    fn clear_word() -> impl Strategy<Value = String> {
        "[a-z]{1,6}".prop_filter("a word of the sentence template", |w| {
            !TEMPLATE_WORDS.contains(&w.as_str())
        })
    }

    /// [`name`] with no word of [`TEMPLATE_WORDS`], for the properties
    /// that say a sentence does not name it.
    fn clear_name() -> impl Strategy<Value = String> {
        proptest::collection::vec(clear_word(), 1..=3).prop_map(|w| w.join("_"))
    }

    /// [`name`] whose last word has three to six letters (an inflection
    /// of a shorter word is another word), built so, not filtered: a
    /// `prop_assume!` on it threw away a third of the cases and aborted
    /// long runs with "too many global rejects".
    fn name_ending_in_a_long_word() -> impl Strategy<Value = String> {
        (proptest::collection::vec("[a-z]{1,6}", 0..=2), "[a-z]{3,6}").prop_map(|(mut w, last)| {
            w.push(last);
            w.join("_")
        })
    }

    /// A name that is a word of the sentence, or two of its words side by
    /// side (a space reads as `_`), is in the sentence: the inputs the
    /// properties used to hit by chance (2026-12-01: head = a, tail = now),
    /// pinned on purpose.
    #[test]
    fn a_name_that_is_a_word_of_the_sentence_is_named() {
        for (text, name) in [
            ("set the motor now", "now"),
            ("set the motor now", "set"),
            ("set the motor now", "the"),
            ("make the motor now", "make"),
            ("set the a now", "a_now"),
            ("set the motor now", "the_motor"),
            ("set the motor now", "set_the"),
            ("set the motor now", "motor_now"),
            ("set the motor now", "set_the_motor_now"),
            ("set a_aaaa a to 10", "a_aaaa_a"),
        ] {
            assert!(named(text, name), "{text:?} names {name:?}");
        }
    }

    /// `name` as an engineer may type it: any case, each `_` a `_` or a
    /// space.
    fn typed(name: &str, upper: &[bool], space: &[bool]) -> String {
        let mut k = 0;
        name.chars()
            .map(|c| {
                k += 1;
                if c == '_' {
                    if space[k % space.len()] { ' ' } else { '_' }
                } else if upper[k % upper.len()] {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect()
    }

    proptest! {
        /// Named in any case, `_` or space, among other words: named.
        #[test]
        fn a_name_typed_in_any_case_with_spaces_for_underscores_is_named(
            n in name(),
            upper in proptest::collection::vec(any::<bool>(), 1..8),
            space in proptest::collection::vec(any::<bool>(), 1..8),
            before in "(set|make|the|please|[0-9]{1,3}|)",
            after in "(to 10|faster|,|\\.|)",
        ) {
            let text = format!("{before} {} {after}", typed(&n, &upper, &space));
            prop_assert!(named(&text, &n), "{text:?} names {n:?}");
        }

        /// A word that only starts or ends like the name is not the name,
        /// unless what it adds is an accepted inflection (-s, -es, -ed,
        /// -d, -ing: Nick, 2026-11-29, "enabled" names `enable`), which
        /// [`an_inflection_of_the_name_names_it`] covers. Every other
        /// ending, -r, -er, -st, -est, -ers, -ings and a doubled last
        /// letter before an inflection among them, is another word.
        #[test]
        fn a_word_with_the_name_inside_it_is_not_the_name(
            n in clear_name(),
            more in "[a-z0-9]{1,3}",
            before in "(set|make|the|)",
        ) {
            prop_assume!(!inflection_like(&n, &more));
            prop_assert!(!named(&format!("{before} {n}{more} now"), &n), "{n}{more}");
            prop_assert!(!named(&format!("{before} {more}{n} now"), &n), "{more}{n}");
        }

        /// A longer identifier with the name and `_` or a digit after it
        /// is another name.
        #[test]
        fn a_longer_identifier_is_not_the_name(
            n in clear_name(),
            more in "(_[a-z]{1,6}|[0-9]{1,3}|_[0-9]{1,2})",
            before in "(set|make|the|)",
        ) {
            prop_assert!(!named(&format!("{before} {n}{more} now"), &n), "{n}{more}");
        }

        /// A simple inflection of the name (of its last word) names it:
        /// plural, -ed and -ing, in any case, among other words.
        #[test]
        fn an_inflection_of_the_name_names_it(
            n in name_ending_in_a_long_word(),
            which in 0..3usize,
            upper in any::<bool>(),
            before in "(set|make|the|please|)",
            after in "(to 10|now|,|\\.|)",
        ) {
            let e = n.ends_with('e');
            let word = match which {
                0 if ["s", "x", "z", "ch", "sh"].iter().any(|t| n.ends_with(t)) => format!("{n}es"),
                0 => format!("{n}s"),
                1 if e => format!("{n}d"),
                1 => format!("{n}ed"),
                _ if e => format!("{}ing", &n[..n.len() - 1]),
                _ => format!("{n}ing"),
            };
            let word = if upper { word.to_uppercase() } else { word };
            let text = format!("{before} {word} {after}");
            prop_assert!(named(&text, &n), "{text:?} names {n:?}");
        }

        /// Part of the name alone does not name it.
        #[test]
        fn part_of_a_name_does_not_name_it(
            head in clear_word(),
            tail in clear_word(),
        ) {
            let n = format!("{head}_{tail}");
            prop_assert!(!named(&format!("set the {head} now"), &n), "{head} of {n}");
            prop_assert!(!named(&format!("set the {tail} now"), &n), "{tail} of {n}");
        }
    }
}

/// The devices of the project's io.map name their outputs (Nick,
/// 2026-11-29), through [`crate::change::summarize`]: an output still
/// unnamed is in [`crate::change::Summary::unnamed`] and never in its
/// refusal (the tab shows it as a warning: the page tests above); the cap
/// and an unreadable change still refuse.
mod device_names {
    use std::fmt::Write as _;

    use super::{MDRIVE, enabled, mdrive_map};
    use crate::change::{Summary, summarize};
    use crate::scope::Files;

    /// The change from [`MDRIVE`] to `new` with `map` as the io.map (none
    /// when `None`), named by `instruction`.
    fn summary_of(map: Option<&str>, new: &str, instruction: &str) -> Summary {
        let mut old = Files::new();
        old.insert("main.st".into(), MDRIVE.into());
        if let Some(m) = map {
            old.insert("io.map".into(), m.into());
        }
        let mut next = old.clone();
        next.insert("main.st".into(), new.into());
        summarize(&old, &next, "main.st", crate::playground::SIZES, &[instruction]).0
    }

    /// [`enabled`]: the drive's `enable` follows the light switch.
    fn summary(map: Option<&str>, instruction: &str) -> Summary {
        summary_of(map, &enabled(), instruction)
    }

    fn lower(v: &[String]) -> Vec<String> {
        v.iter().map(|n| n.to_lowercase()).collect()
    }

    #[test]
    fn the_name_of_the_device_an_output_belongs_to_names_it() {
        for (instruction, device) in [
            ("I want to turn on the motor", "motor"),
            ("When the light switch is active the motor should enable", "motor"),
            ("turn on the drive", "drive"),
            ("turn on the DRIVE", "drive"),
            ("Drive on with the light switch.", "drive"),
            ("turn on my drive", "my_drive"),
            ("turn on my_drive", "my_drive"),
        ] {
            let s = summary(Some(&mdrive_map(device)), instruction);
            assert_eq!(lower(&s.outputs), ["enable"], "{instruction:?}: {s:?}");
            assert!(
                s.unnamed.is_empty(),
                "{instruction:?} names {device}'s enable: {s:?}"
            );
            assert_eq!(s.refusal(), None, "{instruction:?}");
        }
    }

    /// Only the outputs of the device named: another device's stay
    /// unnamed.
    #[test]
    fn a_device_names_only_its_own_outputs() {
        let map = "device motor enip-io 192.168.33.1 config=1\nout enable bool motor out:0.0\ndevice pump enip-io 192.168.33.2 config=1\nout vmax int pump out:8:u32\nin light_switch bool pump in:0.0\n";
        let both = enabled().replace("vmax := 0;", "vmax := 10;");
        let s = summary_of(Some(map), &both, "turn on the motor");
        assert_eq!(lower(&s.unnamed), ["vmax"], "{s:?}");
        let s = summary_of(Some(map), &both, "run the pump");
        assert_eq!(lower(&s.unnamed), ["enable"], "{s:?}");
        let s = summary_of(Some(map), &both, "run the pump and the motor");
        assert!(s.unnamed.is_empty(), "{s:?}");
    }

    /// What does not name the drive: another device's name, a word that is
    /// no device, the device's name inside a longer identifier, an empty
    /// or unreadable io.map, no io.map, an instruction of white space. The
    /// output is a warning, never a refusal.
    #[test]
    fn what_does_not_name_the_device_only_warns() {
        let motor = mdrive_map("motor");
        let cases: Vec<(Option<&str>, &str)> = vec![
            (Some(&motor), "turn on the panel"),
            (Some(&motor), "turn on the pump"),
            (Some(&motor), "turn on motor_2"),
            (Some(&motor), "set motor_mode to 1"),
            (Some(&motor), "turn on the motorway lights"),
            (Some(&motor), "turn on the servomotor"),
            (Some(&motor), "   \n\t  "),
            (Some(&motor), ""),
            (Some(""), "I want to turn on the motor"),
            (Some("# nothing yet\n\n"), "I want to turn on the motor"),
            (
                Some("device\nout\nout enable\ndevice motor\n\u{0}\u{feff}"),
                "turn on the pump",
            ),
            (None, "I want to turn on the motor"),
        ];
        for (map, instruction) in cases {
            let s = summary(map, instruction);
            assert_eq!(lower(&s.outputs), ["enable"], "{instruction:?} {map:?}: {s:?}");
            assert_eq!(lower(&s.unnamed), ["enable"], "{instruction:?} {map:?}: {s:?}");
            assert_eq!(
                s.refusal(),
                None,
                "{instruction:?} {map:?}: an unnamed output refuses nothing"
            );
        }
    }

    /// An example's outputs, each on one of io.map's reserved words (box,
    /// screen, sim, module), and the drive's `enable` on a real device.
    const PSEUDO: &str = "PROGRAM main\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\n  valve : BOOL;\n  count : INT;\n  level : INT;\n  speed : INT;\n  enable : BOOL;\nEND_VAR\nlamp := start;\nvalve := FALSE;\ncount := 0;\nlevel := 0;\nspeed := 0;\nenable := FALSE;\nEND_PROGRAM\n";

    const PSEUDO_MAP: &str = "in  start bool box di:0\nout lamp bool box do:0\nout valve bool box do:1\nout count int screen\nout level int sim\nout speed int module\ndevice motor enip-io 192.168.33.1 config=1\nout enable bool motor out:0.0\n";

    /// The change from [`PSEUDO`] that moves valve, count, level, speed
    /// and enable, with `map`, named by `named_by`.
    fn pseudo(map: &str, named_by: &[&str]) -> Vec<String> {
        let new = PSEUDO
            .replace("valve := FALSE;", "valve := start;")
            .replace("count := 0;", "count := 1;")
            .replace("level := 0;", "level := 2;")
            .replace("speed := 0;", "speed := 3;")
            .replace("enable := FALSE;", "enable := start;");
        let mut old = Files::new();
        old.insert("main.st".into(), PSEUDO.into());
        old.insert("io.map".into(), map.into());
        let mut next = old.clone();
        next.insert("main.st".into(), new);
        let s = summarize(&old, &next, "main.st", crate::playground::SIZES, named_by).0;
        let mut u = lower(&s.unnamed);
        u.sort();
        u
    }

    /// io.map's reserved device words are not devices a person names
    /// (Nick's review, 2026-11-29): an example puts every BOOL output on
    /// `box` and every other on `screen`, so "the box" or "the screen"
    /// would silence every warning. A real device still names its own.
    #[test]
    fn a_reserved_device_word_names_no_output() {
        let all = ["count", "enable", "level", "speed", "valve"];
        for instruction in [
            "when the box starts, turn on the lamp",
            "show the count on the screen",
            "show it on the screen",
            "the boxes",
            "the box's lamp",
            "run it on the sim",
            "the module",
            "BOX SCREEN SIM MODULE",
        ] {
            let mut want: Vec<&str> = all.to_vec();
            if instruction.contains("count") {
                want.retain(|o| *o != "count");
            }
            assert_eq!(pseudo(PSEUDO_MAP, &[instruction]), want, "{instruction:?}");
        }
        assert_eq!(
            pseudo(PSEUDO_MAP, &["turn on the motor on the box"]),
            ["count", "level", "speed", "valve"],
            "the real device still names its enable"
        );
    }

    /// A device token that is not a device name (`*`, a leading digit, a
    /// dash) is no device, so no text names an output through it: not
    /// the `(* ... *)` of a block in focus, not the token typed as is.
    #[test]
    fn a_device_token_that_is_no_device_name_names_nothing() {
        for (token, said) in [
            ("*", "(* keep it as it is *)"),
            ("(", "set it (now)"),
            ("9lives", "turn on 9lives"),
            ("motor-1", "turn on motor-1"),
        ] {
            let map = format!("out enable bool {token} x\n");
            let mut old = Files::new();
            old.insert("main.st".into(), MDRIVE.into());
            old.insert("io.map".into(), map);
            let mut next = old.clone();
            next.insert("main.st".into(), enabled());
            let s = summarize(
                &old,
                &next,
                "main.st",
                crate::playground::SIZES,
                &["turn it on", said],
            )
            .0;
            assert_eq!(lower(&s.unnamed), ["enable"], "{token:?} with {said:?}: {s:?}");
            assert_eq!(s.refusal(), None, "{token:?}");
        }
    }

    /// A very long instruction is read whole.
    #[test]
    fn a_very_long_instruction_names_the_device_anywhere_in_it() {
        let map = mdrive_map("motor");
        let long = "keep everything else as it is ".repeat(500);
        let none: [&str; 0] = [];
        let end = summary(Some(&map), &format!("{long} and turn on the motor"));
        assert_eq!(lower(&end.unnamed), none, "named at the end");
        let start = summary(Some(&map), &format!("turn on the motor, {long}"));
        assert_eq!(lower(&start.unnamed), none, "named at the start");
        assert_eq!(lower(&summary(Some(&map), &long).unnamed), ["enable"]);
    }

    /// The cap and a change that cannot be read still refuse, whatever the
    /// instruction names.
    #[test]
    fn the_cap_and_an_unreadable_change_still_refuse() {
        let map = mdrive_map("motor");
        let notes = (0..31).fold(String::new(), |mut s, k| {
            let _ = writeln!(s, "(* note {k} *)");
            s
        });
        let big = enabled().replace("END_PROGRAM\n", &format!("{notes}END_PROGRAM\n"));
        for instruction in ["turn on the motor", "turn it on"] {
            let s = summary_of(Some(&map), &big, instruction);
            let r = s.refusal().unwrap_or_default();
            assert!(r.contains("Too big for one step"), "{instruction:?}: {r:?}");
        }
        let broken = MDRIVE.replace("enable := FALSE;", "enable := ;\nfoo(");
        let s = summary_of(Some(&map), &broken, "turn on the motor");
        assert!(
            s.refusal().is_some(),
            "a change that does not build is refused: {s:?}"
        );
    }
}

// ---- a held change and the project it was made in (cards
// `show-changes-wrong-rows` and `held-summary-wrong-project`, 2026-11-29) ----

/// A project other than `mine`: nothing of [`LAMP`] in it.
const TANK: &str = "PROGRAM tank\nVAR_INPUT\n  level : BOOL;\nEND_VAR\nVAR_OUTPUT\n  pump : BOOL;\nEND_VAR\npump := level;\nEND_PROGRAM\n";

/// A program of twelve outputs, `lamp` and `o1` to `o11`, each following
/// `start`: inverting them all is past the cap of one step.
fn twelve() -> String {
    let mut out =
        String::from("PROGRAM lamp\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\n");
    for k in 1..=11 {
        let _ = writeln!(out, "  o{k} : BOOL;");
    }
    out.push_str("END_VAR\nlamp := start;\n");
    for k in 1..=11 {
        let _ = writeln!(out, "o{k} := start;");
    }
    out.push_str("END_PROGRAM\n");
    out
}

/// [`twelve`] with every output inverted.
fn twelve_inverted() -> String {
    twelve().replace(":= start;", ":= NOT start;")
}

/// Opens project `other` (made with `main`) beside whatever the page holds.
fn open_other(h: &mut Harness, main: &str) {
    let v = sim(h);
    v.proj.create("other", None);
    v.proj.files.insert("main.st".into(), main.into());
    v.proj.save();
    v.open_project("other");
    v.proj.open_file("main.st");
    h.wait(0.3);
    assert_eq!(sim(h).proj.open, "other");
}

fn open_mine(h: &mut Harness) {
    sim(h).open_project("mine");
    sim(h).proj.open_file("main.st");
    h.wait(0.3);
    assert_eq!(sim(h).proj.open, "mine");
}

/// What `other`'s page must show with `mine`'s change held: its own file
/// in the Code tab and nothing of the proposal for `mine`.
fn assert_other_is_drawn_as_itself(h: &Harness, when: &str) {
    assert!(
        !h.has("st proposed"),
        "{when}: the proposal for mine is the Code tab's file in other"
    );
    assert!(
        !h.drew("lamp := NOT start;"),
        "{when}: mine's proposed line is drawn in other"
    );
    assert!(
        h.drew("pump := level;"),
        "{when}: other's own file is what the Code tab shows"
    );
}

/// With `mine`'s change held and shown, opening `other` does not draw it as
/// `other`'s: the Code tab is `other`'s file, nothing of the proposal for
/// `mine` is on it. Nothing is written into `other`, and `mine`'s change is
/// still held. Pressing Show Changes there, if the page offers it, changes
/// no drawing of `other`.
#[test]
fn a_shown_change_is_not_drawn_as_another_projects_file() {
    let (mut h, store) = held();
    h.press("agent show changes");
    h.app.chrome.show_code();
    h.wait(0.3);
    assert!(
        h.has("st proposed") && h.drew("lamp := NOT start;"),
        "setup: shown in mine"
    );
    let saved = store.0.borrow().clone();
    open_other(&mut h, TANK);
    h.app.chrome.show_code();
    h.wait(0.3);
    assert_other_is_drawn_as_itself(&h, "shown, then other opened");
    assert_eq!(held_instruction(&mut h).as_deref(), Some("invert the lamp"));
    assert_eq!(sim(&mut h).proj.files["main.st"], TANK, "other is untouched");

    // Show Changes pressed with other open (when offered), twice: on, off.
    for turn in ["on", "off"] {
        if h.has("agent show changes") {
            h.press("agent show changes");
            h.wait(0.3);
            assert_other_is_drawn_as_itself(&h, &format!("Show Changes pressed {turn} in other"));
        }
    }
    assert_eq!(sim(&mut h).proj.files["main.st"], TANK, "other is untouched");
    assert_eq!(held_instruction(&mut h).as_deref(), Some("invert the lamp"));
    let _ = saved;
}

/// Show Changes pressed for the first time with `other` open, the change
/// held for `mine`, is not drawn as `other`'s either.
#[test]
fn show_changes_pressed_in_another_project_does_not_draw_the_change_as_its_file() {
    let (mut h, _) = held_then_other_with(TANK);
    h.app.chrome.show_code();
    h.wait(0.3);
    if h.has("agent show changes") {
        h.press("agent show changes");
        h.wait(0.3);
    }
    assert_other_is_drawn_as_itself(&h, "Show Changes pressed in other");
    assert_eq!(sim(&mut h).proj.files["main.st"], TANK);
}

/// [`held`] in `mine`, then `other` (made with `main`) open.
fn held_then_other_with(main: &str) -> (Harness, Store) {
    let (mut h, store) = held();
    open_other(&mut h, main);
    assert_eq!(held_instruction(&mut h).as_deref(), Some("invert the lamp"));
    (h, store)
}

/// Back in `mine`, its change is held as it was (the same size, cap and
/// warning), Show Changes draws it as `mine`'s again, and Apply writes it
/// into `mine` and nothing into `other`.
#[test]
fn back_in_the_project_a_held_change_is_there_and_correct() {
    let (mut h, _) = held();
    let before = sim(&mut h).instruct.pending.as_ref().map(|p| p.summary.clone());
    assert!(before.is_some());
    h.press("agent show changes");
    h.wait(0.3);
    open_other(&mut h, TANK);
    open_mine(&mut h);
    h.app.chrome.show_code();
    h.wait(0.3);
    let now = sim(&mut h).instruct.pending.as_ref().map(|p| p.summary.clone());
    assert_eq!(
        now, before,
        "the same size, outputs, cap and warning as it was held with"
    );
    assert!(
        sim(&mut h)
            .instruct
            .pending
            .as_ref()
            .is_some_and(|p| p.apply.project == "mine"),
        "held for mine"
    );
    if !sim(&mut h).instruct.pending.as_ref().is_some_and(|p| p.showing) {
        h.press("agent show changes");
    }
    h.wait(0.3);
    assert!(h.has("st proposed"), "Show Changes draws it in mine");
    assert!(h.drew("lamp := NOT start;"), "mine's proposal");
    h.apply_by_arrow();
    h.wait(0.2);
    assert_eq!(main_st(&h), inverted(), "applied in its own project");
    assert!(sim(&mut h).instruct.pending.is_none());
    open_other(&mut h, TANK);
    assert_eq!(
        sim(&mut h).proj.files["main.st"],
        TANK,
        "nothing written into other"
    );
}

/// The Agent answers while `other` is open: sends in `mine` (`files`, the
/// first is open), opens `other` made with `other_main` before any answer
/// arrives, then answers with `code` and `scenario`. Returns the page with
/// `other` open.
fn answered_in_other(
    files: &[(&str, &str)],
    other_main: &str,
    instruction: &str,
    code: &str,
    scenario: &str,
) -> Harness {
    let (mut h, _) = page_of(files);
    sim(&mut h).instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    assert!(sim(&mut h).instruct.busy(), "{:?}", sim(&mut h).instruct.outcome);
    open_other(&mut h, other_main);
    let answer = format!("Why: as asked.\n\n```st\n{code}```\n\n{scenario}");
    for _ in 0..5 {
        let n = sim(&mut h).link.sent.len();
        reply(sim(&mut h), &answer);
        h.wait(0.2);
        if !sim(&mut h).instruct.busy() || sim(&mut h).link.sent.len() == n {
            break;
        }
    }
    h
}

/// An answer for `mine` that comes in while `other` is open is either not
/// held at all, or held for `mine` with the size, the refusal and the warning
/// of `mine`'s file: never measured against `other`'s. Nothing is written
/// into either project. Back in `mine`, a change held is held correctly:
/// Apply writes it when it is within the cap and is off when it is not, and
/// a change not held leaves `mine` as it was.
fn assert_measured_in_mine(
    mut h: Harness,
    mine_files: &Files,
    mine_main: &str,
    other_main: &str,
    proposed: &str,
    refused: bool,
) {
    assert_eq!(
        sim(&mut h).proj.files["main.st"],
        other_main,
        "nothing written into other"
    );
    let held = sim(&mut h).instruct.pending.clone();
    if let Some(p) = &held {
        assert_eq!(p.apply.project, "mine", "held for the project it was asked in");
        let own = crate::change::of_apply(mine_files, &p.apply, "", crate::playground::SIZES);
        assert_eq!(
            p.summary.refusal().is_some(),
            refused,
            "refusal: {:?}",
            p.summary.refusal()
        );
        assert_eq!(
            (p.summary.blocks(), p.summary.lines(), p.summary.over_cap()),
            (own.blocks(), own.lines(), own.over_cap()),
            "the size is that of mine's file"
        );
    }
    open_mine(&mut h);
    assert_eq!(main_st(&h), mine_main, "nothing written into mine");
    let again = sim(&mut h).instruct.pending.clone();
    assert_eq!(again.is_some(), held.is_some(), "held the same with mine open");
    if let Some(p) = again {
        assert_eq!(
            p.summary.refusal().is_some(),
            refused,
            "refusal in mine: {:?}",
            p.summary.refusal()
        );
        h.apply_by_arrow();
        h.wait(0.2);
        if refused {
            assert_eq!(main_st(&h), mine_main, "Apply is off for a change past the cap");
            assert!(
                sim(&mut h).instruct.pending.is_some(),
                "and the change stays held"
            );
        } else {
            assert_eq!(main_st(&h), proposed, "Apply writes it in mine");
        }
    }
}

/// An answer for `mine`, a small change, arrives with `other` open, a file
/// that differs from it past the cap in every way. Measured against
/// `other`'s file the change would be refused as too big; it is not.
#[test]
fn an_answer_that_arrives_in_another_project_is_not_refused_by_its_file() {
    let (big, small) = (twelve(), inverted());
    let files: Files = [("main.st".to_string(), LAMP.to_string())].into();
    // The control: the wrong project's file would refuse it.
    let apply = crate::instruct::Apply {
        project: "mine".into(),
        scope: crate::scope::Scope::File("main.st".into()),
        file: "main.st".into(),
        text: small.clone(),
        tests: vec![],
        warnings: vec![],
        record: String::new(),
        status: String::new(),
        why: None,
        instruction: "invert the lamp".into(),
    };
    let wrong: Files = [("main.st".to_string(), big.clone())].into();
    assert!(
        crate::change::of_apply(&wrong, &apply, "", crate::playground::SIZES)
            .refusal()
            .is_some(),
        "setup: against the twelve outputs the change is past the cap"
    );
    assert!(
        crate::change::of_apply(&files, &apply, "", crate::playground::SIZES)
            .refusal()
            .is_none(),
        "setup: against its own file it is within it"
    );
    let h = answered_in_other(
        &[("main.st", LAMP)],
        &big,
        "invert the lamp",
        &small,
        &lamp_inverted(),
    );
    assert_measured_in_mine(h, &files, LAMP, &big, &small, false);
}

/// An answer for `mine`, which has twelve outputs and inverts them all
/// (past the cap), arrives with `other` open, whose file is the very file
/// proposed (no change against it at all). Measured against `other`'s file
/// the change would be within the cap; it is not applied past it.
#[test]
fn an_answer_that_arrives_in_another_project_is_not_passed_by_its_file() {
    let (big, flipped) = (twelve(), twelve_inverted());
    let files: Files = [("main.st".to_string(), big.clone())].into();
    let apply = crate::instruct::Apply {
        project: "mine".into(),
        scope: crate::scope::Scope::File("main.st".into()),
        file: "main.st".into(),
        text: flipped.clone(),
        tests: vec![],
        warnings: vec![],
        record: String::new(),
        status: String::new(),
        why: None,
        instruction: "invert every output".into(),
    };
    assert!(
        crate::change::of_apply(&files, &apply, "", crate::playground::SIZES)
            .refusal()
            .is_some(),
        "setup: against its own file the change is past the cap"
    );
    let same: Files = [("main.st".to_string(), flipped.clone())].into();
    assert!(
        crate::change::of_apply(&same, &apply, "", crate::playground::SIZES)
            .refusal()
            .is_none(),
        "setup: against the file proposed it is no change"
    );
    let h = answered_in_other(
        &[("main.st", &big)],
        &flipped,
        "invert every output",
        &flipped,
        &lamp_inverted(),
    );
    assert_measured_in_mine(h, &files, &big, &flipped, &flipped, true);
}

// ---- Show Changes and Apply for a change held in another project ----

/// A project name as long as one may be (48 characters).
fn long_name() -> String {
    format!("feeder_station_{}", "a".repeat(33))
}

/// [`held`] in a project called `name`: `mine`'s page, the project renamed
/// before the instruction is sent.
fn held_named(name: &str) -> (Harness, Store) {
    let (mut h, store) = page_with(LAMP);
    sim(&mut h).proj.rename("mine", name);
    h.wait(0.2);
    assert_eq!(sim(&mut h).proj.open, name);
    ask(&mut h, "invert the lamp", &inverted(), &lamp_inverted());
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    (h, store)
}

/// The right panel and the left one as they are now.
fn panels(h: &Harness) -> (eframe::egui::Rect, eframe::egui::Rect) {
    (h.rect("left"), h.rect("right"))
}

/// With another project open, Show Changes for the change held for `A` is
/// off: the control is there, inside the right panel at its default width
/// (a long name too), its tip names `A`, and the tip does not move either
/// panel. A click does nothing: nothing is shown and nothing drawn of the
/// change. Apply, by click or by Enter, writes nothing into either project.
/// Discard drops the change and writes nothing. Back in `A` Show Changes
/// works again, with no tip about another project.
#[test]
fn show_changes_is_off_in_another_project_and_its_tip_names_the_project() {
    for name in ["mine".to_string(), long_name()] {
        let (mut h, store) = held_named(&name);
        open_other(&mut h, TANK);
        h.app.chrome.show_code();
        h.wait(0.3);
        let saved = store.0.borrow().clone();
        let edge = h.size.x - crate::editor::RIGHT_W;
        for key in ["agent show changes", "agent apply", "agent discard"] {
            assert!(h.has(key), "{name}: {key} is on the page");
            let r = h.rect(key);
            assert!(
                r.left() >= edge - 1.0 && r.right() <= h.size.x + 1.0,
                "{name}: {key} {r:?} stays in the panel's default {} pt",
                crate::editor::RIGHT_W
            );
        }
        let before = panels(&h);
        let tip = tip_of(&mut h, "agent show changes").join(" ");
        assert!(
            tip.contains(&name),
            "{name}: the tip names the project the change is for: {tip:?}"
        );
        assert_eq!(panels(&h), before, "{name}: the tip moved a panel");
        let tip = tip_of(&mut h, "agent apply").join(" ");
        assert!(tip.contains(&name), "{name}: Apply's tip names it too: {tip:?}");

        h.press("agent show changes");
        h.wait(0.3);
        assert!(
            !sim(&mut h).instruct.pending.as_ref().is_some_and(|p| p.showing),
            "{name}: the click turned Show Changes on"
        );
        assert_other_is_drawn_as_itself(&h, &name);
        h.press("agent apply");
        h.wait(0.2);
        h.key(eframe::egui::Modifiers::NONE, eframe::egui::Key::Enter);
        h.key(eframe::egui::Modifiers::COMMAND, eframe::egui::Key::Enter);
        h.wait(0.2);
        assert_eq!(main_st(&h), TANK, "{name}: nothing written into other");
        assert_eq!(*store.0.borrow(), saved, "{name}: nothing saved");
        assert!(
            held_instruction(&mut h).is_some(),
            "{name}: the change is still held"
        );

        h.press("agent discard");
        h.wait(0.2);
        assert!(sim(&mut h).instruct.pending.is_none(), "{name}: discarded");
        assert_eq!(main_st(&h), TANK, "{name}: Discard wrote nothing");
        assert_eq!(*store.0.borrow(), saved, "{name}: Discard saved nothing");
    }
}

/// Back in its own project the button is on again, with its usual tip, and
/// a click shows the change.
#[test]
fn back_in_the_project_show_changes_works_and_its_tip_is_the_usual_one() {
    let (mut h, _) = held_then_other_with(TANK);
    open_mine(&mut h);
    h.app.chrome.show_code();
    h.wait(0.3);
    let tip = tip_of(&mut h, "agent show changes").join(" ");
    assert!(
        !tip.contains("mine"),
        "no word of another project in mine: {tip:?}"
    );
    h.press("agent show changes");
    h.wait(0.3);
    assert!(
        h.has("st proposed") && h.drew("lamp := NOT start;"),
        "shown in mine"
    );
}

/// A change held for a project that was renamed or deleted is for a name
/// nobody has open: Show Changes and Apply are off, naming it, and write
/// nothing; Discard drops it.
#[test]
fn a_change_held_for_a_project_renamed_or_deleted_is_off_and_writes_nothing() {
    type Step = fn(&mut Harness);
    let cases: [(&str, Step); 2] = [
        ("renamed", |h| sim(h).proj.rename("mine", "mine2")),
        ("deleted", |h| sim(h).proj.delete("mine")),
    ];
    for (how, step) in cases {
        let (mut h, store) = held();
        h.press("agent show changes");
        h.app.chrome.show_code();
        h.wait(0.3);
        step(&mut h);
        h.wait(0.4);
        h.app.chrome.show_code();
        let open = sim(&mut h).proj.open.clone();
        let text = sim(&mut h).proj.files.clone();
        let saved = store.0.borrow().clone();
        assert!(!h.has("st proposed"), "{how}: drawn as {open}'s file");
        assert!(!h.drew("lamp := NOT start;"), "{how}: drawn in {open}");
        let tip = tip_of(&mut h, "agent apply").join(" ");
        assert!(tip.contains("mine"), "{how}: Apply's tip names mine: {tip:?}");
        h.press("agent apply");
        h.wait(0.2);
        assert_eq!(sim(&mut h).proj.files, text, "{how}: nothing written into {open}");
        assert_eq!(*store.0.borrow(), saved, "{how}: nothing saved");
        assert!(held_instruction(&mut h).is_some(), "{how}: still held");
        h.press("agent discard");
        h.wait(0.2);
        assert!(sim(&mut h).instruct.pending.is_none(), "{how}: discarded");
        assert_eq!(sim(&mut h).proj.files, text, "{how}: Discard wrote nothing");
    }
}

/// A project that takes the name of the one a change is held for is not
/// that project. The change was made for the file of one project, and
/// Apply must never write it into another, whatever file the new one holds
/// (card `show-changes-wrong-rows`, reuse of a name, 2026-12-01):
/// - `other` renamed to `mine` after `mine` was renamed away, both with the
///   same program;
/// - `mine` deleted, then a zip named `mine` uploaded with the same program;
/// - `mine` deleted, then a new `mine` made (a different program): the
///   proposal is not drawn as its file.
///
/// A safe alternative passes: the change dropped, or Apply refused with a
/// reason. Apply may do nothing, but must write nothing.
#[test]
fn a_change_is_not_written_or_drawn_into_a_project_that_took_its_name() {
    use helmsman_project::Files as Zip;
    type Step = Box<dyn Fn(&mut Harness)>;
    let zip = |main: &str| {
        Zip([("main.st".to_string(), main.to_string())].into())
            .to_zip()
            .unwrap()
    };
    let uploaded = zip(LAMP);
    let cases: Vec<(&str, Step)> = vec![
        (
            "other renamed to mine",
            Box::new(|h| {
                open_other(h, LAMP);
                sim(h).proj.rename("mine", "old");
                sim(h).proj.rename("other", "mine");
            }),
        ),
        (
            "mine deleted, a zip named mine uploaded",
            Box::new(move |h| {
                sim(h).proj.delete("mine");
                h.wait(0.3);
                sim(h).proj.upload("mine.zip", &uploaded);
            }),
        ),
        (
            "mine deleted, a new mine made",
            Box::new(|h| {
                sim(h).proj.delete("mine");
                h.wait(0.3);
                sim(h).proj.create("mine", None);
            }),
        ),
    ];
    let mut wrong = Vec::new();
    for (how, step) in cases {
        let (mut h, _) = held();
        h.press("agent show changes");
        h.app.chrome.show_code();
        h.wait(0.3);
        step(&mut h);
        h.wait(0.4);
        h.app.chrome.show_code();
        assert_eq!(sim(&mut h).proj.open, "mine", "{how}: setup");
        let before = sim(&mut h).proj.files.clone();
        if h.has("st proposed") || h.drew("lamp := NOT start;") {
            wrong.push(format!(
                "{how}: the old change is drawn as the new project's file"
            ));
        }
        if h.has("agent apply") {
            h.press("agent apply");
            h.wait(0.3);
        }
        if sim(&mut h).proj.files != before {
            wrong.push(format!(
                "{how}: Apply wrote the old change into the project that took the name"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// ---- a project this page renamed, deleted or replaced ----
//
// A change held for it can only be discarded, and an instruction running
// for it ends: its answer is never held or written, whoever has the name
// afterwards (cards `show-changes-wrong-rows`, `held-summary-wrong-project`).

fn zip_of(main: &str) -> Vec<u8> {
    helmsman_project::Files([("main.st".to_string(), main.to_string())].into())
        .to_zip()
        .unwrap()
}

/// `mine.zip` with `main` uploaded, and Replace pressed when the name is
/// taken, as the page's controls do it.
fn replace_mine(h: &mut Harness, main: &str) {
    sim(h).proj.upload("mine.zip", &zip_of(main));
    if sim(h).proj.pending.is_some() {
        sim(h).proj.replace();
    }
    h.wait(0.3);
}

/// Nothing of the change held for `mine` is drawn, Apply writes nothing,
/// it stays held until Discard, and Discard drops it. What went wrong.
fn sim_off_for_good(h: &mut Harness, what: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    h.app.chrome.show_code();
    h.wait(0.3);
    if h.has("st proposed") || h.drew("lamp := NOT start;") {
        wrong.push(format!("{what}: drawn as the open file"));
    }
    if h.has("agent show changes") {
        h.press("agent show changes");
        h.wait(0.3);
        if h.has("st proposed") {
            wrong.push(format!("{what}: Show Changes drew it"));
        }
    }
    let before = sim(h).proj.files.clone();
    if h.has("agent apply") {
        h.press("agent apply");
        h.wait(0.3);
    }
    h.key(eframe::egui::Modifiers::NONE, eframe::egui::Key::Enter);
    h.key(eframe::egui::Modifiers::COMMAND, eframe::egui::Key::Enter);
    h.wait(0.2);
    if sim(h).proj.files != before {
        wrong.push(format!("{what}: Apply wrote the change"));
    }
    if held_instruction(h).is_none() {
        wrong.push(format!("{what}: dropped before Discard"));
    } else {
        h.press("agent discard");
        h.wait(0.2);
        if held_instruction(h).is_some() {
            wrong.push(format!("{what}: Discard did not drop it"));
        }
    }
    wrong
}

/// Replace of the project a change is held for, with the same text and with
/// another, with Show Changes on or off: never drawn, never written.
#[test]
fn replace_with_a_held_change_never_draws_or_writes_it() {
    let mut wrong = Vec::new();
    for text in [LAMP, TANK] {
        for shown in [true, false] {
            let (mut h, _) = held();
            if shown {
                h.press("agent show changes");
                h.app.chrome.show_code();
                h.wait(0.3);
            }
            replace_mine(&mut h, text);
            assert_eq!(sim(&mut h).proj.open, "mine", "setup");
            wrong.extend(sim_off_for_good(
                &mut h,
                &format!("replaced with {:?}, shown {shown}", text.lines().next()),
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The answer of an instruction running for `mine` comes after `mine` was
/// replaced (or deleted and uploaded under the name, with no frame between):
/// the run has ended, nothing is held or written, nothing asked again.
#[test]
fn an_instruction_running_in_a_replaced_project_ends_and_holds_nothing() {
    let mut wrong = Vec::new();
    for text in [LAMP, TANK] {
        for how in ["replace", "delete and upload"] {
            let (mut h, _) = page_of(&[("main.st", LAMP)]);
            sim(&mut h).instruct.draft = "invert the lamp".into();
            // Typed: the row's one button is Send again.
            h.frame(vec![]);
            h.press("agent send");
            h.frame(vec![]);
            assert!(sim(&mut h).instruct.busy(), "setup");
            if how == "replace" {
                replace_mine(&mut h, text);
            } else {
                sim(&mut h).proj.delete("mine");
                sim(&mut h).proj.upload("mine.zip", &zip_of(text));
            }
            let answer = format!(
                "Why: as asked.\n\n```st\n{}```\n\n{}",
                inverted(),
                lamp_inverted()
            );
            reply(sim(&mut h), &answer);
            h.wait(0.3);
            let what = format!("{how}, {:?}", text.lines().next());
            if sim(&mut h).instruct.busy() {
                wrong.push(format!("{what}: still running"));
            }
            if sim(&mut h).instruct.pending.is_some() {
                wrong.push(format!("{what}: held for the project that took the name"));
            }
            if sim(&mut h).instruct.outcome.is_none() {
                wrong.push(format!("{what}: the page does not say the run ended"));
            }
            if sim(&mut h).link.sent.len() != 1 {
                wrong.push(format!("{what}: the Agent was asked again"));
            }
            if sim(&mut h).proj.open == "mine" && main_st(&h) != text {
                wrong.push(format!("{what}: written into the new project"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A first answer that fails its checks asks the Agent again; the project
/// is replaced before the second answer comes: the run ends, and the second
/// answer is not held.
#[test]
fn a_retry_running_when_the_project_is_replaced_ends_and_holds_nothing() {
    let (mut h, _) = page_of(&[("main.st", LAMP)]);
    sim(&mut h).instruct.draft = "invert the lamp".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    let broken = "Why: x.\n\n```st\nPROGRAM lamp\nlamp := ;\nEND_PROGRAM\n```\n";
    reply(sim(&mut h), broken);
    h.wait(0.2);
    assert!(sim(&mut h).instruct.busy(), "setup: the Agent was asked again");
    let asked = sim(&mut h).link.sent.len();
    replace_mine(&mut h, LAMP);
    let answer = format!(
        "Why: as asked.\n\n```st\n{}```\n\n{}",
        inverted(),
        lamp_inverted()
    );
    reply(sim(&mut h), &answer);
    h.wait(0.3);
    assert!(!sim(&mut h).instruct.busy(), "the run ended");
    assert!(sim(&mut h).instruct.pending.is_none(), "nothing held");
    assert_eq!(main_st(&h), LAMP, "nothing written");
    assert_eq!(sim(&mut h).link.sent.len(), asked, "nothing asked again");
}

/// `mine` renamed and another project renamed to `mine`, each with the page
/// drawn between, before the answer comes: nothing is held or written.
#[test]
fn a_rename_and_another_project_renamed_to_the_name_end_the_running_instruction() {
    let (mut h, _) = page_of(&[("main.st", LAMP)]);
    sim(&mut h).instruct.draft = "invert the lamp".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    sim(&mut h).proj.rename("mine", "retired");
    h.wait(0.3);
    sim(&mut h).proj.create("stand_in", None);
    sim(&mut h).proj.files.insert("main.st".into(), LAMP.into());
    sim(&mut h).proj.save();
    sim(&mut h).proj.rename("stand_in", "mine");
    h.wait(0.3);
    sim(&mut h).open_project("mine");
    sim(&mut h).proj.open_file("main.st");
    h.wait(0.3);
    let answer = format!(
        "Why: as asked.\n\n```st\n{}```\n\n{}",
        inverted(),
        lamp_inverted()
    );
    reply(sim(&mut h), &answer);
    h.wait(0.3);
    assert!(!sim(&mut h).instruct.busy());
    assert!(sim(&mut h).instruct.pending.is_none(), "nothing held");
    assert_eq!(main_st(&h), LAMP, "nothing written");
}

/// After the loss: the marked change is carried into no request, Discard
/// drops it, and a new instruction in the new project is held, shown and
/// applied as usual.
#[test]
fn after_discard_a_new_instruction_in_the_replaced_project_works() {
    let (mut h, _) = held();
    replace_mine(&mut h, LAMP);
    // Refused or sent, the request holds nothing of the marked change.
    sim(&mut h).instruct.draft = "turn the horn on".into();
    h.frame(vec![]);
    h.press("agent send");
    h.frame(vec![]);
    if sim(&mut h).instruct.busy() {
        let asked = asked_last(&mut h).to_lowercase();
        assert!(
            !asked.contains("invert the lamp") && !asked.contains("not applied"),
            "the marked change is carried: {asked}"
        );
        h.press("agent stop");
        h.wait(0.2);
    }
    h.press("agent discard");
    h.wait(0.2);
    assert!(sim(&mut h).instruct.pending.is_none(), "Discard clears it");
    ask(&mut h, "invert the lamp", &inverted(), &lamp_inverted());
    assert!(
        sim(&mut h).instruct.pending.is_some(),
        "{:?}",
        sim(&mut h).instruct.outcome
    );
    h.app.chrome.show_code();
    h.press("agent show changes");
    h.wait(0.3);
    assert!(h.has("st proposed") && h.drew("lamp := NOT start;"), "shown");
    h.apply_by_arrow();
    h.wait(0.2);
    assert_eq!(main_st(&h), inverted(), "applied");
}

/// Acts on ANOTHER project, a file imported into the open one and going back
/// in History leave the held change alone: it is held for the project open
/// and Apply writes it.
#[test]
fn acts_on_another_project_an_import_and_history_leave_the_held_change_alone() {
    let (mut h, _) = held();
    open_other(&mut h, TANK);
    sim(&mut h).proj.rename("other", "other_two");
    sim(&mut h).proj.delete("other_two");
    open_mine(&mut h);
    sim(&mut h)
        .proj
        .upload("extra.st", b"PROGRAM extra\nEND_PROGRAM\n");
    h.wait(0.2);
    assert_eq!(sim(&mut h).proj.open, "mine");
    sim(&mut h).proj.open_file("main.st");
    let first = sim(&mut h).proj.revisions().first().map(|r| r.n);
    if let Some(n) = first {
        assert!(sim(&mut h).proj.restore(n), "History goes back");
    }
    sim(&mut h).proj.open_file("main.st");
    h.app.chrome.show_code();
    h.wait(0.3);
    assert!(held_instruction(&mut h).is_some(), "still held");
    h.apply_by_arrow();
    h.wait(0.3);
    assert_eq!(main_st(&h), inverted(), "Apply wrote it");
}

/// A rename to the name the project has, or to a name that is taken, is
/// refused by the page before it does anything: the held change keeps
/// working, and an instruction running keeps running and is held when it is
/// answered.
#[test]
fn a_rename_the_page_refuses_changes_nothing_for_a_held_change_or_a_run() {
    for to in ["mine", "other"] {
        let (mut h, _) = held();
        open_other(&mut h, TANK);
        open_mine(&mut h);
        sim(&mut h).proj.rename("mine", to);
        h.wait(0.3);
        assert_eq!(sim(&mut h).proj.open, "mine", "{to}: still mine");
        h.app.chrome.show_code();
        h.apply_by_arrow();
        h.wait(0.3);
        assert_eq!(main_st(&h), inverted(), "{to}: the held change still applies");

        let (mut h, _) = page_of(&[("main.st", LAMP)]);
        open_other(&mut h, TANK);
        open_mine(&mut h);
        sim(&mut h).instruct.draft = "invert the lamp".into();
        // Typed: the row's one button is Send again.
        h.frame(vec![]);
        h.press("agent send");
        h.frame(vec![]);
        assert!(sim(&mut h).instruct.busy(), "{to}: setup");
        sim(&mut h).proj.rename("mine", to);
        h.wait(0.2);
        assert!(sim(&mut h).instruct.busy(), "{to}: the run is still running");
        let answer = format!(
            "Why: as asked.\n\n```st\n{}```\n\n{}",
            inverted(),
            lamp_inverted()
        );
        reply(sim(&mut h), &answer);
        h.wait(0.3);
        assert!(sim(&mut h).instruct.pending.is_some(), "{to}: its answer is held");
    }
}
