//! What the Skipper runs, beside the project the page has open (Nick's
//! screen recording, 2026-11-29). A box-served page (`--projects --node`)
//! edited `first_time` while the Skipper still ran a program deployed days
//! before, which drives a motor; the project's deploy had been refused in
//! one red log line, the canvas said "`first_time` has not run yet", and Run
//! started the old program under a page that showed the new one.
//!
//! The contract (owner's decisions, 2026-11-29):
//! - A. The canvas shows what the Skipper runs. When that differs from the
//!   open project's program (leading and trailing whitespace aside), a
//!   line on the canvas says so and names the project; "has not run yet"
//!   is said only when the Skipper runs nothing.
//! - B. Run on a mismatch asks first (toolbar and its key): deploy the
//!   project, run what is on the Skipper anyway, or cancel. Only "run
//!   anyway" runs. Stop is never asked.
//! - C. A refused deploy stays on the canvas by the mismatch line, with
//!   what to do now and one button that opens Help on it, until a deploy
//!   succeeds or the project changes. Nothing opens by itself.
//! - D. The same what-now-and-Help wherever Describe reports a refusal.
//!
//! The projects are the bench box's (the real API); the Skipper is
//! helmsman-nodecore's own renderers and router over a view the test
//! holds, so what the page reads and sends is what a Skipper reads and
//! answers.

use super::*;
use helmsman_nodecore::api::{self as node, NodeView, State};
use helmsman_nodecore::check::{Check, Verdict};
use helmsman_nodecore::router::{self, Effect, Outcome};

use crate::remote::Fetch;

/// What the Skipper has run for days: the motor follows the input.
const OLD: &str = "PROGRAM main\nVAR_INPUT\n  di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  motor_run : BOOL;\nEND_VAR\nmotor_run := di_00;\nEND_PROGRAM\n";

/// The project's program: a lamp, no motor.
const PROJ: &str = "PROGRAM main\nVAR_INPUT\n  di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := di_00;\nEND_PROGRAM\n";

/// The Skipper's own I/O list, the E1213's first input under its name.
const SKIPPER_E1213: &str = "device iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool iologik_e1213 di:0\n";

/// The project's map: the same channel under the program's name, by the
/// E1213's profile (what Scan and add writes).
const PROJ_E1213: &str = "device iologik_e1213 device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nin  di_00 bool iologik_e1213 ch:DI-00\n";

/// [`PROJ_E1213`] with its point on a channel the E1213 does not have.
fn no_such_channel() -> String {
    PROJ_E1213.replace("ch:DI-00", "ch:DI-99")
}

/// What the page says of [`no_such_channel`]'s deploy.
const REASON: &str = "di_00: iologik_e1213 has no channel DI-99";

const MISMATCH: &str = "skipper mismatch";
const ASK: &str = "skipper run ask";
const ASK_DEPLOY: &str = "skipper run ask deploy";
const ASK_ANYWAY: &str = "skipper run ask anyway";
const ASK_CANCEL: &str = "skipper run ask cancel";
const REFUSED: &str = "deploy refused";
const REFUSED_HELP: &str = "deploy refused help";
const DESCRIBE_REFUSED_HELP: &str = "agent refused help";
const CHECKING: &str = "skipper run checking";

/// The longest the page may wait for a fresh read before it asks, page
/// seconds (the contract says seconds; this is the tests' bound).
const QUESTION_BY: f64 = 15.0;

/// How long a Skipper is gone after its I/O list is saved, page seconds
/// (the bench one answered again within 8 s, 2026-11-24).
const RESTART_S: f64 = 6.0;

/// A call that puts something on the Skipper, as its router read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Write {
    /// `POST /api/io_map/check`.
    Check(String),
    /// `PUT /api/io_map`.
    Save(String),
    /// `PUT /api/modules/{name}`.
    Program { name: String, source: String },
}

/// A project replay the box was asked for: what it answered, the I/O list
/// the request gave it, and the project's `main.st` on the box when it ran
/// (the box replays its own files).
#[derive(Debug, Clone)]
pub(super) struct Ran {
    pub(super) status: u16,
    pub(super) io_map: Option<String>,
    pub(super) main: String,
    /// The box's own answer, before [`Skipper::alter_replay`].
    pub(super) said: Json,
}

/// What a request left in the Skipper's one slot for its scan loop.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Slot {
    Control(router::Control),
    Program { name: String, source: String },
}

/// A request the Skipper has not answered: what it asked, and when.
struct Waiting {
    q: PReq,
    asked: Slot,
    since: f64,
}

/// Picks a call whose reply is lost, and whether it is done all the same.
pub(super) type Lost = (fn(&PReq) -> bool, bool);

/// How long the firmware waits for its scan loop (`APPLY_TIMEOUT`).
const APPLY_S: f64 = 2.0;

/// The firmware's words when its scan loop does not look in two seconds
/// (helmsman-node-p4 `server.rs`).
const NOT_TAKEN: &str = "the scan loop did not take the control in time";
const NOT_TAKEN_PROGRAM: &str = "the scan loop did not take the program in time";

/// The list [`PROJ`]'s deploy makes with no io.map: a placeholder a port.
/// On an empty list Run would ask about the list (U3).
pub(super) fn projs_list() -> String {
    format!(
        "{}\nin  di_00 bool sim\nout lamp bool sim\n",
        crate::placeholders::HEADER
    )
}

/// A Skipper: helmsman-nodecore's view of it, and every call the page made
/// to it. It answers only what the page asks: a program changed behind
/// the page reaches it through a read the page sends, never pushed in.
/// A saved I/O list restarts it as the firmware does
/// (helmsman-node-p4 `server.rs`, `bin/node.rs`): it answers, is gone for
/// [`RESTART_S`], and then runs the program it has stored on the new list,
/// whether that program was stopped or not; what it held in memory is gone.
// Each bool is one of the test's switches on how the Skipper answers.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Skipper {
    pub(super) view: NodeView,
    /// Page time, as of the last [`step`].
    now: f64,
    /// Gone until then, restarting on a saved I/O list.
    pub(super) back_at: Option<f64>,
    pub(super) restarts: usize,
    /// Everything put on it, in order, each with how many of `replays`
    /// had been carried out by then.
    pub(super) writes: Vec<(Write, usize)>,
    /// It refuses a program (its compiler's words) while this is set. It
    /// has dropped the one it ran by then, and compiles that again, still
    /// stopped if it was, with its state and scan count as they were; or it
    /// cannot (`unrestorable`) and is faulted (node.rs).
    pub(super) refuse_program: bool,
    pub(super) unrestorable: bool,
    /// It has no program to run or stop: a control is answered 200 with
    /// the state "unknown", and nothing changes.
    lost: bool,
    /// It runs a program and cannot keep it (202, `kept` false).
    pub(super) keep_fails: bool,
    /// What its flash has, while another program runs that is not kept.
    kept: Option<(String, String)>,
    /// Its scan loop looks at nothing until then, as the firmware's can
    /// (feat/node-sim's holds.rs). What it is asked is left in its one
    /// slot and answered 503 after [`APPLY_S`]. That does not clear the
    /// slot: the loop does what is in it when it looks again, a later
    /// request takes its place, and a restart empties it. Until the loop
    /// looks every read says what it said before.
    pub(super) stuck_until: Option<f64>,
    pub(super) slot: Option<Slot>,
    waiting: Vec<Waiting>,
    /// What the loop last did for a control (each reads it, whoever it was
    /// for), and whether it did a program (the first that looks takes it).
    controlled: Option<&'static str>,
    programmed: Option<bool>,
    /// The next call this picks is answered nothing, done or not (`true`:
    /// done).
    pub(super) no_reply: Option<Lost>,
    /// When each read of its modules or one of them was answered.
    pub(super) state_reads: Vec<f64>,
    /// Its I/O list cannot be read (500), or is never answered.
    pub(super) fail_list: bool,
    pub(super) hold_list: bool,
    /// The values stream is cut once (the page reads the Skipper again
    /// when it is back).
    pub(super) cut_stream: bool,
    /// Every project replay the box carried out.
    pub(super) replays: Vec<Ran>,
    /// Changes the box's 201 to a replay before the page reads it.
    pub(super) alter_replay: Option<fn(&mut Json)>,
    /// A call this picks is carried out at once and its answer kept in
    /// `late`, for [`answer_late`]: a slow answer.
    pub(super) hold: Option<fn(&PReq) -> bool>,
    pub(super) late: Vec<(PReq, Answer)>,
    /// A call this picks is answered as usual, and a copy of it and its
    /// answer is kept in `copies`, for [`answer_again`].
    pub(super) copy: Option<fn(&PReq) -> bool>,
    pub(super) copies: Vec<(PReq, Answer)>,
    /// More modules than a Skipper has (a hostile module list).
    extra: Vec<helmsman_nodecore::api::ModuleView>,
    pub(super) calls: Vec<PReq>,
    /// Its program's source reads are left unanswered while this is set
    /// (the read is slow or lost), kept in `held_reads` for
    /// [`release_reads`].
    hold_source: bool,
    held_reads: Vec<HeldRead>,
    /// Its program's source reads are answered with an error.
    pub(super) fail_source: bool,
    /// Every read of a module's source the page sent, by module name.
    source_reads: Vec<String>,
    /// The box's answers to the open project's file reads are held here,
    /// unanswered, while this is set ([`release`] delivers them).
    hold_files: bool,
    held: Vec<PReq>,
    /// Runs, stops and restarts are held unanswered while this is set.
    hold_controls: bool,
    held_controls: Vec<PReq>,
    /// The values stream is open: each [`step`] sends it a values event,
    /// as a Skipper does every few ms.
    values_open: bool,
    /// Every mismatch line a [`step`] saw on screen.
    lines_seen: Vec<String>,
    /// The forced inputs its values events carry.
    forces: Json,
}

/// A source read the Skipper has not answered yet.
enum HeldRead {
    Live(Fetch),
    Call(PReq),
}

impl Skipper {
    /// Running `module` (`None`: nothing at all) with `io_map`.
    pub(super) fn new(module: Option<(&str, &str, State)>, io_map: &str) -> Self {
        let mut view = crate::node_api_tests::view();
        match module {
            Some((name, src, st)) => {
                let m = view.module.as_mut().unwrap();
                m.name = name.into();
                m.source = src.into();
                m.state = st;
            }
            None => view.module = None,
        }
        view.io_map = io_map.into();
        view.signals.clear();
        view.devices.clear();
        Self {
            view,
            now: 0.0,
            back_at: None,
            restarts: 0,
            writes: Vec::new(),
            refuse_program: false,
            unrestorable: false,
            lost: false,
            keep_fails: false,
            kept: None,
            stuck_until: None,
            slot: None,
            waiting: Vec::new(),
            controlled: None,
            programmed: None,
            no_reply: None,
            state_reads: Vec::new(),
            fail_list: false,
            hold_list: false,
            cut_stream: false,
            replays: Vec::new(),
            alter_replay: None,
            hold: None,
            late: Vec::new(),
            copy: None,
            copies: Vec::new(),
            extra: Vec::new(),
            calls: Vec::new(),
            hold_source: false,
            held_reads: Vec::new(),
            fail_source: false,
            source_reads: Vec::new(),
            hold_files: false,
            held: Vec::new(),
            hold_controls: false,
            held_controls: Vec::new(),
            values_open: false,
            lines_seen: Vec::new(),
            forces: Json::Array(Vec::new()),
        }
    }

    /// The module the Skipper runs; the test changes it behind the page.
    fn module(&mut self) -> &mut helmsman_nodecore::api::ModuleView {
        self.view.module.as_mut().expect("the Skipper runs a module")
    }

    fn all(&self) -> Vec<&helmsman_nodecore::api::ModuleView> {
        self.view.module.iter().chain(self.extra.iter()).collect()
    }

    fn modules_json(&self) -> Json {
        Json::Array(self.all().into_iter().map(node::module).collect())
    }

    fn values(&self) -> String {
        let mut v = node::values_event(&self.view);
        v["modules"] = self.modules_json();
        v["forces"] = self.forces.clone();
        v.to_string()
    }

    fn detail(&self, n: &str) -> Result<String, String> {
        if self.fail_source {
            return Err("HTTP 500".into());
        }
        self.all()
            .into_iter()
            .find(|m| m.name == n)
            .map(|m| node::module_detail(m).to_string())
            .ok_or_else(|| "HTTP 404".into())
    }

    /// Whether it is restarting; once it is back, what a boot leaves.
    fn gone(&mut self) -> bool {
        let Some(t) = self.back_at else {
            return false;
        };
        if self.now < t {
            return true;
        }
        self.back_at = None;
        self.restarts += 1;
        self.slot = None;
        self.stuck_until = None;
        self.lost = false;
        if let Some(m) = self.view.module.as_mut() {
            if let Some((name, source)) = self.kept.take() {
                m.name = name;
                m.source = source;
            }
            m.state = State::Running;
            m.scans = 0;
        }
        self.view.check = self.view.check.as_ref().map(|_| Check::default());
        self.view.clock_offset_ms = None;
        self.view.uptime_ms = 1000;
        false
    }

    /// The scan loop looks again, once it can: what is in the slot is done.
    fn look(&mut self) {
        if self.stuck_until.is_none_or(|t| self.now < t) {
            return;
        }
        self.stuck_until = None;
        match self.slot.take() {
            Some(Slot::Control(action)) => {
                self.do_control(action);
            }
            // On flash only once its request sees that it was done.
            Some(Slot::Program { name, source }) => {
                let ok = self.do_program(&name, source, false);
                self.programmed = Some(ok);
            }
            None => {}
        }
    }

    /// The loop does `action`: the state it is answered with.
    fn do_control(&mut self, action: router::Control) -> &'static str {
        let (st, word) = match action {
            router::Control::Stop => (State::Stopped, "stopped"),
            _ => (State::Running, "running"),
        };
        let word = match self.view.module.as_mut().filter(|_| !self.lost) {
            Some(m) => {
                m.state = st;
                word
            }
            None => "unknown",
        };
        self.controlled = Some(word);
        word
    }

    /// The loop does a program: whether it compiled.
    fn do_program(&mut self, name: &str, source: String, keep: bool) -> bool {
        if self.refuse_program {
            if let Some(m) = self.view.module.as_mut().filter(|_| self.unrestorable) {
                m.state =
                    State::Faulted("deploy refused and the previous program could not be restored".into());
                self.lost = true;
            }
            return false;
        }
        self.run_program(name, source, keep);
        true
    }

    /// Leaves `q` in the slot of a loop that does not look, to be answered
    /// by [`Self::waited`]; `false` if it is no control or program, or the
    /// loop looks.
    fn leaves(&mut self, q: &PReq) -> bool {
        let Some(rest) = q.url.strip_prefix("/api/modules/") else {
            return false;
        };
        if self.stuck_until.is_none() || !q.call.on_node() || self.back_at.is_some() {
            return false;
        }
        let asked = match (q.method, rest.split_once('/')) {
            ("POST", Some((_, "run"))) => Slot::Control(router::Control::Run),
            ("POST", Some((_, "stop"))) => Slot::Control(router::Control::Stop),
            ("POST", Some((_, "restart"))) => Slot::Control(router::Control::Restart),
            ("PUT", None) => {
                let source = String::from_utf8(q.body.clone().unwrap_or_default()).unwrap();
                let name = rest.to_string();
                self.writes.push((
                    Write::Program {
                        name: name.clone(),
                        source: source.clone(),
                    },
                    self.replays.len(),
                ));
                Slot::Program { name, source }
            }
            _ => return false,
        };
        match asked {
            Slot::Control(_) => self.controlled = None,
            Slot::Program { .. } => self.programmed = None,
        }
        self.calls.push(q.clone());
        self.slot = Some(asked.clone());
        self.waiting.push(Waiting {
            q: q.clone(),
            asked,
            since: self.now,
        });
        true
    }

    /// The answers of the requests that waited long enough: 503 after
    /// [`APPLY_S`] (that is looked at first), else what the loop says it
    /// did once the slot is empty; none at all from a restarting Skipper.
    fn waited(&mut self, gone: bool) -> Vec<(crate::box_projects::PCall, Answer)> {
        let mut out = Vec::new();
        for w in std::mem::take(&mut self.waiting) {
            let name = w.q.url.trim_start_matches("/api/modules/");
            let name = name.split_once('/').map_or(name, |(n, _)| n);
            let reply = if gone {
                None
            } else if self.now - w.since >= APPLY_S {
                let words = match w.asked {
                    Slot::Control(_) => NOT_TAKEN,
                    Slot::Program { .. } => NOT_TAKEN_PROGRAM,
                };
                Some(helmsman_nodecore::http::Response::error(503, words))
            } else if self.slot.is_some() {
                self.waiting.push(w);
                continue;
            } else {
                Some(match &w.asked {
                    Slot::Control(action) => {
                        router::controlled(name, *action, self.controlled.unwrap_or("unknown"))
                    }
                    Slot::Program { source, .. } => match self.programmed.take() {
                        None => {
                            helmsman_nodecore::http::Response::error(500, "the scan loop reported nothing")
                        }
                        Some(false) => router::deploy_refused(&["5:9: expected an expression".into()]),
                        Some(true) => {
                            self.kept = None;
                            router::deployed(name, source.len())
                        }
                    },
                })
            };
            let a = reply.map_or_else(no_answer, |r| Answer {
                status: r.status,
                retry_after: None,
                body: String::from_utf8_lossy(&r.body).into_owned(),
            });
            out.push((w.q.call, a));
        }
        out
    }

    fn run_program(&mut self, name: &str, source: String, keep: bool) {
        let m = self
            .view
            .module
            .get_or_insert_with(|| crate::node_api_tests::view().module.unwrap());
        if keep {
            self.kept = None;
        } else if self.kept.is_none() {
            self.kept = Some((m.name.clone(), m.source.clone()));
        }
        m.name = name.into();
        m.source = source;
        m.state = State::Running;
        m.scans = 0;
        self.lost = false;
    }

    /// The last replay carried out when a write was made, if it ran.
    pub(super) fn ran_before(&self, replays: usize) -> Option<&Ran> {
        self.replays[..replays].last().filter(|r| r.status == 201)
    }

    fn get(&self, what: &Fetch) -> Result<String, String> {
        match what {
            Fetch::Modules => Ok(self.modules_json().to_string()),
            Fetch::Module(n) | Fetch::Source(n) => self.detail(n),
            Fetch::Devices => Ok(node::devices(&self.view).to_string()),
            Fetch::IoMap if self.fail_list => Err("HTTP 500".into()),
            Fetch::IoMap => Ok(node::io_map(&self.view).to_string()),
            Fetch::Adapter => Err("HTTP 404".into()),
        }
    }

    /// The module a `GET /api/modules/{name}` call reads, if `q` is one.
    fn source_read(q: &PReq) -> Option<String> {
        let rest = q.url.strip_prefix("/api/modules/")?;
        (q.method == "GET" && !rest.is_empty() && !rest.contains('/') && !rest.contains('?'))
            .then(|| rest.to_string())
    }

    /// What becomes of `q`: [`Self::reply`], unless its reply is lost.
    fn answer(&mut self, q: &PReq) -> Answer {
        let lost = self.no_reply.filter(|(picks, _)| picks(q));
        match lost {
            None => self.reply(q),
            Some((_, done)) => {
                self.no_reply = None;
                if done {
                    let _ = self.reply(q);
                } else {
                    self.calls.push(q.clone());
                }
                no_answer()
            }
        }
    }

    /// `q` through the Skipper's router; a run, stop or deploy changes
    /// what it runs, as the firmware does.
    fn reply(&mut self, q: &PReq) -> Answer {
        use helmsman_nodecore::http::{Read, parse};
        self.calls.push(q.clone());
        if self.gone() {
            return no_answer();
        }
        if q.method == "GET" && (q.url == "/api/modules" || Self::source_read(q).is_some()) {
            self.state_reads.push(self.now);
        }
        if self.fail_list && q.method == "GET" && q.url == "/api/io_map" {
            return Answer {
                status: 500,
                retry_after: None,
                body: r#"{"error":"not read"}"#.into(),
            };
        }
        let so_far = self.replays.len();
        let ok = |body: String| Answer {
            status: 200,
            retry_after: None,
            body,
        };
        if let Some(n) = Self::source_read(q) {
            return match self.detail(&n) {
                Ok(b) => ok(b),
                Err(e) => Answer {
                    status: e.trim_start_matches("HTTP ").parse().unwrap_or(500),
                    retry_after: None,
                    body: r#"{"error":"no such module"}"#.into(),
                },
            };
        }
        // A control of one of the extra modules: the router knows only one.
        if q.method == "POST"
            && let Some((n, op)) = q
                .url
                .strip_prefix("/api/modules/")
                .and_then(|r| r.split_once('/'))
            && let Some(m) = self.extra.iter_mut().find(|m| m.name == n)
        {
            m.state = if op == "stop" {
                State::Stopped
            } else {
                State::Running
            };
            return ok(serde_json::json!({ "module": n, "action": op }).to_string());
        }
        let settings = helmsman_nodecore::settings::Settings {
            token: "bench-token-2026".into(),
            ..helmsman_nodecore::settings::Settings::default()
        };
        let body = q.body.clone().unwrap_or_default();
        let (name, value) = crate::node_token::header(&crate::node_token::clean("bench-token-2026").unwrap());
        let mut raw = format!(
            "{} {} HTTP/1.1\r\nHost: node\r\n{name}: {value}\r\nContent-Type: {}\r\nContent-Length: {}\r\n\r\n",
            q.method,
            q.url,
            q.ctype,
            body.len()
        )
        .into_bytes();
        raw.extend_from_slice(&body);
        let Ok(Read::Done(r, _)) = parse(&raw) else {
            return Answer {
                status: 400,
                retry_after: None,
                body: "{}".into(),
            };
        };
        let reply = match router::handle(&r, &self.view, &settings) {
            Outcome::Reply(r) => r,
            Outcome::Stream => return ok(String::new()),
            Outcome::Effect(Effect::Control { name, action }) => {
                assert!(self.stuck_until.is_none(), "a held control: see `leaves`");
                let word = self.do_control(action);
                router::controlled(&name, action, word)
            }
            Outcome::Effect(Effect::Deploy { name, source }) => {
                let write = Write::Program {
                    name: name.clone(),
                    source: source.clone(),
                };
                self.writes.push((write, so_far));
                assert!(self.stuck_until.is_none(), "a held program: see `leaves`");
                let (n, keep) = (source.len(), !self.keep_fails);
                if !self.do_program(&name, source, keep) {
                    router::deploy_refused(&["5:9: expected an expression".into()])
                } else if keep {
                    router::deployed(&name, n)
                } else {
                    router::deployed_not_kept(&name, "no flash store")
                }
            }
            Outcome::Effect(Effect::CheckIoMap { text, .. }) => {
                // Every device of the list answers.
                let map = helmsman_nodecore::iomap::parse(&text).expect("the router parsed it");
                let mut c = Check::begin(&map);
                for k in 0..map.devices.len() {
                    c.set(k, Verdict::Answered { ms: 4 });
                }
                c.finish(self.view.uptime_ms);
                self.view.check = Some(c);
                self.writes.push((Write::Check(text), so_far));
                router::check_started(false)
            }
            Outcome::Effect(Effect::SaveIoMap { text, .. }) => {
                self.view.io_map.clone_from(&text);
                self.writes.push((Write::Save(text), so_far));
                self.back_at = Some(self.now + RESTART_S);
                router::io_map_saved(false, true)
            }
            Outcome::Effect(_) => return ok("{}".into()),
        };
        Answer {
            status: reply.status,
            retry_after: None,
            body: String::from_utf8_lossy(&reply.body).into_owned(),
        }
    }

    /// The runs, stops and restarts the page asked of it: module and verb.
    fn controls(&self) -> Vec<(String, String)> {
        self.calls
            .iter()
            .filter(|q| q.method == "POST" && q.url.starts_with("/api/modules/"))
            .map(|q| {
                let rest = q.url.trim_start_matches("/api/modules/");
                let (m, op) = rest.split_once('/').unwrap_or((rest, ""));
                (m.to_string(), op.to_string())
            })
            .collect()
    }

    fn runs(&self) -> usize {
        self.controls().iter().filter(|(_, op)| op == "run").count()
    }

    /// Program deploys sent to it (`PUT /api/modules/{name}`).
    fn deploys(&self) -> usize {
        self.calls
            .iter()
            .filter(|q| q.method == "PUT" && q.url.starts_with("/api/modules/"))
            .count()
    }
}

/// What the page is told of a call that nothing answered.
fn no_answer() -> Answer {
    Answer {
        status: 0,
        retry_after: None,
        body: "no answer".into(),
    }
}

fn is_control(q: &PReq) -> bool {
    q.call.on_node() && q.method == "POST" && q.url.starts_with("/api/modules/")
}

/// `q` carried out: by the Skipper, or by the box, whose project replays
/// are kept with what each one ran on.
fn carry(b: &Bench, jar: &Jar, sk: &mut Skipper, q: &PReq) -> Answer {
    if q.call.on_node() {
        return sk.answer(q);
    }
    let Some(project) = q.url.strip_suffix("/replay").filter(|_| q.method == "POST") else {
        return b.send(jar, q);
    };
    let main = b.json(&format!("{project}/files/main.st"))["text"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let given: Json = serde_json::from_slice(q.body.as_deref().unwrap_or(b"{}")).unwrap_or(Json::Null);
    let mut a = b.send(jar, q);
    sk.replays.push(Ran {
        status: a.status,
        io_map: given["io_map"].as_str().map(str::to_string),
        main,
        said: serde_json::from_str(&a.body).unwrap_or(Json::Null),
    });
    if let Some(alter) = sk.alter_replay.filter(|_| a.status == 201) {
        let mut j: Json = serde_json::from_str(&a.body).unwrap();
        alter(&mut j);
        a.body = j.to_string();
    }
    a
}

/// The first answer [`Skipper::hold`] kept that `pick` picks, now.
pub(super) fn answer_late(sk: &mut Skipper, h: &mut Harness, pick: fn(&PReq) -> bool) {
    let at = sk.late.iter().position(|(q, _)| pick(q)).unwrap_or_else(|| {
        panic!(
            "no such answer is held: {:?}",
            sk.late.iter().map(|l| &l.0).collect::<Vec<_>>()
        )
    });
    let (q, a) = sk.late.remove(at);
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, Vec::new(), vec![(q.call, a)], now);
}

/// The last answer [`Skipper::copy`] kept, given to its own call again: to
/// the page, that call's answer come late, however its deploy ended.
pub(super) fn answer_again(sk: &mut Skipper, h: &mut Harness) {
    let (q, a) = sk.copies.pop().expect("setup: an answer was copied");
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, Vec::new(), vec![(q.call, a)], now);
}

/// One frame, then everything the page asked: the live view and the
/// Skipper's calls answered by `sk`, the projects by the box.
pub(super) fn step(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    h.frame(vec![]);
    sk.now = h.time;
    let gone = sk.gone();
    sk.look();
    if let Some(l) = mismatch(h) {
        sk.lines_seen.push(l);
    }
    let cmds = std::mem::take(&mut h.bv().sent);
    let reqs = std::mem::take(&mut h.bv().psent);
    let mut msgs = Vec::new();
    if sk.values_open && (gone || sk.cut_stream) {
        sk.values_open = false;
        sk.cut_stream = false;
        msgs.push(Msg::Failed(Stream::Values));
    }
    for c in cmds {
        match c {
            Cmd::Get(what, _) if gone => msgs.push(Msg::Got(what, Err("no answer".into()))),
            Cmd::Listen(s, _) if gone => msgs.push(Msg::Failed(s)),
            Cmd::Get(Fetch::IoMap, _) if sk.hold_list => {}
            Cmd::Get(what @ (Fetch::Module(_) | Fetch::Source(_)), _) => {
                sk.state_reads.push(sk.now);
                let (Fetch::Module(n) | Fetch::Source(n)) = &what else {
                    unreachable!()
                };
                sk.source_reads.push(n.clone());
                if sk.hold_source {
                    sk.held_reads.push(HeldRead::Live(what));
                } else {
                    let a = sk.get(&what);
                    msgs.push(Msg::Got(what, a));
                }
            }
            Cmd::Get(what, _) => {
                if matches!(what, Fetch::Modules) {
                    sk.state_reads.push(sk.now);
                }
                let a = sk.get(&what);
                msgs.push(Msg::Got(what, a));
            }
            Cmd::Listen(Stream::Values, _) => {
                sk.values_open = true;
                msgs.push(Msg::Opened(Stream::Values));
            }
            // A Skipper serves no traced scans.
            Cmd::Listen(s, _) => msgs.push(Msg::Failed(s)),
            Cmd::Close(Stream::Values) => sk.values_open = false,
            Cmd::Close(_) => {}
        }
    }
    if sk.values_open {
        msgs.push(Msg::Event(Stream::Values, "values".into(), sk.values()));
    }
    let waited = sk.waited(gone);
    let mut answers: Vec<_> = reqs
        .into_iter()
        .filter_map(|q| {
            if sk.hold_list && q.call.on_node() && q.method == "GET" && q.url == "/api/io_map" {
                return None;
            }
            if sk.hold_files && matches!(q.call, crate::box_projects::PCall::File { .. }) {
                sk.held.push(q);
                return None;
            }
            assert!(
                !(q.method == "POST" && q.url.starts_with("/api/modules/") && !q.call.on_node()),
                "a module control went to the box, not the Skipper: {q:?}"
            );
            if q.call.on_node()
                && let Some(n) = Skipper::source_read(&q)
            {
                sk.source_reads.push(n);
                if sk.hold_source {
                    sk.held_reads.push(HeldRead::Call(q));
                    return None;
                }
            }
            if sk.hold_controls && is_control(&q) {
                sk.held_controls.push(q);
                return None;
            }
            if sk.leaves(&q) {
                return None;
            }
            let a = carry(b, jar, sk, &q);
            if sk.copy.is_some_and(|picks| picks(&q)) {
                sk.copies.push((q.clone(), a.clone()));
            }
            if sk.hold.is_some_and(|picks| picks(&q)) {
                sk.late.push((q, a));
                return None;
            }
            Some((q.call, a))
        })
        .collect();
    answers.extend(waited);
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, answers, now);
}

/// The source reads [`Skipper::hold_source`] held, answered now with what
/// the Skipper runs now.
fn release_reads(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    sk.hold_source = false;
    let mut msgs = Vec::new();
    let mut answers = Vec::new();
    for r in std::mem::take(&mut sk.held_reads) {
        match r {
            HeldRead::Live(what) => {
                let a = sk.get(&what);
                msgs.push(Msg::Got(what, a));
            }
            HeldRead::Call(q) => {
                let a = sk.answer(&q);
                answers.push((q.call, a));
            }
        }
    }
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, answers, now);
    steps(b, jar, sk, h, 5);
    h.wait(0.2);
}

/// The controls [`Skipper::hold_controls`] held, answered now.
fn release_controls(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    sk.hold_controls = false;
    let answers = std::mem::take(&mut sk.held_controls)
        .into_iter()
        .map(|q| {
            let a = sk.answer(&q);
            (q.call, a)
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, Vec::new(), answers, now);
    steps(b, jar, sk, h, 5);
}

/// The mismatch lines [`step`] saw that name `first_time` (project
/// `other`, open on the way, really is another program).
fn first_time_lines(sk: &Skipper) -> Vec<String> {
    sk.lines_seen
        .iter()
        .filter(|l| l.contains("first_time"))
        .cloned()
        .collect()
}

/// The file reads [`Skipper::hold_files`] held, answered by the box now.
fn release(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    sk.hold_files = false;
    let answers = std::mem::take(&mut sk.held)
        .into_iter()
        .map(|q| {
            let a = b.send(jar, &q);
            (q.call, a)
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, Vec::new(), answers, now);
    steps(b, jar, sk, h, 5);
}

/// `n` rounds of [`step`].
fn steps(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, n: usize) {
    for _ in 0..n {
        step(b, jar, sk, h);
    }
}

/// How the open project came to be.
pub(super) enum Made<'a> {
    /// File › New project `first_time`: the starter program, never deployed.
    New,
    /// `first_time` with these files, `main.st` open.
    With(&'a [(&'a str, &'a str)]),
}

/// Alice's box-served page watching the Skipper `sk` (its token held),
/// `first_time` open; project `other` is on the box too.
pub(super) fn skipper_page(b: &Bench, jar: &Jar, sk: &mut Skipper, made: &Made) -> Harness {
    skipper_page_as(b, jar, sk, made, "first_time", false)
}

/// [`skipper_page`] with the project named `name`; `on_monitor`: the page
/// starts on the Monitor before its first frame, as `/?monitor` does (a
/// bookmark, or a reload while on the Monitor), the Editor never shown.
fn skipper_page_as(
    b: &Bench,
    jar: &Jar,
    sk: &mut Skipper,
    made: &Made,
    name: &str,
    on_monitor: bool,
) -> Harness {
    let mut v = page(b, jar, Some(("alice", ALICE)));
    make(b, jar, &mut v.projects, "other", &[("main.st", OLD)]);
    if let Made::With(files) = made {
        make(b, jar, &mut v.projects, name, files);
        v.projects.open_file("main.st");
    }
    v.watches_node = true;
    v.node_token = true;
    v.projects.to_node = true;
    v.state.io_map = Some(sk.view.io_map.clone());
    v.state.io_map_node = true;
    let session = v.session.clone();
    let mut h = if on_monitor {
        // Harness::new, with the Monitor chosen before the first frame.
        let mut app = App::boxed();
        let mut r = ReviewView::new();
        r.state.session = session;
        app.review = Some(r);
        app.boxv = Some(v);
        app.chrome.msgs = false;
        app.open_monitor();
        let mut h = Harness {
            ctx: egui::Context::default(),
            app,
            time: 0.0,
            shapes: Vec::new(),
        };
        h.frame(vec![]);
        h.frame(vec![]);
        h
    } else {
        Harness::new(v, session)
    };
    let r = h.app.review.as_mut().unwrap();
    r.token_held = true;
    r.remote = Some("http://10.0.0.41:8088".into());
    steps(b, jar, sk, &mut h, 10);
    if let Made::New = made {
        h.press("bar file");
        h.press("file new");
        h.wait(0.2);
        assert!(
            h.app.chrome.rect("name").is_some(),
            "setup: the name is asked for"
        );
        h.bv().files_ui.input = name.into();
        h.press("name ok");
        steps(b, jar, sk, &mut h, 20);
        let o = h.bv().projects.open.as_ref().map(|o| o.name.clone());
        assert_eq!(o.as_deref(), Some(name), "setup: the new project is open");
    }
    steps(b, jar, sk, &mut h, 20);
    h.wait(0.3);
    h
}

/// The texts the last frame drew inside `area`.
fn texts_in(h: &Harness, area: Rect) -> Vec<String> {
    fn walk(s: &egui::Shape, area: Rect, out: &mut Vec<String>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, out)),
            egui::Shape::Text(t) if area.expand(2.0).contains(t.visual_bounding_rect().center()) => {
                out.push(t.galley.text().to_string());
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, area, &mut out);
    }
    out
}

/// What the canvas (the diagram's area) drew, upper-cased.
fn canvas_text(h: &Harness) -> String {
    texts_in(h, h.app.chrome.diagram).join("\n").to_uppercase()
}

/// The mismatch line's text, if it is on screen.
fn mismatch(h: &Harness) -> Option<String> {
    h.app.chrome.rect(MISMATCH).map(|_| text_in(h, MISMATCH))
}

fn asking(h: &Harness) -> bool {
    h.app.chrome.rect(ASK).is_some()
}

/// Whether `text` says "agent" or "Agent" as a word.
fn says_agent(text: &str) -> bool {
    text.split_whitespace().any(|w| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .eq_ignore_ascii_case("agent")
    })
}

/// What the page put to the Help tab: each question.
fn help_questions(h: &Harness) -> Vec<String> {
    h.app
        .boxv
        .as_ref()
        .unwrap()
        .help_sent
        .iter()
        .map(|r| {
            let j: Json = serde_json::from_str(&r.body).unwrap();
            j["question"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

/// Presses the toolbar's Run (Stop while running) and carries out what
/// that sends.
fn press_run(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    h.press("run");
    steps(b, jar, sk, h, 5);
    h.wait(0.2);
}

/// The page with `first_time` on [`PROJ`], the Skipper on [`OLD`] in
/// `state`, Run pressed: the question is up and nothing was run.
fn asked(b: &Bench, jar: &Jar, state: State) -> (Harness, Skipper) {
    let mut sk = Skipper::new(Some(("main", OLD, state)), "");
    let mut h = skipper_page(b, jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert!(h.app.chrome.rect("run").is_some(), "setup: Run is on the toolbar");
    press_run(b, jar, &mut sk, &mut h);
    assert_eq!(
        sk.controls(),
        Vec::<(String, String)>::new(),
        "Run on a mismatch sends nothing before it is answered"
    );
    assert!(
        asking(&h),
        "Run on a mismatch asks first ({ASK}); on screen: {:?}",
        h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
    (h, sk)
}

// ---- A. the canvas shows what the Skipper runs ----

#[test]
fn a_skipper_running_another_program_shows_that_program_under_a_line_naming_the_project() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
    let h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    let canvas = canvas_text(&h);
    assert!(
        canvas.contains("MOTOR_RUN"),
        "the canvas draws the program the Skipper runs: {canvas:?}"
    );
    let line = mismatch(&h).unwrap_or_else(|| {
        panic!("no {MISMATCH} line on the canvas while the Skipper runs another program; canvas: {canvas:?}")
    });
    assert!(
        line.contains("different program") && line.contains("first_time"),
        "the line says the Skipper runs a different program and names first_time: {line:?}"
    );
    assert!(
        h.app.chrome.diagram.contains_rect(h.rect(MISMATCH)),
        "the line is on the canvas"
    );
    assert!(!h.drew("has not run yet"), "the Skipper runs something");
}

#[test]
fn a_new_project_beside_a_skipper_running_another_program_shows_what_runs_not_has_not_run_yet() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
    let h = skipper_page(&b, &jar, &mut sk, &Made::New);
    assert!(
        !h.drew("has not run yet"),
        "the Skipper runs a program: \"has not run yet\" is said only when it runs nothing (waiting: {:?})",
        h.app.boxv.as_ref().unwrap().waiting()
    );
    let canvas = canvas_text(&h);
    assert!(
        canvas.contains("MOTOR_RUN"),
        "the canvas draws the program the Skipper runs: {canvas:?}"
    );
    let line = mismatch(&h).unwrap_or_else(|| panic!("no {MISMATCH} line; canvas: {canvas:?}"));
    assert!(line.contains("first_time"), "{line:?}");
}

#[test]
fn a_skipper_running_nothing_says_the_new_project_has_not_run_yet() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(None, "");
    let h = skipper_page(&b, &jar, &mut sk, &Made::New);
    assert!(
        h.drew("first_time has not run yet. Deploy it to see it here."),
        "nothing runs on the Skipper: {:?}",
        h.app.boxv.as_ref().unwrap().waiting()
    );
    assert_eq!(mismatch(&h), None, "nothing runs, so nothing differs");
}

#[test]
fn the_same_program_up_to_surrounding_whitespace_is_no_mismatch() {
    let b = Bench::new();
    let jar = Jar::default();
    let padded = format!("\n\n  {PROJ}\n\n   \n");
    let mut sk = Skipper::new(Some(("main", &padded, State::Running)), "");
    let h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert!(canvas_text(&h).contains("LAMP"), "the program is drawn");
    assert_eq!(mismatch(&h), None, "the same program");
}

/// One changed token is a different program.
#[test]
fn a_program_one_token_apart_is_a_mismatch() {
    let b = Bench::new();
    let jar = Jar::default();
    let near = PROJ.replace("lamp := di_00;", "lamp := NOT di_00;");
    let mut sk = Skipper::new(Some(("main", &near, State::Running)), "");
    let h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert!(
        mismatch(&h).is_some_and(|l| l.contains("first_time")),
        "NOT di_00 against di_00 differs; canvas: {:?}",
        canvas_text(&h)
    );
}

/// Hostile: a Skipper module with an empty source beside a project whose
/// program is only whitespace. They are the same up to whitespace; the
/// page neither calls it a mismatch nor falls over.
#[test]
fn an_empty_skipper_source_beside_a_whitespace_program_is_no_mismatch() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", "", State::Running)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", " \n\t\n  ")]));
    h.wait(0.3);
    assert_eq!(mismatch(&h), None, "empty and blank are the same program");
}

/// Hostile: a huge program on the Skipper. The line stays one short line
/// (not the source), and Run still asks.
#[test]
fn a_huge_skipper_program_gets_one_short_line_and_run_still_asks() {
    use std::fmt::Write as _;
    let mut huge = String::from("PROGRAM main\nVAR_INPUT\n  di_00 : BOOL;\nEND_VAR\nVAR\n");
    for k in 0..1500 {
        let _ = writeln!(huge, "  x{k} : BOOL;");
    }
    huge.push_str("END_VAR\n");
    for k in 0..1500 {
        let _ = writeln!(huge, "x{k} := di_00;");
    }
    huge.push_str("END_PROGRAM\n");
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", &huge, State::Stopped)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    let line = mismatch(&h).unwrap_or_else(|| panic!("no {MISMATCH} line for a huge program"));
    assert!(
        line.chars().count() < 300,
        "one short line: {} chars",
        line.chars().count()
    );
    assert!(!line.contains("x1499"), "the line is not the source");
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.runs(), 0, "nothing run");
    assert!(asking(&h), "Run asks");
}

/// The Skipper's module need not be called `main`: it is its source that
/// is compared, and the question and the run name the module it has.
#[test]
fn a_skipper_module_not_named_main_is_compared_by_its_source_and_run_by_its_name() {
    let b = Bench::new();
    let jar = Jar::default();
    let drive = OLD.replace("PROGRAM main", "PROGRAM drive");
    let mut sk = Skipper::new(Some(("drive", &drive, State::Stopped)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert!(mismatch(&h).is_some(), "drive differs from first_time's main");
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.runs(), 0);
    assert!(asking(&h), "Run asks");
    let q = text_in(&h, ASK);
    assert!(
        q.contains("drive") && q.contains("first_time"),
        "names both: {q:?}"
    );
    h.press(ASK_ANYWAY);
    steps(&b, &jar, &mut sk, &mut h, 5);
    assert_eq!(sk.controls(), [("drive".to_string(), "run".to_string())]);
}

// ---- B. Run on a mismatch asks first ----

#[test]
fn run_on_a_mismatch_asks_naming_both_and_cancel_sends_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = asked(&b, &jar, State::Stopped);
    let q = text_in(&h, ASK);
    assert!(
        q.contains("first_time") && q.contains("main"),
        "the question names the project and the Skipper's program: {q:?}"
    );
    for k in [ASK_DEPLOY, ASK_ANYWAY, ASK_CANCEL] {
        assert!(h.app.chrome.rect(k).is_some(), "{k} on the question");
    }
    assert!(!says_agent(&q), "{q:?}");
    h.press(ASK_CANCEL);
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    assert!(!asking(&h), "Cancel closes the question");
    assert_eq!(
        sk.controls(),
        Vec::<(String, String)>::new(),
        "Cancel runs nothing"
    );
    assert_eq!(sk.deploys(), 0, "and deploys nothing");
    assert_eq!(h.bv().projects.deploy, Deploy::Idle, "no deploy started");
    assert!(h.app.chrome.rect("deploy sheet").is_none(), "no deploy sheet");
    assert_eq!(sk.view.module.as_ref().unwrap().state, State::Stopped);
}

#[test]
fn run_anyway_sends_one_run_of_what_the_skipper_has() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = asked(&b, &jar, State::Stopped);
    h.press(ASK_ANYWAY);
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    assert!(!asking(&h), "the question closes");
    assert_eq!(
        sk.controls(),
        [("main".to_string(), "run".to_string())],
        "one run, of the Skipper's module"
    );
    assert_eq!(sk.deploys(), 0, "nothing deployed");
    assert_eq!(
        sk.view.module.as_ref().unwrap().source,
        OLD,
        "the Skipper runs what it had"
    );
}

#[test]
fn deploy_on_the_question_starts_the_projects_deploy_and_runs_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = asked(&b, &jar, State::Stopped);
    assert_eq!(h.bv().projects.deploy, Deploy::Idle, "setup: no deploy yet");
    h.press(ASK_DEPLOY);
    steps(&b, &jar, &mut sk, &mut h, 3);
    h.wait(0.2);
    assert!(!asking(&h), "the question closes");
    assert_eq!(sk.runs(), 0, "Deploy runs nothing old");
    let started = h.app.chrome.rect("deploy sheet").is_some() || h.bv().projects.deploy != Deploy::Idle;
    assert!(
        started,
        "the project's deploy started as Deploy starts it: {:?}",
        h.bv().projects.deploy
    );
}

/// The toolbar's key: Space on a box (docs/help/keyboard.md) asks "Start
/// the machine?"; on a mismatch, confirming that still runs nothing until
/// the mismatch question is answered, and Enter there is no "run anyway".
#[test]
fn space_on_a_mismatch_asks_before_it_runs_and_enter_does_not_run_anyway() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Stopped)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    space(&mut h);
    steps(&b, &jar, &mut sk, &mut h, 3);
    if h.drew("Start the machine?") {
        h.key(egui::Key::Enter);
        h.wait(0.2);
        steps(&b, &jar, &mut sk, &mut h, 3);
    }
    assert_eq!(
        sk.runs(),
        0,
        "Space on a mismatch runs nothing before it is answered"
    );
    assert!(asking(&h), "Space on a mismatch asks the mismatch question");
    h.key(egui::Key::Enter);
    h.wait(0.2);
    steps(&b, &jar, &mut sk, &mut h, 3);
    assert_eq!(sk.runs(), 0, "Enter is not run anyway");
}

#[test]
fn stop_on_a_mismatch_is_sent_at_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.controls(),
        [("main".to_string(), "stop".to_string())],
        "Stop is never asked"
    );
    assert!(!asking(&h), "no question for a stop");
}

#[test]
fn run_with_the_same_program_is_sent_at_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.controls(), [("main".to_string(), "run".to_string())]);
    assert!(!asking(&h), "the same program: no question");
}

/// The Skipper's program changes while the question is up (another screen
/// deployed): "run anyway" still runs, once, and nothing falls over; so
/// does the module going away.
#[test]
fn the_skippers_program_changing_while_asked_still_runs_once_on_run_anyway() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = asked(&b, &jar, State::Stopped);
    // Another screen deploys over it; the page hears of it only by asking.
    sk.module().source = OLD.replace("motor_run := di_00;", "motor_run := NOT di_00;");
    h.wait(0.2);
    steps(&b, &jar, &mut sk, &mut h, 3);
    if asking(&h) {
        h.press(ASK_ANYWAY);
    }
    steps(&b, &jar, &mut sk, &mut h, 5);
    assert!(sk.runs() <= 1, "at most one run: {:?}", sk.controls());
    assert_eq!(sk.runs(), 1, "run anyway still runs: {:?}", sk.controls());

    // The module gone while asked: no crash, and no run of nothing twice.
    // A box of its own: the first half made its projects on that one.
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = asked(&b, &jar, State::Stopped);
    sk.view.module = None;
    steps(&b, &jar, &mut sk, &mut h, 3);
    h.wait(0.2);
    if asking(&h) {
        h.press(ASK_ANYWAY);
    }
    steps(&b, &jar, &mut sk, &mut h, 5);
    assert!(sk.runs() <= 1, "{:?}", sk.controls());
}

/// Run sent with the programs the same, and the Skipper's program changes
/// (another screen deployed) before the run's answer comes: one run, no
/// crash. Stopped again, Run reads it afresh and asks, and the line shows.
#[test]
fn a_run_sent_on_a_match_survives_the_skipper_changing_before_its_answer() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    sk.hold_controls = true;
    press_run(&b, &jar, &mut sk, &mut h);
    assert!(
        sk.held_controls.iter().any(|q| q.url == "/api/modules/main/run"),
        "setup: the run is on its way: {:?}",
        sk.held_controls
    );
    sk.module().source = OLD.into();
    release_controls(&b, &jar, &mut sk, &mut h);
    h.wait(0.2);
    assert_eq!(sk.runs(), 1, "{:?}", sk.controls());

    // Stopped from elsewhere: the next Run reads what the Skipper has.
    sk.module().state = State::Stopped;
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.runs(),
        1,
        "the changed program is not run unasked: {:?}",
        sk.controls()
    );
    assert!(asking(&h), "Run asks: the Skipper runs another program now");
    assert!(
        mismatch(&h).is_some_and(|l| l.contains("first_time")),
        "the line shows once the page has read it"
    );
}

// ---- C. a refused deploy stays in front of the user ----

/// A deploy the page refuses before anything reaches the Skipper. It was
/// the recording's refusal (the project's `di_00` is the Skipper's
/// `iologik_e1213_di_00`) until the project's names won on the same
/// channel (owner's decision, 2026-11-29, PR #684), which deploys that
/// project; a channel the E1213's profile lacks is refused the same way,
/// in words, before anything is sent. The page with that deploy refused.
fn refused(b: &Bench, jar: &Jar) -> (Harness, Skipper, String) {
    let main = "PROGRAM main\nVAR_INPUT\n  di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := di_00;\nEND_PROGRAM\n";
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), SKIPPER_E1213);
    let no_such_channel = no_such_channel();
    let files = [
        ("main.st", main),
        ("io.map", no_such_channel.as_str()),
        (
            "moxa-iologik-e1213.device",
            include_str!("../../../../docs/devices/moxa-iologik-e1213.device"),
        ),
    ];
    let mut h = skipper_page(b, jar, &mut sk, &Made::With(&files));
    {
        let p = &mut h.bv().projects;
        p.node_map = Some(SKIPPER_E1213.into());
        p.found_hosts = vec![("cip=991:515:0x2a629eae".into(), "192.168.33.60".into())];
        p.deploy();
    }
    steps(b, jar, &mut sk, &mut h, 5);
    h.wait(0.3);
    let Deploy::Failed(why) = h.bv().projects.deploy.clone() else {
        panic!("setup: the deploy is refused: {:?}", h.bv().projects.deploy)
    };
    assert!(
        why.contains(REASON),
        "setup: the deploy is refused before the Skipper: {why}"
    );
    assert_eq!(sk.deploys(), 0, "setup: nothing reached the Skipper");
    (h, sk, why)
}

#[test]
fn a_refused_deploy_keeps_its_reason_on_the_canvas_by_the_line_with_what_now_and_help() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _sk, why) = refused(&b, &jar);
    assert!(
        h.app.chrome.rect(REFUSED).is_some(),
        "the refusal ({REFUSED}) is on the canvas, not only in the log; on screen: {:?}",
        h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
    let shown = text_in(&h, REFUSED);
    assert!(shown.contains(REASON), "the reason: {shown:?}");
    assert!(
        h.app.chrome.rect(REFUSED_HELP).is_some(),
        "one button to open Help on it ({REFUSED_HELP})"
    );
    // What now: words of its own beside the reason and the button.
    let button = text_in(&h, REFUSED_HELP);
    let mut rest = shown.replace(&why, "");
    for l in button.lines().filter(|l| !l.trim().is_empty()) {
        rest = rest.replace(l, "");
    }
    let rest = rest.replace(REASON, "");
    assert!(
        rest.split_whitespace().count() >= 4,
        "a sentence on what to do now besides the reason: {rest:?} (all: {shown:?})"
    );
    assert!(!says_agent(&shown), "{shown:?}");
    // On the canvas, by the mismatch line.
    let canvas = h.app.chrome.diagram;
    let r = h.rect(REFUSED);
    assert!(canvas.contains_rect(r), "{r:?} on the canvas {canvas:?}");
    let line = h.rect(MISMATCH);
    let gap = (r.top() - line.bottom()).max(line.top() - r.bottom()).max(0.0);
    assert!(
        gap <= 100.0,
        "by the mismatch line: {gap} pt apart ({r:?}, {line:?})"
    );
    // Nothing opened by itself.
    assert!(
        !h.app.chrome.showing(crate::editor::Pane::Help),
        "Help did not open by itself"
    );
    assert!(help_questions(&h).is_empty(), "nothing was asked by itself");
    assert!(!asking(&h), "no question opened by itself");

    // It stays while time passes and the log scrolls.
    for k in 0..40 {
        let t = h.time;
        h.bv().log.info(t, format!("line {k}"));
    }
    h.wait(2.0);
    assert!(h.app.chrome.rect(REFUSED).is_some(), "the reason stays");

    // The button opens Help on that problem.
    h.press(REFUSED_HELP);
    h.wait(0.2);
    assert!(h.app.chrome.showing(crate::editor::Pane::Help), "Help is open");
    let q = help_questions(&h);
    assert_eq!(q.len(), 1, "one question: {q:?}");
    assert!(q[0].contains(REASON), "about the refusal: {q:?}");
    let v = h.app.boxv.as_ref().unwrap();
    assert!(v.chat_sent.is_empty(), "nothing to Describe");
}

#[test]
fn the_refusal_on_the_canvas_clears_when_a_deploy_succeeds() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _sk, _) = refused(&b, &jar);
    assert!(h.app.chrome.rect(REFUSED).is_some(), "shown while refused");
    h.bv().projects.deploy = Deploy::Done("first_time is running.".into());
    h.wait(0.3);
    assert!(
        h.app.chrome.rect(REFUSED).is_none(),
        "a deploy that went through clears it"
    );
}

#[test]
fn the_refusal_on_the_canvas_clears_when_another_project_opens() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk, _) = refused(&b, &jar);
    assert!(h.app.chrome.rect(REFUSED).is_some(), "shown while refused");
    h.bv().projects.open_project("other");
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.3);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
        Some("other"),
        "setup: other is open"
    );
    assert!(
        h.app.chrome.rect(REFUSED).is_none(),
        "another project's page has no refusal of first_time's"
    );
}

// ---- D. Describe's refusals offer the same ----

#[test]
fn a_describe_refusal_offers_what_now_and_help_and_opens_nothing_by_itself() {
    use crate::instruct::{Kind, Outcome};
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Running)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    let mut o = Outcome::new(Kind::Refused, "Not changed:");
    o.problems = vec!["the change switches horn, which the instruction did not name".into()];
    h.bv().instruct.outcome = Some(o);
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("agent result").is_some(),
        "setup: the refusal is shown"
    );
    assert!(
        h.app.chrome.rect(DESCRIBE_REFUSED_HELP).is_some(),
        "the refusal on Describe offers Help ({DESCRIBE_REFUSED_HELP}); on screen: {:?}",
        h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
    assert!(
        !h.app.chrome.showing(crate::editor::Pane::Help),
        "nothing opened by itself"
    );
    assert!(help_questions(&h).is_empty(), "nothing asked by itself");
    h.press(DESCRIBE_REFUSED_HELP);
    h.wait(0.2);
    assert!(h.app.chrome.showing(crate::editor::Pane::Help), "Help is open");
    let q = help_questions(&h);
    assert_eq!(q.len(), 1, "one question: {q:?}");
    assert!(q[0].contains("horn"), "about the refusal: {q:?}");
    assert!(
        h.app.boxv.as_ref().unwrap().chat_sent.is_empty(),
        "nothing to Describe"
    );
}

// ---- the panels keep their width ----

/// CLAUDE.md: new panel content is laid out at the panels' default widths.
/// The line, the refusal and the question leave both panels as they were,
/// sit inside the window, and the question's buttons do not overlap.
#[test]
fn the_line_the_refusal_and_the_question_leave_the_panels_their_width() {
    // The widths with nothing new on screen: a page whose project is
    // what the Skipper runs, the Io tab docked right.
    let (left, right) = {
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", PROJ, State::Running)), "");
        let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
        h.app.chrome.dock(crate::editor::Pane::Io, true);
        h.wait(0.3);
        assert_eq!(mismatch(&h), None, "setup: the same program");
        (h.rect("left"), h.rect("right"))
    };
    let held = |h: &Harness, what: &str| {
        let l = h.rect("left").right() - left.right();
        let r = right.left() - h.rect("right").left();
        assert!((-0.5..=8.0).contains(&l), "with {what} the left pane grew {l} pt");
        assert!(
            (-0.5..=8.0).contains(&r),
            "with {what} the right panel grew {r} pt"
        );
    };
    // The mismatch line: the Skipper runs another program.
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk, _) = refused(&b, &jar);
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.bv().projects.deploy = Deploy::Idle;
    sk.module().state = State::Stopped;
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.3);
    assert!(mismatch(&h).is_some(), "the line");
    held(&h, "the line");
    // And the refusal under it.
    h.bv().projects.deploy = Deploy::Failed(
        "Not deployed: di_00 is the Skipper's iologik_e1213_di_00 (the same channel): use iologik_e1213_di_00, not di_00, in the program, or rename the Skipper's point; a long reason that must wrap and not widen anything at all".into(),
    );
    h.wait(0.3);
    assert!(h.app.chrome.rect(REFUSED).is_some(), "the refusal");
    held(&h, "the refusal");
    let canvas = h.app.chrome.diagram;
    for k in [MISMATCH, REFUSED, REFUSED_HELP] {
        assert!(canvas.contains_rect(h.rect(k)), "{k} inside the canvas");
    }
    // And the question.
    press_run(&b, &jar, &mut sk, &mut h);
    assert!(asking(&h), "the question");
    held(&h, "the question");
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0));
    let buttons: Vec<Rect> = [ASK_DEPLOY, ASK_ANYWAY, ASK_CANCEL]
        .iter()
        .map(|k| h.rect(k))
        .collect();
    for (k, r) in [ASK_DEPLOY, ASK_ANYWAY, ASK_CANCEL].iter().zip(&buttons) {
        assert!(screen.contains_rect(*r), "{k} inside the window: {r:?}");
        assert!(r.height() >= 20.0, "{k} is a target: {r:?}");
    }
    for i in 0..buttons.len() {
        for j in i + 1..buttons.len() {
            assert!(
                !buttons[i].shrink(1.0).intersects(buttons[j].shrink(1.0)),
                "the question's buttons overlap: {:?} {:?}",
                buttons[i],
                buttons[j]
            );
        }
    }
    let line = mismatch(&h).unwrap_or_default();
    assert!(!says_agent(&line), "{line:?}");
}

// ---- F. Run fails closed while the page cannot tell (2026-11-29) ----

/// The Skipper's module stopped, the page unable to confirm it runs the
/// open project's program (`case`): Run asks with the same question and
/// sends nothing, Cancel sends nothing; once running, Stop goes at once.
/// `equal`: what the page will find once it can tell is the project's own
/// program, so no "different program" line may show meanwhile. `slow`:
/// the Skipper answers no read, so the question comes only once the
/// page's wait for the answer runs out, seconds after the press.
fn fails_closed(
    b: &Bench,
    jar: &Jar,
    sk: &mut Skipper,
    h: &mut Harness,
    case: &str,
    equal: bool,
    slow: bool,
) {
    assert_eq!(
        sk.view.module.as_ref().map(|m| m.state.clone()),
        Some(State::Stopped),
        "setup: {case}: the Skipper's module is stopped"
    );
    let before = sk.controls().len();
    press_run(b, jar, sk, h);
    if slow {
        asks_only_after_the_wait(b, jar, sk, h, case);
    }
    assert_eq!(
        sk.controls()[before..].to_vec(),
        Vec::<(String, String)>::new(),
        "{case}: Run sends nothing while the page cannot confirm the Skipper runs first_time's program"
    );
    assert!(
        asking(h),
        "{case}: Run asks ({ASK}) as on a mismatch; on screen: {:?}",
        h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
    for k in [ASK_DEPLOY, ASK_ANYWAY, ASK_CANCEL] {
        assert!(h.app.chrome.rect(k).is_some(), "{case}: {k} on the question");
    }
    let q = text_in(h, ASK);
    assert!(
        q.contains("first_time"),
        "{case}: the question names the project: {q:?}"
    );
    if equal {
        assert_eq!(
            mismatch(h),
            None,
            "{case}: no \"different program\" line while the page cannot tell"
        );
    }
    h.press(ASK_CANCEL);
    steps(b, jar, sk, h, 3);
    h.wait(0.2);
    assert!(!asking(h), "{case}: Cancel closes it");
    assert_eq!(sk.controls().len(), before, "{case}: Cancel sends nothing");

    // Running: Stop is never asked.
    sk.module().state = State::Running;
    steps(b, jar, sk, h, 3);
    h.wait(0.2);
    press_run(b, jar, sk, h);
    assert_eq!(
        sk.controls()[before..].to_vec(),
        [("main".to_string(), "stop".to_string())],
        "{case}: Stop is sent at once"
    );
    assert!(!asking(h), "{case}: no question for a stop");
    steps(b, jar, sk, h, 3);
    h.wait(0.2);
}

/// Run (or Space) was just pressed and the Skipper answers no read: no
/// question for at least a second, as a slow link's answer may still
/// come; then, within the page's wait, the question.
fn asks_only_after_the_wait(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, case: &str) {
    let pressed = h.time;
    while h.time - pressed < 1.0 {
        h.wait(0.1);
        step(b, jar, sk, h);
        assert!(
            !asking(h),
            "{case}: asked {:.2} s after the press, before a slow Skipper's answer could come",
            h.time - pressed
        );
    }
    wait_for_question(b, jar, sk, h, case);
}

/// Page time passes (the Skipper's reads still unanswered) until the
/// question is up; at most [`QUESTION_BY`] seconds.
fn wait_for_question(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, case: &str) {
    let from = h.time;
    while !asking(h) {
        assert!(
            h.time - from < QUESTION_BY,
            "{case}: no question {QUESTION_BY} s after the press with no answer from the Skipper"
        );
        h.wait(0.25);
        step(b, jar, sk, h);
    }
}

/// Case 1: a file of the open project has not loaded yet (the page was
/// opening it), though the Skipper runs exactly that program. Once the
/// file is in, Run goes at once.
#[test]
fn run_asks_while_a_file_of_the_open_project_has_not_loaded() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    h.bv().projects.open_project("other");
    steps(&b, &jar, &mut sk, &mut h, 10);
    sk.hold_files = true;
    h.bv().projects.open_project("first_time");
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.2);
    {
        let o = h.bv().projects.open.as_ref();
        assert_eq!(
            o.map(|o| o.name.as_str()),
            Some("first_time"),
            "setup: first_time open"
        );
        assert!(
            o.is_some_and(|o| o.bufs.is_empty() || o.bufs.values().any(|f| !f.loaded)),
            "setup: a file of first_time has not loaded"
        );
    }
    assert!(!sk.held.is_empty(), "setup: the file reads are held");
    fails_closed(&b, &jar, &mut sk, &mut h, "a file not loaded", true, false);

    release(&b, &jar, &mut sk, &mut h);
    h.wait(0.2);
    assert!(
        h.bv()
            .projects
            .open
            .as_ref()
            .is_some_and(|o| o.bufs.values().all(|f| f.loaded)),
        "setup: every file loaded"
    );
    let before = sk.controls().len();
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.controls()[before..].to_vec(),
        [("main".to_string(), "run".to_string())],
        "both known and the same: Run is sent at once"
    );
    assert!(!asking(&h));
    assert!(
        first_time_lines(&sk).is_empty(),
        "no mismatch line at any step: {:?}",
        first_time_lines(&sk)
    );
}

/// Case 2: the Skipper's module is listed but its source has not been
/// read. Space asks too. Once the source is in and is the project's, Run
/// goes at once.
#[test]
fn run_asks_while_the_skippers_source_has_not_been_read() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    sk.hold_source = true;
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    {
        let s = &h.bv().state;
        assert!(!s.modules.is_empty(), "setup: the Skipper lists its module");
        assert!(s.lowered.is_none(), "setup: its source is not read");
    }
    fails_closed(&b, &jar, &mut sk, &mut h, "the source not read", true, true);

    // Space, the toolbar's key, asks the same.
    space(&mut h);
    steps(&b, &jar, &mut sk, &mut h, 3);
    if h.drew("Start the machine?") {
        h.key(egui::Key::Enter);
        h.wait(0.2);
        steps(&b, &jar, &mut sk, &mut h, 3);
    }
    asks_only_after_the_wait(&b, &jar, &mut sk, &mut h, "Space");
    assert_eq!(sk.runs(), 0, "Space runs nothing while the page cannot tell");
    assert!(asking(&h), "Space asks");
    h.press(ASK_CANCEL);
    steps(&b, &jar, &mut sk, &mut h, 3);
    h.wait(0.2);
    assert_eq!(sk.runs(), 0);

    // The Skipper answers again; the page never got that source, and Run
    // reads it afresh.
    sk.hold_source = false;
    sk.held_reads.clear();
    let before = sk.controls().len();
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.controls()[before..].to_vec(),
        [("main".to_string(), "run".to_string())],
        "both known and the same: Run is sent at once"
    );
    assert!(!asking(&h));
    assert!(
        first_time_lines(&sk).is_empty(),
        "no mismatch line at any step: {:?}",
        first_time_lines(&sk)
    );
}

/// Case 3: the Skipper's source will not lower on the page (here the
/// project holds the very same text): the page cannot confirm what runs.
#[test]
fn run_asks_while_the_skippers_source_will_not_lower_on_the_page() {
    const BROKEN: &str = "PROGRAM main\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := ;\nEND_PROGRAM\n";
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", BROKEN, State::Stopped)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", BROKEN)]));
    {
        let s = &h.bv().state;
        assert!(!s.modules.is_empty(), "setup: the Skipper lists its module");
        assert!(
            s.lowered.is_none(),
            "setup: the source did not lower: {:?}",
            s.problem
        );
    }
    fails_closed(
        &b,
        &jar,
        &mut sk,
        &mut h,
        "the source will not lower",
        false,
        false,
    );
}

/// An ordinary load where the two turn out the same: no mismatch line at
/// any step, and Run goes at once (a project made with the page, and a
/// new project from File › New beside a Skipper running the starter).
#[test]
fn an_ordinary_load_of_the_same_program_never_shows_a_mismatch_line_and_run_goes_at_once() {
    for (way, made, src, list) in [
        (
            "a project made with the page",
            Made::With(&[("main.st", PROJ)]),
            PROJ,
            projs_list(),
        ),
        // It has no ports, so its list is an empty one.
        (
            "File › New project",
            Made::New,
            crate::sim_projects::STARTER,
            String::new(),
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", src, State::Stopped)), &list);
        let mut h = skipper_page(&b, &jar, &mut sk, &made);
        assert!(
            first_time_lines(&sk).is_empty(),
            "{way}: no mismatch line during the load: {:?}",
            first_time_lines(&sk)
        );
        assert_eq!(mismatch(&h), None, "{way}");
        press_run(&b, &jar, &mut sk, &mut h);
        assert_eq!(
            sk.controls(),
            [("main".to_string(), "run".to_string())],
            "{way}: loaded and the same: Run at once"
        );
        assert!(!asking(&h), "{way}");
    }
}

// ---- G. Run reads the Skipper's program afresh (review of PR #683) ----

/// `first_time` on [`PROJ`] and the Skipper on it too, stopped, the page
/// loaded: the two are the same. Then another screen (a tab, the CLI)
/// deploys `behind` over the Skipper's module under the same name; the
/// page is told nothing.
fn deployed_behind(b: &Bench, jar: &Jar, behind: &str) -> (Harness, Skipper) {
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    let mut h = skipper_page(b, jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert_eq!(mismatch(&h), None, "setup: the same program at first");
    sk.module().source = behind.into();
    steps(b, jar, &mut sk, &mut h, 10);
    h.wait(0.2);
    (h, sk)
}

/// Run pressed with the Skipper's source reads held: what the page sent
/// before any answer came.
fn press_run_unanswered(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    sk.hold_source = true;
    let reads = sk.source_reads.len();
    press_run(b, jar, sk, h);
    assert_eq!(sk.runs(), 0, "no run is sent before the fresh read is answered");
    assert!(
        sk.source_reads[reads..].iter().any(|m| m == "main"),
        "Run reads the Skipper's program afresh: reads after the press {:?}",
        &sk.source_reads[reads..]
    );
}

/// The hole the review found: the page judged "the same" on a copy it
/// never read again, and Run started what another screen deployed.
#[test]
fn run_reads_the_skippers_program_afresh_and_asks_when_another_screen_deployed_over_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, OLD);
    press_run_unanswered(&b, &jar, &mut sk, &mut h);
    release_reads(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.runs(), 0, "the fresh answer differs: nothing run");
    assert!(asking(&h), "the fresh answer differs: Run asks");
    assert!(
        mismatch(&h).is_some_and(|l| l.contains("first_time")),
        "and the mismatch line shows: {:?}",
        mismatch(&h)
    );
    h.press(ASK_ANYWAY);
    steps(&b, &jar, &mut sk, &mut h, 5);
    assert_eq!(sk.controls(), [("main".to_string(), "run".to_string())]);
}

#[test]
fn run_after_a_fresh_read_that_matches_sends_exactly_one_run() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, &format!("\n{PROJ}\n"));
    press_run_unanswered(&b, &jar, &mut sk, &mut h);
    release_reads(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.controls(),
        [("main".to_string(), "run".to_string())],
        "the fresh answer is the project's program: one run"
    );
    assert!(!asking(&h));
}

/// Stop needs no read: it goes at once while the Skipper answers no read.
#[test]
fn stop_is_sent_at_once_with_the_skippers_reads_unanswered() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, OLD);
    sk.module().state = State::Running;
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    sk.hold_source = true;
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.controls(),
        [("main".to_string(), "stop".to_string())],
        "Stop goes at once"
    );
    assert!(!asking(&h));
}

/// The fresh read fails, or brings a source the page cannot lower (a
/// broken program, `PLCopen` XML): the question in its "could not confirm"
/// form, nothing run, never "the same" from the copy read at load.
#[test]
fn a_fresh_read_that_fails_or_will_not_lower_asks_and_never_judges_the_old_copy_the_same() {
    let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<project xmlns=\"http://www.plcopen.org/xml/tc6_0201\"><types><pous/></types></project>\n";
    let broken = "PROGRAM main\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := ;\nEND_PROGRAM\n";
    for (case, behind, fail) in [
        ("an error", PROJ, true),
        ("a source that will not lower", broken, false),
        ("PLCopen XML", xml, false),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = deployed_behind(&b, &jar, behind);
        sk.fail_source = fail;
        press_run(&b, &jar, &mut sk, &mut h);
        assert_eq!(sk.runs(), 0, "{case}: nothing run");
        assert!(asking(&h), "{case}: Run asks");
        let q = text_in(&h, ASK);
        assert!(
            !q.contains("different program"),
            "{case}: the page could not confirm, it does not know it differs: {q:?}"
        );
    }
}

/// The fresh read never answers and Run is pressed again meanwhile: at
/// most one question, no run.
#[test]
fn a_fresh_read_that_never_answers_with_run_pressed_twice_runs_nothing_and_asks_at_most_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
    press_run_unanswered(&b, &jar, &mut sk, &mut h);
    press_run(&b, &jar, &mut sk, &mut h);
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(1.0);
    assert_eq!(sk.runs(), 0, "{:?}", sk.controls());
    let questions = h.app.chrome.hits.iter().filter(|(k, _)| k == ASK).count();
    assert!(questions <= 1, "{questions} questions up");
}

/// The fresh answer comes after the person opened another project: no
/// run, no crash.
#[test]
fn a_fresh_answer_after_another_project_opened_runs_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
    press_run_unanswered(&b, &jar, &mut sk, &mut h);
    h.bv().projects.open_project("other");
    steps(&b, &jar, &mut sk, &mut h, 10);
    release_reads(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        sk.runs(),
        0,
        "an answer for first_time is no run for other: {:?}",
        sk.controls()
    );
}

/// The Skipper answers with another module list (its module renamed
/// behind the page): nothing is run unasked.
#[test]
fn a_skipper_whose_module_list_changed_behind_the_page_runs_nothing_unasked() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
    let m = sk.module();
    m.name = "drive".into();
    m.source = PROJ.replace("PROGRAM main", "PROGRAM drive");
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    press_run(&b, &jar, &mut sk, &mut h);
    steps(&b, &jar, &mut sk, &mut h, 5);
    assert_eq!(sk.runs(), 0, "{:?}", sk.controls());
}

/// The Monitor's Run and Space read afresh too.
#[test]
fn the_monitors_run_and_space_read_afresh_and_ask() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, OLD);
    h.app.open_monitor();
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.3);
    assert!(h.app.chrome.rect("run").is_some(), "setup: Run on the Monitor");
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.runs(), 0, "Monitor: {:?}", sk.controls());
    assert!(asking(&h), "Monitor: Run asks");
    h.press(ASK_CANCEL);
    steps(&b, &jar, &mut sk, &mut h, 3);

    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, OLD);
    space(&mut h);
    steps(&b, &jar, &mut sk, &mut h, 5);
    if h.drew("Start the machine?") {
        h.key(egui::Key::Enter);
        h.wait(0.2);
        steps(&b, &jar, &mut sk, &mut h, 5);
    }
    assert_eq!(sk.runs(), 0, "Space: {:?}", sk.controls());
    assert!(asking(&h), "Space: asks once it has read the change");
}

// ---- the refusal block says nothing false ----

/// A real deploy of `PROJ` with the I/O list `map` to a Skipper whose list
/// is [`MAP_NOW`], replayed on the box first; the Skipper, restarted if its
/// list was saved, refuses the program at the end. Whether it was saved.
fn refused_on_the_skipper(map: &str) -> (Harness, bool) {
    const MAP_NOW: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  di_00 bool drive in:0.0\nout lamp bool drive out:0.0\n";
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), MAP_NOW);
    sk.view.check = Some(Check::default());
    sk.refuse_program = true;
    let map = format!("{MAP_NOW}{map}");
    let mut h = skipper_page(
        &b,
        &jar,
        &mut sk,
        &Made::With(&[("main.st", PROJ), ("io.map", &map)]),
    );
    h.bv().projects.deploy();
    for _ in 0..120 {
        step(&b, &jar, &mut sk, &mut h);
        h.time += 0.5;
        if matches!(h.bv().projects.deploy, Deploy::Failed(_)) {
            break;
        }
    }
    assert!(
        matches!(&h.bv().projects.deploy, Deploy::Failed(w) if w.contains("5:9")),
        "setup: the Skipper refused the program: {:?}",
        h.bv().projects.deploy
    );
    let map_saved = sk.writes.iter().any(|(w, _)| matches!(w, Write::Save(_)));
    assert_eq!(
        sk.restarts,
        usize::from(map_saved),
        "setup: it restarts on a saved list"
    );
    h.wait(0.3);
    (h, map_saved)
}

/// The I/O list went first and the Skipper restarted on it; then the
/// program was refused. The block says the Skipper has the new I/O list
/// and does not say nothing changed.
#[test]
fn a_refusal_after_the_io_list_was_saved_does_not_say_the_skipper_runs_what_it_ran() {
    let (h, map_saved) =
        refused_on_the_skipper("device moxa modbus-tcp 192.168.33.60 unit=1\nin  di1 bool moxa di:0\n");
    assert!(
        map_saved,
        "setup: the I/O list was saved on the Skipper before the program"
    );
    let shown = text_in(&h, REFUSED).replace('\n', " ");
    let low = shown.to_lowercase();
    assert!(
        !low.contains("still runs what it ran") && !low.contains("nothing changed"),
        "the I/O list changed on the Skipper: the block may not say nothing did: {shown:?}"
    );
    assert!(shown.contains("I/O list"), "it names the I/O list: {shown:?}");
}

/// Nothing reached the Skipper before the refusal: no claim of a new I/O
/// list.
#[test]
fn a_refusal_with_nothing_sent_claims_no_new_io_list() {
    let (h, map_saved) = refused_on_the_skipper("");
    assert!(!map_saved, "setup: the same I/O list is not sent again");
    let shown = text_in(&h, REFUSED).replace('\n', " ");
    assert!(
        !shown.to_lowercase().contains("new i/o list"),
        "nothing was sent: {shown:?}"
    );
}

// ---- Describe's Ask Help only where Help is ----

/// The playground has no Help tab: its Describe refusal offers no Ask
/// Help, and moving to a box page in the same session opens none.
#[test]
fn a_describe_refusal_on_the_playground_offers_no_help_and_a_box_page_opens_none() {
    use crate::instruct::{Kind, Outcome};
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Running)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    // The same session on the playground.
    h.app.source = crate::app::Source::Sim;
    h.wait(0.3);
    assert!(h.app.sim.is_some(), "setup: the playground");
    let mut o = Outcome::new(Kind::Refused, "Not changed:");
    o.problems = vec!["the change switches horn, which the instruction did not name".into()];
    h.app.sim.as_mut().unwrap().instruct.outcome = Some(o);
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("agent result").is_some(),
        "setup: the refusal is shown"
    );
    assert!(
        h.app.chrome.rect(DESCRIBE_REFUSED_HELP).is_none(),
        "the playground has no Help tab: {DESCRIBE_REFUSED_HELP} is drawn there"
    );
    // Back to the box page: nothing opens or is asked by itself.
    h.app.source = crate::app::Source::Box;
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.5);
    assert!(
        !h.app.chrome.showing(crate::editor::Pane::Help),
        "Help did not open by itself on the box page"
    );
    assert!(help_questions(&h).is_empty(), "nothing was asked");
}

// ---- every module Run would start ----

/// A Skipper listing two modules (hostile: a Skipper runs one): `main` is
/// the project's program, `aux` is no part of it. Run starts nothing the
/// page has not confirmed or named in the question, and "run anyway"
/// starts exactly what the question named.
#[test]
fn run_covers_every_module_it_would_start_and_run_anyway_starts_only_what_was_named() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    let mut aux = sk.view.module.clone().unwrap();
    aux.name = "aux".into();
    aux.source = "PROGRAM aux\nVAR_OUTPUT\n  horn : BOOL;\nEND_VAR\nhorn := TRUE;\nEND_PROGRAM\n".into();
    sk.extra.push(aux);
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert_eq!(
        h.bv().state.modules.len(),
        2,
        "setup: the page lists both: {:?}",
        h.bv().state.modules.iter().map(|m| &m.name).collect::<Vec<_>>()
    );
    press_run(&b, &jar, &mut sk, &mut h);
    let started: Vec<String> = sk
        .controls()
        .into_iter()
        .filter(|(_, op)| op == "run")
        .map(|(m, _)| m)
        .collect();
    assert!(
        !started.iter().any(|m| m == "aux"),
        "aux is not the project's program and nobody was asked: it was started: {started:?}"
    );
    if asking(&h) {
        let q = text_in(&h, ASK);
        let before = sk.controls().len();
        h.press(ASK_ANYWAY);
        steps(&b, &jar, &mut sk, &mut h, 5);
        let ran: Vec<String> = sk.controls()[before..]
            .iter()
            .filter(|(_, op)| op == "run")
            .map(|(m, _)| m.clone())
            .collect();
        assert!(!ran.is_empty(), "run anyway runs");
        for m in &ran {
            assert!(
                q.contains(m.as_str()),
                "{m} started but the question did not name it: {q:?}"
            );
        }
    }
}

// ---- layout at laptop size, and the Monitor ----

/// One frame of `h` at `size`.
pub(super) fn frame_at(h: &mut Harness, size: Vec2) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        time: Some(h.time),
        ..Default::default()
    };
    h.time += 1.0 / 60.0;
    let Harness { ctx, app, .. } = h;
    let mut out = ctx.run_ui(input, |ui| app.show(ui));
    out.textures_delta.clear();
    h.shapes = out.shapes;
}

/// The run-control strip floating over the canvas: its glyphs' bounds.
fn strip(h: &Harness) -> Rect {
    ["run", "restart", "save", "upload", "download"]
        .iter()
        .filter_map(|k| h.app.chrome.rect(k))
        .fold(Rect::NOTHING, Rect::union)
}

/// 1280 x 800 with both side panels open: the line and the refusal's Ask
/// Help are whole, on the canvas, clear of the run-control strip, and the
/// panels keep their width.
#[test]
fn at_laptop_size_the_line_and_the_refusals_button_are_whole_and_clear_of_the_run_controls() {
    let size = Vec2::new(1280.0, 800.0);
    let settle = |h: &mut Harness| {
        for _ in 0..30 {
            frame_at(h, size);
        }
    };
    let (left, right) = {
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", PROJ, State::Running)), "");
        let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
        h.app.chrome.dock(crate::editor::Pane::Io, true);
        settle(&mut h);
        (h.rect("left"), h.rect("right"))
    };
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _sk, _) = refused(&b, &jar);
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    settle(&mut h);
    let canvas = h.app.chrome.diagram;
    assert!(
        canvas.width() <= 800.0,
        "setup: both panels open, the canvas {canvas:?}"
    );
    let window = Rect::from_min_size(Pos2::ZERO, size);
    let glyphs = strip(&h);
    assert!(glyphs.is_positive(), "setup: the run controls are drawn");
    for k in [MISMATCH, REFUSED, REFUSED_HELP] {
        let r = h.rect(k);
        assert!(window.contains_rect(r), "{k} inside the window: {r:?}");
        assert!(canvas.contains_rect(r), "{k} on the canvas {canvas:?}: {r:?}");
    }
    for k in [MISMATCH, REFUSED_HELP] {
        let r = h.rect(k);
        assert!(
            !r.intersects(glyphs),
            "{k} {r:?} is under the run-control strip {glyphs:?}"
        );
    }
    let l = h.rect("left").right() - left.right();
    let r = right.left() - h.rect("right").left();
    assert!((-0.5..=8.0).contains(&l), "the left pane grew {l} pt");
    assert!((-0.5..=8.0).contains(&r), "the right panel grew {r} pt");
}

/// The Monitor, whose Run is gated too, shows the line as the Editor does.
#[test]
fn the_monitor_shows_the_mismatch_line() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert!(mismatch(&h).is_some(), "setup: the line on the Editor");
    h.app.open_monitor();
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.3);
    assert!(
        mismatch(&h).is_some_and(|l| l.contains("first_time")),
        "the line on the Monitor; on screen: {:?}",
        h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
}

/// The Skipper's module has the project's name: the question still makes
/// sense ("running `first_time`, a different program from `first_time`"
/// does not).
#[test]
fn a_skipper_module_named_like_the_project_gets_a_question_that_makes_sense() {
    let b = Bench::new();
    let jar = Jar::default();
    let named = OLD.replace("PROGRAM main", "PROGRAM first_time");
    let mut sk = Skipper::new(Some(("first_time", &named, State::Stopped)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.runs(), 0);
    assert!(asking(&h), "Run asks");
    let q = text_in(&h, ASK).replace('\n', " ");
    assert!(q.contains("first_time"), "it names the project: {q:?}");
    assert!(
        !q.contains("running first_time, a different program from first_time"),
        "it reads as nonsense: {q:?}"
    );
}

// ---- round four: one press, its own answer, one wait ----

/// The positions in `held_reads` of the source reads sent as calls (the
/// ones a press sends), oldest first.
fn press_reads(sk: &Skipper) -> Vec<usize> {
    sk.held_reads
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, HeldRead::Call(_)))
        .map(|(k, _)| k)
        .collect()
}

/// Answers the held read at `k` now, with `src` as the module's source:
/// what the Skipper ran when that read reached it.
fn answer_read_with(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, k: usize, src: &str) {
    let mut m = sk.view.module.clone().expect("a module");
    m.source = src.into();
    let body = node::module_detail(&m).to_string();
    let (msgs, answers) = match sk.held_reads.remove(k) {
        HeldRead::Live(what) => (vec![Msg::Got(what, Ok(body))], Vec::new()),
        HeldRead::Call(q) => {
            sk.calls.push(q.clone());
            (
                Vec::new(),
                vec![(
                    q.call,
                    Answer {
                        status: 200,
                        retry_after: None,
                        body,
                    },
                )],
            )
        }
    };
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, answers, now);
    steps(b, jar, sk, h, 5);
    h.wait(0.2);
}

/// Press 1's read is slow; its wait runs out and the question says it
/// could not confirm; Cancel. Another screen deploys Q. Press 2. Press 1's
/// late answer (the old text, the project's) comes before press 2's: it
/// decides nothing, and press 2's own answer (Q) makes the question.
#[test]
fn a_late_answer_to_an_earlier_press_never_decides_a_later_one() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
    sk.hold_source = true;
    press_run(&b, &jar, &mut sk, &mut h);
    wait_for_question(&b, &jar, &mut sk, &mut h, "press 1");
    h.press(ASK_CANCEL);
    steps(&b, &jar, &mut sk, &mut h, 3);
    h.wait(0.2);
    let first = press_reads(&sk);
    assert!(!first.is_empty(), "setup: press 1 sent a read, still unanswered");
    sk.module().source = OLD.into();
    press_run(&b, &jar, &mut sk, &mut h);
    let both = press_reads(&sk);
    assert!(
        both.len() > first.len(),
        "press 2 sends a read of its own: held {:?}",
        both.len()
    );
    // Press 1's answer first: the old text, equal to the project.
    answer_read_with(&b, &jar, &mut sk, &mut h, first[0], PROJ);
    assert_eq!(
        sk.runs(),
        0,
        "press 1's late answer decided press 2 and started what the Skipper runs now: {:?}",
        sk.controls()
    );
    // Press 2's answer: what the Skipper runs now.
    let k = *press_reads(&sk).last().unwrap();
    answer_read_with(&b, &jar, &mut sk, &mut h, k, OLD);
    assert_eq!(sk.runs(), 0, "{:?}", sk.controls());
    assert!(asking(&h), "press 2's own answer differs: the question");
}

/// A read asked for while project `other` was open never counts for a
/// press made with `first_time` open.
#[test]
fn an_answer_asked_for_with_another_project_open_never_counts_for_a_later_press() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
    h.bv().projects.open_project("other");
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.2);
    sk.hold_source = true;
    press_run(&b, &jar, &mut sk, &mut h);
    wait_for_question(&b, &jar, &mut sk, &mut h, "press with other open");
    h.press(ASK_CANCEL);
    steps(&b, &jar, &mut sk, &mut h, 3);
    let first = press_reads(&sk);
    assert!(!first.is_empty(), "setup: the press with other open sent a read");
    h.bv().projects.open_project("first_time");
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.2);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
        Some("first_time"),
        "setup: first_time open"
    );
    sk.module().source = OLD.into();
    press_run(&b, &jar, &mut sk, &mut h);
    // The read asked with other open answers now, with first_time's text.
    answer_read_with(&b, &jar, &mut sk, &mut h, first[0], PROJ);
    assert_eq!(
        sk.runs(),
        0,
        "an answer asked for with other open decided a press made with first_time open: {:?}",
        sk.controls()
    );
    if let Some(&k) = press_reads(&sk).last() {
        answer_read_with(&b, &jar, &mut sk, &mut h, k, OLD);
    }
    assert_eq!(sk.runs(), 0, "{:?}", sk.controls());
}

/// A slow Skipper: the fresh answer comes a second after the press and is
/// the project's program. The run goes, with no question, whether the
/// page's own copy was the same or unknown.
#[test]
fn a_matching_answer_a_second_late_runs_with_no_question_even_when_the_pages_copy_was_unknown() {
    for unknown in [false, true] {
        let case = if unknown { "copy unknown" } else { "copy the same" };
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
        sk.hold_source = unknown;
        let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
        if unknown {
            assert!(h.bv().state.lowered.is_none(), "setup: {case}");
        } else {
            assert_eq!(mismatch(&h), None, "setup: {case}");
        }
        sk.hold_source = true;
        let pressed = h.time;
        press_run(&b, &jar, &mut sk, &mut h);
        while h.time - pressed < 1.0 {
            h.wait(0.1);
            step(&b, &jar, &mut sk, &mut h);
        }
        assert!(
            !asking(&h),
            "{case}: asked before a Skipper a second away could answer"
        );
        assert_eq!(sk.runs(), 0, "{case}: no run before the answer");
        let k = *press_reads(&sk)
            .last()
            .unwrap_or_else(|| panic!("{case}: the press sent a read"));
        answer_read_with(&b, &jar, &mut sk, &mut h, k, PROJ);
        assert_eq!(
            sk.controls(),
            [("main".to_string(), "run".to_string())],
            "{case}: the answer matches: one run"
        );
        assert!(!asking(&h), "{case}: no question");
    }
}

/// While the read is out the Run control says the page is checking, in
/// the Editor's toolbar and on the Monitor; a second press does nothing;
/// the note goes at the verdict.
#[test]
fn while_the_page_checks_the_run_control_says_so_on_the_editor_and_the_monitor() {
    for monitor in [false, true] {
        let place = if monitor { "Monitor" } else { "Editor" };
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
        if monitor {
            h.app.open_monitor();
            steps(&b, &jar, &mut sk, &mut h, 10);
            h.wait(0.3);
        }
        assert!(
            h.app.chrome.rect(CHECKING).is_none(),
            "{place}: nothing to check yet"
        );
        sk.hold_source = true;
        press_run(&b, &jar, &mut sk, &mut h);
        assert!(
            h.app.chrome.rect(CHECKING).is_some(),
            "{place}: the Run control shows the page is checking ({CHECKING}); on screen: {:?}",
            h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
        );
        let said = text_in(&h, CHECKING);
        assert!(!said.trim().is_empty(), "{place}: it says so in words");
        assert!(!says_agent(&said), "{place}: {said:?}");
        let reads = press_reads(&sk).len();
        press_run(&b, &jar, &mut sk, &mut h);
        assert_eq!(sk.runs(), 0, "{place}: a second press does nothing");
        assert!(!asking(&h), "{place}: nor asks");
        assert_eq!(press_reads(&sk).len(), reads, "{place}: nor reads again");
        let k = *press_reads(&sk).last().unwrap();
        answer_read_with(&b, &jar, &mut sk, &mut h, k, PROJ);
        assert_eq!(sk.runs(), 1, "{place}: the verdict: one run");
        assert!(
            h.app.chrome.rect(CHECKING).is_none(),
            "{place}: the note goes at the verdict"
        );
    }
}

/// One frame with no input events at all, at page time `h.time`: how long
/// the page asked to wait for the next one (`Duration::MAX`: until an
/// event, which here never comes).
fn idle_frame(h: &mut Harness) -> std::time::Duration {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0))),
        time: Some(h.time),
        ..Default::default()
    };
    let Harness { ctx, app, .. } = h;
    let mut out = ctx.run_ui(input, |ui| app.show(ui));
    out.textures_delta.clear();
    h.shapes = out.shapes;
    out.viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or(std::time::Duration::MAX, |v| v.repaint_delay)
}

/// After the press nothing happens: no pointer, no key, the values stream
/// silent, the Skipper silent. The page is drawn only when it asks to be
/// (its repaint delay, as the browser's event loop honours it), and the
/// question is still up when the wait runs out.
#[test]
fn the_verdict_comes_on_time_with_no_input_at_all() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = deployed_behind(&b, &jar, PROJ);
    sk.hold_source = true;
    h.press("run");
    steps(&b, &jar, &mut sk, &mut h, 2);
    assert_eq!(sk.runs(), 0, "setup: no run before the answer");
    let pressed = h.time;
    loop {
        let delay = idle_frame(&mut h);
        if asking(&h) {
            break;
        }
        assert!(
            delay != std::time::Duration::MAX,
            "the page asked for no repaint {:.2} s after the press, its read out and nothing decided",
            h.time - pressed
        );
        assert!(
            h.time - pressed < QUESTION_BY,
            "no question {QUESTION_BY} s after the press with no input"
        );
        h.time += delay.as_secs_f64().clamp(1.0 / 60.0, QUESTION_BY);
    }
    assert_eq!(sk.runs(), 0);
}

// ---- round five: layout (headless browser look at PR #683) ----

/// A name the box accepts, 37 characters.
const LONG_NAME: &str = "packaging_line_three_north_conveyor_b";

/// Each text the last frame drew inside the control `key`, with where.
pub(super) fn text_rects_in(h: &Harness, key: &str) -> Vec<(String, Rect)> {
    fn walk(s: &egui::Shape, area: Rect, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, out)),
            egui::Shape::Text(t) => {
                let r = t.visual_bounding_rect();
                if area.expand(2.0).contains(r.center()) && !t.galley.text().trim().is_empty() {
                    out.push((t.galley.text().to_string(), r));
                }
            }
            _ => {}
        }
    }
    let area = h.rect(key);
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, area, &mut out);
    }
    out
}

/// Where the last frame drew the first text containing `needle`.
fn text_rect(h: &Harness, needle: &str) -> Option<Rect> {
    fn walk(s: &egui::Shape, needle: &str) -> Option<Rect> {
        match s {
            egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
            egui::Shape::Text(t) if t.galley.text().contains(needle) => Some(t.visual_bounding_rect()),
            _ => None,
        }
    }
    h.shapes.iter().find_map(|c| walk(&c.shape, needle))
}

/// At 1400x860 and 1280x800, both side panels open, a 37-character
/// project name: the line and the refusal's text wrap short of the run
/// controls, as the forces banner does, and the panels keep their width.
#[test]
fn a_long_project_name_wraps_the_line_and_the_refusal_short_of_the_run_controls() {
    for size in [Vec2::new(1400.0, 860.0), Vec2::new(1280.0, 800.0)] {
        let settle = |h: &mut Harness| {
            for _ in 0..30 {
                frame_at(h, size);
            }
        };
        let (left, right) = {
            let b = Bench::new();
            let jar = Jar::default();
            let mut sk = Skipper::new(Some(("main", PROJ, State::Running)), "");
            let mut h = skipper_page_as(
                &b,
                &jar,
                &mut sk,
                &Made::With(&[("main.st", PROJ)]),
                LONG_NAME,
                false,
            );
            h.app.chrome.dock(crate::editor::Pane::Io, true);
            settle(&mut h);
            (h.rect("left"), h.rect("right"))
        };
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
        let mut h = skipper_page_as(
            &b,
            &jar,
            &mut sk,
            &Made::With(&[("main.st", PROJ)]),
            LONG_NAME,
            false,
        );
        h.app.chrome.dock(crate::editor::Pane::Io, true);
        h.bv().projects.deploy = Deploy::Failed(format!(
            "Not deployed: di_00 is the Skipper's iologik_e1213_di_00 (the same channel): use iologik_e1213_di_00, not di_00, in {LONG_NAME}'s program"
        ));
        settle(&mut h);
        let at = format!("{}x{}", size.x, size.y);
        let line = mismatch(&h).unwrap_or_else(|| panic!("{at}: setup: the line"));
        assert!(
            line.replace('\n', " ").contains(LONG_NAME),
            "{at}: the line names the whole project: {line:?}"
        );
        let glyphs = strip(&h);
        assert!(glyphs.is_positive(), "{at}: setup: the run controls are drawn");
        for key in [MISMATCH, REFUSED] {
            let texts = text_rects_in(&h, key);
            assert!(!texts.is_empty(), "{at}: {key} has text");
            for (t, r) in &texts {
                assert!(
                    !r.intersects(glyphs),
                    "{at}: {key}'s text {t:?} at {r:?} runs under the run controls {glyphs:?}"
                );
            }
        }
        let l = h.rect("left").right() - left.right();
        let r = right.left() - h.rect("right").left();
        assert!((-0.5..=8.0).contains(&l), "{at}: the left pane grew {l} pt");
        assert!((-0.5..=8.0).contains(&r), "{at}: the right panel grew {r} pt");
    }
}

/// `/?monitor`: the page starts on the Monitor, the Editor never shown.
/// The line appears once the project and the Skipper's source are in.
#[test]
fn the_monitor_opened_directly_shows_the_mismatch_line_once_both_have_loaded() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
    let mut h = skipper_page_as(
        &b,
        &jar,
        &mut sk,
        &Made::With(&[("main.st", PROJ)]),
        "first_time",
        true,
    );
    steps(&b, &jar, &mut sk, &mut h, 20);
    h.wait(0.3);
    assert_eq!(h.app.screen, crate::app::Screen::Monitor, "setup: on the Monitor");
    assert!(
        sk.source_reads.iter().any(|m| m == "main"),
        "setup: the page read the Skipper's source: {:?}",
        sk.source_reads
    );
    assert!(
        mismatch(&h).is_some_and(|l| l.contains("first_time")),
        "the Monitor opened directly shows the line; on screen: {:?}",
        h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
    );
}

/// The Monitor's line starts where the Monitor's other text does ("All
/// programs"), not flush against the window, however it was opened.
#[test]
fn the_monitors_line_is_indented_like_its_other_text() {
    for direct in [false, true] {
        let how = if direct {
            "opened directly"
        } else {
            "from the Editor"
        };
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", OLD, State::Running)), "");
        let mut h = skipper_page_as(
            &b,
            &jar,
            &mut sk,
            &Made::With(&[("main.st", PROJ)]),
            "first_time",
            direct,
        );
        if !direct {
            h.app.open_monitor();
        }
        steps(&b, &jar, &mut sk, &mut h, 20);
        h.wait(0.3);
        let other = text_rect(&h, "All programs")
            .unwrap_or_else(|| panic!("{how}: setup: \"All programs\" on the Monitor"));
        assert!(mismatch(&h).is_some(), "{how}: the line on the Monitor");
        let left = text_rects_in(&h, MISMATCH)
            .iter()
            .map(|(_, r)| r.left())
            .fold(f32::INFINITY, f32::min);
        assert!(
            (left - other.left()).abs() <= 4.0,
            "{how}: the line starts at x = {left}, the Monitor's text at x = {}",
            other.left()
        );
    }
}

/// While the page checks, its note ("Checking what the Skipper runs…")
/// covers none of the canvas's notes or the run controls, on the Editor
/// and on the Monitor, and sits in the same place on the Monitor however
/// the Monitor was reached.
#[test]
fn the_checking_note_covers_no_note_or_control_and_sits_alike_on_the_monitor() {
    // The Editor: the line, the refusal and the forces banner all up.
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", OLD, State::Stopped)), "");
    sk.forces = serde_json::json!([{"id": 7, "signal": "di_00", "value": true, "by": "alice (engineer)"}]);
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    h.bv().projects.deploy =
        Deploy::Failed("Not deployed: di_00 is the Skipper's iologik_e1213_di_00.".into());
    h.wait(0.3);
    for k in [MISMATCH, REFUSED, REFUSED_HELP, "forces", "release 7"] {
        assert!(h.app.chrome.rect(k).is_some(), "setup: {k} on the Editor");
    }
    sk.hold_source = true;
    press_run(&b, &jar, &mut sk, &mut h);
    let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0));
    let clear = |h: &Harness, place: &str| -> Rect {
        let note = h
            .app
            .chrome
            .rect(CHECKING)
            .unwrap_or_else(|| panic!("{place}: setup: the checking note is up"));
        assert!(
            window.contains_rect(note),
            "{place}: the note {note:?} inside the window"
        );
        for k in [
            MISMATCH,
            REFUSED,
            REFUSED_HELP,
            "forces",
            "release 7",
            "release all",
            "run",
            "restart",
            "save",
            "upload",
            "download",
        ] {
            if let Some(r) = h.app.chrome.rect(k) {
                assert!(
                    !note.shrink(0.5).intersects(r.shrink(0.5)),
                    "{place}: the checking note {note:?} covers {k} {r:?}"
                );
            }
        }
        note
    };
    clear(&h, "Editor");

    // The Monitor, reached from the Editor and opened directly.
    let mut on_monitor = Vec::new();
    for direct in [false, true] {
        let place = if direct {
            "Monitor opened directly"
        } else {
            "Monitor from the Editor"
        };
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", OLD, State::Stopped)), "");
        let mut h = skipper_page_as(
            &b,
            &jar,
            &mut sk,
            &Made::With(&[("main.st", PROJ)]),
            "first_time",
            direct,
        );
        if !direct {
            h.app.open_monitor();
        }
        steps(&b, &jar, &mut sk, &mut h, 20);
        h.wait(0.3);
        sk.hold_source = true;
        press_run(&b, &jar, &mut sk, &mut h);
        on_monitor.push((place, clear(&h, place)));
    }
    let (a, b) = (on_monitor[0].1, on_monitor[1].1);
    assert!(
        (a.min - b.min).length() <= 1.0,
        "the note sits at {a:?} on the Monitor from the Editor and at {b:?} opened directly"
    );
}

// ---- H6: a Run whose result is not known (2026-11-30) ----
//
// (Stop's own rules, P1 to P6 of stop-press.md, are fix/stop-press's.)
// A 503 from the Skipper, or no reply, does not mean nothing was done: the
// request stays in its one slot until the scan loop looks, and what is
// read meanwhile is what was there before (feat/node-sim's holds.rs). A
// 200 says "running" only when its state is that. When the reply does not
// say, the page says that the result is not known and that it may still
// happen, reads the Skipper again and says what it found, and sends
// nothing more by itself. It says so in `control result`, on the Editor
// and the Monitor, with the Messages folded, for as long as the Skipper is
// still found stopped.

const CONTROL: &str = "control result";

/// What the page never says of a Run whose result it does not know.
const NOT_KNOWN_CLAIMS: [&str; 5] = [
    "was not changed",
    "nothing changed",
    "nothing was changed",
    "keeps running",
    "still runs",
];

/// `word` as a word of `text`, case aside.
fn word_in(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|w| w.eq_ignore_ascii_case(word))
}

/// What [`CONTROL`] says, on one line; empty when it is not shown.
fn control_said(h: &Harness) -> String {
    h.app.chrome.rect(CONTROL).map_or_else(String::new, |_| {
        text_in(h, CONTROL)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    })
}

/// `first_time` on the program and the list the Skipper has, stopped, with
/// the Editor or the Monitor up.
fn same_program(b: &Bench, jar: &Jar, monitor: bool) -> (Harness, Skipper) {
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), &projs_list());
    let mut h = skipper_page(b, jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    assert_eq!(mismatch(&h), None, "setup: the same program");
    if monitor {
        h.app.open_monitor();
        steps(b, jar, &mut sk, &mut h, 10);
        h.wait(0.3);
    }
    assert!(h.app.chrome.rect("run").is_some(), "setup: the control is there");
    (h, sk)
}

/// What the page said and how the Skipper was at that time.
struct Said {
    control: String,
    notice: String,
    running: bool,
}

fn runs_now(sk: &Skipper) -> bool {
    sk.view.module.as_ref().unwrap().state == State::Running
}

/// `secs` of page time, half a second a step: what was said at each.
fn watched(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, secs: f64) -> Vec<Said> {
    let mut seen = Vec::new();
    let end = h.time + secs;
    while h.time < end {
        step(b, jar, sk, h);
        h.time += 0.5;
        h.frame(vec![]);
        seen.push(Said {
            control: control_said(h),
            notice: h.bv().projects.notice.clone().map_or_else(String::new, |n| n.0),
            running: runs_now(sk),
        });
    }
    seen
}

/// Everything said, each once, for a failure's message.
fn texts(seen: &[Said]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for s in seen.iter().flat_map(|s| [s.control.as_str(), s.notice.as_str()]) {
        if !s.is_empty() && !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Never said to run while it is stopped, and never that nothing changed.
#[track_caller]
fn claims_nothing(seen: &[Said], case: &str) {
    for s in seen {
        for text in [&s.control, &s.notice] {
            let low = text.to_lowercase();
            for claim in NOT_KNOWN_CLAIMS {
                assert!(!low.contains(claim), "{case}: `{claim}`: {text:?}");
            }
            assert!(
                s.running || !low.contains("running again"),
                "{case}: it is stopped: {text:?}"
            );
        }
    }
}

/// How a Run goes wrong: before it is sent, then once it was not answered
/// or was answered 503; and whether the program runs in the end.
type Trouble = (&'static str, fn(&mut Skipper), fn(&mut Skipper), bool);

const TROUBLES: [Trouble; 6] = [
    (
        "503, done 6 s after that",
        |sk| sk.stuck_until = Some(f64::MAX),
        |sk| sk.stuck_until = Some(sk.now + 6.0),
        true,
    ),
    (
        "503, and the loop does not look again",
        |sk| sk.stuck_until = Some(f64::MAX),
        |_| (),
        false,
    ),
    (
        "503, then another screen's Stop takes its place",
        |sk| sk.stuck_until = Some(f64::MAX),
        |sk| {
            assert_eq!(
                sk.slot,
                Some(Slot::Control(router::Control::Run)),
                "setup: still there"
            );
            sk.slot = Some(Slot::Control(router::Control::Stop));
            sk.stuck_until = Some(sk.now + 6.0);
        },
        false,
    ),
    // A restart runs what the Skipper has, whatever was in the slot.
    (
        "503, then a restart empties the slot",
        |sk| sk.stuck_until = Some(f64::MAX),
        |sk| sk.back_at = Some(sk.now + 8.0),
        true,
    ),
    (
        "no reply, done",
        |sk| sk.no_reply = Some((is_control, true)),
        |_| (),
        true,
    ),
    (
        "no reply, never got there",
        |sk| sk.no_reply = Some((is_control, false)),
        |_| (),
        false,
    ),
];

/// A Run in each trouble: said to be not known, read again, said as found
/// and as it then changes, and sent once.
#[track_caller]
fn run_not_known(monitor: bool) {
    for (what, before, after, runs) in TROUBLES {
        let case = format!("on the {}: {what}", if monitor { "Monitor" } else { "Editor" });
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = same_program(&b, &jar, monitor);
        sk.now = h.time;
        before(&mut sk);
        h.press("run");
        let mut seen = watched(&b, &jar, &mut sk, &mut h, 5.0);
        let run = [("main".to_string(), "run".to_string())];
        assert_eq!(sk.controls(), run, "setup: {case}: it was sent");
        assert!(
            sk.waiting.is_empty() && sk.no_reply.is_none(),
            "setup: {case}: the page has its answer"
        );
        let answered = sk.now;
        after(&mut sk);
        seen.extend(watched(&b, &jar, &mut sk, &mut h, 40.0));
        assert_eq!(runs_now(&sk), runs, "setup: {case}: how it ends");
        assert_eq!(sk.controls(), run, "{case}: nothing is sent again by itself");
        assert_eq!(sk.deploys(), 0, "{case}");
        let unknown = |s: &Said| {
            let low = s.control.to_lowercase();
            word_in(&low, "run") && low.contains("not known") && low.contains("may still")
        };
        assert!(
            seen.iter().any(unknown),
            "{case}: {CONTROL} says the run's result is not known and it may still happen: {:?}",
            texts(&seen)
        );
        claims_nothing(&seen, &case);
        assert!(
            sk.state_reads.iter().any(|t| *t > answered - 3.0),
            "{case}: the Skipper is read again"
        );
        let last = seen.last().unwrap();
        if runs {
            assert!(
                seen.iter()
                    .any(|s| s.running && word_in(&s.control, "running") && !word_in(&s.control, "stopped")),
                "{case}: it says it found it running: {:?}",
                texts(&seen)
            );
            assert!(
                !last.control.to_lowercase().contains("may still"),
                "{case}: it has happened: {:?}",
                last.control
            );
        } else {
            assert!(
                unknown(last) && word_in(&last.control, "stopped") && !word_in(&last.control, "running"),
                "{case}: 40 s on it is found stopped, and may still start: {:?}",
                last.control
            );
        }
    }
}

#[test]
fn a_run_whose_result_is_not_known_is_said_read_again_and_never_resent() {
    run_not_known(false);
}

#[test]
fn on_the_monitor_a_run_whose_result_is_not_known_says_the_same() {
    run_not_known(true);
}

/// A 200 says it runs only when its state is "running". Another screen's
/// Stop took the Run's place before the loop looked ("stopped"), or the
/// Skipper has no program since a refused deploy ("unknown"): the Run was
/// not done, and that stays in view.
#[test]
fn a_run_answered_200_with_another_state_is_never_said_to_run() {
    for monitor in [false, true] {
        for lost in [false, true] {
            let state = if lost { "unknown" } else { "stopped" };
            let case = format!("{state}, monitor {monitor}");
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = same_program(&b, &jar, monitor);
            sk.lost = lost;
            sk.now = h.time;
            if !lost {
                sk.stuck_until = Some(f64::MAX);
            }
            h.press("run");
            for _ in 0..10 {
                if lost || !sk.waiting.is_empty() {
                    break;
                }
                step(&b, &jar, &mut sk, &mut h);
            }
            if !lost {
                assert_eq!(sk.waiting.len(), 1, "setup: {case}: the Run waits");
                sk.slot = Some(Slot::Control(router::Control::Stop));
                sk.stuck_until = Some(sk.now);
            }
            let seen = watched(&b, &jar, &mut sk, &mut h, 20.0);
            assert_eq!(
                sk.controls(),
                [("main".to_string(), "run".to_string())],
                "setup: {case}"
            );
            assert!(
                sk.waiting.is_empty() && sk.controlled == Some(state),
                "setup: {case}: it was answered {:?}",
                sk.controlled
            );
            assert!(!runs_now(&sk), "setup: {case}: it was not done");
            claims_nothing(&seen, &case);
            let last = &seen.last().unwrap().control;
            assert!(
                word_in(last, "run") && !word_in(last, "running"),
                "{case}: it stays in view that the Run was not done: {:?}",
                texts(&seen)
            );
        }
    }
}

// ---- U3: Run also asks when the Skipper's I/O list is not the project's ----
//
// K3: it asks when the list differs from the project's, cannot be read, or
// the page saw it change since the program was last known to be deployed
// with it. A fresh page with equal lists and an equal program does not.
// Stop is never gated.

/// A project whose ports are on the Skipper's drive.
const WIRED: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  di_00 bool drive in:0.0\nout lamp bool drive out:0.0\n";

/// `first_time` ([`PROJ`] on [`WIRED`]), the Skipper with the same program
/// stopped, and `list`.
fn wired(b: &Bench, jar: &Jar, list: &str, state: State) -> (Harness, Skipper) {
    let mut sk = Skipper::new(Some(("main", PROJ, state)), list);
    let files = [("main.st", PROJ), ("io.map", WIRED)];
    let h = skipper_page(b, jar, &mut sk, &Made::With(&files));
    assert_eq!(mismatch(&h), None, "setup: the same program");
    (h, sk)
}

/// Each list that is not [`WIRED`], whose program is the same.
fn other_lists() -> Vec<(&'static str, String)> {
    vec![
        (
            "an output is missing",
            WIRED.replace("out lamp bool drive out:0.0\n", ""),
        ),
        (
            "an input is on another channel",
            WIRED.replace("in:0.0", "in:0.1"),
        ),
        (
            "the output is on another channel",
            WIRED.replace("out:0.0", "out:0.1"),
        ),
        (
            "the output is a placeholder",
            WIRED.replace("drive out:0.0", "sim"),
        ),
        (
            "the drive is another connection",
            WIRED.replace("o2t=112:36", "o2t=113:36"),
        ),
    ]
}

/// A question about the list, with its three ways out, and nothing run.
#[track_caller]
fn asks_about_the_list(h: &Harness, sk: &Skipper, case: &str, words: &str) {
    assert_eq!(sk.runs(), 0, "{case}: nothing is run before it is answered");
    assert!(asking(h), "{case}: Run asks");
    for k in [ASK_DEPLOY, ASK_ANYWAY, ASK_CANCEL] {
        assert!(h.app.chrome.rect(k).is_some(), "{case}: {k}");
    }
    let q = text_in(h, ASK).split_whitespace().collect::<Vec<_>>().join(" ");
    let low = q.to_lowercase();
    assert!(
        low.contains("i/o list") && low.contains(words),
        "{case}: it asks about the I/O list (`{words}`): {q:?}"
    );
    assert!(!says_agent(&q), "{case}: {q:?}");
}

#[test]
fn run_asks_when_the_skippers_list_differs_and_each_way_out_does_its_one_thing() {
    for (what, list) in other_lists() {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = wired(&b, &jar, &list, State::Stopped);
        press_run(&b, &jar, &mut sk, &mut h);
        asks_about_the_list(&h, &sk, what, "");
        h.press(ASK_CANCEL);
        steps(&b, &jar, &mut sk, &mut h, 5);
        assert_eq!(sk.controls(), vec![], "{what}: Cancel sends nothing");
        press_run(&b, &jar, &mut sk, &mut h);
        asks_about_the_list(&h, &sk, what, "");
        h.press(ASK_ANYWAY);
        steps(&b, &jar, &mut sk, &mut h, 5);
        assert_eq!(sk.runs(), 1, "{what}: Run anyway runs it once");
        assert_eq!(sk.deploys(), 0, "{what}");
    }
    let b = Bench::new();
    let jar = Jar::default();
    let list = WIRED.replace("drive out:0.0", "sim");
    let (mut h, mut sk) = wired(&b, &jar, &list, State::Stopped);
    press_run(&b, &jar, &mut sk, &mut h);
    asks_about_the_list(&h, &sk, "Deploy", "");
    h.press(ASK_DEPLOY);
    steps(&b, &jar, &mut sk, &mut h, 3);
    h.wait(0.2);
    assert!(!asking(&h), "Deploy closes the question");
    assert_eq!(sk.controls(), vec![], "and runs nothing");
    assert!(
        h.app.chrome.rect("deploy sheet").is_some() || h.bv().projects.deploy != Deploy::Idle,
        "it starts the project's deploy: {:?}",
        h.bv().projects.deploy
    );
}

/// The page's own deploy changes the list and then sends the program that
/// was replayed on it: the page knows the two belong together. Stopped,
/// Run goes at once.
#[test]
fn run_after_the_pages_own_deploy_of_both_is_sent_at_once() {
    let b = Bench::new();
    let jar = Jar::default();
    let list = WIRED.replace("out lamp bool drive out:0.0\n", "");
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), &list);
    sk.view.check = Some(Check::default());
    let mut h = skipper_page(
        &b,
        &jar,
        &mut sk,
        &Made::With(&[("main.st", PROJ), ("io.map", WIRED)]),
    );
    h.bv().projects.deploy();
    for _ in 0..80 {
        step(&b, &jar, &mut sk, &mut h);
        h.time += 0.5;
    }
    assert!(
        matches!(h.bv().projects.deploy, Deploy::Done(_)),
        "setup: {:?}",
        h.bv().projects.deploy
    );
    assert_eq!(sk.restarts, 1, "setup: the list was saved");
    sk.module().state = State::Stopped;
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.3);
    press_run(&b, &jar, &mut sk, &mut h);
    assert_eq!(sk.runs(), 1, "no question: {:?}", sk.controls());
    assert!(!asking(&h));
}

/// The same list, written another way, is the same: a fresh page runs it
/// at once, as it does with a device on it the project does not name.
#[test]
fn run_with_the_same_program_and_list_is_sent_at_once_however_the_list_is_written() {
    for list in [
        WIRED.to_string(),
        format!("# as it was sent\n\n{}", WIRED.replace("in  di_00", "in di_00")),
        // A device the project does not name stays on the Skipper's list.
        format!(
            "{WIRED}device spare enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  spare_di_00 bool spare di:0\n"
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = wired(&b, &jar, &list, State::Stopped);
        press_run(&b, &jar, &mut sk, &mut h);
        assert_eq!(sk.runs(), 1, "no question: {list}");
        assert!(!asking(&h), "{list}");
    }
}

/// Run reads the list afresh: one that changed behind the page since it
/// loaded is asked about.
#[test]
fn run_reads_the_skippers_list_afresh_and_asks_when_it_changed() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = wired(&b, &jar, WIRED, State::Stopped);
    sk.view.io_map = WIRED.replace("out:0.0", "out:0.1");
    press_run(&b, &jar, &mut sk, &mut h);
    wait_for_question(&b, &jar, &mut sk, &mut h, "changed behind the page");
    asks_about_the_list(&h, &sk, "changed behind the page", "");
}

/// Seen to change and change back: equal now, and the program may have
/// been restarted on either. Run asks.
#[test]
fn run_asks_when_the_page_saw_the_list_change_even_if_it_is_equal_again() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = wired(&b, &jar, WIRED, State::Stopped);
    for list in [WIRED.replace("out:0.0", "out:0.1"), WIRED.to_string()] {
        sk.view.io_map.clone_from(&list);
        sk.cut_stream = true;
        for _ in 0..60 {
            step(&b, &jar, &mut sk, &mut h);
            h.time += 0.5;
            if h.bv().state.io_map.as_deref() == Some(list.as_str()) {
                break;
            }
        }
        assert_eq!(
            h.bv().state.io_map.as_deref(),
            Some(list.as_str()),
            "setup: the page read it"
        );
    }
    press_run(&b, &jar, &mut sk, &mut h);
    wait_for_question(&b, &jar, &mut sk, &mut h, "changed and changed back");
    asks_about_the_list(&h, &sk, "changed and changed back", "");
}

/// The list cannot be read, or never is: it could not be confirmed, and
/// Run asks in so many words.
#[test]
fn run_asks_when_the_skippers_list_could_not_be_confirmed() {
    for hold in [false, true] {
        let case = if hold { "never answered" } else { "a 500" };
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = wired(&b, &jar, WIRED, State::Stopped);
        (sk.hold_list, sk.fail_list) = (hold, !hold);
        press_run(&b, &jar, &mut sk, &mut h);
        wait_for_question(&b, &jar, &mut sk, &mut h, case);
        asks_about_the_list(&h, &sk, case, "could not confirm");
    }
}

/// Stop is never gated: whatever the list is, or cannot be read.
#[test]
fn stop_is_sent_at_once_whatever_the_skippers_list() {
    let mut lists = other_lists();
    lists.push(("the same", WIRED.to_string()));
    for (what, list) in lists {
        for (hold, fail) in [(false, false), (true, false), (false, true)] {
            let case = format!("{what}, list reads held {hold}, failing {fail}");
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = wired(&b, &jar, &list, State::Running);
            (sk.hold_list, sk.fail_list, sk.hold_source) = (hold, fail, hold);
            h.press("run");
            steps(&b, &jar, &mut sk, &mut h, 2);
            assert_eq!(
                sk.controls(),
                [("main".to_string(), "stop".to_string())],
                "{case}: Stop goes at once"
            );
            assert!(!asking(&h), "{case}");
        }
    }
}

/// Space and the Monitor's Run are gated by the list too.
#[test]
fn space_and_the_monitors_run_ask_about_the_list() {
    let list = WIRED.replace("out:0.0", "out:0.1");
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = wired(&b, &jar, &list, State::Stopped);
    h.app.open_monitor();
    steps(&b, &jar, &mut sk, &mut h, 10);
    h.wait(0.3);
    press_run(&b, &jar, &mut sk, &mut h);
    asks_about_the_list(&h, &sk, "the Monitor", "");

    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = wired(&b, &jar, &list, State::Stopped);
    space(&mut h);
    steps(&b, &jar, &mut sk, &mut h, 5);
    if h.drew("Start the machine?") {
        h.key(egui::Key::Enter);
        h.wait(0.2);
        steps(&b, &jar, &mut sk, &mut h, 5);
    }
    asks_about_the_list(&h, &sk, "Space", "");
}

/// K2 in the module editor's own words, on a Skipper with no projects:
/// the tip over the module's name does not say it either.
#[test]
fn the_module_editors_tip_never_says_the_old_version_keeps_running() {
    let src = PROJ.replace("PROGRAM main", "PROGRAM drive");
    let mut bv = BoxView::new();
    bv.watches_node = true;
    bv.projects.available = Some(false);
    let list = r#"[{"name":"drive","origin":"node","scan_ms":10.0,"status":{"state":"running"}}]"#;
    bv.state.apply(Msg::Got(Fetch::Modules, Ok(list.into())), 1.0);
    bv.state.select("drive");
    let detail = serde_json::json!({ "name": "drive", "status": {"state": "running"}, "source": src });
    bv.state.apply(
        Msg::Got(Fetch::Module("drive".into()), Ok(detail.to_string())),
        1.1,
    );
    let engineer = Session {
        user: None,
        role: "engineer".into(),
    };
    let mut h = Harness::new(bv, Some(engineer));
    h.app.chrome.show_code();
    h.wait(0.3);
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::splat(4000.0));
    let before = texts_in(&h, screen);
    let at = h.rect("code file").center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.0);
    let tip: Vec<String> = texts_in(&h, screen)
        .into_iter()
        .filter(|t| !before.contains(t))
        .collect();
    assert!(!tip.is_empty(), "setup: the tip is up");
    assert!(
        !tip.iter().any(|t| t.to_lowercase().contains("keeps running")),
        "{tip:?}"
    );
}
