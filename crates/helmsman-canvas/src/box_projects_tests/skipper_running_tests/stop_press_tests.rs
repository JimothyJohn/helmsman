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
    /// When the page was last told that every module is stopped.
    heard_stopped: Option<f64>,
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
            heard_stopped: None,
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

/// Says that something is stopped ("not confirmed stopped" does not).
fn claims_stopped(text: &str) -> bool {
    plain(text)
        .replace("not confirmed stopped", "")
        .contains("stopped")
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
            r.go(0.5);
            if r.h.drew("Stop the machine?") {
                r.key(yes);
                r.go(QUESTION_BY);
                assert_eq!(r.ops(0), ["stop"], "{case}");
            }
            assert!(!asking(&r.h), "{case}");
        }
    }
}

#[test]
fn space_again_and_again_after_a_stop_never_starts_the_machine() {
    for monitor in [false, true] {
        for gap in [0.0, 0.1, 0.3, 0.6] {
            let case = format!("{}: every {gap} s", place(monitor));
            let mut r = Rig::new(State::Running).on(monitor);
            for _ in 0..8 {
                r.key(egui::Key::Space);
                assert!(!r.h.drew("Start the machine?"), "{case}");
                r.go(gap);
            }
            assert_eq!(r.ops(0), ["stop"; 4], "{case}: each answer is a Stop");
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
}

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
        self.r.tick(events);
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
        self.pressed(face);
        self.tick(vec![press_key(key, true, false)])?;
        self.tick(vec![])?;
        if face == Some(Face::Stop) {
            let now = self.r.ops(0).iter().filter(|o| **o == "stop").count();
            prop_assert!(now > sent, "a confirmed Stop not sent: {:#?}", self.log);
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
