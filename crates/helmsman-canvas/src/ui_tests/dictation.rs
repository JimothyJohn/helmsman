//! Speak instead of typing (Nick, 2026-12-12; docs/UI.md "Speak instead
//! of typing", docs/help/agent.md "You can also say it."). Where the
//! browser recognises speech on the device, a microphone is the first
//! button at the left of the Describe row; a press listens, the next
//! stops; the words are typed at the end of the box, the unsettled ones
//! replaced as they settle; speaking sends nothing; Send, Enter, a note
//! and a question that takes the box stop the listening; a press that
//! ends in no words says why (CLAUDE.md "Errors a user meets").
//!
//! The browser's half is wasm-only: on a desk build nothing reports
//! support, so these tests tell the microphone what a browser would
//! report ([`Ev`]) and drive the rest through the page as a person meets
//! it. Whether a failure shows where a failed instruction's line shows
//! cannot be reached from here (only the browser's reports reach the
//! tab), so that half is not pinned.

use eframe::egui::{Event, Key, Rect};
use proptest::prelude::*;

use super::enter_deploy::{focused_on, tab, tap_key};
use super::help_tab::with_program;
use super::proposal::open;
use super::steer_notes::{focus_box, ins, tab_onto, type_in, working};
use super::too_big_steps::{page, requests, screen_text, sim, tip_of, type_and_send};
use super::{App, Harness};
use crate::claude::{Free, Incoming, Takes};
use crate::dictate::{Dictation, Event as Ev, Phase, Support};
use crate::instruct::Instruct;
use crate::instruct_tests::{LAMP, latches, mine, reply, stream};

const MIC: &str = "agent microphone";

// ---- reporting what a browser would ----

fn ready() -> Ev {
    Ev::Support(Support::Ready, "en-US".into())
}

fn heard(settled: &str, hearing: &str) -> Ev {
    Ev::Heard {
        settled: settled.into(),
        hearing: hearing.into(),
    }
}

/// The box's microphone told `ev` on the playground page, then a frame.
fn tell(h: &mut Harness, ev: Ev) -> Option<String> {
    let i = &mut sim(h).instruct;
    let raised = i.dictation.apply(&mut i.draft, ev);
    h.frame(vec![]);
    raised
}

fn box_ins(h: &mut Harness) -> &mut Instruct {
    &mut h.app.boxv.as_mut().expect("the box page").instruct
}

/// The same on the box page.
fn tell_box(h: &mut Harness, ev: Ev) -> Option<String> {
    let i = box_ins(h);
    let raised = i.dictation.apply(&mut i.draft, ev);
    h.frame(vec![]);
    raised
}

/// The playground page, the browser able to listen on the device.
fn page_ready() -> Harness {
    let mut h = page();
    tell(&mut h, ready());
    h.wait(0.2);
    assert!(h.has(MIC), "a browser that can listens gets the microphone");
    h
}

/// Clicks the microphone and the browser says it listens.
fn listen(h: &mut Harness) {
    h.press(MIC);
    assert!(ins(h).dictation.listening(), "a click listens");
    tell(h, Ev::Started);
    assert_eq!(ins(h).dictation.phase(), Phase::Listening);
}

fn draft(h: &Harness) -> String {
    ins(h).draft.clone()
}

/// A signed-in engineer's box page, a program open, the Describe tab up.
fn box_page() -> Harness {
    let mut h = open("engineer");
    with_program(&mut h);
    h.press("tab claude");
    h.wait(0.3);
    assert!(h.has("agent instruction"), "the Describe tab is up");
    h
}

/// Every control the last frame drew in the Describe row (Send's row),
/// the box itself left out.
fn row(h: &Harness) -> Vec<(String, Rect)> {
    let end = ["agent send", "agent stop", "agent deploy"]
        .into_iter()
        .find_map(|k| h.app.chrome.rect(k))
        .expect("the row's end button");
    h.app
        .chrome
        .hits
        .iter()
        .filter(|(k, r)| {
            k.starts_with("agent ")
                && *k != "agent instruction"
                && r.center().y > end.top()
                && r.center().y < end.bottom()
        })
        .cloned()
        .collect()
}

/// The text is one clean line: no control character, no line or
/// paragraph separator, no space at either end.
#[track_caller]
fn one_clean_line(text: &str, when: &str) {
    assert!(
        !text
            .chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}'),
        "{when}: one line, no control characters: {text:?}"
    );
    assert_eq!(text.trim(), text, "{when}: no space at either end: {text:?}");
}

// ---- 1. No support, no microphone ----

#[test]
fn with_no_support_reported_there_is_no_microphone_on_the_page_or_the_box() {
    let mut h = page();
    h.wait(0.3);
    assert!(!ins(&h).dictation.shown());
    assert!(!h.has(MIC), "no microphone: {:?}", row(&h));
    type_and_send(&mut h, "make the lamp latch");
    h.wait(0.2);
    assert!(!h.has(MIC), "none while the Agent works either");
    // Asked and said it cannot (Support::None) is the same.
    tell(&mut h, Ev::Support(Support::None, "en-US".into()));
    h.wait(0.2);
    assert!(!h.has(MIC));
    assert!(
        !screen_text(&h).to_lowercase().contains("microphone"),
        "no word about one: {}",
        screen_text(&h)
    );

    let mut b = box_page();
    assert!(!h.has(MIC) && !b.has(MIC), "the box page has none either");
    tell_box(&mut b, Ev::Support(Support::None, "en-US".into()));
    b.wait(0.2);
    assert!(!b.has(MIC));
}

#[test]
fn support_withdrawn_puts_the_row_back_as_it_was() {
    let mut h = page();
    type_in(&mut h, "make the lamp latch");
    h.wait(0.2);
    let before = row(&h);
    assert!(before.iter().all(|(k, _)| k != MIC));
    tell(&mut h, ready());
    h.wait(0.2);
    assert!(h.has(MIC));
    tell(&mut h, Ev::Support(Support::None, "en-US".into()));
    h.wait(0.3);
    assert!(!h.has(MIC), "withdrawn: no microphone");
    let after = row(&h);
    assert_eq!(
        before.iter().map(|(k, _)| k).collect::<Vec<_>>(),
        after.iter().map(|(k, _)| k).collect::<Vec<_>>(),
        "the same controls"
    );
    for ((k, a), (_, b)) in before.iter().zip(&after) {
        assert!(
            (a.left() - b.left()).abs() <= 0.5 && (a.width() - b.width()).abs() <= 0.5,
            "{k} where it was: {a:?} now {b:?}"
        );
    }
}

// ---- 2. Words land at the end, unsettled ones replaced ----

#[test]
fn the_microphone_is_the_first_button_at_the_left_of_the_row() {
    for on_box in [false, true] {
        let h = if on_box {
            let mut b = box_page();
            tell_box(&mut b, ready());
            b.wait(0.2);
            b
        } else {
            page_ready()
        };
        assert!(h.has(MIC), "shown");
        let mic = h.rect(MIC);
        let field = h.rect("agent instruction");
        assert!(mic.left() >= field.left() - 1.0, "inside the box's width");
        for (k, r) in row(&h) {
            if k != MIC {
                assert!(mic.right() <= r.left() + 1.0, "left of {k}: {mic:?} {r:?}");
            }
        }
    }
}

#[test]
fn a_click_listens_and_the_words_land_at_the_end_of_the_box() {
    let mut h = page_ready();
    type_in(&mut h, "make the lamp");
    listen(&mut h);
    tell(&mut h, heard("", "blink"));
    assert_eq!(draft(&h), "make the lamp blink", "after a space");
    tell(&mut h, heard("", "blink twice"));
    assert_eq!(draft(&h), "make the lamp blink twice", "replaced, not added");
    tell(&mut h, heard("blink twice a second", ""));
    assert_eq!(draft(&h), "make the lamp blink twice a second", "settled");
    tell(&mut h, heard("", "when"));
    tell(&mut h, heard("", "when start"));
    tell(&mut h, heard("when start is pressed", ""));
    assert_eq!(
        draft(&h),
        "make the lamp blink twice a second when start is pressed",
        "settled words stay, none twice"
    );
    // A box that ends in a space gets no second one; an empty box no
    // leading one.
    sim(&mut h).instruct.draft = "make the lamp ".into();
    tell(&mut h, heard("blink", ""));
    assert_eq!(draft(&h), "make the lamp blink");
    sim(&mut h).instruct.draft.clear();
    tell(&mut h, heard("blink", ""));
    assert_eq!(draft(&h), "blink");
    // The next click stops it: the browser is asked to stop and says it
    // did (what was said so far still arrives); it does not start again.
    h.press(MIC);
    assert_ne!(
        ins(&h).dictation.phase(),
        Phase::Starting,
        "the next click is no new start"
    );
    tell(&mut h, heard("now", ""));
    assert_eq!(draft(&h), "blink now", "what was said before the stop arrives");
    tell(&mut h, Ev::Ended);
    assert!(!ins(&h).dictation.listening(), "stopped");
    tell(&mut h, heard("stray", ""));
    assert_eq!(draft(&h), "blink now", "nothing after the end");
    assert_eq!(requests(&mut h), 0, "nothing sent");
}

#[test]
fn edits_made_while_listening_are_kept() {
    let mut h = page_ready();
    type_in(&mut h, "make the lamp");
    listen(&mut h);
    tell(&mut h, heard("", "blink"));
    // An edit before the unsettled words.
    let d = draft(&h).replacen("make", "let", 1);
    sim(&mut h).instruct.draft = d;
    tell(&mut h, heard("", "blink twice"));
    assert_eq!(draft(&h), "let the lamp blink twice");
    // Text typed after the unsettled words.
    sim(&mut h).instruct.draft.push_str(" fast");
    h.frame(vec![]);
    assert!(draft(&h).ends_with("fast"), "{:?}", draft(&h));
    tell(&mut h, heard("", "blink twice a second"));
    let d = draft(&h);
    assert!(d.contains("fast"), "what was typed stays: {d:?}");
    assert!(d.contains("blink twice a second"), "the new words: {d:?}");
    assert_eq!(d.matches("blink").count(), 1, "no word twice: {d:?}");
    assert!(d.starts_with("let the lamp"), "{d:?}");
    // The box emptied by hand: the next words do not bring back the old.
    sim(&mut h).instruct.draft.clear();
    tell(&mut h, heard("", "start"));
    assert_eq!(draft(&h), "start");
    tell(&mut h, heard("start pressed", ""));
    assert_eq!(draft(&h), "start pressed");
}

// ---- 3. Speaking never sends ----

#[test]
fn speaking_never_sends_whatever_is_heard() {
    let mut h = page_ready();
    listen(&mut h);
    for (s, u) in [
        ("make the lamp blink\n", "\r\n"),
        ("send\n\n", "enter\r"),
        ("\u{1b}[13~\n", "\n\n\n"),
        ("go\u{0}now\u{7}", "\u{85}"),
    ] {
        tell(&mut h, heard(s, u));
        h.wait(0.2);
        one_clean_line(&draft(&h), &format!("after {s:?} {u:?}"));
    }
    assert_eq!(requests(&mut h), 0, "nothing sent");
    assert!(ins(&h).run.is_none(), "no run started");
    assert!(ins(&h).dictation.listening(), "still listening");

    let mut b = box_page();
    tell_box(&mut b, ready());
    b.wait(0.2);
    b.press(MIC);
    tell_box(&mut b, Ev::Started);
    tell_box(&mut b, heard("make the lamp blink\n", "\r\n"));
    b.wait(0.3);
    assert!(
        b.app.boxv.as_ref().unwrap().chat_sent.is_empty(),
        "nothing went to the Agent from the box page"
    );
    one_clean_line(&box_ins(&mut b).draft, "on the box");
}

// ---- 4. Send, Enter, a note and a question stop the listening ----

#[test]
fn send_stops_the_listening_and_late_words_do_not_land_in_the_emptied_box() {
    let mut h = page_ready();
    type_in(&mut h, "make the lamp");
    listen(&mut h);
    tell(&mut h, heard("", "blink"));
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(requests(&mut h), 1, "Send sent");
    assert!(
        super::too_big_steps::asked_last(&mut h).contains("make the lamp blink"),
        "with the words heard"
    );
    assert!(!ins(&h).dictation.listening(), "Send stopped the listening");
    let left = draft(&h);
    tell(&mut h, heard("late words", "later"));
    tell(&mut h, Ev::Ended);
    h.wait(0.2);
    assert_eq!(draft(&h), left, "nothing late lands");
    assert!(!draft(&h).contains("late"));
    assert_eq!(requests(&mut h), 1);
}

#[test]
fn enter_stops_the_listening_too() {
    let mut h = page_ready();
    type_in(&mut h, "make the lamp");
    listen(&mut h);
    tell(&mut h, heard("blink", ""));
    focus_box(&mut h);
    tap_key(&mut h, Key::Enter);
    h.frame(vec![]);
    assert_eq!(requests(&mut h), 1, "Enter sent");
    assert!(!ins(&h).dictation.listening(), "Enter stopped the listening");
    tell(&mut h, heard("late", "later"));
    assert!(!draft(&h).contains("late"), "{:?}", draft(&h));
}

#[test]
fn a_note_sent_while_the_agent_works_stops_the_listening_and_the_run_goes_on() {
    let mut h = working("make the lamp latch");
    tell(&mut h, ready());
    h.wait(0.2);
    assert!(h.has(MIC), "the microphone while the Agent works");
    listen(&mut h);
    tell(&mut h, heard("keep it short", ""));
    assert_eq!(draft(&h), "keep it short");
    focus_box(&mut h);
    tap_key(&mut h, Key::Enter);
    h.frame(vec![]);
    assert!(
        ins(&h).notes.iter().any(|n| n == "keep it short"),
        "the note was added: {:?}",
        ins(&h).notes
    );
    assert!(ins(&h).busy(), "the run goes on");
    assert!(!ins(&h).dictation.listening(), "the note stopped the listening");
    tell(&mut h, heard("late", "later"));
    assert_eq!(draft(&h), "", "nothing late lands in the emptied box");
    assert_eq!(requests(&mut h), 1, "a note is not sent at once");
}

/// Project `mine` on a free chat that asks a question; the Describe tab in
/// the right pane; the browser able to listen.
fn asking_page() -> Harness {
    let mut v = mine();
    v.chat.receive(Incoming::Proxy(false));
    v.chat.set_free_base("https://relay.example");
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    v.chat.receive(Incoming::Free(Free::Open));
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    if !h.has("agent instruction") {
        h.press("tab claude");
    }
    h.wait(0.3);
    tell(&mut h, ready());
    h.wait(0.2);
    h
}

const QUESTION: &str = "Q: After a power loss, does the lamp come back on by itself?\nA: Stays off until start is pressed\nA: Comes back on by itself";

fn question_arrives(h: &mut Harness) {
    let (seq, _) = sim(h).side.sent.last().cloned().expect("a question request");
    let v = sim(h);
    v.side.inbox.push(Incoming::Chunk {
        seq,
        text: stream(QUESTION),
    });
    v.side.inbox.push(Incoming::End { seq });
    h.frame(vec![]);
    h.wait(1.0);
    assert!(sim(h).card.is_some(), "the question card is up");
}

#[test]
fn a_question_that_takes_the_box_stops_the_listening_until_it_is_answered() {
    let mut h = asking_page();
    type_and_send(&mut h, "Keep the lamp on once start was pressed.");
    h.wait(0.2);
    assert!(ins(&h).busy(), "under way");
    listen(&mut h);
    tell(&mut h, heard("", "and the"));
    question_arrives(&mut h);
    assert!(
        !ins(&h).dictation.listening(),
        "the question stopped the listening"
    );
    let left = draft(&h);
    tell(&mut h, heard("late", "later"));
    assert_eq!(draft(&h), left, "nothing late lands while the card waits");
    // The microphone is off until the answer.
    if h.has(MIC) {
        h.press(MIC);
        h.wait(0.1);
    }
    assert!(!ins(&h).dictation.listening(), "a click does not listen");
    assert!(sim(&mut h).card.is_some(), "the card still waits");
    // The first answer (a click on it), then the microphone listens again.
    let first = h.rect("agent answer enter").center();
    h.click(first);
    h.wait(0.3);
    assert!(h.has(MIC), "the microphone is back");
    h.press(MIC);
    assert!(
        ins(&h).dictation.listening(),
        "after the answer a click listens again"
    );
}

// ---- 5. The speech pack ----

#[test]
fn the_first_press_downloads_the_pack_with_the_button_off_and_then_it_listens() {
    let mut h = page();
    type_in(&mut h, "make the lamp");
    tell(&mut h, Ev::Support(Support::Download, "en-US".into()));
    h.wait(0.2);
    assert!(h.has(MIC), "shown where the pack can be fetched");
    let tip = tip_of(&mut h, MIC);
    assert!(
        tip.contains("download"),
        "the tip says the first press downloads: {tip}"
    );
    h.press(MIC);
    assert_eq!(ins(&h).dictation.phase(), Phase::Preparing);
    assert!(!ins(&h).dictation.listening(), "not listening while it downloads");
    assert!(
        !keyboard_onto_mic(&mut h),
        "the button is off while it downloads: the keyboard cannot reach it"
    );
    h.press(MIC);
    h.wait(0.2);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "the button is off meanwhile"
    );
    assert!(tell(&mut h, Ev::Prepared(true)).is_none(), "nothing to say");
    assert_eq!(ins(&h).dictation.phase(), Phase::Idle, "ready, not listening yet");
    h.wait(0.2);
    h.press(MIC);
    assert!(ins(&h).dictation.listening(), "the next press listens");
    assert_eq!(draft(&h), "make the lamp", "the box as it was");
    assert_eq!(requests(&mut h), 0);
}

#[test]
fn a_pack_that_did_not_download_says_why_and_changes_nothing() {
    let mut h = page();
    type_in(&mut h, "make the lamp");
    tell(&mut h, Ev::Support(Support::Download, "en-US".into()));
    h.wait(0.2);
    h.press(MIC);
    let said = tell(&mut h, Ev::Prepared(false)).expect("it says why");
    let low = said.to_lowercase();
    assert!(low.contains("not"), "what was not done: {said}");
    assert!(low.contains("check"), "what to check: {said}");
    assert!(
        low.contains("pack") || low.contains("download"),
        "names the speech pack: {said}"
    );
    assert_eq!(draft(&h), "make the lamp", "the box as it was");
    assert!(!ins(&h).dictation.listening());
    assert_ne!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "the button is on again"
    );
    assert_eq!(requests(&mut h), 0);
    assert!(
        ins(&h).run.is_none() && ins(&h).outcome.is_none(),
        "nothing else changed"
    );
}

// ---- 6. Failures ----

/// What a failure with `code` says, raised while listening.
fn failure(code: &str) -> (Option<String>, String) {
    let ctx = eframe::egui::Context::default();
    let mut d = Dictation::default();
    let mut text = "make the lamp".to_string();
    d.apply(&mut text, ready());
    d.press(&ctx);
    d.apply(&mut text, Ev::Started);
    let said = d.apply(&mut text, Ev::Failed(code.into()));
    assert_eq!(text, "make the lamp", "{code}: the box as it was");
    assert!(!d.listening(), "{code}: no longer listening");
    (said, d.tip())
}

#[test]
fn a_failure_says_what_was_not_done_that_nothing_changed_and_what_to_check() {
    for (code, about) in [
        ("not-allowed", &["allow", "microphone"][..]),
        ("audio-capture", &["microphone"][..]),
        ("no-speech", &["speech", "speak"][..]),
        ("service-not-allowed", &[][..]),
        ("language-not-supported", &[][..]),
        ("some-code-no-browser-sends", &[][..]),
    ] {
        let (said, tip) = failure(code);
        let said = said.unwrap_or_else(|| panic!("{code}: says why"));
        let low = said.to_lowercase();
        assert!(
            low.contains("nothing was added") || low.contains("still there"),
            "{code}: says the box is as it was: {said}"
        );
        assert!(
            low.contains("nothing was sent") || low.contains("nothing was added") || low.contains("not sent"),
            "{code}: says nothing was sent or added: {said}"
        );
        assert!(
            low.contains("check") || low.contains("press the microphone"),
            "{code}: what to check or do: {said}"
        );
        for word in about {
            assert!(low.contains(word), "{code}: about {word}: {said}");
        }
        for wrong in ["api", "error", "exception", "webkit", "chrome", "undefined"] {
            assert!(!low.contains(wrong), "{code}: no {wrong:?}: {said}");
        }
        assert!(tip.contains(&said), "{code}: the tip carries it: {tip}");
    }
}

#[test]
fn an_aborted_listening_says_nothing() {
    let (said, tip) = failure("aborted");
    assert!(said.is_none(), "aborted raises nothing: {said:?}");
    assert!(!tip.to_lowercase().contains("stopped"), "{tip}");
}

#[test]
fn an_unknown_code_says_why_in_one_bounded_line() {
    // A code no browser is known to send is the browser's string: what
    // the engineer reads stays one line of bounded length whatever it is.
    for code in [
        "<script>alert(1)</script>".to_string(),
        "x".repeat(10_000),
        "bad\ncode\u{0}".to_string(),
    ] {
        let short: String = code.chars().take(30).collect();
        let (said, tip) = failure(&code);
        let said = said.unwrap_or_else(|| panic!("{short:?}: says why"));
        one_clean_line(&said, &format!("{short:?}"));
        assert!(
            said.chars().count() <= 400,
            "{short:?}: {} characters, the browser's string echoed whole",
            said.chars().count()
        );
        assert!(
            said.to_lowercase().contains("nothing was sent"),
            "{short:?}: says nothing was sent: {said}"
        );
        assert!(tip.contains(&said), "{short:?}: the tip carries it");
    }
}

#[test]
fn a_failure_while_the_agent_works_leaves_the_run_alone_and_the_tip_says_why() {
    let mut h = working("make the lamp latch");
    tell(&mut h, ready());
    h.wait(0.2);
    listen(&mut h);
    let said = tell(&mut h, Ev::Failed("not-allowed".into())).expect("says why");
    h.wait(0.3);
    assert!(ins(&h).busy(), "the run is still under way");
    assert!(ins(&h).outcome.is_none(), "the run is not ended");
    assert!(h.has("agent stop"), "Stop is still there");
    assert_eq!(requests(&mut h), 1, "nothing asked again");
    let tip = tip_of(&mut h, MIC);
    let first = said.to_lowercase();
    let first = first.split('.').next().unwrap_or_default();
    assert!(tip.contains(first.trim()), "the tip carries {first:?}: {tip}");
    // The Agent's answer still lands as it would have.
    let latched = LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    reply(
        sim(&mut h),
        &format!("Why: the lamp latches.\n\n```st\n{latched}```\n\n{}", latches()),
    );
    h.wait(0.3);
    assert!(!ins(&h).busy(), "the run ended by its answer");
    let status = ins(&h)
        .outcome
        .as_ref()
        .map(|o| o.status.clone())
        .unwrap_or_default();
    assert!(
        !status.to_lowercase().contains("microphone"),
        "the outcome is the run's: {status}"
    );
    assert!(
        h.has("agent pending") || h.has("agent deploy"),
        "the change is held"
    );
}

// ---- 7. Hostile and out of order ----

#[test]
fn hostile_words_land_as_one_clean_line_and_nothing_panics() {
    let mut h = page_ready();
    listen(&mut h);
    let rtl = "הדלק את המנורה \u{1F44B}\u{1F3FD} شغّل المصباح";
    tell(&mut h, heard(rtl, ""));
    assert!(draft(&h).contains(rtl), "RTL and emoji intact: {:?}", draft(&h));
    let long = "blink ".repeat(20_000);
    tell(&mut h, heard(&long, &"x".repeat(50_000)));
    h.wait(0.2);
    one_clean_line(&draft(&h), "after very long words");
    tell(
        &mut h,
        heard("\u{0}\u{7}\u{8}\u{7f}\t\u{9b}a", "\u{feff}\u{200b}"),
    );
    h.wait(0.2);
    one_clean_line(&draft(&h), "after control characters");
    assert_eq!(requests(&mut h), 0);
}

#[test]
fn words_reported_with_nothing_asked_do_not_land() {
    let ctx = eframe::egui::Context::default();
    let mut d = Dictation::default();
    let mut text = "make the lamp".to_string();
    d.apply(&mut text, ready());
    // Never pressed.
    d.apply(&mut text, heard("stray", "words"));
    d.apply(&mut text, Ev::Ended);
    assert_eq!(text, "make the lamp", "never pressed: nothing lands");
    assert!(d.apply(&mut text, Ev::Failed("no-speech".into())).is_none() || !d.listening());
    // Pressed and stopped: a straggler after the stop does not land.
    d.press(&ctx);
    d.apply(&mut text, Ev::Started);
    d.apply(&mut text, heard("blink", ""));
    d.cut();
    d.apply(&mut text, heard("stray", "words"));
    assert_eq!(text, "make the lamp blink");
}

#[test]
fn started_twice_adds_nothing_twice() {
    let ctx = eframe::egui::Context::default();
    let mut d = Dictation::default();
    let mut text = String::new();
    d.apply(&mut text, ready());
    d.press(&ctx);
    d.apply(&mut text, Ev::Started);
    d.apply(&mut text, heard("", "blink"));
    d.apply(&mut text, Ev::Started);
    d.apply(&mut text, heard("", "blink twice"));
    assert_eq!(text, "blink twice");
}

#[test]
fn support_withdrawn_while_listening_stops_it_and_hides_the_microphone() {
    let mut h = page_ready();
    type_in(&mut h, "make the lamp");
    listen(&mut h);
    tell(&mut h, heard("blink", ""));
    tell(&mut h, Ev::Support(Support::None, "en-US".into()));
    h.wait(0.2);
    assert!(!h.has(MIC), "no microphone");
    assert!(
        !ins(&h).dictation.listening(),
        "no microphone left open with no button to stop it"
    );
    tell(&mut h, heard("late", ""));
    assert_eq!(draft(&h), "make the lamp blink", "nothing more lands");
}

/// One thing that happens to the microphone.
#[derive(Clone, Debug)]
enum Act {
    Press,
    Cut,
    Tell(Ev),
}

fn any_event() -> impl Strategy<Value = Ev> {
    prop_oneof![
        Just(ready()),
        Just(Ev::Support(Support::Download, "en-US".into())),
        Just(Ev::Support(Support::None, String::new())),
        any::<String>().prop_map(|l| Ev::Support(Support::Ready, l)),
        any::<bool>().prop_map(Ev::Prepared),
        Just(Ev::Started),
        Just(Ev::Ended),
        any::<String>().prop_map(Ev::Failed),
        (any::<String>(), any::<String>()).prop_map(|(s, u)| heard(&s, &u)),
    ]
}

fn any_act() -> impl Strategy<Value = Act> {
    prop_oneof![
        1 => Just(Act::Press),
        1 => Just(Act::Cut),
        6 => any_event().prop_map(Act::Tell),
    ]
}

proptest! {
    /// Whatever the browser reports, in whatever order, with presses and
    /// cuts between: nothing panics and an empty box holds one clean line.
    #[test]
    fn any_reports_in_any_order_leave_one_clean_line(acts in prop::collection::vec(any_act(), 0..40)) {
        let ctx = eframe::egui::Context::default();
        let mut d = Dictation::default();
        let mut text = String::new();
        for a in acts {
            match a {
                Act::Press => d.press(&ctx),
                Act::Cut => d.cut(),
                Act::Tell(ev) => {
                    let _ = d.apply(&mut text, ev);
                }
            }
            let _ = d.tip();
            prop_assert!(
                !text.chars().any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}'),
                "one line: {:?}", text
            );
            prop_assert_eq!(text.trim(), text.as_str());
        }
    }

    /// Whatever the browser reports: the microphone is never open, or
    /// about to be, with no microphone on screen to stop it.
    #[test]
    fn never_listening_with_no_microphone_shown(acts in prop::collection::vec(any_act(), 0..40)) {
        let ctx = eframe::egui::Context::default();
        let mut d = Dictation::default();
        let mut text = String::new();
        for a in acts {
            match a {
                Act::Press => d.press(&ctx),
                Act::Cut => d.cut(),
                Act::Tell(ev) => {
                    let _ = d.apply(&mut text, ev);
                }
            }
            prop_assert!(!d.listening() || d.shown(), "listening with no microphone shown: {:?}", d.phase());
        }
    }

    /// Plain words heard in one listening end as the naive reading: every
    /// settled piece, then the last unsettled one, one space between, after
    /// what was typed.
    #[test]
    fn settled_words_stay_and_unsettled_ones_are_replaced(
        typed in "[a-z]{0,6}( [a-z]{1,6}){0,2}",
        reports in prop::collection::vec(("([a-z]{1,6}( [a-z]{1,6}){0,2})?", "([a-z]{1,6}( [a-z]{1,6}){0,2})?"), 1..12),
    ) {
        let ctx = eframe::egui::Context::default();
        let mut d = Dictation::default();
        let mut text = typed.clone();
        d.apply(&mut text, ready());
        d.press(&ctx);
        d.apply(&mut text, Ev::Started);
        let mut kept: Vec<String> = Vec::new();
        if !typed.is_empty() {
            kept.push(typed);
        }
        let mut last = String::new();
        for (s, u) in &reports {
            d.apply(&mut text, heard(s, u));
            if !s.is_empty() {
                kept.push(s.clone());
            }
            last.clone_from(u);
        }
        let mut want = kept;
        if !last.is_empty() {
            want.push(last);
        }
        prop_assert_eq!(text, want.join(" "));
    }
}

// ---- 8. The keyboard ----

/// Shift+Tab onto the microphone; whether it got there.
fn keyboard_onto_mic(h: &mut Harness) -> bool {
    h.ctx
        .memory_mut(|m| m.surrender_focus(m.focused().unwrap_or(eframe::egui::Id::NULL)));
    h.frame(vec![]);
    for _ in 0..80 {
        if focused_on(h, MIC) {
            return true;
        }
        tab(h, true);
        h.frame(vec![]);
    }
    focused_on(h, MIC)
}

#[test]
fn tab_to_the_microphone_then_enter_or_space_toggles_it_and_sends_nothing() {
    let mut h = page_ready();
    type_in(&mut h, "make the lamp latch");
    tab_onto(&mut h, MIC);
    tap_key(&mut h, Key::Enter);
    assert!(ins(&h).dictation.listening(), "Enter on the microphone listens");
    assert_eq!(requests(&mut h), 0, "and sends nothing");
    assert_eq!(draft(&h), "make the lamp latch");
    tell(&mut h, Ev::Started);
    assert!(focused_on(&h, MIC), "the keyboard stays on it");
    // Space asks it to stop; the browser says it did.
    tap_key(&mut h, Key::Space);
    assert_ne!(
        ins(&h).dictation.phase(),
        Phase::Starting,
        "Space is no new start"
    );
    tell(&mut h, Ev::Ended);
    assert!(!ins(&h).dictation.listening());
    assert_eq!(requests(&mut h), 0, "and sends nothing");
    assert_eq!(draft(&h), "make the lamp latch", "no space typed into the box");
    // Space from idle listens too.
    assert!(focused_on(&h, MIC), "still on the microphone");
    tap_key(&mut h, Key::Space);
    assert!(ins(&h).dictation.listening(), "Space on the microphone listens");
    assert_eq!(requests(&mut h), 0);
    assert_eq!(draft(&h), "make the lamp latch");
}

#[test]
fn a_line_or_paragraph_separator_heard_is_no_second_line() {
    let ctx = eframe::egui::Context::default();
    let mut d = Dictation::default();
    let mut text = String::new();
    d.apply(&mut text, ready());
    d.press(&ctx);
    d.apply(&mut text, Ev::Started);
    d.apply(&mut text, heard("go\u{2028}now\u{2029}", ""));
    one_clean_line(&text, "after U+2028 and U+2029");
}

#[test]
fn enter_on_the_microphone_does_not_deploy_a_held_change() {
    let mut h = page_ready();
    type_and_send(&mut h, "make the lamp latch");
    let latched = LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    reply(
        sim(&mut h),
        &format!("Why: the lamp latches.\n\n```st\n{latched}```\n\n{}", latches()),
    );
    h.wait(1.0);
    assert!(h.has("agent deploy"), "the arrow waits: {}", screen_text(&h));
    let versions = super::too_big_steps::versions(&mut h);
    for key in [Key::Enter, Key::Space] {
        tab_onto(&mut h, MIC);
        tap_key(&mut h, key);
        h.wait(0.3);
        assert_eq!(
            super::too_big_steps::versions(&mut h),
            versions,
            "{key:?} on the microphone applied nothing"
        );
        assert_eq!(
            super::too_big_steps::main_st(&h),
            LAMP,
            "{key:?}: main.st as it was"
        );
        assert!(h.has("agent deploy"), "{key:?}: the change still waits");
        assert_eq!(requests(&mut h), 1, "{key:?}: nothing sent");
    }
}

#[test]
fn the_microphone_takes_no_keyboard_or_click_while_a_question_waits() {
    let mut h = asking_page();
    type_and_send(&mut h, "Keep the lamp on once start was pressed.");
    h.wait(0.2);
    question_arrives(&mut h);
    let sent = requests(&mut h);
    assert!(
        !keyboard_onto_mic(&mut h),
        "the keyboard cannot reach the microphone that is off"
    );
    if h.has(MIC) {
        h.press(MIC);
    }
    h.wait(0.3);
    assert!(!ins(&h).dictation.listening());
    assert!(sim(&mut h).card.is_some(), "the question still waits");
    assert_eq!(requests(&mut h), sent, "nothing answered or sent");
}

// ---- 9. Width ----

#[test]
fn the_fullest_row_with_the_microphone_leaves_the_panels_their_default_width() {
    let mut h = page();
    // The clock, the arrows and Send: a change applied, more typed.
    type_and_send(&mut h, "make the lamp latch");
    let latched = LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    reply(
        sim(&mut h),
        &format!("Why: the lamp latches.\n\n```st\n{latched}```\n\n{}", latches()),
    );
    h.wait(0.3);
    h.apply_by_arrow();
    h.wait(0.3);
    type_in(&mut h, "and blink it");
    h.wait(0.3);
    for k in ["agent versions", "agent back", "agent forward", "agent send"] {
        assert!(h.has(k), "{k} in the row: {:?}", row(&h));
    }
    let left = h.rect("left");
    let right = h.rect("right");
    let check = |h: &Harness, when: &str| {
        let l = h.rect("left").right() - left.right();
        let r = right.left() - h.rect("right").left();
        assert!(l.abs() <= 1.0, "{when}: the left pane moved {l} pt");
        assert!(r.abs() <= 1.0, "{when}: the right panel grew {r} pt");
        let field = h.rect("agent instruction");
        let cells = row(h);
        assert!(
            cells.iter().any(|(k, _)| k == MIC),
            "{when}: the microphone is in the row"
        );
        for (i, (a, ra)) in cells.iter().enumerate() {
            assert!(
                ra.left() >= field.left() - 1.0 && ra.right() <= field.right() + 1.0,
                "{when}: {a} {ra:?} inside the box's width {field:?}"
            );
            for (b, rb) in &cells[i + 1..] {
                assert!(
                    ra.intersect(*rb).width() <= 1.0,
                    "{when}: {a} {ra:?} overlaps {b} {rb:?}"
                );
            }
        }
    };
    tell(&mut h, ready());
    h.wait(0.5);
    check(&h, "shown");
    listen(&mut h);
    h.wait(0.5);
    check(&h, "listening");
    tell(&mut h, Ev::Failed("not-allowed".into()));
    h.wait(0.5);
    check(&h, "after a failure");
    tell(&mut h, Ev::Support(Support::Download, "en-US".into()));
    h.press(MIC);
    h.wait(0.5);
    check(&h, "downloading");
}

#[test]
fn the_microphone_leaves_the_box_pages_panels_their_width() {
    let mut h = box_page();
    type_in_box(&mut h, "make the lamp latch");
    // The box page docks the Describe tab in the left pane.
    let left = h.rect("left");
    tell_box(&mut h, ready());
    h.wait(0.5);
    assert!(h.has(MIC));
    h.press(MIC);
    tell_box(&mut h, Ev::Started);
    tell_box(
        &mut h,
        heard(&"conveyor_infeed_photo_eye_blocked ".repeat(30), ""),
    );
    h.wait(0.5);
    assert!(
        (h.rect("left").right() - left.right()).abs() <= 1.0,
        "the left pane kept its width: {left:?} now {:?}",
        h.rect("left")
    );
}

fn type_in_box(h: &mut Harness, text: &str) {
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![Event::Text(text.into())]);
    h.frame(vec![]);
}

#[test]
fn send_on_the_box_page_stops_the_listening_too() {
    let mut h = box_page();
    tell_box(&mut h, ready());
    h.wait(0.2);
    type_in_box(&mut h, "make the lamp");
    h.press(MIC);
    tell_box(&mut h, Ev::Started);
    tell_box(&mut h, heard("", "blink"));
    h.press("agent send");
    h.wait(0.2);
    let sent = &h.app.boxv.as_ref().unwrap().chat_sent;
    assert_eq!(sent.len(), 1, "Send sent");
    assert!(
        sent[0].body.contains("make the lamp blink"),
        "with the words heard"
    );
    assert!(
        !box_ins(&mut h).dictation.listening(),
        "Send stopped the listening"
    );
    let left = box_ins(&mut h).draft.clone();
    tell_box(&mut h, heard("late words", "later"));
    assert_eq!(box_ins(&mut h).draft, left, "nothing late lands");
}
// ---- 10. Asked at the first press, never at load (round 2) ----
//
// docs/UI.md "Speak instead of typing", as of 2026-12-13: where the
// browser has the speech API at all, the button is drawn (`Support::Ask`)
// and whether it can recognise on the device is asked at the first press.
// While it is asked the button is off; the answer goes on with that press:
// it listens, or downloads the pack (then the next press listens), or the
// microphone goes and the tab says so once. The question itself is the
// browser's half and is not seen here; what the tests see is the button
// and what the answer does.

fn ask() -> Ev {
    Ev::Support(Support::Ask, String::new())
}

/// The playground page with the speech API present and nothing asked yet.
fn page_asking_nothing_yet() -> Harness {
    let mut h = page();
    type_in(&mut h, "make the lamp");
    tell(&mut h, ask());
    h.wait(0.2);
    h
}

#[test]
fn with_the_speech_api_present_the_button_is_drawn_and_nothing_happens_until_a_press() {
    let mut h = page_asking_nothing_yet();
    assert!(h.has(MIC), "the button is drawn before anything is asked");
    h.wait(1.0);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Idle,
        "nothing under way before a press"
    );
    assert!(!ins(&h).dictation.listening());
    assert_eq!(draft(&h), "make the lamp");
    assert_eq!(requests(&mut h), 0);
}

#[test]
fn the_first_press_asks_with_the_button_off_and_ready_goes_straight_on_to_listening() {
    let mut h = page_asking_nothing_yet();
    h.press(MIC);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "asking: the button shows it"
    );
    assert!(!ins(&h).dictation.listening(), "not listening before the answer");
    assert!(!keyboard_onto_mic(&mut h), "the button is off while it asks");
    // A second press while the question is out starts nothing.
    h.press(MIC);
    h.wait(0.5);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "a second press starts nothing early"
    );
    assert!(!ins(&h).dictation.listening());
    // The answer: it can, in en-US. No second press is needed.
    assert!(tell(&mut h, ready()).is_none(), "nothing to say");
    h.wait(0.1);
    assert!(
        ins(&h).dictation.listening(),
        "the press that asked goes on to listen"
    );
    assert_eq!(ins(&h).dictation.phase(), Phase::Starting);
    tell(&mut h, Ev::Started);
    tell(&mut h, heard("blink", ""));
    assert_eq!(draft(&h), "make the lamp blink");
    assert_eq!(requests(&mut h), 0, "nothing sent");
}

#[test]
fn a_ready_answer_that_comes_again_starts_nothing_twice() {
    let mut h = page_asking_nothing_yet();
    h.press(MIC);
    h.press(MIC);
    tell(&mut h, ready());
    h.wait(0.1);
    tell(&mut h, Ev::Started);
    tell(&mut h, heard("", "blink"));
    // The same answer again (a second question would bring one).
    tell(&mut h, ready());
    h.wait(0.2);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Listening,
        "still the one listening"
    );
    tell(&mut h, heard("", "blink twice"));
    assert_eq!(draft(&h), "make the lamp blink twice", "no word twice");
    // And once stopped, a late answer does not start it again.
    h.press(MIC);
    tell(&mut h, Ev::Ended);
    tell(&mut h, ready());
    h.wait(0.2);
    assert!(!ins(&h).dictation.listening(), "a late answer starts nothing");
}

#[test]
fn an_answer_that_needs_the_pack_goes_on_to_download_it_and_the_next_press_listens() {
    let mut h = page_asking_nothing_yet();
    h.press(MIC);
    tell(&mut h, Ev::Support(Support::Download, "en-US".into()));
    h.wait(0.2);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "the press goes on to fetch the pack"
    );
    assert!(!ins(&h).dictation.listening());
    assert!(!keyboard_onto_mic(&mut h), "the button is off while it downloads");
    h.press(MIC);
    assert_eq!(ins(&h).dictation.phase(), Phase::Preparing);
    tell(&mut h, Ev::Prepared(true));
    h.wait(0.2);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Idle,
        "installed; it waits for a press"
    );
    h.press(MIC);
    assert!(ins(&h).dictation.listening(), "the next press listens");
    assert_eq!(draft(&h), "make the lamp");
}

#[test]
fn an_answer_of_no_on_device_recognition_takes_the_microphone_away_and_says_so_once() {
    let mut h = page_asking_nothing_yet();
    h.press(MIC);
    let said = tell(&mut h, Ev::Support(Support::None, String::new())).expect("the answer is said, once");
    h.wait(0.2);
    assert!(!h.has(MIC), "the microphone goes");
    assert!(!ins(&h).dictation.listening());
    let low = said.to_lowercase();
    assert!(
        low.contains("cannot recognise speech on this device"),
        "says what the browser cannot do: {said}"
    );
    assert!(
        low.contains("nothing was added"),
        "says the box is as it was: {said}"
    );
    assert!(low.contains("type"), "says what to do instead: {said}");
    one_clean_line(&said, "the no-recognition line");
    assert_eq!(draft(&h), "make the lamp", "the box as it was");
    assert_eq!(requests(&mut h), 0);
    // Once: the same answer again says nothing more.
    assert!(
        tell(&mut h, Ev::Support(Support::None, String::new())).is_none(),
        "said once"
    );
}

#[test]
fn no_recognition_reported_with_nothing_asked_says_nothing() {
    let mut h = page_asking_nothing_yet();
    assert!(
        tell(&mut h, Ev::Support(Support::None, String::new())).is_none(),
        "nobody pressed: no word about a microphone"
    );
    h.wait(0.2);
    assert!(!h.has(MIC));
}

#[test]
fn an_answer_after_send_does_not_open_the_microphone() {
    let mut h = page_asking_nothing_yet();
    h.press(MIC);
    assert_eq!(ins(&h).dictation.phase(), Phase::Preparing);
    h.press("agent send");
    h.frame(vec![]);
    assert_eq!(requests(&mut h), 1, "Send sent");
    tell(&mut h, ready());
    h.wait(0.3);
    assert!(
        !ins(&h).dictation.listening(),
        "the answer came after the box was sent: the microphone stays shut"
    );
    tell(&mut h, heard("late words", ""));
    assert!(!draft(&h).contains("late"), "nothing lands: {:?}", draft(&h));
}

#[test]
fn an_answer_after_the_dictation_was_cut_does_not_open_the_microphone() {
    let ctx = eframe::egui::Context::default();
    let mut wrong = Vec::new();
    for answer in [ready(), Ev::Support(Support::Download, "en-US".into())] {
        let mut d = Dictation::default();
        let mut text = "make the lamp".to_string();
        d.apply(&mut text, ask());
        d.press(&ctx);
        assert_eq!(d.phase(), Phase::Preparing);
        d.cut();
        d.apply(&mut text, answer.clone());
        // The next pass of the tab is what carries a press on.
        let _ = d.poll(&mut text, &ctx);
        if d.listening() {
            wrong.push(format!(
                "{answer:?} after the cut: the microphone opened ({:?})",
                d.phase()
            ));
        }
        if d.phase() == Phase::Preparing {
            wrong.push(format!(
                "{answer:?} after the cut: a pack fetched for nobody, the button off"
            ));
        }
        assert_eq!(text, "make the lamp");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_answer_after_a_question_took_the_box_does_not_open_the_microphone() {
    let mut h = asking_page();
    tell(&mut h, ask());
    h.wait(0.2);
    type_and_send(&mut h, "Keep the lamp on once start was pressed.");
    h.wait(0.2);
    h.press(MIC);
    assert_eq!(ins(&h).dictation.phase(), Phase::Preparing, "asking");
    question_arrives(&mut h);
    tell(&mut h, ready());
    assert!(
        !ins(&h).dictation.listening(),
        "the question has the box: the answer opens nothing, not even for a frame ({:?})",
        ins(&h).dictation.phase()
    );
    h.wait(0.5);
    assert!(!ins(&h).dictation.listening());
    // Answered, the microphone is there and a press listens.
    let first = h.rect("agent answer enter").center();
    h.click(first);
    h.wait(0.3);
    assert!(h.has(MIC), "the microphone is back");
    h.press(MIC);
    h.wait(0.1);
    assert!(
        ins(&h).dictation.listening() || ins(&h).dictation.phase() == Phase::Preparing,
        "a press after the answer works: {:?}",
        ins(&h).dictation.phase()
    );
}

#[test]
fn tab_onto_the_button_then_space_or_enter_asks_and_sends_nothing() {
    for key in [Key::Space, Key::Enter] {
        let mut h = page_asking_nothing_yet();
        tab_onto(&mut h, MIC);
        tap_key(&mut h, key);
        assert_eq!(
            ins(&h).dictation.phase(),
            Phase::Preparing,
            "{key:?} is a press: it asks"
        );
        assert_eq!(requests(&mut h), 0, "{key:?} sent nothing");
        assert_eq!(draft(&h), "make the lamp", "{key:?} typed nothing");
        tell(&mut h, ready());
        h.wait(0.1);
        assert!(
            ins(&h).dictation.listening(),
            "{key:?}: the answer goes on to listen"
        );
        assert_eq!(requests(&mut h), 0);
    }
}

#[test]
fn a_second_press_while_the_question_is_out_starts_nothing() {
    // The button is off while it asks, so the page cannot press twice;
    // the microphone itself must not take a second press either.
    let ctx = eframe::egui::Context::default();
    let mut d = Dictation::default();
    let mut text = "make the lamp".to_string();
    d.apply(&mut text, ask());
    d.press(&ctx);
    d.press(&ctx);
    let _ = d.poll(&mut text, &ctx);
    assert_eq!(d.phase(), Phase::Preparing, "still asking");
    assert!(!d.listening(), "nothing started early");
    d.apply(&mut text, ready());
    let _ = d.poll(&mut text, &ctx);
    assert_eq!(d.phase(), Phase::Starting, "the answer goes on, once");
    d.apply(&mut text, Ev::Started);
    let _ = d.poll(&mut text, &ctx);
    assert_eq!(d.phase(), Phase::Listening);
}

// ---- 11. Through the tab's own pass (round 3) ----
//
// docs/UI.md "Speak instead of typing", as rewritten 2026-12-13: a press
// that ends in no words says why on a red line of its own above the
// answer (`agent microphone problem`), which stays as it was with its
// offers, in the button's tip and in Messages; the line goes at the next
// press or Send; a wait that runs out says it timed out; the unsettled
// words are taken back only where they were put; the microphone closes
// when the Describe tab is not on show. These tests hand the browser's
// reports to the tab's own pass (`crate::dictate::report`).

const PROBLEM: &str = "agent microphone problem";

/// Empties this thread's queue of browser reports, so that nothing a
/// test before left behind reaches this one.
fn drain() {
    let ctx = eframe::egui::Context::default();
    let _ = Dictation::default().poll(&mut String::new(), &ctx);
}

/// The browser reports `ev`; the tab takes it in on its next passes.
fn report(h: &mut Harness, ev: Ev) {
    crate::dictate::report(ev);
    h.frame(vec![]);
    h.frame(vec![]);
}

/// The playground page, the browser able to listen, through the tab.
fn page_reported_ready() -> Harness {
    drain();
    let mut h = page();
    report(&mut h, ready());
    h.wait(0.2);
    assert!(h.has(MIC));
    h
}

/// Clicks the microphone and the browser says it listens, through the tab.
fn listen_reported(h: &mut Harness) {
    h.press(MIC);
    report(h, Ev::Started);
    assert_eq!(ins(h).dictation.phase(), Phase::Listening);
}

/// Advances the page's clock by `secs` at once, then a few frames.
fn later_by(h: &mut Harness, secs: f64) {
    h.time += secs;
    h.wait(0.1);
}

fn latched_answer() -> String {
    let latched = LAMP.replace("lamp := start;", "lamp := start OR lamp;");
    format!("Why: the lamp latches.\n\n```st\n{latched}```\n\n{}", latches())
}

/// The page with a checked change held (the answer on show), the
/// browser able to listen.
fn held_page() -> Harness {
    let mut h = page_reported_ready();
    type_and_send(&mut h, "make the lamp latch");
    reply(sim(&mut h), &latched_answer());
    h.wait(1.0);
    assert!(
        ins(&h).pending.is_some() && h.has("agent show changes"),
        "a checked change is held: {}",
        screen_text(&h)
    );
    h
}

/// The errors in the page's Messages that contain `needle`.
fn errors_with(log: &crate::messages::Log, needle: &str) -> usize {
    log.iter()
        .filter(|m| m.level == crate::messages::Level::Error && m.full().contains(needle))
        .count()
}

/// The four ways a press ends in no words, from a held change's page:
/// how to get there, and a few words of what it says.
#[derive(Clone, Copy, Debug)]
enum Ends {
    Refused,
    Silence,
    NoPack,
    NoRecognition,
}

fn end_in_no_words(h: &mut Harness, how: Ends) {
    match how {
        Ends::Refused | Ends::Silence => {
            listen_reported(h);
            let code = if matches!(how, Ends::Refused) {
                "not-allowed"
            } else {
                "no-speech"
            };
            report(h, Ev::Failed(code.into()));
        }
        Ends::NoPack => {
            report(h, Ev::Support(Support::Download, "en-US".into()));
            h.press(MIC);
            report(h, Ev::Prepared(false));
        }
        Ends::NoRecognition => {
            report(h, ask());
            h.press(MIC);
            report(h, Ev::Support(Support::None, String::new()));
        }
    }
    h.wait(0.3);
}

// -- 1. typed words are never taken back --

#[test]
fn a_stray_word_deleted_by_hand_takes_no_typed_word_with_it() {
    let mut h = page_reported_ready();
    type_in(&mut h, "start the motor");
    listen_reported(&mut h);
    report(&mut h, heard("", "the"));
    assert_eq!(draft(&h), "start the motor the");
    // The engineer deletes the stray word.
    sim(&mut h).instruct.draft = "start the motor".into();
    h.frame(vec![]);
    report(&mut h, heard("", "the conveyor"));
    let d = draft(&h);
    assert!(d.starts_with("start the motor"), "every typed word stays: {d:?}");
    assert!(d.ends_with("the conveyor"), "the new words at the end: {d:?}");
    assert_eq!(d, "start the motor the conveyor");
    report(&mut h, heard("the conveyor belt", ""));
    assert_eq!(draft(&h), "start the motor the conveyor belt");
}

#[test]
fn an_old_prompt_put_in_the_box_by_an_arrow_keeps_its_words() {
    let mut h = held_page();
    h.apply_by_arrow();
    h.wait(0.5);
    assert!(h.has("agent back"), "the arrows: {}", screen_text(&h));
    listen_reported(&mut h);
    report(&mut h, heard("", "make the"));
    assert_eq!(draft(&h), "make the");
    h.press("agent back");
    h.wait(0.3);
    let prompt = draft(&h);
    assert!(
        prompt.contains("make the lamp latch"),
        "the arrow put the old prompt in the box: {prompt:?}"
    );
    report(&mut h, heard("", "make the lamp blink"));
    let d = draft(&h);
    assert!(
        d.contains("make the lamp latch"),
        "the old prompt's words stay: {d:?}"
    );
    assert!(d.ends_with("make the lamp blink"), "{d:?}");
    assert_eq!(requests(&mut h), 1, "nothing sent");
}

// -- 2. a failure leaves the answer alone --

#[test]
fn a_failure_with_a_change_held_leaves_the_change_and_shows_its_own_line() {
    for how in [Ends::Refused, Ends::Silence, Ends::NoPack, Ends::NoRecognition] {
        let mut h = held_page();
        let outcome = ins(&h).outcome.clone();
        let pending = ins(&h).pending.is_some();
        let errors = sim(&mut h).log.errors();
        end_in_no_words(&mut h, how);
        let v = ins(&h);
        assert_eq!(v.outcome, outcome, "{how:?}: the answer on show as it was");
        assert_eq!(v.pending.is_some(), pending, "{how:?}: the change still held");
        assert!(
            v.outcome
                .as_ref()
                .is_none_or(|o| o.kind != crate::instruct::Kind::Failed),
            "{how:?}: no instruction marked as failed"
        );
        assert!(h.has("agent show changes"), "{how:?}: Show Changes still there");
        assert!(
            h.has(PROBLEM),
            "{how:?}: the reason on a line of its own: {}",
            screen_text(&h)
        );
        let line = super::too_big_steps::text_of(&h, PROBLEM).to_lowercase();
        assert!(
            line.contains("nothing was added") || line.contains("nothing was heard"),
            "{how:?}: the line says why: {line}"
        );
        let answer = ["agent pending", "agent result", "agent answer area"]
            .into_iter()
            .find_map(|k| h.app.chrome.rect(k))
            .expect("the answer");
        assert!(
            h.rect(PROBLEM).bottom() <= answer.top() + 1.0,
            "{how:?}: above the answer: {:?} {answer:?}",
            h.rect(PROBLEM)
        );
        h.wait(1.0);
        let log = &sim(&mut h).log;
        assert_eq!(log.errors(), errors + 1, "{how:?}: one error in Messages");
        let said = super::too_big_steps::text_of(&h, PROBLEM);
        let first: String = said.chars().take(30).collect();
        assert_eq!(
            errors_with(&sim(&mut h).log, &first),
            1,
            "{how:?}: the same reason in Messages, once: {first:?}"
        );
        // Apply still applies it.
        let versions = super::too_big_steps::versions(&mut h);
        if h.has("agent deploy") {
            h.apply_by_arrow();
        } else {
            h.press("agent apply");
        }
        h.wait(0.5);
        assert_eq!(
            super::too_big_steps::versions(&mut h),
            versions + 1,
            "{how:?}: Apply still applies the held change"
        );
        assert!(
            super::too_big_steps::main_st(&h).contains("lamp := start OR lamp;"),
            "{how:?}: the change written"
        );
    }
}

#[test]
fn the_line_goes_at_the_next_press_and_at_send() {
    let mut h = held_page();
    end_in_no_words(&mut h, Ends::Refused);
    assert!(h.has(PROBLEM));
    h.press(MIC);
    h.wait(0.2);
    assert!(!h.has(PROBLEM), "the next press takes the line away");
    report(&mut h, Ev::Failed("not-allowed".into()));
    h.wait(0.2);
    assert!(h.has(PROBLEM), "a new failure, a new line");
    type_and_send(&mut h, "make the lamp blink");
    h.wait(0.3);
    assert!(!h.has(PROBLEM), "Send takes the line away");
}

#[test]
fn a_failure_with_nothing_under_way_and_no_answer_shows_its_line_and_messages_once() {
    let mut h = page_reported_ready();
    let errors = sim(&mut h).log.errors();
    end_in_no_words(&mut h, Ends::Refused);
    assert!(h.has(PROBLEM), "{}", screen_text(&h));
    assert!(ins(&h).outcome.is_none(), "no instruction outcome made up");
    h.wait(1.0);
    assert_eq!(sim(&mut h).log.errors(), errors + 1, "one error in Messages");
    // Other messages come and go meanwhile: the reason is still told once.
    let said = super::too_big_steps::text_of(&h, PROBLEM);
    let first: String = said.chars().take(30).collect();
    for k in 0..3 {
        let t = h.time;
        sim(&mut h).log.info(t, format!("something else happened ({k})"));
        h.wait(0.3);
    }
    assert_eq!(
        errors_with(&sim(&mut h).log, &first),
        1,
        "the reason reaches Messages once, not once a pass: {first:?}"
    );
}

#[test]
fn a_failure_on_the_box_page_reaches_messages_once() {
    drain();
    let mut h = box_page();
    report(&mut h, ready());
    h.wait(0.2);
    let errors = h.app.boxv.as_ref().unwrap().log.errors();
    h.press(MIC);
    report(&mut h, Ev::Started);
    report(&mut h, Ev::Failed("not-allowed".into()));
    h.wait(1.0);
    assert!(h.has(PROBLEM), "the line on the box page too");
    let log = &h.app.boxv.as_ref().unwrap().log;
    assert_eq!(log.errors(), errors + 1, "one error in the box page's Messages");
    assert_eq!(errors_with(log, "microphone"), 1, "it names the microphone");
}

#[test]
fn a_failure_with_a_question_card_open_leaves_the_card_saying_what_it_said() {
    drain();
    let mut h = asking_page();
    type_and_send(&mut h, "Keep the lamp on once start was pressed.");
    h.wait(0.2);
    question_arrives(&mut h);
    // The run ends with a checked change held; the card stays.
    reply(sim(&mut h), &latched_answer());
    h.wait(1.0);
    assert!(sim(&mut h).card.is_some(), "the card stays after the run");
    assert!(!ins(&h).busy(), "the run ended");
    report(&mut h, ready());
    h.wait(0.2);
    let card = super::too_big_steps::text_of(&h, "agent card");
    let outcome = ins(&h).outcome.clone();
    end_in_no_words(&mut h, Ends::Refused);
    let after = super::too_big_steps::text_of(&h, "agent card");
    assert_eq!(after, card, "the card says what it said");
    assert!(
        !after.to_lowercase().contains("not made"),
        "the card does not claim the change was not made: {after}"
    );
    assert_eq!(ins(&h).outcome, outcome, "the answer as it was");
}

// -- 3. the microphone closes when the tab is not on show --

/// Another tab of the same pane on show instead of Describe: the I/O tab
/// docked beside it and clicked.
fn away_from_describe(h: &mut Harness) {
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.2);
    h.press("tab io");
    h.wait(0.3);
    assert!(!h.has("agent instruction"), "the Describe tab is not on show");
}

#[test]
fn another_tab_or_a_collapsed_pane_closes_the_microphone_and_drops_its_words() {
    for collapse in [false, true] {
        let mut h = page_reported_ready();
        type_in(&mut h, "make the lamp");
        listen_reported(&mut h);
        report(&mut h, heard("", "blink"));
        if collapse {
            h.app.chrome.right = false;
        } else {
            away_from_describe(&mut h);
        }
        h.wait(0.3);
        assert!(
            !h.has("agent instruction"),
            "collapse={collapse}: the tab is not on show"
        );
        assert!(
            !ins(&h).dictation.listening(),
            "collapse={collapse}: the microphone closed"
        );
        crate::dictate::report(heard("stray words", "more"));
        h.wait(0.3);
        if collapse {
            h.app.chrome.right = true;
            h.wait(0.2);
            if !h.has("agent instruction") {
                h.press("tab claude");
            }
        } else {
            h.press("tab claude");
        }
        h.wait(0.3);
        assert!(h.has("agent instruction"));
        let d = draft(&h);
        assert!(
            !d.contains("stray"),
            "collapse={collapse}: nothing landed meanwhile: {d:?}"
        );
        assert!(
            !ins(&h).dictation.listening(),
            "collapse={collapse}: still shut on return"
        );
    }
}

#[test]
fn a_press_waiting_for_the_answer_is_dropped_when_the_tab_goes() {
    drain();
    let mut h = page();
    report(&mut h, ask());
    h.wait(0.2);
    h.press(MIC);
    assert_eq!(ins(&h).dictation.phase(), Phase::Preparing);
    away_from_describe(&mut h);
    crate::dictate::report(ready());
    h.wait(0.3);
    h.press("tab claude");
    h.wait(0.3);
    assert!(
        !ins(&h).dictation.listening(),
        "the answer came while the tab was away: nothing opens"
    );
    assert_ne!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "the button is not left off"
    );
}

// -- 4. a wait that runs out --

#[test]
fn no_answer_to_the_first_press_in_15_s_says_it_timed_out_and_gives_the_button_back() {
    drain();
    let mut h = page();
    report(&mut h, ask());
    h.wait(0.2);
    let errors = sim(&mut h).log.errors();
    h.press(MIC);
    later_by(&mut h, 14.0);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "before the limit: still off"
    );
    assert!(!h.has(PROBLEM), "before the limit nothing is said");
    assert_eq!(sim(&mut h).log.errors(), errors);
    later_by(&mut h, 1.5);
    assert_eq!(ins(&h).dictation.phase(), Phase::Idle, "the button is back");
    assert!(h.has(PROBLEM), "it says so");
    let line = super::too_big_steps::text_of(&h, PROBLEM).to_lowercase();
    assert!(line.contains("timed out"), "it says it timed out: {line}");
    // An answer after the limit opens nothing.
    report(&mut h, ready());
    h.wait(0.3);
    assert!(!ins(&h).dictation.listening(), "a late answer opens nothing");
    assert!(keyboard_onto_mic(&mut h), "the button is on again");
}

#[test]
fn a_pack_not_ready_in_5_minutes_says_it_timed_out_and_gives_the_button_back() {
    drain();
    let mut h = page();
    report(&mut h, Ev::Support(Support::Download, "en-US".into()));
    h.wait(0.2);
    h.press(MIC);
    later_by(&mut h, 290.0);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "before the limit: still off"
    );
    assert!(!h.has(PROBLEM), "before the limit nothing is said");
    later_by(&mut h, 15.0);
    assert_eq!(ins(&h).dictation.phase(), Phase::Idle, "the button is back");
    let line = super::too_big_steps::text_of(&h, PROBLEM).to_lowercase();
    assert!(line.contains("timed out"), "it says it timed out: {line}");
    report(&mut h, Ev::Prepared(true));
    h.wait(0.3);
    assert!(!ins(&h).dictation.listening(), "a late answer opens nothing");
}

// -- 5. a start refused for want of the service asks again --

#[test]
fn a_start_refused_with_service_not_allowed_asks_again_at_the_next_press() {
    let mut h = page_reported_ready();
    h.press(MIC);
    assert_eq!(ins(&h).dictation.phase(), Phase::Starting);
    report(&mut h, Ev::Failed("service-not-allowed".into()));
    h.wait(0.2);
    assert!(!ins(&h).dictation.listening());
    h.press(MIC);
    assert_eq!(
        ins(&h).dictation.phase(),
        Phase::Preparing,
        "the next press asks the browser again instead of starting"
    );
}

// -- 6. the pack sentence --

#[test]
fn the_pack_not_downloaded_says_nothing_was_added_and_both_things_to_check() {
    let mut h = page_reported_ready();
    report(&mut h, Ev::Support(Support::Download, "en-US".into()));
    h.press(MIC);
    let said = tell(&mut h, Ev::Prepared(false)).expect("it says why");
    let low = said.to_lowercase();
    assert!(low.contains("nothing was added"), "{said}");
    assert!(low.contains("check"), "{said}");
    assert!(low.contains("connection"), "the connection: {said}");
    assert!(
        low.contains("refuse the download") || low.contains("download was refused"),
        "and that the browser was not told to refuse it: {said}"
    );
}

// -- the box page's fullest row --

#[test]
fn the_box_pages_fullest_row_with_the_microphone_keeps_the_panes_default_width() {
    use crate::history_ui::RevisionRow;
    drain();
    let mut h = box_page();
    let row_of = |n| RevisionRow {
        n,
        at_ms: 0,
        by: "alice".into(),
        what: format!("Described: step {n}"),
        page: true,
        about: Some(format!("the lamp latches until stop, step {n}")),
    };
    h.app.boxv.as_mut().unwrap().projects.history = vec![row_of(1), row_of(2), row_of(3)];
    h.wait(0.3);
    type_in_box(&mut h, "make the lamp latch");
    h.wait(0.3);
    let left = h.rect("left");
    report(&mut h, ready());
    h.wait(0.5);
    let cells = row(&h);
    let keys: Vec<&str> = cells.iter().map(|(k, _)| k.as_str()).collect();
    for k in [MIC, "agent versions", "agent back"] {
        assert!(keys.contains(&k), "{k} in the row: {keys:?}");
    }
    assert!(
        keys.contains(&"agent send") || keys.contains(&"agent deploy"),
        "Send or Deploy at its end: {keys:?}"
    );
    for state in ["shown", "listening"] {
        if state == "listening" {
            h.press(MIC);
            report(&mut h, Ev::Started);
            assert!(box_ins(&mut h).dictation.listening());
            h.wait(0.5);
        }
        assert!(
            (h.rect("left").right() - left.right()).abs() <= 1.0,
            "{state}: the pane kept its default width: {left:?} now {:?}",
            h.rect("left")
        );
        let field = h.rect("agent instruction");
        let cells = row(&h);
        for (i, (a, ra)) in cells.iter().enumerate() {
            assert!(
                ra.left() >= field.left() - 1.0 && ra.right() <= field.right() + 1.0,
                "{state}: {a} {ra:?} inside the box's width {field:?}"
            );
            for (b, rb) in &cells[i + 1..] {
                assert!(
                    ra.intersect(*rb).width() <= 1.0,
                    "{state}: {a} {ra:?} overlaps {b} {rb:?}"
                );
            }
        }
    }
}
