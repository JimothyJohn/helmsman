//! Stop on the page (card `stop-press-page`, 2026-11-30): a person at a
//! running machine presses Stop, and the page must send it, must never
//! turn it into a Run, and must never say more than it knows.
//!
//! - P1. "Stopped" is said only when the reply's own state is stopped (or
//!   a fresh read says so).
//! - P2. A Stop press is always sent at once. Beside the Run/Stop control
//!   is one that is always Stop ([`STOP`]), in one place, whatever the
//!   page thinks the machine does.
//! - P3. A press meant as Stop never becomes a Run.
//! - P4. A Stop that is not confirmed says so in red ([`ALARM`]) until a
//!   fresh read shows stopped. Nothing is sent again by itself.
//! - P5. One press is at most one Run, and a Run that failed does not say
//!   that nothing changed.
//! - P6. Each module that is not confirmed is named.
//!
//! The Skipper's requests go through helmsman-nodecore's router, and its
//! scan loop is [`Rig::scan`], after
//! `helmsman-nodesim/tests/stand_in/holds.rs` (62aaa5d0): one slot, which a
//! 503 at two seconds leaves as it is and the next request replaces, and
//! one outcome, read by every request that waits. The box is the real API.
//! What the Run/Stop control says is read off what it draws ([`shows`]),
//! as a person does: a square is Stop, a triangle is Run.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use proptest::test_runner::{Config as PropConfig, RngAlgorithm, TestRng, TestRunner};

use super::*;

/// The control that is always Stop.
const STOP: &str = "stop";
/// The red words while a Stop is not confirmed.
const ALARM: &str = "stop alarm";
/// After the last Stop press, for this long nothing runs, page seconds.
const QUIET_S: f64 = 2.0;
/// A Stop with no fresh "stopped" by then is not confirmed.
const CONFIRM_S: f64 = 3.0;
/// How long a window may take to fade in.
const FADE_S: f64 = 0.2;
/// The firmware's own limit on a request.
const APPLY_S: f64 = 2.0;
const NOT_TAKEN: &str = r#"{"error":"the scan loop did not take the control in time"}"#;
const JS_ERROR: &str = "TypeError: Failed to fetch";

#[derive(Clone, Debug, PartialEq)]
enum Fate {
    /// It reaches the scan loop.
    Taken,
    /// It reaches the scan loop; its reply is lost.
    ReplyLost,
    /// Never answered, and never seen by the machine.
    Unanswered,
    /// Answered with this, and nothing done.
    Says(u16, String),
}

fn says(status: u16, body: &str) -> Fate {
    Fate::Says(status, body.into())
}

/// Every way a Stop fails, with a word its reason must have, if known.
fn failures() -> Vec<(&'static str, Fate, &'static str)> {
    vec![
        ("no reply", says(0, JS_ERROR), "did not answer"),
        ("401", says(401, r#"{"error":"a session is needed"}"#), "sign in"),
        (
            "403",
            says(403, r#"{"error":"the token is wrong"}"#),
            "the token is wrong",
        ),
        (
            "404",
            says(404, r#"{"error":"no such module"}"#),
            "no such module",
        ),
        (
            "429",
            says(429, r#"{"error":"too many requests"}"#),
            "too many requests",
        ),
        ("500", says(500, r#"{"error":"it broke"}"#), "it broke"),
        ("503", says(503, NOT_TAKEN), "did not take the control in time"),
    ]
}

/// A control the page sent.
#[derive(Clone, Debug, PartialEq)]
struct Sent {
    at: f64,
    module: String,
    op: String,
}

/// A request the firmware has and has not answered.
struct Waiting {
    q: PReq,
    module: String,
    op: String,
    since: f64,
    reply: bool,
}

/// A page watching a Skipper, and the Skipper.
// Each bool is one of the test's switches.
#[allow(clippy::struct_excessive_bools)]
struct Rig {
    b: Bench,
    jar: Jar,
    sk: Skipper,
    h: Harness,
    /// No read and no stream gets through; a control still meets its fate.
    dark: bool,
    /// The stream is open and says nothing.
    silent: bool,
    /// The scan loop takes nothing.
    loop_held: bool,
    slot: Option<(String, String)>,
    outcome: Option<&'static str>,
    waiting: Vec<Waiting>,
    /// Answers are kept in `ready` until a test gives them, in any order.
    keep_answers: bool,
    ready: Vec<(PReq, Answer)>,
    fate: Fate,
    fates: BTreeMap<String, Fate>,
    sent: Vec<Sent>,
    /// When the page last read the modules' state, by asking.
    asked_state: Vec<f64>,
    /// When it asked for the list of programs itself.
    list_times: Vec<f64>,
    /// When the page was last told that every module is stopped.
    heard_stopped: Option<f64>,
    /// Reads of the modules' state are kept unanswered, with when each was
    /// sent, for [`Rig::read_back`] (a slow network).
    hold_reads: bool,
    reads: Vec<(f64, HeldRead)>,
}

impl Rig {
    fn new(state: State) -> Self {
        Self::with(state, &[])
    }

    /// `main` in `state`, and these modules too. The programs match.
    fn with(state: State, extra: &[(&str, State)]) -> Self {
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", PROJ, state)), "");
        for (name, st) in extra {
            let mut m = sk.view.module.clone().unwrap();
            m.name = (*name).into();
            m.state = st.clone();
            sk.extra.push(m);
        }
        let h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
        let mut rig = Self {
            b,
            jar,
            sk,
            h,
            dark: false,
            silent: false,
            loop_held: false,
            slot: None,
            outcome: None,
            waiting: Vec::new(),
            keep_answers: false,
            ready: Vec::new(),
            fate: Fate::Taken,
            fates: BTreeMap::new(),
            sent: Vec::new(),
            asked_state: Vec::new(),
            list_times: Vec::new(),
            heard_stopped: None,
            hold_reads: false,
            reads: Vec::new(),
        };
        rig.go(0.5);
        assert!(rig.h.app.chrome.rect("run").is_some(), "setup: Run/Stop is drawn");
        assert_eq!(rig.sent, [], "setup");
        rig
    }

    fn on(mut self, monitor: bool) -> Self {
        self.show(monitor);
        self
    }

    fn show(&mut self, monitor: bool) {
        if monitor {
            self.h.app.open_monitor();
        } else {
            self.h.app.screen = crate::app::Screen::Editor;
        }
        self.go(0.4);
    }

    fn set(&mut self, module: &str, state: State) {
        let m = self
            .sk
            .view
            .module
            .iter_mut()
            .chain(self.sk.extra.iter_mut())
            .find(|m| m.name == module)
            .expect("a module of the machine");
        m.state = state;
    }

    fn state_of(&self, module: &str) -> State {
        self.sk
            .all()
            .into_iter()
            .find(|m| m.name == module)
            .unwrap()
            .state
            .clone()
    }

    /// The router's word on a control: refused, or the module and verb.
    fn route(&self, q: &PReq) -> Result<(String, router::Control), Answer> {
        use helmsman_nodecore::http::{Read, parse};
        let settings = helmsman_nodecore::settings::Settings {
            token: "bench-token-2026".into(),
            ..helmsman_nodecore::settings::Settings::default()
        };
        let (name, value) = crate::node_token::header(&crate::node_token::clean("bench-token-2026").unwrap());
        let raw = format!(
            "{} {} HTTP/1.1\r\nHost: node\r\n{name}: {value}\r\nContent-Length: 0\r\n\r\n",
            q.method, q.url
        );
        let Ok(Read::Done(r, _)) = parse(raw.as_bytes()) else {
            panic!("the Skipper cannot read {q:?}");
        };
        // The router knows one module; another is routed as if it were it.
        let mut view = self.sk.view.clone();
        let wanted = q.url.split('/').nth(3).unwrap_or_default();
        if let Some(m) = self.sk.extra.iter().find(|m| m.name == wanted) {
            view.module = Some(m.clone());
        }
        match router::handle(&r, &view, &settings) {
            Outcome::Effect(Effect::Control { name, action }) => Ok((name, action)),
            Outcome::Reply(r) => Err(Answer {
                status: r.status,
                retry_after: None,
                body: String::from_utf8_lossy(&r.body).into_owned(),
            }),
            _ => panic!("no control: {q:?}"),
        }
    }

    fn control(&mut self, q: PReq, out: &mut Vec<(PReq, Answer)>) {
        let mut parts = q.url.split('/').skip(3);
        let module = parts.next().unwrap_or_default().to_string();
        let op = parts.next().unwrap_or_default().to_string();
        self.sent.push(Sent {
            at: self.h.time,
            module: module.clone(),
            op: op.clone(),
        });
        let fate = self.fates.get(&module).unwrap_or(&self.fate).clone();
        let reply = match fate {
            Fate::Says(status, body) => {
                out.push((
                    q,
                    Answer {
                        status,
                        retry_after: None,
                        body,
                    },
                ));
                return;
            }
            Fate::Unanswered => return,
            Fate::Taken => true,
            Fate::ReplyLost => false,
        };
        if let Err(a) = self.route(&q) {
            out.push((q, a));
            return;
        }
        // Another module is a box's: each has its own.
        if self.sk.extra.iter().any(|m| m.name == module) {
            let word = self.apply(&module, &op);
            if reply {
                out.push((q, Self::controlled(&module, &op, word)));
            }
            return;
        }
        self.outcome = None;
        self.slot = Some((module.clone(), op.clone()));
        self.waiting.push(Waiting {
            q,
            module,
            op,
            since: self.h.time,
            reply,
        });
    }

    fn apply(&mut self, module: &str, op: &str) -> &'static str {
        let (state, word) = if op == "stop" {
            (State::Stopped, "stopped")
        } else {
            (State::Running, "running")
        };
        self.set(module, state);
        word
    }

    fn controlled(module: &str, op: &str, word: &str) -> Answer {
        let action = match op {
            "stop" => router::Control::Stop,
            "run" => router::Control::Run,
            _ => router::Control::Restart,
        };
        let r = router::controlled(module, action, word);
        Answer {
            status: r.status,
            retry_after: None,
            body: String::from_utf8_lossy(&r.body).into_owned(),
        }
    }

    /// The scan loop's turn, then each waiting request's (the time first,
    /// then the outcome: holds.rs).
    fn scan(&mut self, out: &mut Vec<(PReq, Answer)>) {
        let mut done = false;
        if !self.loop_held
            && let Some((m, op)) = self.slot.take()
        {
            self.outcome = Some(self.apply(&m, &op));
            done = true;
        }
        let now = self.h.time;
        for w in std::mem::take(&mut self.waiting) {
            let answer = if now - w.since >= APPLY_S {
                Answer {
                    status: 503,
                    retry_after: None,
                    body: NOT_TAKEN.into(),
                }
            } else if done {
                Self::controlled(&w.module, &w.op, self.outcome.unwrap_or("unknown"))
            } else {
                self.waiting.push(w);
                continue;
            };
            if w.reply {
                out.push((w.q, answer));
            }
        }
    }

    /// One frame with `events`, then what the page asked, answered.
    fn tick(&mut self, events: Vec<Event>) {
        self.h.frame(events);
        let cmds = std::mem::take(&mut self.h.bv().sent);
        let reqs = std::mem::take(&mut self.h.bv().psent);
        let (mut msgs, mut answers) = (Vec::new(), Vec::new());
        let mut told = false;
        for c in cmds {
            match c {
                Cmd::Get(what, _) => {
                    let state = matches!(what, Fetch::Modules | Fetch::Module(_));
                    if state {
                        self.asked_state.push(self.h.time);
                    }
                    if what == Fetch::Modules {
                        self.list_times.push(self.h.time);
                    }
                    if state && self.hold_reads && !self.dark {
                        self.reads.push((self.h.time, HeldRead::Live(what)));
                        continue;
                    }
                    let got = if self.dark {
                        Err("no answer".to_string())
                    } else {
                        told |= state;
                        self.sk.get(&what)
                    };
                    msgs.push(Msg::Got(what, got));
                }
                Cmd::Listen(Stream::Values, _) if !self.dark => {
                    self.sk.values_open = true;
                    msgs.push(Msg::Opened(Stream::Values));
                }
                Cmd::Listen(s, _) => msgs.push(Msg::Failed(s)),
                Cmd::Close(Stream::Values) => self.sk.values_open = false,
                Cmd::Close(_) => {}
            }
        }
        if self.sk.values_open && !self.dark && !self.silent {
            msgs.push(Msg::Event(Stream::Values, "values".into(), self.sk.values()));
            told = true;
        }
        for q in reqs {
            if is_control(&q) {
                let mut out = Vec::new();
                self.control(q, &mut out);
                self.ready.append(&mut out);
            } else if q.call.on_node() {
                let state = q.method == "GET" && q.url.starts_with("/api/modules");
                if state {
                    self.asked_state.push(self.h.time);
                }
                if q.method == "GET" && q.url == "/api/modules" {
                    self.list_times.push(self.h.time);
                }
                if state && self.hold_reads && !self.dark {
                    self.reads.push((self.h.time, HeldRead::Call(q)));
                    continue;
                }
                let a = if self.dark {
                    Answer {
                        status: 0,
                        retry_after: None,
                        body: "no answer".into(),
                    }
                } else {
                    told |= state;
                    self.sk.answer(&q)
                };
                answers.push((q.call, a));
            } else {
                let a = self.b.send(&self.jar, &q);
                answers.push((q.call, a));
            }
        }
        let mut out = Vec::new();
        self.scan(&mut out);
        self.ready.append(&mut out);
        if told && self.sk.all().iter().all(|m| m.state == State::Stopped) {
            self.heard_stopped = Some(self.h.time);
        }
        if !self.keep_answers {
            for (q, a) in std::mem::take(&mut self.ready) {
                self.hear(&a);
                answers.push((q.call, a));
            }
        }
        let (ctx, now) = (self.h.ctx.clone(), self.h.time);
        self.h.bv().step_all(&ctx, msgs, answers, now);
    }

    fn hear(&mut self, a: &Answer) {
        let j: Json = serde_json::from_str(&a.body).unwrap_or_default();
        if a.status == 200 && j["status"]["state"] == "stopped" {
            self.heard_stopped = Some(self.h.time);
        }
    }

    /// Answers the `k`th read [`Rig::hold_reads`] kept, with what the
    /// Skipper would have said had `main` been `main_was` (when it built
    /// the answer), and gives it to the page now.
    fn read_back(&mut self, k: usize, main_was: State) {
        let (_, read) = self.reads.remove(k);
        let now_state = self.state_of("main");
        self.set("main", main_was);
        let (mut msgs, mut answers) = (Vec::new(), Vec::new());
        match read {
            HeldRead::Live(what) => {
                let got = self.sk.get(&what);
                msgs.push(Msg::Got(what, got));
            }
            HeldRead::Call(q) => {
                let a = self.sk.answer(&q);
                answers.push((q.call, a));
            }
        }
        self.set("main", now_state);
        let (ctx, now) = (self.h.ctx.clone(), self.h.time);
        self.h.bv().step_all(&ctx, msgs, answers, now);
    }

    /// The held reads that are the list of programs, by index.
    fn held_lists(&self) -> Vec<usize> {
        self.reads
            .iter()
            .enumerate()
            .filter(|(_, (_, r))| match r {
                HeldRead::Live(what) => *what == Fetch::Modules,
                HeldRead::Call(q) => q.method == "GET" && q.url == "/api/modules",
            })
            .map(|(k, _)| k)
            .collect()
    }

    /// Answers the `k`th held list as it would read with `main` in
    /// `list_main`, and in the SAME message batch, after it, a values
    /// frame built with `main` in `frame_main` (a Skipper's frames carry
    /// its modules). The machine itself is left as it was.
    fn list_and_frame(&mut self, k: usize, list_main: State, frame_main: State) {
        let (_, read) = self.reads.remove(k);
        let now_state = self.state_of("main");
        self.set("main", frame_main);
        let frame = self.sk.values();
        self.set("main", list_main);
        let list = self.sk.get(&Fetch::Modules);
        self.set("main", now_state);
        let HeldRead::Live(what) = read else {
            panic!("setup: the page reads its list as a request, not a fetch: the batch cannot be built");
        };
        let msgs = vec![
            Msg::Got(what, list),
            Msg::Event(Stream::Values, "values".into(), frame),
        ];
        let (ctx, now) = (self.h.ctx.clone(), self.h.time);
        self.h.bv().step_all(&ctx, msgs, Vec::new(), now);
    }

    /// The page's list reads (a fetch or a request) since `from`.
    fn lists_asked(&self, from: f64) -> usize {
        self.list_times.iter().filter(|t| **t >= from).count()
    }

    /// Gives the page the `k`th answer kept for it.
    fn give(&mut self, k: usize) {
        let (q, a) = self.ready.remove(k);
        self.hear(&a);
        let (ctx, now) = (self.h.ctx.clone(), self.h.time);
        self.h.bv().step_all(&ctx, Vec::new(), vec![(q.call, a)], now);
    }

    fn go(&mut self, secs: f64) {
        let end = self.h.time + secs;
        while self.h.time < end {
            self.tick(vec![]);
        }
    }

    fn until(&mut self, what: &str, secs: f64, ok: impl Fn(&Self) -> bool) {
        let end = self.h.time + secs;
        while !ok(self) {
            assert!(
                self.h.time < end,
                "{what}: not within {secs} s; on screen {:?}",
                self.texts()
            );
            self.tick(vec![]);
        }
    }

    fn down(&mut self, key: &str) -> Pos2 {
        let at = self.rect(key).center();
        self.tick(vec![Event::PointerMoved(at)]);
        self.tick(vec![button(at, true)]);
        at
    }

    fn click(&mut self, key: &str) {
        let at = self.down(key);
        self.tick(vec![button(at, false)]);
        self.tick(vec![]);
    }

    fn key(&mut self, key: egui::Key) {
        self.tick(vec![press_key(key, true, false)]);
        self.tick(vec![press_key(key, false, false)]);
        self.tick(vec![]);
    }

    fn rect(&self, key: &str) -> Rect {
        assert!(
            key != STOP || self.has(STOP),
            "no {STOP:?} control: nothing on the page is always Stop (P2)"
        );
        self.h.rect(key)
    }

    fn has(&self, key: &str) -> bool {
        self.h.app.chrome.rect(key).is_some()
    }

    /// The verbs sent from the `n`th control on.
    fn ops(&self, n: usize) -> Vec<&str> {
        self.sent[n..].iter().map(|s| s.op.as_str()).collect()
    }

    fn texts(&self) -> Vec<String> {
        texts_in(
            &self.h,
            Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0)),
        )
    }

    /// The notice, as it is in the Log.
    fn notice(&self) -> String {
        let p = &self.h.app.boxv.as_ref().unwrap().projects;
        p.notice.as_ref().map(|n| plain(&n.0)).unwrap_or_default()
    }

    fn alarm(&self) -> Option<String> {
        self.has(ALARM).then(|| alarm_words(&self.h))
    }

    /// The alarm is up, red, and says what it must and nothing it must not.
    #[track_caller]
    fn alarmed(&self, case: &str) -> String {
        let a = self.alarm().unwrap_or_else(|| {
            panic!(
                "{case}: no {ALARM}; notice {:?}; on screen {:?}",
                self.notice(),
                self.texts()
            )
        });
        assert!(a.contains("not confirmed"), "{case}: {a:?}");
        assert!(a.contains("machine's own stop"), "{case}: {a:?}");
        assert!(!a.contains("agent"), "{case}: {a:?}");
        assert!(alarm_is_red(&self.h), "{case}: the alarm is not red");
        self.honest(case);
        a
    }

    /// Nothing on the page claims what a Stop that is not confirmed
    /// cannot.
    #[track_caller]
    fn honest(&self, case: &str) {
        for t in self.texts().iter().map(|t| plain(t)).chain([self.notice()]) {
            for never in ["not changed", "typeerror", "failed to fetch", "jsvalue"] {
                assert!(!t.contains(never), "{case}: {never:?} in {t:?}");
            }
            assert!(!claims_stopped(&t), "{case}: says stopped: {t:?}");
        }
        for t in [self.notice(), self.alarm().unwrap_or_default()] {
            assert!(!t.contains("safe"), "{case}: {t:?}");
        }
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn press_key(key: egui::Key, pressed: bool, repeat: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

/// Lower case, on one line, with a plain apostrophe.
fn plain(text: &str) -> String {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Says that something is stopped. These do not: "not confirmed
/// stopped", and the two the round-2 brief asks for (V6: "its reply did
/// not say stopped"; V3: Run stays off "until a read shows it stopped").
fn claims_stopped(text: &str) -> bool {
    let mut t = plain(text);
    for not_a_claim in [
        "not confirmed stopped",
        "did not say stopped",
        "until a read shows it stopped",
        // Round 4, Y4: the alarm's own words for Run being held.
        "until a read shows each of these stopped",
    ] {
        t = t.replace(not_a_claim, "");
    }
    t.contains("stopped")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Face {
    Stop,
    Run,
}

/// What the Run/Stop control said in the last frame drawn.
fn shows(h: &Harness) -> Option<Face> {
    fn walk(s: &egui::Shape, r: Rect, out: &mut BTreeSet<u8>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            egui::Shape::Path(p) if p.points.len() == 3 && r.contains_rect(s.visual_bounding_rect()) => {
                out.insert(1);
            }
            egui::Shape::Rect(q)
                if r.contains_rect(q.rect)
                    && q.rect.width() < r.width() * 0.7
                    && (q.rect.width() - q.rect.height()).abs() < 1.0 =>
            {
                out.insert(0);
            }
            _ => {}
        }
    }
    let r = h.app.chrome.rect("run")?;
    let mut out = BTreeSet::new();
    for c in &h.shapes {
        walk(&c.shape, r, &mut out);
    }
    match out.into_iter().collect::<Vec<_>>()[..] {
        [0] => Some(Face::Stop),
        [1] => Some(Face::Run),
        _ => None,
    }
}

/// What the alarm drew, over whatever is behind it: from the last fill
/// that covers it (its own, or its panel's) on.
fn alarm_shapes(h: &Harness) -> Vec<egui::Shape> {
    fn flat(s: &egui::Shape, out: &mut Vec<egui::Shape>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| flat(s, out)),
            s => out.push(s.clone()),
        }
    }
    let area = h.rect(ALARM);
    let mut all = Vec::new();
    h.shapes.iter().for_each(|c| flat(&c.shape, &mut all));
    let from = all
        .iter()
        .rposition(|s| {
            matches!(s, egui::Shape::Rect(q)
                if q.fill.a() > 200 && q.rect.expand(1.0).contains_rect(area.shrink(8.0)))
        })
        .unwrap_or(0);
    all.drain(..from);
    all.retain(|s| {
        area.expand(2.0).contains(s.visual_bounding_rect().center()) || matches!(s, egui::Shape::Rect(_))
    });
    all
}

/// The alarm's words, and where each piece is.
fn alarm_texts(h: &Harness) -> Vec<(String, Rect)> {
    alarm_shapes(h)
        .iter()
        .filter_map(|s| match s {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
            _ => None,
        })
        .collect()
}

fn alarm_words(h: &Harness) -> String {
    let words: Vec<String> = alarm_texts(h).into_iter().map(|t| t.0).collect();
    plain(&words.join(" "))
}

/// Whether the alarm (its words, fill or frame) is red.
fn alarm_is_red(h: &Harness) -> bool {
    fn red(c: egui::Color32) -> bool {
        let [r, g, b, a] = c.to_array().map(u32::from);
        a > 100 && r > 110 && r * 2 > g * 3 && r * 2 > b * 3
    }
    let area = h.rect(ALARM).expand(2.0);
    alarm_shapes(h).iter().any(|s| match s {
        egui::Shape::Text(t) => {
            red(t.fallback_color)
                || t.override_text_color.is_some_and(red)
                || t.galley.job.sections.iter().any(|s| red(s.format.color))
        }
        egui::Shape::Rect(q) => {
            area.contains_rect(q.rect) && (red(q.fill) || (q.stroke.width > 0.0 && red(q.stroke.color)))
        }
        _ => false,
    })
}

fn place(monitor: bool) -> &'static str {
    if monitor { "Monitor" } else { "Editor" }
}

// ---- P1: what a reply is called ----

#[test]
fn a_stop_is_called_stopped_only_when_its_own_reply_says_so() {
    for monitor in [false, true] {
        for body in [
            r#"{"module":"main","action":"stop","status":{"state":"running"}}"#,
            r#"{"module":"main","action":"stop","status":{"state":"unknown"}}"#,
            r#"{"module":"main","action":"stop","status":{"state":"held"}}"#,
            r#"{"module":"main","action":"stop","status":{"state":"not stopped"}}"#,
            r#"{"module":"main","action":"stop","status":{"state":null}}"#,
            r#"{"module":"main","action":"stop","status":{"state":["stopped"]}}"#,
            r#"{"module":"main","action":"stop","status":"stopped"}"#,
            r#"{"module":"main","action":"stop","state":"stopped"}"#,
            r#"{"module":"main","action":"stop"}"#,
            r#""stopped""#,
            "{\"status\":{\"state\":\"stopped\"}",
            "<html>stopped</html>",
            "",
        ] {
            let case = format!("{}: {body:?}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.fate = says(200, body);
            r.click("run");
            r.go(0.2);
            assert_eq!(r.ops(0), ["stop"], "{case}");
            r.alarmed(&case);
        }
        // And stopped, when it does. The reply is all the page is told.
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.click("run");
        r.go(0.2);
        assert!(claims_stopped(&r.notice()), "{case}: {:?}", r.notice());
        assert!(!r.notice().contains("safe"), "{case}: {:?}", r.notice());
        let end = r.h.time + CONFIRM_S + 1.0;
        while r.h.time < end {
            r.tick(vec![]);
            assert_eq!(r.alarm(), None, "{case}: the reply said stopped");
        }
    }
}

/// A Run that a Stop replaced is answered 200 "stopped" (holds.rs), and
/// one that a deploy replaced "unknown". Restart is a box's: on a Skipper
/// its button only sets simulated inputs back (Nick, 2026-11-25).
#[test]
fn a_run_or_a_restart_is_called_running_only_when_its_own_reply_says_so() {
    let honest = |n: &str, case: &str| {
        assert!(n.contains("not confirmed"), "{case}: {n:?}");
        assert!(
            !n.contains("running again") && !n.contains("restarted"),
            "{case}: {n:?}"
        );
    };
    for state in ["stopped", "unknown"] {
        let body = format!(r#"{{"status":{{"state":"{state}"}}}}"#);
        let case = format!("run answered {state}");
        let mut r = Rig::new(State::Stopped);
        r.fate = says(200, &body);
        r.click("run");
        r.go(0.5);
        assert_eq!(r.ops(0), ["run"], "{case}");
        honest(&r.notice(), &case);

        let case = format!("restart answered {state}");
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = monitor(&b, &jar, Some(("alice", ALICE)));
        h.press("restart");
        let reqs = h.sent();
        assert_eq!(reqs.len(), 1, "{case}: {reqs:?}");
        assert_eq!(reqs[0].url, "/api/modules/conveyor/restart", "{case}");
        for q in reqs {
            let a = Answer {
                status: 200,
                retry_after: None,
                body: body.clone(),
            };
            h.bv().projects.answer(q.call, &a);
        }
        let n = h.bv().projects.notice.clone().expect("a notice");
        honest(&plain(&n.0), &case);
    }
}

// ---- P2: a Stop press is always sent, at once ----

#[test]
fn every_stop_press_is_sent_whatever_became_of_the_ones_before() {
    let mut fates = failures();
    fates.push(("no answer yet", Fate::Unanswered, ""));
    fates.push(("no answer, and done", Fate::ReplyLost, ""));
    fates.push(("done", Fate::Taken, ""));
    for monitor in [false, true] {
        for (name, fate, _) in &fates {
            for key in ["run", STOP] {
                let mut r = Rig::new(State::Running).on(monitor);
                r.fate = fate.clone();
                for (k, gap) in [0.0, 0.05, 0.3, 0.7, 1.5, 1.8].into_iter().enumerate() {
                    r.go(gap);
                    let case = format!("{}: {key}, press {k}, after {name}", place(monitor));
                    // A whole click: when within it is the next test's.
                    r.click(key);
                    assert_eq!(r.ops(0), vec!["stop"; k + 1], "{case}");
                }
            }
        }
    }
}

/// egui calls it a click only under 0.8 s and 6 pt. A hand on Stop in a
/// hurry is neither.
#[test]
fn a_long_or_unsteady_press_on_stop_is_sent_as_it_begins() {
    for monitor in [false, true] {
        for key in ["run", STOP] {
            for slip in [0.0, 8.0, 60.0] {
                let case = format!("{}: {key}, moved {slip} pt", place(monitor));
                let mut r = Rig::new(State::Running).on(monitor);
                let at = r.down(key);
                r.tick(vec![]);
                assert_eq!(r.ops(0), ["stop"], "{case}: sent before it is let go");
                r.go(1.2);
                let to = at + Vec2::new(0.0, slip);
                r.tick(vec![Event::PointerMoved(to)]);
                r.tick(vec![button(to, false)]);
                r.go(3.0);
                assert!(r.ops(0).iter().all(|o| *o == "stop"), "{case}: {:?}", r.sent);
            }
        }
    }
}

/// The page's list says stopped and is old: the machine runs. The stream
/// has just gone quiet, has been for long, or is down.
#[test]
fn the_stop_control_sends_stop_when_the_page_wrongly_thinks_the_machine_is_stopped() {
    for monitor in [false, true] {
        for (how, secs, dark) in [
            ("just quiet", 0.1, false),
            ("quiet", 4.0, false),
            ("down", 1.0, true),
            ("long down", 30.0, true),
        ] {
            let case = format!("{}: {how}", place(monitor));
            let mut r = Rig::new(State::Stopped).on(monitor);
            r.silent = true;
            r.dark = dark;
            r.set("main", State::Running);
            if dark {
                r.sk.values_open = false;
                let now = r.h.time;
                r.h.bv().state.apply(Msg::Failed(Stream::Values), now);
            }
            r.go(secs);
            for k in 1..=3 {
                r.down(STOP);
                r.tick(vec![]);
                assert_eq!(r.ops(0), vec!["stop"; k], "{case}");
                let at = r.rect(STOP).center();
                r.tick(vec![button(at, false)]);
            }
            assert_eq!(r.state_of("main"), State::Stopped, "{case}");
        }
    }
}

#[test]
fn the_stop_control_is_always_there_in_one_place() {
    for monitor in [false, true] {
        let mut r = Rig::new(State::Stopped).on(monitor);
        let home = r.rect(STOP);
        let run = r.rect("run");
        assert!(!home.intersects(run.shrink(0.5)), "{home:?} and Run/Stop {run:?}");
        let same = |r: &Rig, case: &str| {
            let now = r.rect(STOP);
            assert!(
                (now.min - home.min).length() < 1.0 && (now.max - home.max).length() < 1.0,
                "{}: {case}: Stop moved from {home:?} to {now:?}",
                place(monitor)
            );
        };
        for st in [
            State::Starting,
            State::Running,
            State::Held,
            State::Faulted("overrun".into()),
            State::Stopped,
        ] {
            r.set("main", st.clone());
            r.go(0.3);
            same(&r, &format!("{st:?}"));
        }
        r.set("main", State::Running);
        r.fate = says(503, NOT_TAKEN);
        r.go(0.3);
        r.click(STOP);
        r.go(0.5);
        r.alarmed("a Stop answered 503");
        same(&r, "the alarm is up");
        r.dark = true;
        r.go(30.0);
        same(&r, "out of reach");
    }
}

/// Who may not stop a machine is offered no Stop, as with Run/Stop.
#[test]
fn the_stop_control_is_there_for_whoever_has_run_and_stop() {
    for who in [Some(("bob", BOB)), None] {
        let b = Bench::new();
        let jar = Jar::default();
        let v = page(&b, &jar, who);
        let session = v.session.clone();
        let mut h = Harness::new(v, session);
        for monitor in [false, true] {
            if monitor {
                h.app.open_monitor();
            }
            h.wait(0.5);
            assert!(h.app.chrome.rect("run").is_none(), "setup: {who:?}");
            assert!(h.app.chrome.rect(STOP).is_none(), "{who:?}, {}", place(monitor));
        }
    }
}

/// Stop goes to every module the control acts on, those the list calls
/// stopped too, in one go.
#[test]
fn stop_goes_to_every_module_also_those_listed_as_stopped() {
    for monitor in [false, true] {
        for key in ["run", STOP] {
            let mut r = Rig::with(
                State::Running,
                &[("pump", State::Stopped), ("fan", State::Running)],
            )
            .on(monitor);
            r.click(key);
            let to: BTreeSet<&str> = r.sent.iter().map(|s| s.module.as_str()).collect();
            assert_eq!(
                (r.ops(0), to),
                (vec!["stop"; 3], BTreeSet::from(["fan", "main", "pump"])),
                "{}: {key}",
                place(monitor)
            );
        }
    }
}

/// Run was pressed and the page is reading what the Skipper runs, or has
/// asked about it. Stop goes at once, and ends both.
#[test]
fn stop_while_run_is_checked_or_asked_about_is_sent_and_nothing_runs_later() {
    let stop = [("main".to_string(), "stop".to_string())];
    for on_monitor in [false, true] {
        for question in [false, true] {
            let case = format!("{}: question {question}", place(on_monitor));
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = deployed_behind(&b, &jar, if question { OLD } else { PROJ });
            if on_monitor {
                h.app.open_monitor();
                steps(&b, &jar, &mut sk, &mut h, 30);
            }
            sk.hold_source = !question;
            press_run(&b, &jar, &mut sk, &mut h);
            let key = if question { ASK } else { CHECKING };
            assert!(h.app.chrome.rect(key).is_some(), "{case}: setup: {key}");
            // Held: no click, which would close a question by itself.
            let at = h.rect(STOP).center();
            h.frame(vec![Event::PointerMoved(at)]);
            h.frame(vec![button(at, true)]);
            steps(&b, &jar, &mut sk, &mut h, 70);
            assert_eq!(sk.controls(), stop, "{case}: sent before it is let go");
            assert!(!asking(&h), "{case}: the question is gone");
            h.frame(vec![button(at, false)]);
            steps(&b, &jar, &mut sk, &mut h, 3);
            assert!(!asking(&h), "{case}: let go");
            release_reads(&b, &jar, &mut sk, &mut h);
            h.key(egui::Key::Enter);
            let end = h.time + QUESTION_BY;
            while h.time < end {
                step(&b, &jar, &mut sk, &mut h);
                assert!(!asking(&h), "{case}: asked again");
            }
            assert_eq!(sk.controls(), stop, "{case}: nothing ran later");
            // A new Run press, once Run is back, starts afresh: on another
            // program it asks again, on the same one it runs, once. Nothing
            // left from before the Stop answers for it.
            let deadline = h.time + QUESTION_BY;
            while shows(&h) != Some(Face::Run) {
                assert!(h.time < deadline, "{case}: Run never came back");
                step(&b, &jar, &mut sk, &mut h);
            }
            press_run(&b, &jar, &mut sk, &mut h);
            steps(&b, &jar, &mut sk, &mut h, 30);
            if question {
                assert!(asking(&h), "{case}: a new Run on another program asks");
                assert_eq!(sk.controls(), stop, "{case}: and sends nothing yet");
            } else {
                let run = ("main".to_string(), "run".to_string());
                assert_eq!(sk.controls(), [stop[0].clone(), run], "{case}: one Run");
            }
        }
    }
}

// ---- P3: a Stop press never becomes a Run ----

#[test]
fn presses_soon_after_a_stop_are_stops_and_run_comes_back_only_later() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.click("run");
        r.go(0.1);
        assert_eq!(r.state_of("main"), State::Stopped, "setup: {case}");
        // Each of these is a Stop, and starts the two seconds again.
        let mut last = 0.0;
        for gap in [0.0, 0.1, 0.25, 0.5, 1.0, 1.7] {
            r.go(gap);
            assert_eq!(shows(&r.h), Some(Face::Stop), "{case}: {gap} s later");
            let n = r.sent.len();
            last = r.h.time;
            r.click("run");
            assert_eq!(r.ops(n), ["stop"], "{case}: {gap} s later");
        }
        r.until("Run is back", 4.0, |r| shows(&r.h) == Some(Face::Run));
        assert!(
            r.h.time - last >= QUIET_S - 0.05,
            "{case}: Run came back {:.2} s after the last Stop press",
            r.h.time - last
        );
        // Nothing ran by itself; a new press runs, once.
        let n = r.sent.len();
        r.go(5.0);
        assert_eq!(r.ops(n), [""; 0], "{case}");
        r.click("run");
        r.go(1.0);
        assert_eq!(r.ops(n), ["run"], "{case}");
        assert_eq!(r.state_of("main"), State::Running, "{case}");
        // And a Stop right after a Run is a Stop.
        r.click("run");
        assert_eq!(r.ops(n), ["run", "stop"], "{case}");
    }
}

/// The page is told nothing after the Stop press, or that it runs: no
/// time makes the control a Run, though its old list says stopped.
#[test]
fn an_unsettled_stop_never_gives_run_back() {
    for monitor in [false, true] {
        for (name, fate, _) in failures() {
            let case = format!("{}: {name}", place(monitor));
            let mut r = Rig::new(State::Stopped).on(monitor);
            r.silent = true;
            r.dark = true;
            r.fate = fate;
            r.set("main", State::Running);
            r.click(STOP);
            for k in 1..=4 {
                r.go(2.5);
                assert_eq!(shows(&r.h), Some(Face::Stop), "{case}");
                r.click("run");
                assert_eq!(r.ops(0), vec!["stop"; k + 1], "{case}");
            }
        }
    }
}

/// The action is the one on the control as the press began: the news that
/// another stopped the machine comes in that very frame, or while it is
/// held.
#[test]
fn a_press_that_began_on_stop_never_runs_whenever_the_news_comes() {
    for monitor in [false, true] {
        for before in [true, false] {
            for held in [0.0, 0.3, 0.7] {
                let case = format!("{}: news first {before}, held {held}", place(monitor));
                let mut r = Rig::new(State::Running).on(monitor);
                let at = r.rect("run").center();
                r.tick(vec![Event::PointerMoved(at)]);
                r.go(0.1);
                if before {
                    // Told after the last frame that was drawn.
                    r.set("main", State::Stopped);
                    r.tick(vec![]);
                }
                assert_eq!(shows(&r.h), Some(Face::Stop), "setup: {case}");
                r.tick(vec![button(at, true)]);
                r.set("main", State::Stopped);
                r.go(held);
                r.tick(vec![button(at, false)]);
                r.go(QUESTION_BY);
                assert!(
                    !r.ops(0).is_empty() && r.ops(0).iter().all(|o| *o == "stop"),
                    "{case}: {:?}",
                    r.sent
                );
                assert!(!asking(&r.h), "{case}");
            }
        }
    }
}

/// Space asks first (Nick, 2026-11-26), and what it asked is what its
/// answer does.
#[test]
fn the_stop_question_only_ever_stops() {
    for monitor in [false, true] {
        for yes in [egui::Key::Enter, egui::Key::Space] {
            let case = format!("{}: {yes:?}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.key(egui::Key::Space);
            assert!(r.h.drew("Stop the machine?"), "{case}");
            assert_eq!(r.sent, [], "{case}: it asks first");
            r.set("main", State::Stopped);
            r.go(KEY_ANSWERS_AFTER);
            if r.h.drew("Stop the machine?") {
                r.key(yes);
                r.go(QUESTION_BY);
                assert_eq!(r.ops(0), ["stop"], "{case}");
            }
            assert!(!asking(&r.h), "{case}");
        }
    }
}

/// Space tapped 8 times at a steady pace on a running machine (a tap is
/// three frames: down, up, one more; then `gap` empty frames). Each Space
/// asks on its release, a key answers a question that has been on screen
/// half a second (FEATURES.md, "Space asks, and a key answers only a
/// question that was seen"), and an answer is a Stop. So the count of
/// Stops is the rule's, exactly: none at a tap every 3 frames (all 8 in
/// 0.35 s), one every 9 (the 5th tap, 35 frames after the question; the
/// next question has 17 frames), two every 21 (taps 3 and 6), four every
/// 39 (each second tap).
#[test]
fn space_again_and_again_after_a_stop_never_starts_the_machine() {
    for monitor in [false, true] {
        for (gap, stops) in [(0, 0), (6, 1), (18, 2), (36, 4)] {
            let case = format!("{}: a tap every {} frames", place(monitor), 3 + gap);
            let mut r = Rig::new(State::Running).on(monitor);
            for _ in 0..8 {
                r.key(egui::Key::Space);
                assert!(!r.h.drew("Start the machine?"), "{case}");
                for _ in 0..gap {
                    r.tick(vec![]);
                }
            }
            assert_eq!(
                r.ops(0),
                vec!["stop"; stops],
                "{case}: the Stops the half second allows, each a Stop: {:?}",
                r.sent
            );
        }
    }
}

/// A key down before the two seconds are over and let go after them, with
/// its repeats, is no new press.
#[test]
fn a_held_space_is_not_a_new_press() {
    for monitor in [false, true] {
        for wait in [0.0, 1.0] {
            let case = format!("{}: down {wait} s after", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.key(egui::Key::Space);
            if wait > 0.0 {
                r.go(KEY_ANSWERS_AFTER);
                r.key(egui::Key::Enter);
                assert_eq!(r.ops(0), ["stop"], "{case}: setup");
                r.go(wait);
            }
            r.tick(vec![press_key(egui::Key::Space, true, false)]);
            let end = r.h.time + 4.0;
            while r.h.time < end {
                r.tick(vec![press_key(egui::Key::Space, true, true)]);
                assert!(!r.h.drew("Start the machine?"), "{case}");
            }
            r.tick(vec![press_key(egui::Key::Space, false, false)]);
            r.go(0.5);
            assert!(!r.h.drew("Start the machine?"), "{case}: let go");
            assert!(r.ops(0).iter().all(|o| *o == "stop"), "{case}: {:?}", r.sent);
        }
    }
}

/// Nor do the repeats of an Enter held since before the question answer
/// "Start the machine?" (egui works out what is a repeat from the keys
/// that are down, so it is down first here).
#[test]
fn the_repeats_of_a_held_enter_do_not_answer_the_start_question() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Stopped).on(monitor);
        r.tick(vec![press_key(egui::Key::Enter, true, false)]);
        r.key(egui::Key::Space);
        assert!(r.h.drew("Start the machine?"), "{case}: setup");
        for _ in 0..30 {
            r.tick(vec![press_key(egui::Key::Enter, true, true)]);
        }
        r.go(QUESTION_BY);
        assert_eq!(r.sent, [], "{case}: only repeats answered it");
        r.tick(vec![press_key(egui::Key::Enter, false, false)]);
        if r.h.drew("Start the machine?") {
            r.key(egui::Key::Enter);
            r.go(1.0);
            assert_eq!(r.ops(0), ["run"], "{case}: a new Enter does");
        }
    }
}

/// "Start the machine?" is up and Stop is pressed, and held: the question
/// is gone, and no key starts anything.
#[test]
fn a_held_press_on_stop_ends_the_start_question() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Stopped).on(monitor);
        r.key(egui::Key::Space);
        assert!(r.h.drew("Start the machine?"), "{case}: setup");
        let at = r.down(STOP);
        r.go(1.2);
        assert_eq!(r.ops(0), ["stop"], "{case}: sent before it is let go");
        assert!(!r.h.drew("Start the machine?"), "{case}: the question is gone");
        r.key(egui::Key::Enter);
        r.tick(vec![button(at, false)]);
        r.go(QUESTION_BY);
        assert_eq!(r.ops(0), ["stop"], "{case}");
    }
}

// ---- P4: a Stop that is not confirmed ----

#[test]
fn every_failed_stop_shows_at_once_in_red_on_both_screens_and_says_why() {
    for (monitor, space) in [(false, false), (true, false), (false, true), (true, true)] {
        for (name, fate, why) in failures() {
            let how = if space { "Space, Enter" } else { "a click" };
            let case = format!("{}: {name}, by {how}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.silent = true;
            r.fate = fate;
            if space {
                r.key(egui::Key::Space);
                assert!(r.h.drew("Stop the machine?"), "{case}: setup");
                r.go(KEY_ANSWERS_AFTER);
                r.key(egui::Key::Enter);
            } else {
                r.click("run");
            }
            r.go(0.1);
            let a = r.alarmed(&case);
            assert!(a.contains(why), "{case}: says why ({why:?}): {a:?}");
            assert!(a.contains("main"), "{case}: names it: {a:?}");
            // It stays, on the other screen and with another project open.
            r.show(!monitor);
            r.alarmed(&format!("{case}, then the other screen"));
            r.h.bv().projects.open_project("other");
            r.go(8.0);
            r.alarmed(&format!("{case}, then another project"));
            assert_eq!(r.ops(0), ["stop"], "{case}: nothing is sent again");
        }
    }
}

/// No reply, and no word from the machine. Nobody touches anything, and
/// the page is drawn only when it asks to be.
#[test]
fn three_seconds_without_a_fresh_stopped_is_not_confirmed_with_no_input() {
    for monitor in [false, true] {
        for listed in [State::Running, State::Stopped] {
            let case = format!("{}: listed {listed:?}", place(monitor));
            // Run/Stop shows Stop for a list that says running; an old
            // list that says stopped leaves the control that is always Stop.
            let key = if listed == State::Running { "run" } else { STOP };
            let mut r = Rig::new(listed).on(monitor);
            r.silent = true;
            r.dark = true;
            r.set("main", State::Running);
            r.fate = Fate::Unanswered;
            r.click(key);
            let pressed = r.h.time;
            loop {
                let delay = idle_frame(&mut r.h);
                // What it asks for is lost.
                r.h.bv().sent.clear();
                r.h.bv().psent.clear();
                let after = r.h.time - pressed;
                assert!(
                    after <= CONFIRM_S + 0.5,
                    "{case}: no {ALARM} by {after:.1} s after the press"
                );
                if r.has(ALARM) {
                    break;
                }
                assert!(
                    delay != std::time::Duration::MAX,
                    "{case}: {after:.1} s after the press it asks for no frame"
                );
                r.h.time += delay.as_secs_f64().clamp(1.0 / 60.0, 60.0);
            }
            // A new window may fade in.
            for _ in 0..12 {
                r.h.time += FADE_S / 12.0;
                idle_frame(&mut r.h);
            }
            r.alarmed(&case);
        }
    }
}

#[test]
fn the_alarm_stays_until_a_fresh_read_shows_stopped() {
    for (monitor, listed) in [
        (false, State::Running),
        (true, State::Running),
        (false, State::Stopped),
        (true, State::Stopped),
    ] {
        let case = format!("{}, listed {listed:?}", place(monitor));
        // The list is old: it says running, or stopped, and the machine runs.
        let key = if listed == State::Running { "run" } else { STOP };
        let mut r = Rig::new(listed).on(monitor);
        r.silent = true;
        r.dark = true;
        r.set("main", State::Running);
        r.fate = says(0, JS_ERROR);
        r.click(key);
        r.go(6.0);
        r.alarmed(&format!("{case}: an old list"));
        // Back, and it runs.
        r.dark = false;
        r.silent = false;
        r.go(12.0);
        let a = r.alarmed(&format!("{case}: back, and it runs"));
        assert!(a.contains("running"), "{case}: what the page found: {a:?}");
        assert_eq!(r.ops(0), ["stop"], "{case}: nothing is sent again");
        // Stopped, at last.
        r.set("main", State::Stopped);
        r.go(1.0);
        assert_eq!(r.alarm(), None, "{case}");
    }
}

/// The stream is quiet: the page asks, and says what it found.
#[test]
fn after_a_failed_stop_the_page_reads_the_state_again() {
    for monitor in [false, true] {
        for (name, fate, _) in failures() {
            let case = format!("{}: {name}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.silent = true;
            r.fate = fate;
            r.asked_state.clear();
            r.click("run");
            r.go(CONFIRM_S);
            assert!(!r.asked_state.is_empty(), "{case}: no read of the state");
            let a = r.alarmed(&case);
            assert!(a.contains("running"), "{case}: what the page found: {a:?}");
            assert_eq!(r.ops(0), ["stop"], "{case}: nothing is sent again");
        }
    }
}

/// The firmware's own story: 503 at two seconds, then done late; and a
/// Stop whose place another client's Run took, answered 200 "running".
#[test]
fn the_page_is_honest_about_the_firmwares_late_and_replaced_stops() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.loop_held = true;
        r.click("run");
        r.until("the 503", 2.6, |r| r.has(ALARM));
        // A new window may fade in.
        r.go(FADE_S);
        r.alarmed(&format!("{case}: 503"));
        assert_eq!(r.slot, Some(("main".into(), "stop".into())), "still in the slot");
        r.loop_held = false;
        r.until("the late Stop is seen", 1.0, |r| r.alarm().is_none());
        assert_eq!(r.state_of("main"), State::Stopped, "{case}");

        let mut r = Rig::new(State::Running).on(monitor);
        r.loop_held = true;
        r.click("run");
        r.go(0.2);
        r.outcome = None;
        r.slot = Some(("main".into(), "run".into()));
        r.loop_held = false;
        r.go(0.5);
        r.alarmed(&format!("{case}: replaced by a Run"));
        assert_eq!(r.state_of("main"), State::Running, "{case}");
    }
}

/// The real box ends the session: the Stop is a 401, its controls go, and
/// the alarm does not.
#[test]
fn a_box_that_ended_the_session_says_sign_in_and_that_stop_is_not_confirmed() {
    for on_monitor in [false, true] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = monitor(&b, &jar, Some(("alice", ALICE)));
        if !on_monitor {
            h.app.screen = crate::app::Screen::Editor;
            h.wait(0.3);
        }
        h.press("run");
        let reqs = h.sent();
        assert!(
            reqs.iter().any(|q| q.url == "/api/modules/conveyor/stop"),
            "{reqs:?}"
        );
        let gone = Jar::default();
        for q in reqs.into_iter().filter(|q| q.method == "POST") {
            let a = b.send(&gone, &q);
            assert_eq!(a.status, 401, "{a:?}");
            let (ctx, now) = (h.ctx.clone(), h.time);
            h.bv().step_all(&ctx, Vec::new(), vec![(q.call, a)], now);
        }
        for secs in [0.2, 8.0] {
            h.wait(secs);
            assert!(
                h.app.chrome.rect(ALARM).is_some(),
                "{}: {secs} s after the 401",
                place(on_monitor)
            );
            let a = alarm_words(&h);
            for want in ["not confirmed", "machine's own stop", "sign in", "conveyor"] {
                assert!(a.contains(want), "{}: {want:?} in {a:?}", place(on_monitor));
            }
        }
        assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
    }
}

/// The same press on a real box: Stop, and a quick second press.
#[test]
fn a_quick_second_press_on_a_box_stops_again() {
    for (on_monitor, key) in [(true, "run"), (false, "run"), (true, STOP), (false, STOP)] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        for gap in [0.0, 0.5, 1.0] {
            h.wait(gap);
            h.press(key);
            let reqs = h.sent();
            assert_eq!(
                posts(&reqs),
                ["/api/modules/conveyor/stop"],
                "{}: {key}, {gap} s later",
                place(on_monitor)
            );
            for q in reqs {
                let a = b.send(&jar, &q);
                h.bv().projects.answer(q.call, &a);
            }
            wait("the page sees it stopped", || {
                let now = h.time;
                values(&b, h.bv(), now);
                run_of(&h) == crate::monitor::Run::Stopped(Some("alice (engineer)".into()))
            });
        }
    }
}

/// Alice's page on a real box, the conveyor in its header, on the Monitor
/// or the Editor.
fn box_page(b: &Bench, jar: &Jar, on_monitor: bool) -> Harness {
    let mut h = monitor(b, jar, Some(("alice", ALICE)));
    if !on_monitor {
        h.app.screen = crate::app::Screen::Editor;
        h.wait(0.3);
    }
    let _ = h.sent();
    h
}

/// The URLs of the controls among `reqs`.
fn posts(reqs: &[PReq]) -> Vec<&str> {
    reqs.iter()
        .filter(|q| q.method == "POST" && q.url.starts_with("/api/modules/"))
        .map(|q| q.url.as_str())
        .collect()
}

/// Every text the last frame drew, and the notice, plain.
fn page_texts(h: &Harness) -> Vec<String> {
    let notice = h.app.boxv.as_ref().unwrap().projects.notice.as_ref();
    texts_in(h, Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0)))
        .iter()
        .map(|t| plain(t))
        .chain(notice.map(|n| plain(&n.0)))
        .collect()
}

/// A box page answers `reqs` with `status` and `body`, whatever the box
/// would have said.
fn answer_all(h: &mut Harness, reqs: Vec<PReq>, status: u16, body: &str) {
    let answers = reqs
        .into_iter()
        .map(|q| {
            let a = Answer {
                status,
                retry_after: None,
                body: body.into(),
            };
            (q.call, a)
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, Vec::new(), answers, now);
}

/// A box page, both screens: every way a Stop fails, and a 200 that does
/// not say stopped, is not confirmed, in red, names the program and says
/// why; nothing calls it stopped and nothing is sent again. The box never
/// had these Stops: it runs on.
#[test]
fn a_stop_on_a_box_that_is_not_confirmed_says_so_on_both_screens() {
    let mut cases: Vec<(&str, u16, String, &str)> = failures()
        .into_iter()
        .filter_map(|(name, fate, why)| match fate {
            Fate::Says(status, body) => Some((name, status, body, why)),
            _ => None,
        })
        .collect();
    for body in [
        r#"{"module":"conveyor","action":"stop","status":{"state":"running"}}"#,
        r#"{"module":"conveyor","action":"stop"}"#,
        "<html>stopped</html>",
    ] {
        cases.push(("200", 200, body.into(), ""));
    }
    let b = Bench::new();
    let jar = Jar::default();
    for on_monitor in [false, true] {
        for (name, status, body, why) in &cases {
            let case = format!("box, {}: {name} {body:?}", place(on_monitor));
            let mut h = box_page(&b, &jar, on_monitor);
            h.press("run");
            let reqs = h.sent();
            assert_eq!(posts(&reqs), ["/api/modules/conveyor/stop"], "{case}");
            let stops = reqs.into_iter().filter(|q| q.method == "POST").collect();
            answer_all(&mut h, stops, *status, body);
            for secs in [0.2, 8.0] {
                h.wait(secs);
                assert!(
                    h.app.chrome.rect(ALARM).is_some(),
                    "{case}: no {ALARM} {secs} s after the reply; on screen {:?}",
                    page_texts(&h)
                );
                let a = alarm_words(&h);
                for want in ["not confirmed", "machine's own stop", why, "conveyor"] {
                    assert!(a.contains(want), "{case}: {want:?} in {a:?}");
                }
                assert!(!a.contains("safe"), "{case}: {a:?}");
                assert!(alarm_is_red(&h), "{case}: the alarm is not red");
                for t in page_texts(&h) {
                    for never in ["not changed", "typeerror", "failed to fetch", "jsvalue", "safe"] {
                        assert!(!t.contains(never), "{case}: {never:?} in {t:?}");
                    }
                    assert!(!claims_stopped(&t), "{case}: says stopped: {t:?}");
                }
                assert_eq!(posts(&h.sent()), [""; 0], "{case}: nothing is sent again");
            }
        }
    }
    assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
}

/// A box page, both screens: a Stop with no reply is not confirmed by
/// three seconds after the press, says what a read finds, and is not sent
/// again. Another client then stops the box: the alarm goes once a read
/// shows it stopped.
#[test]
fn a_stop_on_a_box_with_no_reply_is_not_confirmed_until_a_read_shows_stopped() {
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        h.press("run");
        let pressed = h.time;
        let stops: Vec<PReq> = h.sent().into_iter().filter(|q| q.method == "POST").collect();
        assert_eq!(posts(&stops), ["/api/modules/conveyor/stop"], "{case}");
        // No reply; nothing the page asks is answered.
        while h.app.chrome.rect(ALARM).is_none() {
            let after = h.time - pressed;
            assert!(after <= CONFIRM_S + 0.5, "{case}: no {ALARM} by {after:.1} s");
            h.frame(vec![]);
        }
        h.wait(FADE_S);
        let a = alarm_words(&h);
        for want in ["not confirmed", "machine's own stop", "conveyor"] {
            assert!(a.contains(want), "{case}: {want:?} in {a:?}");
        }
        assert_eq!(posts(&h.sent()), [""; 0], "{case}: nothing is sent again");
        // The box answers reads again, and runs.
        let until = h.time + 2.0;
        while !alarm_words(&h).contains("running") {
            assert!(
                h.time < until,
                "{case}: what the page found: {:?}",
                alarm_words(&h)
            );
            monitor_pump(&b, &jar, &mut h);
        }
        assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
        // Another client's Stop; its reply is not the page's.
        let _ = b.send(&jar, &stops[0]);
        let until = h.time + 1.0;
        while h.app.chrome.rect(ALARM).is_some() {
            assert!(
                h.time < until,
                "{case}: the alarm stays after a read shows stopped"
            );
            monitor_pump(&b, &jar, &mut h);
        }
    }
}

/// A box page whose list says stopped, and is old: the box runs. The
/// control that is always Stop sends Stop, each press, on both screens.
#[test]
fn the_stop_control_on_a_box_sends_stop_when_its_list_is_old() {
    let b = Bench::new();
    let jar = Jar::default();
    for on_monitor in [false, true] {
        let mut h = box_page(&b, &jar, on_monitor);
        for m in &mut h.bv().state.modules {
            m.state = "stopped".into();
        }
        h.wait(0.3);
        for k in 1..=3 {
            h.press(STOP);
            assert_eq!(
                posts(&h.sent()),
                ["/api/modules/conveyor/stop"],
                "{}: press {k}",
                place(on_monitor)
            );
        }
    }
}

/// A box page, both screens: Space soon after a Stop asks about Stop and
/// its answer stops; it never asks to start the machine.
#[test]
fn space_soon_after_a_stop_on_a_box_never_asks_to_start() {
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        let mut sent = Vec::new();
        for k in 0..5 {
            space(&mut h);
            assert!(!h.drew("Start the machine?"), "{case}: Space {k}");
            if k == 0 {
                assert!(h.drew("Stop the machine?"), "{case}: setup: Space asks first");
            }
            if h.drew("Stop the machine?") {
                h.wait(KEY_ANSWERS_AFTER);
                h.key(egui::Key::Enter);
            }
            let reqs = h.sent();
            sent.extend(posts(&reqs).into_iter().map(String::from));
            for q in reqs {
                let a = b.send(&jar, &q);
                h.bv().projects.answer(q.call, &a);
            }
            let now = h.time;
            values(&b, h.bv(), now);
        }
        assert!(
            !sent.is_empty() && sent.iter().all(|u| u == "/api/modules/conveyor/stop"),
            "{case}: {sent:?}"
        );
    }
}

/// A box page, both screens: a Run that fails does not say that nothing
/// changed, nor show the browser's error, and is not sent again.
#[test]
fn a_failed_run_on_a_box_does_not_say_that_nothing_changed() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar, true);
    h.press("run");
    for q in h.sent() {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    wait("the box reports it stopped", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "stopped"
    });
    for on_monitor in [false, true] {
        for (name, fate, _) in failures() {
            let Fate::Says(status, body) = fate else {
                continue;
            };
            let case = format!("box, {}: {name}", place(on_monitor));
            let mut h = box_page(&b, &jar, on_monitor);
            h.press("run");
            let reqs = h.sent();
            assert_eq!(posts(&reqs), ["/api/modules/conveyor/run"], "{case}: setup");
            let runs = reqs.into_iter().filter(|q| q.method == "POST").collect();
            answer_all(&mut h, runs, status, &body);
            h.wait(1.0);
            for t in page_texts(&h) {
                for never in ["not changed", "typeerror", "failed to fetch", "running again"] {
                    assert!(!t.contains(never), "{case}: {never:?} in {t:?}");
                }
            }
            assert_eq!(posts(&h.sent()), [""; 0], "{case}: nothing is sent again");
        }
    }
}

// ---- P5: Run ----

#[test]
fn one_press_is_one_run_and_a_failed_run_does_not_say_that_nothing_changed() {
    for monitor in [false, true] {
        for (name, fate, _) in failures() {
            let case = format!("{}: {name}", place(monitor));
            let mut r = Rig::new(State::Stopped).on(monitor);
            r.fate = fate;
            r.click("run");
            r.go(1.0);
            assert_eq!(r.ops(0), ["run"], "{case}");
            for t in r.texts().iter().map(|t| plain(t)).chain([r.notice()]) {
                for never in ["not changed", "typeerror", "failed to fetch", "running again"] {
                    assert!(!t.contains(never), "{case}: {never:?} in {t:?}");
                }
            }
        }
        // A second press on a Run that is under way is no second Run.
        let mut r = Rig::new(State::Stopped).on(monitor);
        r.fate = Fate::Unanswered;
        r.click("run");
        r.until("the Run", 2.0, |r| !r.sent.is_empty());
        r.click("run");
        r.go(1.0);
        assert_eq!(r.ops(0), ["run"], "{}", place(monitor));
    }
}

/// What a box's Restart and a Skipper's Reset do is as it was: one
/// request, and none (Nick, 2026-11-25; `ui_tests::sim_points`).
#[test]
fn restart_is_one_request_on_a_box_and_none_on_a_skipper() {
    for on_monitor in [false, true] {
        let mut r = Rig::new(State::Running).on(on_monitor);
        r.click("restart");
        r.go(3.0);
        assert_eq!(r.sent, [], "{}: a Skipper restarts nothing", place(on_monitor));
        assert_eq!(r.alarm(), None);
    }
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = monitor(&b, &jar, Some(("alice", ALICE)));
    h.press("restart");
    let mut reqs = h.sent();
    h.wait(1.0);
    reqs.extend(h.sent());
    let urls: Vec<&str> = reqs
        .iter()
        .filter(|q| q.method == "POST")
        .map(|q| q.url.as_str())
        .collect();
    assert_eq!(urls, ["/api/modules/conveyor/restart"]);
    assert!(h.app.chrome.rect(ALARM).is_none());
}

// ---- P6: several modules ----

#[test]
fn each_module_that_is_not_confirmed_is_named_whatever_the_order() {
    let names = ["main", "pump", "fan"];
    for monitor in [false, true] {
        for fate in [
            says(0, JS_ERROR),
            says(503, NOT_TAKEN),
            says(200, r#"{"status":{"state":"running"}}"#),
        ] {
            for bad in names {
                for backwards in [false, true] {
                    let case = format!("{}: {bad} {fate:?}, backwards {backwards}", place(monitor));
                    let mut r = Rig::with(
                        State::Running,
                        &[("pump", State::Running), ("fan", State::Running)],
                    )
                    .on(monitor);
                    r.fates.insert(bad.into(), fate.clone());
                    r.keep_answers = true;
                    // Run/Stop shows Stop: all three run. Either control.
                    r.click(if backwards { STOP } else { "run" });
                    r.go(0.2);
                    assert_eq!(r.ready.len(), 3, "setup: {case}");
                    // These three answers and no more: a page that sends
                    // again by itself is caught below, not waited on.
                    let mut first = std::mem::take(&mut r.ready);
                    if backwards {
                        first.reverse();
                    }
                    for qa in first {
                        r.ready.push(qa);
                        let k = r.ready.len() - 1;
                        r.give(k);
                        r.tick(vec![]);
                    }
                    r.go(0.5);
                    assert_eq!(r.ops(0), ["stop"; 3], "{case}: nothing is sent again by itself");
                    assert!(r.has(ALARM), "{case}: notice {:?}", r.notice());
                    let a = alarm_words(&r.h);
                    assert!(a.contains("not confirmed"), "{case}: {a:?}");
                    for n in names {
                        let word = a
                            .split(|c: char| !c.is_alphanumeric() && c != '_')
                            .any(|w| w == n);
                        assert_eq!(word, n == bad, "{case}: {n} in {a:?}");
                    }
                    assert!(!claims_stopped(&a), "{case}: {a:?}");
                    let n = r.notice();
                    assert!(
                        !(n.contains(bad) && claims_stopped(&n)),
                        "{case}: the notice {n:?}"
                    );
                }
            }
        }
    }
}

// ---- layout ----

/// The Stop control and the alarm, at the sizes the toolbar's tests have:
/// whole, clear of every run control, and the panels keep their width.
#[test]
fn the_stop_control_and_the_alarm_fit_and_leave_the_panels_their_width() {
    const STRIP: [&str; 7] = ["run", STOP, "restart", "save", "upload", "download", CHECKING];
    for size in [
        Vec2::new(1400.0, 860.0),
        Vec2::new(1280.0, 800.0),
        Vec2::new(760.0, 1180.0),
    ] {
        for monitor in [false, true] {
            let case = format!("{} {}x{}", place(monitor), size.x, size.y);
            let mut r = Rig::with(
                State::Running,
                &[(LONG_NAME, State::Running), ("pump", State::Running)],
            )
            .on(monitor);
            if !monitor && size.x > 1000.0 {
                r.h.app.chrome.dock(crate::editor::Pane::Io, true);
            }
            let settle = |r: &mut Rig| {
                for _ in 0..40 {
                    frame_at(&mut r.h, size);
                }
            };
            settle(&mut r);
            let panes = |r: &Rig| {
                ["left", "right"].map(|k| {
                    r.h.app
                        .chrome
                        .rect(k)
                        .filter(|_| !monitor)
                        .map(|p| (p.left(), p.right()))
                })
            };
            let before = panes(&r);
            r.fate = says(503, NOT_TAKEN);
            r.silent = true;
            // Pressed at this size: its place is this size's.
            let at = r.rect(STOP).center();
            for events in [
                vec![Event::PointerMoved(at)],
                vec![button(at, true)],
                vec![button(at, false)],
                vec![],
            ] {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    time: Some(r.h.time),
                    events,
                    ..Default::default()
                };
                r.h.time += 1.0 / 60.0;
                let Harness { ctx, app, .. } = &mut r.h;
                let mut out = ctx.run_ui(input, |ui| app.show(ui));
                out.textures_delta.clear();
                r.h.shapes = out.shapes;
            }
            let answers: Vec<_> = std::mem::take(&mut r.h.bv().psent)
                .into_iter()
                .filter(is_control)
                .map(|q| {
                    let a = Answer {
                        status: 503,
                        retry_after: None,
                        body: NOT_TAKEN.into(),
                    };
                    (q.call, a)
                })
                .collect();
            assert_eq!(answers.len(), 3, "{case}: a Stop for each module");
            let (ctx, now) = (r.h.ctx.clone(), r.h.time);
            r.h.bv().step_all(&ctx, Vec::new(), answers, now);
            settle(&mut r);

            let window = Rect::from_min_size(Pos2::ZERO, size);
            let alarm = r.rect(ALARM);
            for (k, a) in STRIP.iter().enumerate() {
                let Some(ra) = r.h.app.chrome.rect(a) else {
                    continue;
                };
                assert!(window.contains_rect(ra), "{case}: {a} {ra:?} off the window");
                assert!(
                    !ra.shrink(0.5).intersects(alarm),
                    "{case}: the alarm {alarm:?} covers {a} {ra:?}"
                );
                for b in &STRIP[k + 1..] {
                    if let Some(rb) = r.h.app.chrome.rect(b) {
                        assert!(
                            !ra.shrink(0.5).intersects(rb.shrink(0.5)),
                            "{case}: {a} {ra:?} and {b} {rb:?}"
                        );
                    }
                }
            }
            assert!(window.contains_rect(alarm), "{case}: the alarm {alarm:?}");
            for (t, at) in alarm_texts(&r.h) {
                assert!(alarm.expand(2.0).contains_rect(at), "{case}: {t:?} at {at:?}");
            }
            let text = alarm_words(&r.h);
            for want in ["main", LONG_NAME, "pump", "machine's own stop"] {
                assert!(text.contains(want), "{case}: {want:?} in {text:?}");
            }
            for (was, is) in before.into_iter().zip(panes(&r)) {
                let (Some(was), Some(is)) = (was, is) else {
                    assert_eq!(was.is_some(), is.is_some(), "{case}: a panel came or went");
                    continue;
                };
                assert!(
                    (was.0 - is.0).abs() <= 1.0 && (was.1 - is.1).abs() <= 1.0,
                    "{case}: a panel went from {was:?} to {is:?}"
                );
            }
        }
    }
}

/// The browser's simulation asks nothing of a machine and shows no alarm.
#[test]
fn the_simulations_controls_reach_no_machine() {
    let mut r = Rig::new(State::Running);
    r.h.app.source = crate::app::Source::Sim;
    r.go(1.0);
    for key in ["run", STOP, "restart"] {
        for _ in 0..2 {
            r.click(key);
            r.go(0.2);
        }
    }
    r.go(CONFIRM_S + 1.0);
    assert_eq!(r.sent, [], "the simulation's controls reach no machine");
    assert_eq!(r.alarm(), None);
}

// ---- any order of anything ----

#[derive(Clone, Debug)]
enum Do {
    Click(bool),
    Double(bool),
    /// Down on the control (always Stop, or Run/Stop), held, moved, up.
    Hold(bool, f64, f32),
    Space,
    /// Held for so long, with its repeats.
    HoldSpace(f64),
    Enter,
    Esc,
    Anyway,
    Wait(f64),
    Fate(Fate),
    Loop(bool),
    /// Another client's.
    Set(bool),
    Dark(bool),
    Silent(bool),
    Drop,
    Keep(bool),
    Give(usize),
    Show(bool),
    Project(bool),
}

fn step_of() -> impl Strategy<Value = Do> {
    let fate = prop_oneof![
        3 => Just(Fate::Taken),
        1 => Just(Fate::ReplyLost),
        1 => Just(Fate::Unanswered),
        2 => prop::sample::select(failures().into_iter().map(|f| f.1).collect::<Vec<_>>()),
        1 => prop::sample::select(vec!["running", "unknown", "stopped?"])
            .prop_map(|s| Fate::Says(200, format!(r#"{{"status":{{"state":"{s}"}}}}"#))),
    ];
    prop_oneof![
        6 => any::<bool>().prop_map(Do::Click),
        3 => any::<bool>().prop_map(Do::Double),
        3 => (any::<bool>(), 0.0..2.5f64, 0.0..30.0f32).prop_map(|(k, t, d)| Do::Hold(k, t, d)),
        6 => Just(Do::Space),
        2 => (0.1..3.0f64).prop_map(Do::HoldSpace),
        2 => Just(Do::Enter),
        1 => Just(Do::Esc),
        2 => Just(Do::Anyway),
        6 => prop_oneof![0.0..0.5f64, 1.5..3.5f64].prop_map(Do::Wait),
        3 => fate.prop_map(Do::Fate),
        2 => any::<bool>().prop_map(Do::Loop),
        4 => any::<bool>().prop_map(Do::Set),
        2 => any::<bool>().prop_map(Do::Dark),
        2 => any::<bool>().prop_map(Do::Silent),
        1 => Just(Do::Drop),
        2 => any::<bool>().prop_map(Do::Keep),
        3 => (0usize..4).prop_map(Do::Give),
        1 => any::<bool>().prop_map(Do::Show),
        1 => any::<bool>().prop_map(Do::Project),
    ]
}

/// What a person did, and may so expect.
struct Model {
    r: Rig,
    /// The last Stop press.
    stop: Option<f64>,
    /// Run presses P3 allows, not sent yet: each is good for one Run, and
    /// none outlives a Stop press.
    run: usize,
    /// How many of `r.sent` were checked.
    seen: usize,
    notice: String,
    log: Vec<String>,
    /// When the question Space asks was first drawn, while it is up.
    asked: Option<f64>,
}

/// Card `space-confirm-seen` (2026-12-02): a key answers the question only
/// once it has been on screen this long. Within [`BAND`] of it either is
/// right (the frame it counts from is the page's to choose).
const SEEN_S: f64 = 0.5;
const BAND: (f64, f64) = (0.02, 0.06);

impl Model {
    fn may_run(&self) -> bool {
        self.stop.is_none_or(|t| {
            self.r.h.time - t >= QUIET_S - 0.05 && self.r.heard_stopped.is_some_and(|s| s >= t)
        })
    }

    /// A person presses what says `face`, from what the last frame drew.
    fn pressed(&mut self, face: Option<Face>) {
        match face {
            Some(Face::Stop) => {
                self.stop = Some(self.r.h.time);
                self.run = 0;
            }
            Some(Face::Run) => self.run += usize::from(self.may_run()),
            None => {}
        }
        self.log.push(format!("{:.2} pressed {face:?}", self.r.h.time));
    }

    fn check(&mut self) -> Result<(), TestCaseError> {
        for s in &self.r.sent[self.seen..] {
            self.log.push(format!("{:.2} sent {}", s.at, s.op));
            if s.op == "run" {
                prop_assert!(self.run > 0, "a Run nobody pressed: {:#?}", self.log);
                self.run -= 1;
            }
        }
        self.seen = self.r.sent.len();
        let n = self.r.notice();
        if n != self.notice {
            let told = self
                .r
                .heard_stopped
                .is_some_and(|t| self.stop.is_none_or(|s| t >= s));
            prop_assert!(
                told || !claims_stopped(&n),
                "told of no stop, it says {n:?}: {:#?}",
                self.log
            );
            self.notice = n;
        }
        if let Some(a) = self.r.alarm() {
            prop_assert!(!claims_stopped(&a) && !a.contains("safe"), "{a:?}");
        }
        for t in self.r.texts() {
            let t = plain(&t);
            for never in ["not changed", "typeerror", "failed to fetch"] {
                prop_assert!(!t.contains(never), "{never:?} in {t:?}");
            }
        }
        Ok(())
    }

    fn tick(&mut self, events: Vec<Event>) -> Result<(), TestCaseError> {
        let at = self.r.h.time;
        self.r.tick(events);
        if self.r.h.drew("Stop the machine?") || self.r.h.drew("Start the machine?") {
            self.asked.get_or_insert(at);
        } else {
            self.asked = None;
        }
        self.check()
    }

    fn go(&mut self, secs: f64) -> Result<(), TestCaseError> {
        let end = self.r.h.time + secs;
        while self.r.h.time < end {
            self.tick(vec![])?;
        }
        Ok(())
    }

    /// The pointer goes down on the control, held, moved and let go. A
    /// Stop is sent before it is let go.
    fn hold(&mut self, always: bool, secs: f64, slip: f32) -> Result<(), TestCaseError> {
        let key = if always { STOP } else { "run" };
        let Some(rect) = self.r.h.app.chrome.rect(key) else {
            return Ok(());
        };
        let at = rect.center();
        self.tick(vec![Event::PointerMoved(at)])?;
        // A question drawn over the control has the press.
        let covered = self.r.h.drew("the machine?") || asking(&self.r.h);
        let face = if always {
            Some(Face::Stop)
        } else {
            shows(&self.r.h)
        };
        let sent = self.r.ops(0).iter().filter(|o| **o == "stop").count();
        if !covered {
            self.pressed(face);
        }
        self.tick(vec![button(at, true)])?;
        self.tick(vec![])?;
        if !covered && face == Some(Face::Stop) {
            let now = self.r.ops(0).iter().filter(|o| **o == "stop").count();
            prop_assert!(now > sent, "a Stop press on {key} not sent: {:#?}", self.log);
        }
        self.go(secs)?;
        let to = at + Vec2::new(0.0, slip);
        self.tick(vec![Event::PointerMoved(to)])?;
        self.tick(vec![button(to, false)])?;
        self.tick(vec![])
    }

    /// Space or Enter: an answer to the question on screen, if any.
    fn key(&mut self, key: egui::Key, secs: f64) -> Result<(), TestCaseError> {
        let face = if self.r.h.drew("Stop the machine?") {
            Some(Face::Stop)
        } else if self.r.h.drew("Start the machine?") {
            Some(Face::Run)
        } else {
            None
        };
        let sent = self.r.ops(0).iter().filter(|o| **o == "stop").count();
        let n = self.r.sent.len();
        // How long the question has been up as the key goes down: too soon,
        // long enough, or within the band either way.
        let up = self.asked.map_or(0.0, |t| self.r.h.time - t);
        let early = face.is_some() && up < SEEN_S - BAND.0;
        let late = face.is_some() && up >= SEEN_S + BAND.1;
        if face.is_none() || late || (face == Some(Face::Run) && !early) {
            self.pressed(face);
        } else {
            self.log.push(format!(
                "{:.2} {key:?} {up:.2} s into the question",
                self.r.h.time
            ));
        }
        let title = if face == Some(Face::Stop) {
            "Stop the machine?"
        } else {
            "Start the machine?"
        };
        self.tick(vec![press_key(key, true, false)])?;
        self.tick(vec![])?;
        let now = self.r.ops(0).iter().filter(|o| **o == "stop").count();
        if face == Some(Face::Stop) && late {
            prop_assert!(now > sent, "a confirmed Stop not sent: {:#?}", self.log);
        } else if face == Some(Face::Stop) && !early && now > sent {
            self.pressed(face);
        }
        if early {
            prop_assert!(
                self.r.sent.len() == n && self.r.h.drew(title),
                "a key {up:.2} s into {title:?} answered it (still asking: {}, sent {:?}): {:#?}",
                self.r.h.drew(title),
                &self.r.sent[n..],
                self.log
            );
        }
        let end = self.r.h.time + secs;
        while self.r.h.time < end {
            self.tick(vec![press_key(key, true, true)])?;
        }
        self.tick(vec![press_key(key, false, false)])?;
        self.tick(vec![])
    }

    fn act(&mut self, step: Do) -> Result<(), TestCaseError> {
        self.log.push(format!("{:.2} {step:?}", self.r.h.time));
        match step {
            Do::Click(always) => self.hold(always, 0.0, 0.0)?,
            Do::Double(always) => {
                self.hold(always, 0.0, 0.0)?;
                self.hold(always, 0.0, 0.0)?;
            }
            Do::Hold(always, secs, slip) => self.hold(always, secs, slip)?,
            Do::Space => self.key(egui::Key::Space, 0.0)?,
            Do::HoldSpace(secs) => self.key(egui::Key::Space, secs)?,
            Do::Enter => self.key(egui::Key::Enter, 0.0)?,
            Do::Esc => {
                self.tick(vec![press_key(egui::Key::Escape, true, false)])?;
                self.tick(vec![press_key(egui::Key::Escape, false, false)])?;
            }
            Do::Anyway => {
                if let Some(rect) = self.r.h.app.chrome.rect(ASK_ANYWAY) {
                    let at = rect.center();
                    self.tick(vec![Event::PointerMoved(at)])?;
                    self.pressed(Some(Face::Run));
                    self.tick(vec![button(at, true)])?;
                    self.tick(vec![button(at, false)])?;
                }
            }
            Do::Wait(secs) => self.go(secs)?,
            Do::Fate(f) => self.r.fate = f,
            Do::Loop(held) => self.r.loop_held = held,
            Do::Set(runs) => {
                let st = if runs { State::Running } else { State::Stopped };
                self.r.set("main", st);
            }
            Do::Dark(on) => self.r.dark = on,
            Do::Silent(on) => self.r.silent = on,
            Do::Drop => {
                self.r.sk.values_open = false;
                let now = self.r.h.time;
                self.r.h.bv().state.apply(Msg::Failed(Stream::Values), now);
            }
            Do::Keep(on) => self.r.keep_answers = on,
            Do::Give(k) => {
                if !self.r.ready.is_empty() {
                    let k = k % self.r.ready.len();
                    self.r.give(k);
                }
            }
            Do::Show(monitor) => {
                if monitor {
                    self.r.h.app.open_monitor();
                } else {
                    self.r.h.app.screen = crate::app::Screen::Editor;
                }
            }
            Do::Project(other) => {
                let name = if other { "other" } else { "first_time" };
                self.r.h.bv().projects.open_project(name);
            }
        }
        self.tick(vec![])
    }
}

/// Presses, keys, replies late, lost, failed and out of order, reads,
/// reconnects, screens and projects, in any order. Every Stop press has
/// left before it is let go. Every Run has a press of its own, on what
/// said Run, as P3 has it. The page says stopped only when it was told.
#[test]
fn whatever_happens_stop_is_sent_run_is_pressed_and_stopped_is_told() {
    let mut runner = TestRunner::new_with_rng(
        PropConfig {
            cases: 64,
            max_shrink_iters: 200,
            // A failure is reported, shrunk or not, within two minutes.
            max_shrink_time: 120_000,
            failure_persistence: None,
            ..PropConfig::default()
        },
        TestRng::deterministic_rng(RngAlgorithm::ChaCha),
    );
    let runs = std::cell::Cell::new(0usize);
    let stops = std::cell::Cell::new(0usize);
    let cases = (any::<bool>(), prop::collection::vec(step_of(), 5..45));
    let ran = runner.run(&cases, |(running, steps)| {
        let state = if running { State::Running } else { State::Stopped };
        let mut m = Model {
            r: Rig::new(state),
            stop: None,
            run: 0,
            seen: 0,
            notice: String::new(),
            log: Vec::new(),
            asked: None,
        };
        m.notice = m.r.notice();
        for s in steps {
            m.act(s)?;
        }
        runs.set(runs.get() + m.r.ops(0).iter().filter(|o| **o == "run").count());
        stops.set(stops.get() + m.r.ops(0).iter().filter(|o| **o == "stop").count());
        Ok(())
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
    // It must have had both to say anything.
    assert!(runs.get() >= 5, "only {} Runs", runs.get());
    assert!(stops.get() >= 100, "only {} Stops", stops.get());
}

// ---- round 2 (review of d874442d, 2026-11-30): V1 to V7 ----

/// The line a program gone from the list keeps (V3, the brief's words).
const GONE_PUMP: &str = "pump is no longer on the list. its stop was not confirmed: look at the machine.";
/// The button on that line, and only on it.
const CHECKED_PUMP: &str = "stop alarm checked pump";

/// The alarm is up and says, in red, what an alarm must, and nothing that
/// claims a stop; its words. Nothing else on the page is looked at (the
/// simulation's own program has a state of its own).
#[track_caller]
fn alarm_up(h: &Harness, case: &str) -> String {
    assert!(
        h.app.chrome.rect(ALARM).is_some(),
        "{case}: no {ALARM}; on screen {:?}",
        texts_in(h, Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0)))
    );
    let a = alarm_words(h);
    for want in ["not confirmed", "machine's own stop"] {
        assert!(a.contains(want), "{case}: {want:?} in {a:?}");
    }
    assert!(!claims_stopped(&a) && !a.contains("safe"), "{case}: {a:?}");
    assert!(alarm_is_red(h), "{case}: the alarm is not red");
    a
}

/// Whether `word` is in `text` as a whole word.
fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|w| w == word)
}

/// The hit ids of the alarm's "Checked at the machine" buttons.
fn checked_buttons(h: &Harness) -> Vec<String> {
    h.app
        .chrome
        .hits
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| k.starts_with("stop alarm checked"))
        .collect()
}

/// The texts drawn inside the `sign in` control, plain.
fn sign_in_words(h: &Harness) -> String {
    let r = h.rect("sign in");
    plain(&texts_in(h, r).join(" "))
}

/// The box goes away for good: its stream fails, is retried and fails,
/// until it is unreachable (as `ui_tests` has it).
fn lose_the_box(h: &mut Harness) {
    let t = h.time;
    let b = h.bv();
    b.state.apply(Msg::Failed(Stream::Values), t);
    b.state.apply(Msg::Failed(Stream::Values), t);
    for k in 1..3 {
        b.state.apply(Msg::Failed(Stream::Values), t + f64::from(k));
    }
    h.wait(0.3);
}

/// Presses `route` to the simulation, through View when it is View's
/// item. False when the page does not offer it here.
fn simulate_by(h: &mut Harness, route: &str) -> bool {
    if route == "view sim" {
        h.press("bar view");
        h.frame(vec![]);
    }
    if h.app.chrome.rect(route).is_none() {
        return false;
    }
    h.press(route);
    h.wait(0.5);
    assert_eq!(h.app.source, crate::app::Source::Sim, "{route}: the simulation");
    true
}

/// V1. A Stop on a Skipper got no answer and the Skipper is lost. The
/// person picks the simulation (the toolbar, the lost-Skipper window, or
/// View): the alarm stays on both screens, and says which machine it is
/// about.
#[test]
fn the_alarm_stays_on_the_simulation_and_names_the_skipper() {
    for monitor in [false, true] {
        let mut taken = Vec::new();
        for route in ["simulate", "popup simulate", "view sim"] {
            let case = format!("{}: {route}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.silent = true;
            r.fate = Fate::Unanswered;
            r.click(STOP);
            r.dark = true;
            r.sk.values_open = false;
            lose_the_box(&mut r.h);
            r.until("the Skipper is lost", 30.0, |r| {
                r.has("simulate") || r.has("popup simulate")
            });
            r.go(CONFIRM_S);
            r.alarmed(&format!("{case}: setup"));
            if !simulate_by(&mut r.h, route) {
                continue;
            }
            taken.push(route);
            for (k, when) in ["at once", "the other screen", "8 s on"].into_iter().enumerate() {
                match k {
                    1 => r.show(!monitor),
                    2 => r.go(8.0),
                    _ => r.go(0.3),
                }
                let case = format!("{case}, simulating, {when}");
                let a = alarm_up(&r.h, &case);
                assert!(has_word(&a, "main"), "{case}: names the program: {a:?}");
                assert!(has_word(&a, "skipper"), "{case}: names the Skipper: {a:?}");
                assert!(!a.contains("the box"), "{case}: {a:?}");
            }
            assert_eq!(r.ops(0), ["stop"], "{case}: the simulation sends nothing");
        }
        assert!(
            taken.contains(&"popup simulate"),
            "{}: setup: the lost-Skipper window offers the simulation ({taken:?})",
            place(monitor)
        );
    }
}

/// V1 on a box page: the same, with the box named.
#[test]
fn the_alarm_stays_on_the_simulation_and_names_the_box() {
    let b = Bench::new();
    let jar = Jar::default();
    for on_monitor in [false, true] {
        let mut taken = Vec::new();
        for route in ["simulate", "popup simulate", "view sim"] {
            let case = format!("box, {}: {route}", place(on_monitor));
            let mut h = box_page(&b, &jar, on_monitor);
            h.press("run");
            let pressed = h.time;
            assert_eq!(posts(&h.sent()), ["/api/modules/conveyor/stop"], "{case}");
            // No reply, ever.
            while h.app.chrome.rect(ALARM).is_none() {
                assert!(h.time - pressed <= CONFIRM_S + 0.5, "{case}: setup: no {ALARM}");
                h.frame(vec![]);
            }
            lose_the_box(&mut h);
            if !simulate_by(&mut h, route) {
                continue;
            }
            taken.push(route);
            for (k, when) in ["at once", "the other screen", "8 s on"].into_iter().enumerate() {
                match k {
                    1 if on_monitor => {
                        h.app.screen = crate::app::Screen::Editor;
                        h.wait(0.4);
                    }
                    1 => {
                        h.app.open_monitor();
                        h.wait(0.4);
                    }
                    2 => h.wait(8.0),
                    _ => h.wait(0.3),
                }
                let case = format!("{case}, simulating, {when}");
                let a = alarm_up(&h, &case);
                assert!(has_word(&a, "conveyor"), "{case}: names the program: {a:?}");
                assert!(has_word(&a, "box"), "{case}: names the box: {a:?}");
            }
        }
        assert!(
            taken.contains(&"popup simulate"),
            "box, {}: setup: the lost-box window offers the simulation ({taken:?})",
            place(on_monitor)
        );
    }
    assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
}

/// V2. Old news confirms nothing. Someone at the machine stopped it while
/// a first Stop failed, and the page's read of that is slow. The machine
/// is started again, Stop is pressed and fails, and the slow read arrives
/// saying stopped: it was sent before this Stop, so this Stop is still not
/// confirmed. A read sent after this Stop's reply that says stopped does
/// confirm it, and after that a read saying running alarms nobody.
#[test]
fn a_read_sent_before_a_failed_stop_never_confirms_it() {
    for monitor in [false, true] {
        for (name, fate) in [
            ("503", says(503, NOT_TAKEN)),
            ("no reply", says(0, JS_ERROR)),
            ("no answer", Fate::Unanswered),
        ] {
            let case = format!("{}: {name}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.silent = true;
            r.hold_reads = true;
            r.fate = says(503, NOT_TAKEN);
            r.click(STOP);
            r.until("setup: a read of the state", CONFIRM_S + 0.5, |r| {
                !r.reads.is_empty()
            });
            // This Stop, which fails as well.
            r.fate = fate.clone();
            let n = r.sent.len();
            r.click(STOP);
            assert_eq!(r.ops(n), ["stop"], "{case}");
            let replied = r.sent[n].at;
            r.go(CONFIRM_S + 0.5);
            // Every read sent before that Stop arrives now, saying stopped.
            while let Some(k) = r.reads.iter().position(|(at, _)| *at < replied) {
                r.read_back(k, State::Stopped);
                r.tick(vec![]);
            }
            r.go(1.0);
            let a = r.alarmed(&format!(
                "{case}: a read sent before this Stop arrives after it saying stopped"
            ));
            assert!(has_word(&a, "main"), "{case}: {a:?}");
            if fate == Fate::Unanswered {
                continue;
            }
            // A read sent after this Stop's reply, saying stopped, confirms it.
            r.set("main", State::Stopped);
            assert!(
                r.reads.iter().any(|(at, _)| *at > replied),
                "{case}: the page read nothing after the Stop failed"
            );
            while let Some(k) = r.reads.iter().position(|(at, _)| *at > replied) {
                r.read_back(k, State::Stopped);
            }
            r.until("a read sent after the reply confirms it", 1.0, |r| {
                r.alarm().is_none()
            });
            // Then someone runs it: news, no alarm.
            r.hold_reads = false;
            r.silent = false;
            r.set("main", State::Running);
            let end = r.h.time + 5.0;
            while r.h.time < end {
                r.tick(vec![]);
                assert_eq!(r.alarm(), None, "{case}: a run after a confirmed Stop");
            }
            assert_eq!(r.ops(0), ["stop", "stop"], "{case}: nothing sent by itself");
        }
    }
}

/// V2, the stream: a frame the Skipper built while the machine was
/// stopped, delivered after this Stop failed, cannot be tied to after the
/// Stop: it confirms nothing.
#[test]
fn a_stream_frame_from_before_a_failed_stop_never_confirms_it() {
    for monitor in [false, true] {
        for (name, fate) in [("503", says(503, NOT_TAKEN)), ("no reply", says(0, JS_ERROR))] {
            let case = format!("{}: {name}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.silent = true;
            r.hold_reads = true;
            // Stopped at the machine: a frame that says so is slow to come.
            r.set("main", State::Stopped);
            let old = r.sk.values();
            // Started again.
            r.set("main", State::Running);
            r.fate = fate;
            r.click(STOP);
            r.go(0.3);
            let (ctx, now) = (r.h.ctx.clone(), r.h.time);
            let frame = Msg::Event(Stream::Values, "values".into(), old);
            r.h.bv().step_all(&ctx, vec![frame], Vec::new(), now);
            r.go(1.0);
            let a = r.alarmed(&format!("{case}: an old frame saying stopped"));
            assert!(has_word(&a, "main"), "{case}: {a:?}");
            assert_eq!(r.ops(0), ["stop"], "{case}");
        }
    }
}

/// V3. Pump's Stop is not confirmed (and fan's, the second time), and a
/// deploy takes pump off the Skipper. Pump holds Run no longer: Run comes
/// back for what is there. Pump's line stays, in the brief's words, with
/// the one button that puts it away; no other line has one.
#[test]
fn a_program_gone_from_the_list_holds_no_run_and_only_its_line_can_be_put_away() {
    for monitor in [false, true] {
        for fan_too in [false, true] {
            let case = format!("{}: fan not confirmed too {fan_too}", place(monitor));
            let mut r = Rig::with(
                State::Running,
                &[("pump", State::Running), ("fan", State::Running)],
            )
            .on(monitor);
            r.fates.insert("pump".into(), says(503, NOT_TAKEN));
            if fan_too {
                r.fates.insert("fan".into(), says(503, NOT_TAKEN));
            }
            r.click(STOP);
            r.go(0.5);
            let first = alarm_up(&r.h, &case);
            assert!(has_word(&first, "pump"), "{case}: {first:?}");
            assert_eq!(
                checked_buttons(&r.h),
                Vec::<String>::new(),
                "{case}: no line can be put away while its program is listed"
            );
            // A deploy takes pump off the Skipper.
            r.sk.extra.retain(|m| m.name != "pump");
            r.until("pump's line says it is gone", 5.0, |r| {
                r.alarm().is_some_and(|a| a.contains(GONE_PUMP))
            });
            if !fan_too {
                r.until("Run is back for main and fan", QUIET_S + 3.0, |r| {
                    shows(&r.h) == Some(Face::Run)
                });
                let n = r.sent.len();
                r.click("run");
                r.go(1.0);
                let runs: BTreeSet<(&str, &str)> = r.sent[n..]
                    .iter()
                    .map(|s| (s.module.as_str(), s.op.as_str()))
                    .collect();
                assert_eq!(
                    (r.sent.len() - n, runs),
                    (2, BTreeSet::from([("fan", "run"), ("main", "run")])),
                    "{case}: one Run each for what is there"
                );
            }
            r.go(8.0);
            let n = r.notice();
            assert!(
                !(has_word(&n, "pump") && claims_stopped(&n)),
                "{case}: the notice {n:?}"
            );
            let a = alarm_up(&r.h, &format!("{case}: 8 s on"));
            assert!(a.contains(GONE_PUMP), "{case}: {a:?}");
            assert_eq!(has_word(&a, "fan"), fan_too, "{case}: {a:?}");
            assert_eq!(
                checked_buttons(&r.h),
                [CHECKED_PUMP],
                "{case}: one button, on pump's line"
            );
            let label = alarm_texts(&r.h)
                .iter()
                .filter(|(t, _)| plain(t).contains("checked at the machine"))
                .count();
            assert_eq!(label, 1, "{case}: \"Checked at the machine\" once: {a:?}");
            assert!(
                r.rect(ALARM).expand(2.0).contains_rect(r.rect(CHECKED_PUMP)),
                "{case}: the button is in the alarm"
            );
            let n = r.sent.len();
            r.click(CHECKED_PUMP);
            r.go(0.5);
            assert_eq!(r.ops(n), [""; 0], "{case}: the button sends nothing");
            if fan_too {
                let a = alarm_up(&r.h, &format!("{case}: pump put away"));
                assert!(has_word(&a, "fan") && !has_word(&a, "pump"), "{case}: {a:?}");
                assert_eq!(checked_buttons(&r.h), Vec::<String>::new(), "{case}");
            } else {
                assert_eq!(r.alarm(), None, "{case}: its only line was put away");
            }
            assert!(
                first.contains("run stays off"),
                "{case}: the alarm while pump was listed does not say Run stays off: {first:?}"
            );
        }
    }
}

/// Presses `restart` if the page offers it; what it sent.
fn restart_posts(h: &mut Harness) -> Vec<String> {
    if h.app.chrome.rect("restart").is_some() {
        h.press("restart");
    }
    posts(&h.sent()).into_iter().map(String::from).collect()
}

/// A frame, and nothing the page queued for the box is a Restart (a held
/// press is dropped, not sent later).
#[track_caller]
fn no_restart_queued(h: &mut Harness, case: &str) {
    h.frame(vec![]);
    let queued = posts(&h.bv().psent).join(" ");
    assert!(
        !queued.contains("/restart"),
        "{case}: a Restart went out by itself: {queued}"
    );
}

/// V4. Restart is held like Run: none within two seconds of a Stop press,
/// none while that Stop is not confirmed; one after.
#[test]
fn restart_is_held_like_run_after_a_stop_on_a_box() {
    let restart = ["/api/modules/conveyor/restart".to_string()];
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        let pressed = h.time;
        h.press("run");
        let reqs = h.sent();
        assert_eq!(posts(&reqs), ["/api/modules/conveyor/stop"], "{case}");
        for q in reqs {
            let a = b.send(&jar, &q);
            h.bv().projects.answer(q.call, &a);
        }
        while h.time - pressed < QUIET_S - 0.3 {
            let at = h.time - pressed;
            assert_eq!(
                restart_posts(&mut h),
                Vec::<String>::new(),
                "{case}: Restart {at:.2} s after a Stop press"
            );
            h.wait(0.3);
        }
        while h.time - pressed < QUIET_S + 0.3 {
            no_restart_queued(&mut h, &case);
            monitor_pump(&b, &jar, &mut h);
        }
        assert_eq!(restart_posts(&mut h), restart, "{case}: once the Stop settled");

        // A Stop with no reply: Restart stays held until a read shows stopped.
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        h.press("run");
        let pressed = h.time;
        let stops: Vec<PReq> = h.sent().into_iter().filter(|q| q.method == "POST").collect();
        while h.app.chrome.rect(ALARM).is_none() {
            assert!(h.time - pressed <= CONFIRM_S + 0.5, "{case}: setup: no {ALARM}");
            h.frame(vec![]);
        }
        for k in 0..3 {
            h.wait(1.0);
            assert_eq!(
                restart_posts(&mut h),
                Vec::<String>::new(),
                "{case}: Restart {k} while the Stop is not confirmed"
            );
        }
        // Another client's Stop; its reply is not the page's.
        let _ = b.send(&jar, &stops[0]);
        let until = h.time + 1.0;
        while h.app.chrome.rect(ALARM).is_some() {
            assert!(
                h.time < until,
                "{case}: setup: the alarm stays after a read shows stopped"
            );
            no_restart_queued(&mut h, &case);
            monitor_pump(&b, &jar, &mut h);
        }
        h.wait(0.2);
        assert_eq!(
            restart_posts(&mut h),
            restart,
            "{case}: once a read showed it stopped"
        );
    }
}

/// V5. The box ended the session (signed out elsewhere) and a Stop is
/// answered 401: the header signs out and offers Sign in, the alarm says
/// the session ended and how to sign in, and still that Stop is not
/// confirmed. Sign in stays reachable, uncovered.
#[test]
fn a_401_on_a_box_page_signs_the_header_out_and_says_how_to_sign_in() {
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        assert!(h.app.session().is_some(), "{case}: setup: signed in");
        let head =
            "POST /api/logout HTTP/1.1\r\nHost: box\r\nX-Helmsman-Request: 1\r\nOrigin: http://box\r\n";
        let c = jar.get().unwrap();
        let _ = b.raw(&format!("{head}Cookie: helmsman_session={c}\r\n\r\n"), b"");
        h.press("run");
        let reqs: Vec<PReq> = h.sent().into_iter().filter(|q| q.method == "POST").collect();
        assert_eq!(posts(&reqs), ["/api/modules/conveyor/stop"], "{case}");
        for q in reqs {
            let a = b.send(&jar, &q);
            assert_eq!(a.status, 401, "{case}: setup: {a:?}");
            h.bv().projects.answer(q.call, &a);
        }
        for secs in [0.5, 8.0] {
            h.wait(secs);
            let case = format!("{case}, {secs} s after the 401");
            let a = alarm_up(&h, &case);
            let missing: Vec<&str> = ["conveyor", "session", "sign in", "top right"]
                .into_iter()
                .filter(|w| !a.contains(w))
                .collect();
            let header = sign_in_words(&h);
            assert!(
                missing.is_empty() && h.app.session().is_none() && header.contains("sign in"),
                "{case}: the alarm lacks {missing:?}: {a:?}; signed in {:?}; the header's Sign in says {header:?}",
                h.app.session().map(|s| s.user)
            );
            let s = h.rect("sign in");
            let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0));
            assert!(window.contains_rect(s), "{case}: Sign in {s:?}");
            assert!(
                !s.shrink(0.5).intersects(h.rect(ALARM)),
                "{case}: the alarm covers Sign in"
            );
        }
        assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
    }
}

/// V5 on a Skipper page: a 401 means its token; the alarm says to enter it
/// under Sign in (top right), as the deploy message does, and nothing says
/// "the box".
#[test]
fn a_401_on_a_skipper_page_says_to_enter_its_token_and_never_the_box() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.fate = says(401, r#"{"error":"a session is needed"}"#);
        r.click(STOP);
        r.go(0.3);
        let a = r.alarmed(case);
        for want in ["token", "sign in (top right)"] {
            assert!(a.contains(want), "{case}: {want:?} in {a:?}");
        }
        for t in r.texts().iter().map(|t| plain(t)).chain([r.notice()]) {
            assert!(!t.contains("the box"), "{case}: {t:?}");
        }
    }
}

/// V6. A 200 whose state is not stopped: the alarm says the reply did not
/// say stopped, not that it did not confirm it.
#[test]
fn a_reply_that_does_not_say_stopped_is_said_in_those_words() {
    let circular = "did not confirm it";
    let plainly = "its reply did not say stopped";
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.fate = says(
            200,
            r#"{"module":"main","action":"stop","status":{"state":"running"}}"#,
        );
        r.click(STOP);
        r.go(0.3);
        let a = r.alarmed(case);
        assert!(a.contains(plainly) && !a.contains(circular), "{case}: {a:?}");
    }
    let b = Bench::new();
    let jar = Jar::default();
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let mut h = box_page(&b, &jar, on_monitor);
        h.press("run");
        let stops: Vec<PReq> = h.sent().into_iter().filter(|q| q.method == "POST").collect();
        assert_eq!(posts(&stops), ["/api/modules/conveyor/stop"], "{case}");
        let body = r#"{"module":"conveyor","action":"stop","status":{"state":"running"}}"#;
        answer_all(&mut h, stops, 200, body);
        h.wait(0.3);
        let a = alarm_up(&h, &case);
        assert!(a.contains(plainly) && !a.contains(circular), "{case}: {a:?}");
    }
}

/// V6. A box's Run answered 200 with the module held: the page says held,
/// not that it may still happen.
#[test]
fn a_box_run_that_ends_held_says_held() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar, true);
    h.press("run");
    for q in h.sent() {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    wait("setup: the box reports it stopped", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "stopped"
    });
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let mut h = box_page(&b, &jar, on_monitor);
        h.press("run");
        let runs: Vec<PReq> = h.sent().into_iter().filter(|q| q.method == "POST").collect();
        assert_eq!(posts(&runs), ["/api/modules/conveyor/run"], "{case}: setup");
        let body = r#"{"module":"conveyor","action":"run","status":{"state":"held"}}"#;
        answer_all(&mut h, runs, 200, body);
        h.wait(0.5);
        let n = h
            .bv()
            .projects
            .notice
            .clone()
            .map(|n| plain(&n.0))
            .unwrap_or_default();
        assert!(has_word(&n, "held"), "{case}: the notice {n:?}");
        for t in page_texts(&h) {
            for never in ["may still happen", "running again", "not changed"] {
                assert!(!t.contains(never), "{case}: {never:?} in {t:?}");
            }
        }
    }
}

/// V7. Something lies over the control that is always Stop: the open
/// menu's View item on the Monitor, the Skipper's token window on the
/// Editor. A press there is that thing's, and sends no Stop. Closed, a
/// press on the control itself sends Stop as it goes down.
#[test]
fn a_press_on_something_lying_over_the_stop_control_sends_no_stop() {
    for (monitor, opener) in [(true, "bar menu"), (false, "sign in")] {
        let case = format!("{}, {opener} open", place(monitor));
        let mut r = Rig::new(State::Running).on(monitor);
        let at = r.rect(STOP).center();
        let bare = r.h.ctx.layer_id_at(at);
        let o = r.rect(opener).center();
        r.tick(vec![Event::PointerMoved(o)]);
        r.tick(vec![button(o, true)]);
        r.tick(vec![button(o, false)]);
        r.go(0.3);
        // The menu's items are 22 pt rows 8 pt apart, so Stop's centre can
        // fall in the gap between two of them (the popup's own background
        // still lies over it): press where View itself covers Stop.
        let at = if monitor && r.has("bar view") {
            r.rect("bar view").intersect(r.rect(STOP)).center()
        } else {
            at
        };
        assert_ne!(
            r.h.ctx.layer_id_at(at),
            bare,
            "{case}: setup: nothing lies over Stop"
        );
        if monitor {
            assert!(
                r.has("bar view") && r.rect("bar view").contains(at),
                "{case}: setup: View lies over Stop"
            );
        }
        r.tick(vec![Event::PointerMoved(at)]);
        r.tick(vec![button(at, true)]);
        r.tick(vec![]);
        assert_eq!(
            r.ops(0),
            [""; 0],
            "{case}: a press on what lies over Stop, going down"
        );
        r.tick(vec![button(at, false)]);
        r.go(0.5);
        assert_eq!(r.ops(0), [""; 0], "{case}: and let go");
        // Closed: the control itself.
        r.key(egui::Key::Escape);
        if r.h.ctx.layer_id_at(at) != bare {
            r.tick(vec![Event::PointerMoved(o)]);
            r.tick(vec![button(o, true)]);
            r.tick(vec![button(o, false)]);
        }
        r.go(0.5);
        assert_eq!(r.h.ctx.layer_id_at(at), bare, "{case}: setup: closed");
        r.down(STOP);
        r.tick(vec![]);
        assert_eq!(r.ops(0), ["stop"], "{case}: a press on Stop itself");
        r.tick(vec![button(at, false)]);
    }
    // A box page's Monitor: the same menu.
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_page(&b, &jar, true);
    let o = h.rect("bar menu").center();
    let stop = h.rect(STOP);
    h.click(o);
    h.wait(0.3);
    // Where View itself covers Stop (not the gap between two items).
    let at = h
        .app
        .chrome
        .rect("bar view")
        .map_or(stop.center(), |v| v.intersect(stop).center());
    assert!(
        h.app.chrome.rect("bar view").is_some_and(|v| v.contains(at)),
        "box: setup"
    );
    h.frame(vec![Event::PointerMoved(at)]);
    h.frame(vec![button(at, true)]);
    h.frame(vec![]);
    h.frame(vec![button(at, false)]);
    assert_eq!(
        posts(&h.sent()),
        [""; 0],
        "box, Monitor: a press on View over Stop"
    );
    assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
}

// ---- round 3 (second review, of fd52ed99): X1 to X5 ----

/// X1. A values frame after the list answer, in the same message batch,
/// must not decide what the list answer says. The list says running (the
/// machine runs; the Stop was lost) and the frame says stopped: the Stop is
/// not confirmed, whatever the frame's rows were.
#[test]
fn a_frame_after_a_list_that_says_running_in_one_batch_confirms_nothing() {
    for monitor in [false, true] {
        let case = format!("{}: list running, frame stopped", place(monitor));
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.hold_reads = true;
        r.fate = says(503, NOT_TAKEN);
        r.click(STOP);
        let t0 = r.h.time;
        while r.h.time < t0 + CONFIRM_S + 4.0 {
            r.tick(vec![]);
            while let Some(&k) = r.held_lists().first() {
                r.list_and_frame(k, State::Running, State::Stopped);
            }
            r.tick(vec![]);
            if r.h.time > t0 + CONFIRM_S + 0.5 {
                r.alarmed(&format!("{case}: at {:.1} s", r.h.time - t0));
            }
        }
        assert_eq!(r.ops(0), ["stop"], "{case}: nothing is sent again");
    }
}

/// X1, the other way round, pinned as: the list answer's own rows decide.
/// The list says stopped (read after the Stop failed) and a frame later in
/// the same batch says running: the Stop is confirmed, and the frame after
/// it raises nothing. (A frame never confirms; it does not take a
/// confirmation away either.)
#[test]
fn a_list_that_says_stopped_confirms_though_a_frame_in_one_batch_says_running() {
    for monitor in [false, true] {
        let case = format!("{}: list stopped, frame running", place(monitor));
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.hold_reads = true;
        r.fate = says(503, NOT_TAKEN);
        r.click(STOP);
        let t0 = r.h.time;
        while r.alarm().is_some() || r.h.time < t0 + CONFIRM_S + 0.5 {
            assert!(
                r.h.time < t0 + CONFIRM_S + 5.0,
                "{case}: a list that says stopped, read after the Stop failed, did not confirm it; on screen {:?}",
                r.texts()
            );
            r.tick(vec![]);
            while let Some(&k) = r.held_lists().first() {
                r.list_and_frame(k, State::Stopped, State::Running);
            }
            r.tick(vec![]);
        }
        let end = r.h.time + 3.0;
        while r.h.time < end {
            r.tick(vec![]);
            while let Some(&k) = r.held_lists().first() {
                r.list_and_frame(k, State::Stopped, State::Running);
            }
            assert_eq!(
                r.alarm(),
                None,
                "{case}: a frame after the confirmation raises nothing"
            );
        }
        assert_eq!(r.ops(0), ["stop"], "{case}");
    }
}

/// X2. Stop #1 is never answered; the alarm comes up at 3 s; Stop is
/// pressed again. Whatever Stop #2 does (its reply says stopped; or it
/// fails or is never answered, and the machine is then stopped by someone
/// else), the page reads the machine after it and the alarm goes, and Run
/// comes back, without Stop #1 ever answering.
#[test]
fn a_second_stop_ends_the_alarm_though_the_first_never_answers() {
    for monitor in [false, true] {
        for (name, second, stopped_elsewhere) in [
            ("its reply says stopped", Fate::Taken, false),
            ("503, then stopped elsewhere", says(503, NOT_TAKEN), true),
            ("no answer, then stopped elsewhere", Fate::Unanswered, true),
        ] {
            let case = format!("{}: Stop #2 {name}", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            r.silent = true;
            r.fate = Fate::Unanswered;
            r.click(STOP);
            r.until(&format!("{case}: the alarm for Stop #1"), CONFIRM_S + 0.5, |r| {
                r.alarm().is_some()
            });
            r.go(1.0);
            r.fate = second;
            let n = r.sent.len();
            r.click(STOP);
            assert_eq!(r.ops(n), ["stop"], "{case}: Stop #2 is sent");
            if stopped_elsewhere {
                r.set("main", State::Stopped);
            }
            let end = r.h.time + CONFIRM_S + 4.0;
            while r.alarm().is_some() {
                assert!(
                    r.h.time < end,
                    "{case}: the alarm is still up {} s after Stop #2, with Stop #1 never answered; notice {:?}; on screen {:?}",
                    CONFIRM_S + 4.0,
                    r.notice(),
                    r.texts()
                );
                r.tick(vec![]);
            }
            r.fate = Fate::Taken;
            r.until(&format!("{case}: Run is back"), QUIET_S + 2.0, |r| {
                shows(&r.h) == Some(Face::Run)
            });
            let n = r.sent.len();
            r.click("run");
            r.go(0.5);
            assert_eq!(r.ops(n), ["run"], "{case}: one press, one Run");
            assert_eq!(r.alarm(), None, "{case}");
        }
    }
}

/// X2. A reply to an EARLIER Stop, 200 "stopped", arrives while a later one
/// is out and unanswered. It does not confirm the later one (the machine
/// runs; reads say so), and the Log does not say stopped under the alarm;
/// and it does not stop the page from reading: when the machine is stopped
/// by someone else, the alarm goes.
#[test]
fn a_reply_to_an_earlier_stop_neither_confirms_nor_blocks() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.keep_answers = true;
        // Stop #1's answer is kept, and says stopped; the machine runs on.
        r.fate = says(
            200,
            &String::from_utf8_lossy(&router::controlled("main", router::Control::Stop, "stopped").body),
        );
        r.click(STOP);
        assert_eq!(r.ready.len(), 1, "{case}: setup: Stop #1's answer is kept");
        r.go(1.0);
        r.fate = Fate::Unanswered;
        r.click(STOP);
        r.until(&format!("{case}: the alarm"), CONFIRM_S + 0.5, |r| {
            r.alarm().is_some()
        });
        r.go(0.5);
        // The earlier reply comes now.
        r.give(0);
        let end = r.h.time + 4.0;
        while r.h.time < end {
            r.tick(vec![]);
            let a = r.alarm().unwrap_or_else(|| {
                panic!(
                    "{case}: the alarm is gone {:.1} s after an earlier Stop's reply (200 stopped) came, the machine running; on screen {:?}",
                    r.h.time - (end - 4.0),
                    r.texts()
                )
            });
            assert!(has_word(&a, "main"), "{case}: {a:?}");
            assert!(
                alarm_is_red(&r.h),
                "{case}: the alarm is not red: {a:?} at {:.2}",
                r.h.time - (end - 4.0)
            );
        }
        // Someone stops it; the page reads that.
        r.set("main", State::Stopped);
        r.until(
            &format!("{case}: the earlier reply blocks the page's reads"),
            3.0,
            |r| r.alarm().is_none(),
        );
        assert_eq!(r.ops(0), ["stop", "stop"], "{case}: nothing is sent by itself");
    }
}

/// X2. The Log (the notice) never says "stopped" for a program whose alarm
/// line is up: Stop #1 is never answered, Stop #2's reply says stopped.
#[test]
fn the_log_never_says_stopped_under_the_alarm() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.fate = Fate::Unanswered;
        r.click(STOP);
        r.until(&format!("{case}: the alarm"), CONFIRM_S + 0.5, |r| {
            r.alarm().is_some()
        });
        r.fate = Fate::Taken;
        r.click(STOP);
        let end = r.h.time + CONFIRM_S + 4.0;
        while r.h.time < end {
            r.tick(vec![]);
            if r.alarm().is_some_and(|a| has_word(&a, "main")) {
                let notice = r.notice();
                assert!(
                    !claims_stopped(&notice),
                    "{case}: the Log says stopped under the alarm: {notice:?}"
                );
            }
        }
    }
}

/// X3. Reads are not answered. At most one alarm read is out at any time
/// (a browser gives a GET up at 15 s: the test does as it does), over 20 s
/// of page time, and few are sent; a Stop pressed meanwhile is sent at
/// once and leaves connections free.
#[test]
fn at_most_one_alarm_read_is_out_while_reads_are_not_answered() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.hold_reads = true;
        r.fate = says(503, NOT_TAKEN);
        r.click(STOP);
        let t0 = r.h.time;
        let (mut most, mut pressed) = (0, false);
        while r.h.time < t0 + 20.0 {
            // The browser's own give-up, at 15 s.
            while let Some(k) = r
                .held_lists()
                .into_iter()
                .find(|k| r.h.time - r.reads[*k].0 >= 15.0)
            {
                let (_, read) = r.reads.remove(k);
                let (ctx, now) = (r.h.ctx.clone(), r.h.time);
                let (msgs, answers) = match read {
                    HeldRead::Live(what) => (vec![Msg::Got(what, Err("no answer".into()))], Vec::new()),
                    HeldRead::Call(q) => (
                        Vec::new(),
                        vec![(
                            q.call,
                            Answer {
                                status: 0,
                                retry_after: None,
                                body: "no answer".into(),
                            },
                        )],
                    ),
                };
                r.h.bv().step_all(&ctx, msgs, answers, now);
            }
            r.tick(vec![]);
            let out = r.held_lists().len();
            most = most.max(out);
            assert!(
                out <= 1,
                "{case}: {out} list reads are out at {:.1} s: {:?}",
                r.h.time - t0,
                r.reads
                    .iter()
                    .map(|(t, h)| (
                        *t,
                        match h {
                            HeldRead::Live(f) => format!("{f:?}"),
                            HeldRead::Call(q) => q.url.clone(),
                        }
                    ))
                    .collect::<Vec<_>>()
            );
            if !pressed && r.h.time > t0 + 8.0 {
                pressed = true;
                let (n, at) = (r.sent.len(), r.h.time);
                r.click(STOP);
                assert_eq!(r.ops(n), ["stop"], "{case}: a Stop pressed with reads unanswered");
                assert!(
                    r.sent[n].at - at < 0.2,
                    "{case}: the Stop went {:.2} s after the press",
                    r.sent[n].at - at
                );
            }
        }
        let asked = r.lists_asked(t0);
        assert!(
            (1..=3).contains(&asked),
            "{case}: {asked} reads in 20 s ({most} out at most), unanswered"
        );
    }
}

/// X3. Reads are answered (and say running): the next goes about a second
/// after the last was answered.
#[test]
fn answered_alarm_reads_go_about_a_second_apart() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.fate = says(503, NOT_TAKEN);
        r.click(STOP);
        r.until(&format!("{case}: the alarm"), CONFIRM_S + 0.5, |r| {
            r.alarm().is_some()
        });
        let from = r.h.time;
        r.go(10.0);
        let times: Vec<f64> = r.list_times.iter().copied().filter(|t| *t >= from).collect();
        assert!(times.len() >= 5, "{case}: {times:?}");
        for w in times.windows(2) {
            assert!(
                (0.8..=1.6).contains(&(w[1] - w[0])),
                "{case}: reads {:.2} s apart: {times:?}",
                w[1] - w[0]
            );
        }
    }
}

/// X3. Only "no longer on the list" lines are left: nothing to confirm, no
/// reads.
#[test]
fn only_gone_lines_left_make_no_reads() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::with(
            State::Running,
            &[("pump", State::Running), ("fan", State::Running)],
        )
        .on(monitor);
        r.fates.insert("pump".into(), says(503, NOT_TAKEN));
        r.click(STOP);
        r.go(0.5);
        r.sk.extra.retain(|m| m.name != "pump");
        r.until(&format!("{case}: pump's line says it is gone"), 6.0, |r| {
            r.alarm().is_some_and(|a| a.contains(GONE_PUMP))
        });
        r.go(2.0);
        let from = r.h.time;
        r.go(10.0);
        assert_eq!(
            r.lists_asked(from),
            0,
            "{case}: reads while only a gone line is up; {:?}",
            r.alarm()
        );
        assert!(r.alarm().is_some_and(|a| a.contains(GONE_PUMP)), "{case}");
    }
}

/// X4. Run is held for every program while any Stop is unconfirmed, and the
/// alarm says so in those words, not "for a program".
#[test]
fn run_is_held_for_every_program_while_any_stop_is_unconfirmed_and_it_says_so() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::with(
            State::Running,
            &[("pump", State::Running), ("fan", State::Running)],
        )
        .on(monitor);
        r.fates.insert("pump".into(), says(503, NOT_TAKEN));
        r.click(STOP);
        let end = r.h.time + 8.0;
        while r.h.time < end {
            r.tick(vec![]);
            assert_ne!(
                shows(&r.h),
                Some(Face::Run),
                "{case}: Run is offered at {:.1} s with pump's Stop not confirmed",
                r.h.time
            );
        }
        let a = alarm_up(&r.h, case);
        assert!(has_word(&a, "pump"), "{case}: {a:?}");
        assert!(a.contains("run stays off"), "{case}: {a:?}");
        assert!(
            a.contains("every program") || a.contains("all programs"),
            "{case}: the alarm does not say Run is off for every program: {a:?}"
        );
        assert!(!a.contains("for a program"), "{case}: {a:?}");
        assert!(r.sent.iter().all(|s| s.op == "stop"), "{case}: {:?}", r.sent);
    }
}

/// X4. The box's 401 line is a sentence, not a chain of colons: after the
/// program's name and its colon, no other. It still says what it said.
#[test]
fn the_401_line_on_a_box_is_not_a_chain_of_colons() {
    for on_monitor in [false, true] {
        let case = format!("box, {}", place(on_monitor));
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_page(&b, &jar, on_monitor);
        let head =
            "POST /api/logout HTTP/1.1\r\nHost: box\r\nX-Helmsman-Request: 1\r\nOrigin: http://box\r\n";
        let c = jar.get().unwrap();
        let _ = b.raw(&format!("{head}Cookie: helmsman_session={c}\r\n\r\n"), b"");
        h.press("run");
        let reqs: Vec<PReq> = h.sent().into_iter().filter(|q| q.method == "POST").collect();
        assert_eq!(posts(&reqs), ["/api/modules/conveyor/stop"], "{case}");
        for q in reqs {
            let a = b.send(&jar, &q);
            assert_eq!(a.status, 401, "{case}: setup: {a:?}");
            h.bv().projects.answer(q.call, &a);
        }
        h.wait(0.5);
        let a = alarm_up(&h, &case);
        for want in ["conveyor", "session", "sign in", "top right"] {
            assert!(a.contains(want), "{case}: {want:?} in {a:?}");
        }
        assert!(
            a.matches(':').count() <= 1,
            "{case}: {} colons in {a:?}",
            a.matches(':').count()
        );
    }
}

/// X5. On a Skipper page the Stop tooltips name the Skipper, never "the
/// box", and claim no audit (a Skipper keeps none).
#[test]
fn the_stop_tooltips_on_a_skipper_page_say_the_skipper_and_claim_no_audit() {
    for monitor in [false, true] {
        let mut r = Rig::new(State::Running).on(monitor);
        for key in ["run", STOP] {
            let case = format!("{}: {key} (the Stop face)", place(monitor));
            let at = r.rect(key).center();
            r.tick(vec![Event::PointerMoved(Pos2::new(700.0, 900.0))]);
            r.go(0.5);
            let before = r.texts();
            r.tick(vec![Event::PointerMoved(at)]);
            r.go(1.5);
            let tip = plain(
                &r.texts()
                    .into_iter()
                    .filter(|t| !before.contains(t))
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            assert!(tip.contains("stop"), "{case}: no tooltip reached: {tip:?}");
            assert!(has_word(&tip, "skipper"), "{case}: {tip:?}");
            assert!(!tip.contains("the box"), "{case}: {tip:?}");
            assert!(!tip.contains("audit"), "{case}: {tip:?}");
        }
    }
}

// ---- round 4 (third review, of 77e9fb6f / d4986afb): Y1, Y2, Y4, Y5 ----

/// The Skipper's own reply to a Stop of `module` that says stopped.
fn stopped_reply(module: &str) -> String {
    String::from_utf8_lossy(&router::controlled(module, router::Control::Stop, "stopped").body).into_owned()
}

/// The kept answer to the `op` sent to `module`, by index.
fn kept(r: &Rig, module: &str, op: &str) -> Option<usize> {
    r.ready
        .iter()
        .position(|(q, _)| q.url.ends_with(&format!("/{module}/{op}")))
}

/// The late replies Stop #1 may meet: what it says, and the page's own
/// give-up (no answer at all, status 0).
fn late_replies(module: &str) -> Vec<(&'static str, Fate)> {
    vec![
        ("a reply that says stopped", says(200, &stopped_reply(module))),
        ("the give-up (status 0)", says(0, JS_ERROR)),
    ]
}

/// Stop #1 of `main` is not answered until the test says: its alarm comes
/// up, a read confirms stopped (someone stopped it elsewhere), the alarm
/// goes, Run is pressed and the machine runs, Run's reply is given. Stop
/// #1's own reply is still kept (and is the only one kept).
fn stop_one_late_and_the_machine_running_again(monitor: bool, late: Fate, case: &str) -> Rig {
    let mut r = Rig::new(State::Running).on(monitor);
    r.silent = true;
    r.keep_answers = true;
    r.fate = late;
    r.click(STOP);
    assert_eq!(r.ready.len(), 1, "{case}: setup: Stop #1's answer is kept");
    r.until(&format!("{case}: the alarm for Stop #1"), CONFIRM_S + 0.5, |r| {
        r.alarm().is_some()
    });
    r.set("main", State::Stopped);
    r.until(
        &format!("{case}: a read confirms stopped"),
        CONFIRM_S + 2.0,
        |r| r.alarm().is_none(),
    );
    r.until(&format!("{case}: Run is offered"), QUIET_S + 2.0, |r| {
        shows(&r.h) == Some(Face::Run)
    });
    r.fate = Fate::Taken;
    r.click("run");
    r.until(&format!("{case}: Run's answer is kept"), 1.0, |r| {
        kept(r, "main", "run").is_some()
    });
    assert_eq!(
        r.state_of("main"),
        State::Running,
        "{case}: setup: the machine runs"
    );
    let k = kept(&r, "main", "run").unwrap();
    r.give(k);
    r.go(0.5);
    assert_eq!(r.ready.len(), 1, "{case}: setup: only Stop #1's answer is kept");
    assert!(
        !claims_stopped(&r.notice()),
        "{case}: setup: the Log says stopped: {:?}",
        r.notice()
    );
    r
}

/// Y1, case A. Stop #1's reply is late; a read confirmed stopped; Run; a
/// new Stop is pressed and never answered. Stop #1's reply then comes.
/// It is not the new Stop's: the Log never says stopped, and the alarm
/// comes up for the Stop nobody answered.
#[test]
fn a_late_reply_to_an_earlier_stop_does_not_confirm_a_new_one() {
    for monitor in [false, true] {
        for (what, late) in late_replies("main") {
            let case = format!("{}: Stop #1's {what}, after Run and a new Stop", place(monitor));
            let mut r = stop_one_late_and_the_machine_running_again(monitor, late, &case);
            r.fate = Fate::Unanswered;
            let n = r.sent.len();
            r.click(STOP);
            assert_eq!(r.ops(n), ["stop"], "{case}: the new Stop is sent");
            r.go(0.5);
            let k = kept(&r, "main", "stop").expect("Stop #1's answer is still kept");
            r.give(k);
            let end = r.h.time + CONFIRM_S + 0.5;
            loop {
                r.tick(vec![]);
                assert!(
                    !claims_stopped(&r.notice()),
                    "{case}: the Log says stopped for the new Stop at {:.1} s after it: {:?}",
                    CONFIRM_S + 0.5 - (end - r.h.time),
                    r.notice()
                );
                if r.alarm().is_some() {
                    break;
                }
                assert!(
                    r.h.time < end,
                    "{case}: the new Stop got no answer for {} s and there is no alarm; notice {:?}; on screen {:?}",
                    CONFIRM_S + 0.5,
                    r.notice(),
                    r.texts()
                );
            }
            r.go(2.0);
            let a = r.alarm().unwrap_or_else(|| {
                panic!(
                    "{case}: the alarm went with the machine running; on screen {:?}",
                    r.texts()
                )
            });
            assert!(has_word(&a, "main"), "{case}: {a:?}");
            assert!(!claims_stopped(&r.notice()), "{case}: {:?}", r.notice());
        }
    }
}

/// Y1, case B. The same late reply, no new Stop: it settles nothing. No
/// alarm, no Run held, no "stopped" in the Log.
#[test]
fn a_late_reply_to_an_earlier_stop_with_no_stop_out_settles_nothing() {
    for monitor in [false, true] {
        for (what, late) in late_replies("main") {
            let case = format!("{}: Stop #1's {what}, after Run, no new Stop", place(monitor));
            let mut r = stop_one_late_and_the_machine_running_again(monitor, late, &case);
            let n = r.sent.len();
            let k = kept(&r, "main", "stop").expect("Stop #1's answer is still kept");
            r.give(k);
            let end = r.h.time + 6.0;
            while r.h.time < end {
                r.tick(vec![]);
                assert_eq!(
                    r.alarm(),
                    None,
                    "{case}: an alarm for a Stop nobody is waiting on at {:.1} s",
                    r.h.time - (end - 6.0)
                );
                assert!(
                    !claims_stopped(&r.notice()),
                    "{case}: the Log says stopped: {:?}",
                    r.notice()
                );
            }
            // It stops later, by someone else: Run comes back without delay.
            r.set("main", State::Stopped);
            r.until(
                &format!("{case}: Run is held by a Stop nobody waits on"),
                QUIET_S + 3.0,
                |r| shows(&r.h) == Some(Face::Run),
            );
            assert_eq!(r.ops(n), [""; 0], "{case}: nothing was sent");
        }
    }
}

/// A box gives pump's Stop #1 no answer yet (its reply is kept), pump leaves
/// the list, and its "no longer on the list" line is put away with
/// "Checked at the machine": that deletes pump's track, the other place.
fn pump_stop_one_kept_then_checked(
    monitor: bool,
    late: Fate,
    case: &str,
) -> (Rig, helmsman_nodecore::api::ModuleView) {
    let mut r = Rig::with(State::Running, &[("pump", State::Running)]).on(monitor);
    r.silent = true;
    r.keep_answers = true;
    r.fates.insert("pump".into(), late);
    r.click(STOP);
    let k = kept(&r, "main", "stop").expect("main's answer");
    r.give(k);
    assert!(
        kept(&r, "pump", "stop").is_some(),
        "{case}: setup: pump's answer is kept"
    );
    let pump = r.sk.extra.iter().find(|m| m.name == "pump").cloned().unwrap();
    r.sk.extra.retain(|m| m.name != "pump");
    r.until(&format!("{case}: pump's line says it is gone"), 8.0, |r| {
        r.alarm().is_some_and(|a| a.contains(GONE_PUMP))
    });
    r.click(CHECKED_PUMP);
    r.go(0.5);
    assert_eq!(r.alarm(), None, "{case}: setup: pump's line was put away");
    (r, pump)
}

/// Y1 after "Checked at the machine" (it deletes the track too), case B.
#[test]
fn a_late_stop_reply_after_checked_at_the_machine_settles_nothing() {
    for monitor in [false, true] {
        for (what, late) in late_replies("pump") {
            let case = format!("{}: pump's Stop #1 {what}, after Checked", place(monitor));
            let (mut r, _) = pump_stop_one_kept_then_checked(monitor, late, &case);
            let k = kept(&r, "pump", "stop").unwrap();
            r.give(k);
            let end = r.h.time + 6.0;
            while r.h.time < end {
                r.tick(vec![]);
                assert_eq!(r.alarm(), None, "{case}: an alarm for a Stop nobody waits on");
                let n = r.notice();
                assert!(
                    !(has_word(&n, "pump") && claims_stopped(&n)),
                    "{case}: the Log says pump stopped: {n:?}"
                );
            }
            r.until(&format!("{case}: Run is offered"), QUIET_S + 3.0, |r| {
                shows(&r.h) == Some(Face::Run)
            });
        }
    }
}

/// Y1 after "Checked at the machine", case A: pump is back, a new Stop is
/// never answered; Stop #1's late reply must not confirm it.
#[test]
fn a_late_stop_reply_after_checked_does_not_confirm_a_new_stop() {
    for monitor in [false, true] {
        for (what, late) in late_replies("pump") {
            let case = format!(
                "{}: pump's Stop #1 {what}, after Checked and a new Stop",
                place(monitor)
            );
            let (mut r, pump) = pump_stop_one_kept_then_checked(monitor, late, &case);
            let mut back = pump;
            back.state = State::Running;
            r.sk.extra.push(back);
            r.fates.insert("pump".into(), Fate::Unanswered);
            // The stream tells the page pump is back.
            r.silent = false;
            r.go(3.0);
            let n = r.sent.len();
            r.click(STOP);
            assert!(
                r.sent[n..].iter().any(|s| s.module == "pump" && s.op == "stop"),
                "{case}: setup: the new Stop goes to pump: {:?}",
                &r.sent[n..]
            );
            if let Some(k) = kept(&r, "main", "stop") {
                r.give(k);
            }
            r.go(0.5);
            let k = kept(&r, "pump", "stop").expect("Stop #1's answer is still kept");
            r.give(k);
            let end = r.h.time + CONFIRM_S + 0.5;
            loop {
                r.tick(vec![]);
                let notice = r.notice();
                assert!(
                    !(has_word(&notice, "pump") && claims_stopped(&notice)),
                    "{case}: the Log says pump stopped for the new Stop: {notice:?}"
                );
                if r.alarm().is_some_and(|a| has_word(&a, "pump")) {
                    break;
                }
                assert!(
                    r.h.time < end,
                    "{case}: pump's new Stop got no answer and there is no alarm for pump; on screen {:?}",
                    r.texts()
                );
            }
        }
    }
}

/// Y2. A Stop's give-up (no answer at all) arrives after a read already
/// confirmed that Stop: the Log has no "not confirmed" note for it.
#[test]
fn a_give_up_after_a_read_confirmed_the_stop_writes_no_not_confirmed_note() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::new(State::Running).on(monitor);
        r.silent = true;
        r.keep_answers = true;
        r.fate = says(0, JS_ERROR);
        r.click(STOP);
        r.until(&format!("{case}: the alarm"), CONFIRM_S + 0.5, |r| {
            r.alarm().is_some()
        });
        r.set("main", State::Stopped);
        r.until(
            &format!("{case}: a read confirms stopped"),
            CONFIRM_S + 2.0,
            |r| r.alarm().is_none(),
        );
        r.go(0.5);
        let k = kept(&r, "main", "stop").expect("the give-up is kept");
        r.give(k);
        let end = r.h.time + 3.0;
        while r.h.time < end {
            r.tick(vec![]);
            let n = r.notice();
            assert!(
                !n.contains("not confirmed"),
                "{case}: a give-up after the read confirmed the Stop wrote {n:?}"
            );
        }
        assert_eq!(r.alarm(), None, "{case}: the alarm came back");
    }
}

/// Y4. The alarm says Run stays off for every program until a read shows
/// each of these stopped ("it" had no referent).
#[test]
fn the_alarm_says_what_run_waits_for_in_words_that_have_a_referent() {
    for monitor in [false, true] {
        let case = place(monitor);
        let mut r = Rig::with(
            State::Running,
            &[("pump", State::Running), ("fan", State::Running)],
        )
        .on(monitor);
        r.fates.insert("pump".into(), says(503, NOT_TAKEN));
        r.click(STOP);
        r.go(0.5);
        let a = alarm_up(&r.h, case);
        assert!(has_word(&a, "pump"), "{case}: {a:?}");
        assert!(a.contains("run stays off"), "{case}: {a:?}");
        assert!(a.contains("every program"), "{case}: {a:?}");
        assert!(a.contains("each of these stopped"), "{case}: {a:?}");
        assert!(!a.contains("shows it stopped"), "{case}: {a:?}");
    }
}

/// Y5. On a Skipper page the Restart control resets the simulated inputs
/// and reaches no box: its tooltip says neither "the box" nor "audited".
#[test]
fn the_restart_tooltip_on_a_skipper_page_names_no_box_and_claims_no_audit() {
    for monitor in [false, true] {
        let mut r = Rig::new(State::Running).on(monitor);
        let case = format!("{}: restart", place(monitor));
        let at = r.rect("restart").center();
        r.tick(vec![Event::PointerMoved(Pos2::new(700.0, 900.0))]);
        r.go(0.5);
        let before = r.texts();
        r.tick(vec![Event::PointerMoved(at)]);
        r.go(1.5);
        let tip = plain(
            &r.texts()
                .into_iter()
                .filter(|t| !before.contains(t))
                .collect::<Vec<_>>()
                .join(" "),
        );
        assert!(!tip.is_empty(), "{case}: no tooltip reached");
        assert!(!tip.contains("the box"), "{case}: {tip:?}");
        assert!(!tip.contains("audit"), "{case}: {tip:?}");
    }
}

/// Space's question is seen before a key answers it (card `space-confirm-seen`).
mod space_confirm_tests;
