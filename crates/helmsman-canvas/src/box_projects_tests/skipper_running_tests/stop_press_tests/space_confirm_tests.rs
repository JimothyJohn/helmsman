//! Space's question on a machine is seen before a key answers it (card
//! `space-confirm-seen`, 2026-12-02). On a box or Skipper page, Space over
//! the page asks "Stop the machine?" (running) or "Start the machine?"
//! (stopped). Today any new Enter or Space press answers it, also one in
//! the frame that opened it, so two quick Spaces stop or START a machine
//! with the question never drawn.
//!
//! - Q1. A key (Enter or Space) answers the question only when it has been
//!   on screen for [`SEEN_S`] (the page's clock) AND that key has been up
//!   since it was first drawn. Otherwise the key does nothing: the
//!   question stays and nothing is sent. A key let go before the question
//!   was drawn (the release that opened it) is up when it is drawn, and
//!   the wait is what holds a double tap; a focus loss clears the page's
//!   record of held keys but is no release. Each question waits afresh:
//!   one asked again after a Cancel, or one the machine changed under.
//! - Q2. The question's buttons answer at once, by click. Esc and a click
//!   outside cancel at once, and Cancel sends nothing.
//! - Q3. Both ways, Start at least as hard as Stop.
//! - Q4. The page's own Stop control still sends its Stop at once.
//! - Q5. No question unless a plain Space went down AND up with no
//!   modifier at either, and no drag in between: nothing is left over
//!   from an earlier Space for a later release to use.
//! - Q6. Events are taken in the order they came within a frame, and a
//!   slow frame never turns two taps into an answer: what came in one
//!   frame was done before the frame before it was on screen.
//! - Q7. Space in a text field types a space. (The simulation's Space,
//!   at once and with no question, and Space with a drag panning, are
//!   `ui_tests::hotkeys`.)
//! - Q8. The question says, in its text or its button's tooltip, that a
//!   key answers it only once it has been up a moment.
//!
//! Every case runs on a Skipper (the rig of [`super`]) and on the real
//! box (`Bench`), on the Editor and the Monitor, Stop and Start. What went
//! out is the page's own requests, `POST /api/modules/<program>/<verb>`.

use proptest::test_runner::{Config as PropConfig, RngAlgorithm, TestRng, TestRunner};

use super::*;

const STOP_Q: &str = "Stop the machine?";
const START_Q: &str = "Start the machine?";
/// Q1: how long the question is on screen before a key may answer it.
const SEEN_S: f64 = 0.5;
/// Comfortably past [`SEEN_S`], in frames at 60 a second.
const PAST_S: f64 = 0.7;
const FRAME: f64 = 1.0 / 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dir {
    /// The machine runs: "Stop the machine?".
    Stop,
    /// The machine is stopped: "Start the machine?".
    Start,
}

const DIRS: [Dir; 2] = [Dir::Start, Dir::Stop];

impl Dir {
    fn question(self) -> &'static str {
        match self {
            Self::Stop => STOP_Q,
            Self::Start => START_Q,
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Start => "run",
        }
    }

    fn button(self) -> &'static str {
        match self {
            Self::Stop => "Stop",
            Self::Start => "Start",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Stop => Self::Start,
            Self::Start => Self::Stop,
        }
    }
}

/// Which page.
#[derive(Clone, Copy, Debug)]
enum On {
    /// A page watching a Skipper; on the Monitor if true.
    Skipper(bool),
    /// Alice's page on the real box; on the Monitor if true.
    Box(bool),
}

const PAGES: [On; 4] = [
    On::Skipper(false),
    On::Box(false),
    On::Skipper(true),
    On::Box(true),
];

/// A page and what it sent to the machine.
trait Page {
    /// One frame with `events`; what it sends is carried out.
    fn frame(&mut self, events: Vec<Event>);
    fn h(&self) -> &Harness;
    fn h_mut(&mut self) -> &mut Harness;
    /// Every control the page sent, as `POST <url>`, in order.
    fn out(&self) -> Vec<String>;
    /// The program the controls go to.
    fn program(&self) -> &'static str;
    /// The machine starts (`running`) or stops by itself, not from this
    /// page; the page hears of it as it would.
    fn turn(&mut self, running: bool);
}

impl Page for Rig {
    fn frame(&mut self, events: Vec<Event>) {
        self.tick(events);
    }

    fn h(&self) -> &Harness {
        &self.h
    }

    fn h_mut(&mut self) -> &mut Harness {
        &mut self.h
    }

    fn out(&self) -> Vec<String> {
        self.sent
            .iter()
            .map(|s| format!("POST /api/modules/{}/{}", s.module, s.op))
            .collect()
    }

    fn program(&self) -> &'static str {
        "main"
    }

    fn turn(&mut self, running: bool) {
        self.set("main", if running { State::Running } else { State::Stopped });
    }
}

/// Alice's page on the real box, its controls carried out on the box.
struct OnBox {
    h: Harness,
    jar: Jar,
    b: Bench,
    out: Vec<String>,
}

impl Page for OnBox {
    fn frame(&mut self, events: Vec<Event>) {
        self.h.frame(events);
        for q in std::mem::take(&mut self.h.bv().psent) {
            if q.method == "POST" && q.url.starts_with("/api/modules/") {
                self.out.push(format!("{} {}", q.method, q.url));
                let a = self.b.send(&self.jar, &q);
                self.h.bv().projects.answer(q.call, &a);
            }
        }
    }

    fn h(&self) -> &Harness {
        &self.h
    }

    fn h_mut(&mut self) -> &mut Harness {
        &mut self.h
    }

    fn out(&self) -> Vec<String> {
        self.out.clone()
    }

    fn program(&self) -> &'static str {
        "conveyor"
    }

    /// The engineer's other tab runs or stops it.
    fn turn(&mut self, running: bool) {
        let (verb, state) = if running {
            ("run", "running")
        } else {
            ("stop", "stopped")
        };
        let head = format!(
            "POST /api/modules/conveyor/{verb} HTTP/1.1\r\nHost: box\r\nX-Helmsman-Request: 1\r\nOrigin: http://box\r\nCookie: helmsman_session={}\r\nContent-Length: 0\r\n\r\n",
            self.jar.get().expect("setup: signed in")
        );
        let (status, _, body) = self.b.raw(&head, b"");
        assert!(
            status < 300,
            "setup: the box's {verb}: {status} {}",
            String::from_utf8_lossy(&body)
        );
        wait("the box turned", || {
            self.b.json("/api/modules/conveyor")["status"]["state"] == state
        });
        wait("the page sees it", || {
            let now = self.h.time;
            values(&self.b, self.h.bv(), now);
            self.h.bv().state.modules[0].state == state
        });
    }
}

/// The page `on`, its machine running (Stop) or stopped (Start), nothing
/// sent yet, the pointer over the diagram on the Editor.
fn open(on: On, dir: Dir) -> Box<dyn Page> {
    let mut p: Box<dyn Page> = match on {
        On::Skipper(monitor) => {
            let state = if dir == Dir::Stop {
                State::Running
            } else {
                State::Stopped
            };
            Box::new(Rig::new(state).on(monitor))
        }
        On::Box(monitor) => {
            let b = Bench::new();
            let jar = Jar::default();
            let h = box_page(&b, &jar, monitor);
            let mut p = OnBox {
                h,
                jar,
                b,
                out: Vec::new(),
            };
            if dir == Dir::Start {
                stop_the_box(&mut p);
            }
            Box::new(p)
        }
    };
    let monitor = matches!(on, On::Skipper(true) | On::Box(true));
    let d = p.h().app.chrome.diagram;
    if !monitor && d.width() > 10.0 {
        p.frame(vec![Event::PointerMoved(d.center())]);
    }
    frames(p.as_mut(), 2);
    assert_eq!(
        p.out(),
        Vec::<String>::new(),
        "{on:?} {dir:?}: setup: nothing sent"
    );
    assert!(
        !p.h().drew(STOP_Q) && !p.h().drew(START_Q),
        "{on:?} {dir:?}: setup: no question yet"
    );
    p
}

/// The box's page presses its own Stop, the box stops, the page sees it,
/// and Run is back on it (two seconds after the Stop).
fn stop_the_box(p: &mut OnBox) {
    let at = p.h.rect(STOP).center();
    click_at(p, at);
    assert_eq!(
        p.out,
        ["POST /api/modules/conveyor/stop"],
        "setup: the box's Stop"
    );
    wait("the box stopped", || {
        p.b.json("/api/modules/conveyor")["status"]["state"] == "stopped"
    });
    wait("the page sees it stopped", || {
        let now = p.h.time;
        values(&p.b, p.h.bv(), now);
        p.h.bv().state.modules[0].state == "stopped"
    });
    go(p, 2.5);
    p.out.clear();
}

fn key(key: egui::Key, pressed: bool) -> Event {
    press_key(key, pressed, false)
}

fn chord(key: egui::Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

const SPACE: egui::Key = egui::Key::Space;
const ENTER: egui::Key = egui::Key::Enter;

fn frames(p: &mut dyn Page, n: usize) {
    for _ in 0..n {
        p.frame(vec![]);
    }
}

fn go(p: &mut dyn Page, secs: f64) {
    let end = p.h().time + secs;
    while p.h().time < end {
        p.frame(vec![]);
    }
}

/// The next frame comes `secs` after the one before (a slow frame).
fn late(p: &mut dyn Page, secs: f64) {
    p.h_mut().time += secs - FRAME;
}

fn tap(p: &mut dyn Page, k: egui::Key) {
    p.frame(vec![key(k, true)]);
    p.frame(vec![key(k, false)]);
}

fn click_at(p: &mut dyn Page, at: Pos2) {
    p.frame(vec![Event::PointerMoved(at)]);
    p.frame(vec![button(at, true)]);
    p.frame(vec![button(at, false)]);
    p.frame(vec![]);
}

fn on_screen(p: &dyn Page) -> Vec<String> {
    texts_in(p.h(), Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0)))
}

/// Where the question drew `word`, a whole text: under its title.
fn in_question(h: &Harness, title: &str, word: &str) -> Option<Rect> {
    question_parts(h, title)
        .into_iter()
        .rev()
        .find(|(t, _)| t == word)
        .map(|(_, r)| r)
}

/// The texts the question drew: its title and what is under it, with
/// where each is.
fn question_parts(h: &Harness, title: &str) -> Vec<(String, Rect)> {
    fn walk(s: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.push((t.galley.text().trim().to_string(), t.visual_bounding_rect())),
            _ => {}
        }
    }
    let mut all = Vec::new();
    h.shapes.iter().for_each(|c| walk(&c.shape, &mut all));
    let Some(head) = all.iter().rev().find(|(t, _)| t == title).map(|t| t.1) else {
        return Vec::new();
    };
    all.into_iter()
        .filter(|(_, r)| {
            r.top() >= head.top() - 1.0
                && r.top() <= head.bottom() + 260.0
                && (r.center().x - head.center().x).abs() < 320.0
        })
        .collect()
}

fn question_texts(h: &Harness, title: &str) -> Vec<String> {
    question_parts(h, title).into_iter().map(|(t, _)| t).collect()
}

/// Q1 not met: after the presses, nothing went out and the question is
/// still up.
#[track_caller]
fn still_asking(p: &mut dyn Page, dir: Dir, case: &str) {
    frames(p, 3);
    assert_eq!(
        p.out(),
        Vec::<String>::new(),
        "{case}: a key answered {:?} before it was seen (Q1)",
        dir.question()
    );
    assert!(
        p.h().drew(dir.question()),
        "{case}: {:?} went away without an answer; on screen {:?}",
        dir.question(),
        on_screen(p)
    );
}

/// Then, once it has been up a while and every key is up, one new press
/// of `k` answers it, once.
#[track_caller]
fn one_answer(p: &mut dyn Page, dir: Dir, k: egui::Key, case: &str) {
    go(p, PAST_S);
    assert!(p.h().drew(dir.question()), "{case}: setup: still asking");
    let want = [format!("POST /api/modules/{}/{}", p.program(), dir.verb())];
    tap(p, k);
    frames(p, 4);
    assert_eq!(
        p.out(),
        want,
        "{case}: one {k:?} after {PAST_S} s answers {:?}, once",
        dir.question()
    );
    go(p, 0.5);
    assert_eq!(p.out(), want, "{case}: and nothing more");
    assert!(!p.h().drew(dir.question()), "{case}: the question is gone");
}

fn each(mut f: impl FnMut(On, Dir, &str)) {
    for dir in DIRS {
        for on in PAGES {
            f(on, dir, &format!("{on:?}, {dir:?}"));
        }
    }
}

// ---- Q1: a key answers only a question that was seen ----

/// The reviewer's probe (`probe2_box_same_frame_double_tap_on_diagram`):
/// the second Space comes in the frame whose first one opens the question.
#[test]
fn a_second_press_in_the_frame_that_asks_answers_nothing() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            let case = format!("{case}, then {k:?}, in the frame that asks");
            let mut p = open(on, dir);
            p.frame(vec![key(SPACE, true)]);
            p.frame(vec![key(SPACE, false), key(k, true)]);
            p.frame(vec![key(k, false)]);
            still_asking(p.as_mut(), dir, &case);
            one_answer(p.as_mut(), dir, k, &case);
        }
        let case = format!("{case}, two Spaces in one frame");
        let mut p = open(on, dir);
        p.frame(vec![
            key(SPACE, true),
            key(SPACE, false),
            key(SPACE, true),
            key(SPACE, false),
        ]);
        still_asking(p.as_mut(), dir, &case);
        one_answer(p.as_mut(), dir, SPACE, &case);
    });
}

#[test]
fn a_second_press_under_half_a_second_answers_nothing() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            // Frames after the one that opened it; 28 is 0.47 s.
            for n in [1usize, 2, 5, 20, 28] {
                let case = format!("{case}, {k:?} {n} frames after");
                let mut p = open(on, dir);
                tap(p.as_mut(), SPACE);
                frames(p.as_mut(), n - 1);
                p.frame(vec![key(k, true)]);
                p.frame(vec![key(k, false)]);
                still_asking(p.as_mut(), dir, &case);
                one_answer(p.as_mut(), dir, k, &case);
            }
        }
    });
}

/// The release that opened the question, then the key down again at once
/// and held: its repeats, and the first down after the window loses and
/// regains focus (sent with `repeat: false`), answer nothing.
#[test]
fn a_key_held_from_before_the_question_never_answers_it() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            let case = format!("{case}, {k:?} held");
            let mut p = open(on, dir);
            if k == ENTER {
                // Down before the question.
                p.frame(vec![key(ENTER, true)]);
                tap(p.as_mut(), SPACE);
            } else {
                tap(p.as_mut(), SPACE);
                p.frame(vec![key(SPACE, true)]);
            }
            let end = p.h().time + 1.0;
            while p.h().time < end {
                p.frame(vec![press_key(k, true, true)]);
            }
            still_asking(p.as_mut(), dir, &format!("{case}, its repeats"));
            p.frame(vec![Event::WindowFocused(false)]);
            late(p.as_mut(), 3.0);
            p.frame(vec![Event::WindowFocused(true)]);
            p.frame(vec![key(k, true)]);
            for _ in 0..10 {
                p.frame(vec![press_key(k, true, true)]);
            }
            still_asking(
                p.as_mut(),
                dir,
                &format!("{case}, through a focus loss, down again"),
            );
            p.frame(vec![key(k, false)]);
            one_answer(p.as_mut(), dir, k, &case);
        }
    });
}

/// The question up a second, every key up; the window loses focus and
/// gets it back. The page cannot tell a key pressed afresh from one held
/// through the switch (both come as a first down, `repeat: false`), so the
/// first press after it, and its repeats, answer nothing; once that key
/// has been let go, one press answers.
#[test]
fn after_a_focus_loss_a_key_answers_only_once_it_has_been_let_go() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            let case = format!("{case}, {k:?} after the window came back");
            let mut p = open(on, dir);
            tap(p.as_mut(), SPACE);
            go(p.as_mut(), 1.0);
            p.frame(vec![Event::WindowFocused(false)]);
            late(p.as_mut(), 2.0);
            p.frame(vec![Event::WindowFocused(true)]);
            p.frame(vec![key(k, true)]);
            for _ in 0..10 {
                p.frame(vec![press_key(k, true, true)]);
            }
            still_asking(p.as_mut(), dir, &case);
            p.frame(vec![key(k, false)]);
            let want = [format!("POST /api/modules/{}/{}", p.program(), dir.verb())];
            tap(p.as_mut(), k);
            frames(p.as_mut(), 4);
            assert_eq!(p.out(), want, "{case}: let go, then one press answers, once");
            assert!(!p.h().drew(dir.question()), "{case}: answered");
        }
    });
}

#[test]
fn after_half_a_second_and_a_release_one_press_answers_once() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            let mut p = open(on, dir);
            tap(p.as_mut(), SPACE);
            one_answer(p.as_mut(), dir, k, &format!("{case}, {k:?}"));
        }
    });
}

// ---- Q2: its buttons, Esc and a click outside, at once ----

#[test]
fn the_questions_buttons_esc_and_a_click_outside_act_at_once() {
    each(|on, dir, case| {
        let want = |p: &dyn Page| [format!("POST /api/modules/{}/{}", p.program(), dir.verb())];
        // The verb, clicked as soon as it is drawn.
        let mut p = open(on, dir);
        tap(p.as_mut(), SPACE);
        p.frame(vec![]);
        let at = in_question(p.h(), dir.question(), dir.button())
            .unwrap_or_else(|| {
                panic!(
                    "{case}: no {:?} button; on screen {:?}",
                    dir.button(),
                    on_screen(p.as_ref())
                )
            })
            .center();
        click_at(p.as_mut(), at);
        assert!(!p.h().drew(dir.question()), "{case}: answered at once");
        // A Run on a Skipper goes a frame later, after its check.
        frames(p.as_mut(), 3);
        assert_eq!(
            p.out(),
            want(p.as_ref()),
            "{case}: {} clicked at once",
            dir.button()
        );
        go(p.as_mut(), 1.0);
        assert_eq!(p.out(), want(p.as_ref()), "{case}: once");
        assert!(!p.h().drew(dir.question()), "{case}: answered");
        // Cancel, Esc, a click outside: gone at once, nothing sent.
        for how in ["Cancel", "Esc", "outside"] {
            let case = format!("{case}, {how}");
            let mut p = open(on, dir);
            tap(p.as_mut(), SPACE);
            p.frame(vec![]);
            let cancel = in_question(p.h(), dir.question(), "Cancel")
                .unwrap_or_else(|| panic!("{case}: no Cancel; on screen {:?}", on_screen(p.as_ref())));
            match how {
                "Cancel" => click_at(p.as_mut(), cancel.center()),
                "Esc" => {
                    tap(p.as_mut(), egui::Key::Escape);
                    p.frame(vec![]);
                }
                _ => click_at(p.as_mut(), Pos2::new(cancel.center().x, 1120.0)),
            }
            assert!(!p.h().drew(dir.question()), "{case}: still asking");
            go(p.as_mut(), 1.0);
            assert_eq!(p.out(), Vec::<String>::new(), "{case}: sent");
            // And no key answers it later.
            tap(p.as_mut(), ENTER);
            go(p.as_mut(), 0.3);
            assert_eq!(p.out(), Vec::<String>::new(), "{case}: Enter afterwards");
        }
    });
}

/// A question asked again starts its own wait: one up a second, then
/// cancelled (Cancel, Esc, a click outside), then two quick taps, the
/// first asking again. The second answers nothing.
#[test]
fn a_question_asked_again_after_a_cancel_waits_afresh() {
    each(|on, dir, case| {
        for how in ["Cancel", "Esc", "outside"] {
            for k in [SPACE, ENTER] {
                let case = format!("{case}, {how}, then Space and {k:?}");
                let mut p = open(on, dir);
                tap(p.as_mut(), SPACE);
                go(p.as_mut(), 1.0);
                let cancel = in_question(p.h(), dir.question(), "Cancel")
                    .unwrap_or_else(|| panic!("{case}: no Cancel; on screen {:?}", on_screen(p.as_ref())));
                match how {
                    "Cancel" => click_at(p.as_mut(), cancel.center()),
                    "Esc" => tap(p.as_mut(), egui::Key::Escape),
                    _ => click_at(p.as_mut(), Pos2::new(cancel.center().x, 1120.0)),
                }
                frames(p.as_mut(), 2);
                assert!(!p.h().drew(dir.question()), "{case}: setup: cancelled");
                if matches!(on, On::Skipper(false) | On::Box(false)) {
                    // The click left the pointer under the question.
                    let d = p.h().app.chrome.diagram;
                    p.frame(vec![Event::PointerMoved(d.center())]);
                }
                tap(p.as_mut(), SPACE);
                frames(p.as_mut(), 2);
                tap(p.as_mut(), k);
                still_asking(p.as_mut(), dir, &case);
                one_answer(p.as_mut(), dir, k, &case);
            }
        }
    });
}

/// The same after a key answered it: up a second, Space answers, then
/// Space asks again (the same question, or the other one once the page
/// has heard the machine change) and a second key 2 frames later answers
/// nothing.
#[test]
fn a_question_asked_again_after_a_key_answered_it_waits_afresh() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            let case = format!("{case}, answered, then Space and {k:?}");
            let mut p = open(on, dir);
            let want = [format!("POST /api/modules/{}/{}", p.program(), dir.verb())];
            tap(p.as_mut(), SPACE);
            go(p.as_mut(), 1.0);
            tap(p.as_mut(), SPACE);
            frames(p.as_mut(), 4);
            assert_eq!(p.out(), want, "{case}: setup: answered");
            tap(p.as_mut(), SPACE);
            frames(p.as_mut(), 2);
            // Stop or Start, as far as the page has heard: either may be
            // asked, and neither may be answered yet.
            assert!(
                p.h().drew(STOP_Q) || p.h().drew(START_Q),
                "{case}: setup: Space asks again; on screen {:?}",
                on_screen(p.as_ref())
            );
            tap(p.as_mut(), k);
            frames(p.as_mut(), 4);
            assert_eq!(
                p.out(),
                want,
                "{case}: the second key answered the question asked again before it was seen (Q1)"
            );
        }
    });
}

/// The question has been up a second when the machine turns by itself
/// (a script, a fault, the program's end), so "Stop the machine?" may now
/// be about a stopped one. Space keeps tapping, every 3 frames. Whatever
/// the page shows, the other verb goes out only for its own question
/// once that has been on screen [`SEEN_S`] (each time it is asked anew):
/// no key starts a machine under a Stop question seen, or stops one under
/// a Start question seen. (Today the open question keeps its words, and
/// a key answers it as asked; this holds the page to it if that changes.)
#[test]
fn a_question_the_machine_turns_under_is_seen_afresh() {
    each(|on, dir, case| {
        let mut p = open(on, dir);
        tap(p.as_mut(), SPACE);
        go(p.as_mut(), 1.0);
        assert!(p.h().drew(dir.question()), "{case}: setup: asking");
        p.turn(dir == Dir::Start);
        let other = dir.other();
        let wrong = format!("POST /api/modules/{}/{}", p.program(), other.verb());
        // When the other question was last put up, having been away.
        let mut asked: Option<f64> = None;
        let mut up = false;
        let end = p.h().time + 2.0;
        let mut n = 0usize;
        while p.h().time < end {
            let before = p.out().len();
            p.frame(match n % 3 {
                0 => vec![key(SPACE, true)],
                1 => vec![key(SPACE, false)],
                _ => vec![],
            });
            n += 1;
            let now = p.h().time;
            let drawn = p.h().drew(other.question());
            if drawn && !up {
                asked = Some(now);
            }
            up = drawn;
            if p.out()[before..].contains(&wrong) {
                let seen = asked.map(|t| now - t);
                assert!(
                    seen.is_some_and(|s| s >= SEEN_S - FRAME),
                    "{case}: the machine turned under {:?}; Space sent {wrong:?} with {:?} up for {seen:?} s (Q1); sent {:?}",
                    dir.question(),
                    other.question(),
                    p.out()
                );
            }
        }
    });
}

// ---- Q4: the page's own Stop is never held up ----

#[test]
fn the_stop_control_sends_its_stop_at_once_with_the_question_up() {
    each(|on, dir, case| {
        let mut p = open(on, dir);
        tap(p.as_mut(), SPACE);
        p.frame(vec![]);
        assert!(p.h().drew(dir.question()), "{case}: setup");
        let at = p.h().rect(STOP).center();
        p.frame(vec![Event::PointerMoved(at)]);
        p.frame(vec![button(at, true)]);
        p.frame(vec![]);
        let stop = format!("POST /api/modules/{}/stop", p.program());
        assert_eq!(
            p.out(),
            std::slice::from_ref(&stop),
            "{case}: sent as the press begins"
        );
        p.frame(vec![button(at, false)]);
        go(p.as_mut(), 0.5);
        assert!(
            p.out().iter().all(|o| *o == stop),
            "{case}: only Stops: {:?}",
            p.out()
        );
    });
}

// ---- Q3: Start, as hard as Stop ----

/// Space after Space, six taps, all within half a second of the first:
/// the stopped machine is never started, the running one never stopped,
/// and the other question is never asked.
#[test]
fn tapping_space_fast_never_answers_either_question() {
    each(|on, dir, case| {
        // Every 2, 3 and 5 frames: the sixth press is 10, 15 and 25 frames
        // after the first.
        for gap in [0usize, 1, 3] {
            let case = format!("{case}, Space every {} frames", gap + 2);
            let mut p = open(on, dir);
            for _ in 0..6 {
                tap(p.as_mut(), SPACE);
                frames(p.as_mut(), gap);
                assert_eq!(
                    p.out(),
                    Vec::<String>::new(),
                    "{case}: a tap answered the question"
                );
                let other = match dir {
                    Dir::Stop => START_Q,
                    Dir::Start => STOP_Q,
                };
                assert!(!p.h().drew(other), "{case}: asked {other:?}");
            }
            still_asking(p.as_mut(), dir, &case);
            one_answer(p.as_mut(), dir, SPACE, &case);
        }
    });
}

// ---- Q5: nothing left over from an earlier Space ----

/// Modifier state as the platform reports it, and the key's own.
fn mods(m: Modifiers) -> Event {
    Event::ModifiersChanged(m)
}

/// A Space with `m` held, down then up, `m` let go before Space (Ctrl
/// first): its release is plain.
fn chord_let_go_first(m: Modifiers) -> Vec<Vec<Event>> {
    vec![
        vec![mods(m)],
        vec![chord(SPACE, true, m)],
        vec![mods(Modifiers::NONE)],
        vec![key(SPACE, false)],
    ]
}

#[test]
fn no_question_without_a_plain_space_down_and_up() {
    let shift = Modifiers::SHIFT;
    let ctrl = Modifiers::CTRL;
    let alt = Modifiers::ALT;
    let mut sequences: Vec<(&str, Vec<Vec<Event>>)> = vec![
        (
            "Space down, Shift down, Space up, Shift up; then Ctrl+Space, Ctrl let go first",
            [
                vec![
                    vec![key(SPACE, true)],
                    vec![mods(shift)],
                    vec![chord(SPACE, false, shift)],
                    vec![mods(Modifiers::NONE)],
                ],
                chord_let_go_first(ctrl),
            ]
            .concat(),
        ),
        (
            "Shift down, Space down, Shift up, Space up",
            chord_let_go_first(shift),
        ),
        (
            "Space down, Alt down, Space up, Alt up; then Ctrl+Space, Ctrl let go first",
            [
                vec![
                    vec![key(SPACE, true)],
                    vec![mods(alt)],
                    vec![chord(SPACE, false, alt)],
                    vec![mods(Modifiers::NONE)],
                ],
                chord_let_go_first(ctrl),
            ]
            .concat(),
        ),
        (
            "Space down, Ctrl down, Space up, Ctrl up; then Space down with Ctrl, Ctrl up, Space up",
            [
                vec![
                    vec![key(SPACE, true)],
                    vec![mods(ctrl)],
                    vec![chord(SPACE, false, ctrl)],
                    vec![mods(Modifiers::NONE)],
                ],
                chord_let_go_first(ctrl),
            ]
            .concat(),
        ),
        (
            "Space down, the window loses focus (its release is lost), regains it; then Ctrl+Space, Ctrl let go first",
            [
                vec![
                    vec![key(SPACE, true)],
                    vec![Event::WindowFocused(false)],
                    vec![Event::WindowFocused(true)],
                ],
                chord_let_go_first(ctrl),
            ]
            .concat(),
        ),
        (
            "Shift+Space down, Shift up, the window loses focus and regains it, Space up",
            vec![
                vec![mods(shift)],
                vec![chord(SPACE, true, shift)],
                vec![mods(Modifiers::NONE)],
                vec![Event::WindowFocused(false)],
                vec![Event::WindowFocused(true)],
                vec![key(SPACE, false)],
            ],
        ),
    ];
    // A drag with Space held is a pan; then Ctrl+Space, Ctrl let go first.
    let drag = |at: Pos2| -> Vec<Vec<Event>> {
        let to = at + Vec2::new(-80.0, 40.0);
        [
            vec![
                vec![Event::PointerMoved(at)],
                vec![key(SPACE, true)],
                vec![button(at, true)],
                vec![Event::PointerMoved(at.lerp(to, 0.5))],
                vec![Event::PointerMoved(to)],
                vec![button(to, false)],
                vec![key(SPACE, false)],
            ],
            chord_let_go_first(ctrl),
        ]
        .concat()
    };
    sequences.push(("a pan", Vec::new()));
    each(|on, dir, case| {
        for (name, seq) in &sequences {
            let monitor = matches!(on, On::Skipper(true) | On::Box(true));
            if *name == "a pan" && monitor {
                continue;
            }
            let case = format!("{case}: {name}");
            let mut p = open(on, dir);
            let seq = if *name == "a pan" {
                drag(p.h().app.chrome.diagram.center())
            } else {
                seq.clone()
            };
            for (k, events) in seq.into_iter().enumerate() {
                let unfocused = events.iter().any(|e| matches!(e, Event::WindowFocused(false)));
                p.frame(events);
                if unfocused {
                    late(p.as_mut(), 2.0);
                }
                assert!(
                    !p.h().drew(STOP_Q) && !p.h().drew(START_Q),
                    "{case}: a question after step {k}"
                );
            }
            go(p.as_mut(), 0.5);
            assert!(
                !p.h().drew(STOP_Q) && !p.h().drew(START_Q),
                "{case}: a question opened"
            );
            assert_eq!(p.out(), Vec::<String>::new(), "{case}: sent");
            // A plain Space still asks.
            tap(p.as_mut(), SPACE);
            p.frame(vec![]);
            assert!(p.h().drew(dir.question()), "{case}: then a plain Space asks");
        }
    });
}

// ---- Q6: the order within a frame, and slow frames ----

/// A key held since the frame that opened the question, the question up
/// for longer than half a second. In one frame, the key up then down is a
/// release and a new press: it answers. Down then up is the held key's
/// repeat and its release: it does not.
#[test]
fn within_a_frame_events_are_taken_in_the_order_they_came() {
    each(|on, dir, case| {
        for (order, answers) in [("up, down", true), ("down, up", false)] {
            let case = format!("{case}: {order}");
            let mut p = open(on, dir);
            p.frame(vec![key(SPACE, true)]);
            p.frame(vec![key(SPACE, false), key(SPACE, true)]);
            let end = p.h().time + PAST_S;
            while p.h().time < end {
                p.frame(vec![press_key(SPACE, true, true)]);
            }
            still_asking(p.as_mut(), dir, &format!("{case}: held"));
            let events = if answers {
                vec![key(SPACE, false), key(SPACE, true)]
            } else {
                vec![key(SPACE, true), key(SPACE, false)]
            };
            p.frame(events);
            frames(p.as_mut(), 3);
            if answers {
                let want = [format!("POST /api/modules/{}/{}", p.program(), dir.verb())];
                assert_eq!(p.out(), want, "{case}: a release, then a new press");
                p.frame(vec![key(SPACE, false)]);
            } else {
                still_asking(p.as_mut(), dir, &case);
                one_answer(p.as_mut(), dir, SPACE, &case);
            }
        }
    });
}

/// The page takes over a second a frame (a debug build on a 400-point I/O
/// tab). Two taps never answer the question one of them opened.
#[test]
fn a_slow_frame_never_turns_two_taps_into_an_answer() {
    each(|on, dir, case| {
        for k in [SPACE, ENTER] {
            // Both taps in the frame that comes 1.2 s after the last.
            let case1 = format!("{case}: both taps in one slow frame, then {k:?}");
            let mut p = open(on, dir);
            late(p.as_mut(), 1.2);
            p.frame(vec![
                key(SPACE, true),
                key(SPACE, false),
                key(k, true),
                key(k, false),
            ]);
            late(p.as_mut(), 1.2);
            p.frame(vec![]);
            still_asking(p.as_mut(), dir, &case1);
            one_answer(p.as_mut(), dir, k, &case1);
            // The first tap in one frame, the second in the next, 1.2 s on.
            let case2 = format!("{case}: Space, then {k:?} in the next frame 1.2 s on");
            let mut p = open(on, dir);
            tap(p.as_mut(), SPACE);
            late(p.as_mut(), 1.2);
            p.frame(vec![key(k, true), key(k, false)]);
            late(p.as_mut(), 1.2);
            p.frame(vec![]);
            still_asking(p.as_mut(), dir, &case2);
            one_answer(p.as_mut(), dir, k, &case2);
            // Every frame 1.2 s: each of the four in its own frame, and then
            // with a frame between the taps. A key that reaches the page in
            // a frame was pressed while the frame before it was being drawn,
            // before what that frame drew was on screen.
            for between in [0usize, 1] {
                let case3 = format!("{case}: every frame 1.2 s, Space, {between} frames, then {k:?}");
                let mut p = open(on, dir);
                let mut seq = vec![vec![key(SPACE, true)], vec![key(SPACE, false)]];
                seq.extend(std::iter::repeat_n(Vec::new(), between));
                seq.extend([vec![key(k, true)], vec![key(k, false)]]);
                for events in seq {
                    late(p.as_mut(), 1.2);
                    p.frame(events);
                }
                late(p.as_mut(), 1.2);
                p.frame(vec![]);
                still_asking(p.as_mut(), dir, &case3);
                one_answer(p.as_mut(), dir, k, &case3);
            }
        }
    });
}

/// Two taps a person makes under half a second apart, whatever the frames
/// do: each event reaches the page in the first frame that starts after
/// it, and frames take from a sixtieth of a second to 1.2 s. The question
/// is never answered. (Each event is taken as made just after the frame
/// before its own began, the latest a page can know.)
#[test]
fn two_taps_under_half_a_second_apart_never_answer_whatever_the_frames() {
    let mut runner = TestRunner::new_with_rng(
        PropConfig {
            cases: 20,
            max_shrink_iters: 100,
            max_shrink_time: 120_000,
            failure_persistence: None,
            ..PropConfig::default()
        },
        TestRng::deterministic_rng(RngAlgorithm::ChaCha),
    );
    let durations = prop::sample::select(vec![FRAME, 0.05, 0.2, 0.45, 0.8, 1.2]);
    let cases = (
        any::<bool>(),
        any::<bool>(),
        0.0..0.1f64,
        (0.02..0.15f64, 0.02..0.45f64, 0.02..0.15f64),
        prop::collection::vec(durations, 1..10),
    );
    let ran = runner.run(&cases, |(start, enter, offset, (held, gap, second), frame_s)| {
        prop_assume!(gap < SEEN_S);
        let dir = if start { Dir::Start } else { Dir::Stop };
        let k = if enter { ENTER } else { SPACE };
        let mut r = Rig::new(if start { State::Stopped } else { State::Running });
        let t0 = r.h.time + offset;
        let mut events = vec![
            (t0, key(SPACE, true)),
            (t0 + held, key(SPACE, false)),
            (t0 + held + gap, key(k, true)),
            (t0 + held + gap + second, key(k, false)),
        ];
        let mut lens = frame_s.into_iter();
        let mut log = Vec::new();
        // A frame at `r.h.time` takes what happened since the last one.
        while !events.is_empty() {
            let now = r.h.time;
            let due: Vec<Event> = events
                .iter()
                .filter(|(t, _)| *t <= now)
                .map(|(_, e)| e.clone())
                .collect();
            events.retain(|(t, _)| *t > now);
            log.push(format!("{now:.3}: {due:?}"));
            r.tick(due);
            if let Some(s) = lens.next() {
                r.h.time = now + s;
            }
        }
        let p: &mut dyn Page = &mut r;
        frames(p, 20);
        let case = format!("{dir:?}, Space then {k:?} {gap:.2} s later; frames {log:#?}");
        prop_assert_eq!(p.out(), Vec::<String>::new(), "{}", case);
        prop_assert!(p.h().drew(dir.question()), "{}: not asking", case);
        Ok(())
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
}

// ---- Q7: Space in a field ----

#[test]
fn space_in_a_text_field_on_a_machines_page_types_a_space() {
    for dir in DIRS {
        let case = format!("{dir:?}");
        let mut p = open(On::Skipper(false), dir);
        p.h_mut().app.chrome.show(crate::editor::Pane::Claude);
        go(p.as_mut(), 0.3);
        let at = p.h().rect("agent instruction").center();
        click_at(p.as_mut(), at);
        assert!(
            p.h().ctx.egui_wants_keyboard_input(),
            "{case}: setup: the field has the keyboard"
        );
        p.frame(vec![Event::Text("lamp".into())]);
        p.frame(vec![key(SPACE, true), Event::Text(" ".into())]);
        p.frame(vec![key(SPACE, false)]);
        p.frame(vec![Event::Text("on".into())]);
        go(p.as_mut(), 0.3);
        assert!(
            p.h().drew("lamp on"),
            "{case}: it typed a space: {:?}",
            on_screen(p.as_ref())
        );
        assert!(!p.h().drew(STOP_Q) && !p.h().drew(START_Q), "{case}: it asked");
        assert_eq!(p.out(), Vec::<String>::new(), "{case}: sent");
    }
}

// ---- Q8: the question says a key waits ----

/// Lower case, one line.
fn flat(t: &str) -> String {
    t.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_question_says_a_key_answers_only_once_it_has_been_up_a_moment() {
    for on in [On::Skipper(false), On::Skipper(true)] {
        for dir in DIRS {
            let case = format!("{on:?}, {dir:?}");
            let mut p = open(on, dir);
            tap(p.as_mut(), SPACE);
            frames(p.as_mut(), 2);
            let verb = in_question(p.h(), dir.question(), dir.button())
                .unwrap_or_else(|| panic!("{case}: no {:?}", dir.button()));
            let before = on_screen(p.as_ref());
            p.frame(vec![Event::PointerMoved(verb.center())]);
            go(p.as_mut(), 1.5);
            let after = on_screen(p.as_ref());
            assert!(p.h().drew(dir.question()), "{case}: still asking while hovered");
            // The question's own words (drawn before the hover, beside its
            // title) and the button's tooltip (drawn only on the hover).
            let mut said: Vec<String> = after.iter().filter(|t| !before.contains(t)).cloned().collect();
            said.extend(question_texts(p.h(), dir.question()));
            let sentences: Vec<String> = said
                .iter()
                .flat_map(|t| flat(t).split(['.', '\n']).map(str::to_string).collect::<Vec<_>>())
                .filter(|s| s.contains("enter") || s.contains("space"))
                .collect();
            assert!(
                !sentences.is_empty(),
                "{case}: nothing in the question or its {:?} tooltip says what Enter or Space does: {said:?}",
                dir.button()
            );
            for s in &sentences {
                assert!(
                    [
                        "moment", "second", "after", "once", "wait", "until", "half", "0.5"
                    ]
                    .iter()
                    .any(|w| s.contains(w)),
                    "{case}: says what a key does with no word of the wait: {s:?}"
                );
                for never in ["at once", "immediately", "right away", "does it now"] {
                    assert!(!s.contains(never), "{case}: {never:?} in {s:?}");
                }
            }
        }
    }
}
