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

const MISMATCH: &str = "skipper mismatch";
const ASK: &str = "skipper run ask";
const ASK_DEPLOY: &str = "skipper run ask deploy";
const ASK_ANYWAY: &str = "skipper run ask anyway";
const ASK_CANCEL: &str = "skipper run ask cancel";
const REFUSED: &str = "deploy refused";
const REFUSED_HELP: &str = "deploy refused help";
const DESCRIBE_REFUSED_HELP: &str = "agent refused help";

/// A Skipper: helmsman-nodecore's view of it, and every call the page made
/// to it.
struct Skipper {
    view: NodeView,
    calls: Vec<PReq>,
    /// Its program's source is not answered (the read is slow or lost):
    /// the page knows a module runs, not what it is.
    hold_source: bool,
    /// The box's answers to the open project's file reads are held here,
    /// unanswered, while this is set ([`release`] delivers them).
    hold_files: bool,
    held: Vec<PReq>,
    /// Every mismatch line a [`step`] saw on screen.
    lines_seen: Vec<String>,
}

impl Skipper {
    /// Running `module` (`None`: nothing at all) with `io_map`.
    fn new(module: Option<(&str, &str, State)>, io_map: &str) -> Self {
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
            calls: Vec::new(),
            hold_source: false,
            hold_files: false,
            held: Vec::new(),
            lines_seen: Vec::new(),
        }
    }

    fn get(&self, what: &Fetch) -> Result<String, String> {
        match what {
            Fetch::Modules => Ok(node::modules(&self.view).to_string()),
            Fetch::Module(n) | Fetch::Source(n) => match &self.view.module {
                Some(m) if &m.name == n => Ok(node::module_detail(m).to_string()),
                _ => Err("HTTP 404".into()),
            },
            Fetch::Devices => Ok(node::devices(&self.view).to_string()),
            Fetch::IoMap => Ok(node::io_map(&self.view).to_string()),
            Fetch::Adapter => Err("HTTP 404".into()),
        }
    }

    /// `q` through the Skipper's router; a run, stop or deploy changes
    /// what it runs, as the firmware does.
    fn answer(&mut self, q: &PReq) -> Answer {
        use helmsman_nodecore::http::{Read, parse};
        self.calls.push(q.clone());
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
        let ok = |body: &str| Answer {
            status: 200,
            retry_after: None,
            body: body.into(),
        };
        let Ok(Read::Done(r, _)) = parse(&raw) else {
            return Answer {
                status: 400,
                retry_after: None,
                body: "{}".into(),
            };
        };
        let reply = match router::handle(&r, &self.view, &settings) {
            Outcome::Reply(r) => r,
            Outcome::Stream => return ok(""),
            Outcome::Effect(Effect::Control { name, action }) => {
                let (st, word) = match action {
                    router::Control::Stop => (State::Stopped, "stopped"),
                    _ => (State::Running, "running"),
                };
                if let Some(m) = self.view.module.as_mut() {
                    m.state = st;
                }
                router::controlled(&name, action, word)
            }
            Outcome::Effect(Effect::Deploy { name, source }) => {
                let n = source.len();
                let m = self
                    .view
                    .module
                    .get_or_insert_with(|| crate::node_api_tests::view().module.unwrap());
                m.name.clone_from(&name);
                m.source = source;
                m.state = State::Running;
                router::deployed(&name, n)
            }
            Outcome::Effect(_) => return ok("{}"),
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

/// One frame, then everything the page asked: the live view and the
/// Skipper's calls answered by `sk`, the projects by the box.
fn step(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) {
    h.frame(vec![]);
    if let Some(l) = mismatch(h) {
        sk.lines_seen.push(l);
    }
    let cmds = std::mem::take(&mut h.bv().sent);
    let reqs = std::mem::take(&mut h.bv().psent);
    let mut msgs = Vec::new();
    for c in cmds {
        match c {
            Cmd::Get(Fetch::Module(_) | Fetch::Source(_), _) if sk.hold_source => {}
            Cmd::Get(what, _) => {
                let a = sk.get(&what);
                msgs.push(Msg::Got(what, a));
            }
            Cmd::Listen(Stream::Values, _) => {
                msgs.push(Msg::Opened(Stream::Values));
                msgs.push(Msg::Event(
                    Stream::Values,
                    "values".into(),
                    node::values_event(&sk.view).to_string(),
                ));
            }
            // A Skipper serves no traced scans.
            Cmd::Listen(s, _) => msgs.push(Msg::Failed(s)),
            Cmd::Close(_) => {}
        }
    }
    let answers = reqs
        .into_iter()
        .filter_map(|q| {
            if sk.hold_files && matches!(q.call, crate::box_projects::PCall::File { .. }) {
                sk.held.push(q);
                return None;
            }
            assert!(
                !(q.method == "POST" && q.url.starts_with("/api/modules/") && !q.call.on_node()),
                "a module control went to the box, not the Skipper: {q:?}"
            );
            let a = if q.call.on_node() {
                sk.answer(&q)
            } else {
                b.send(jar, &q)
            };
            Some((q.call, a))
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, answers, now);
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

/// The Skipper's module list alone, read again (its state, not its source).
fn skipper_lists(sk: &Skipper, h: &mut Harness) {
    let msgs = vec![Msg::Got(Fetch::Modules, sk.get(&Fetch::Modules))];
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, Vec::new(), now);
    h.frame(vec![]);
}

/// `n` rounds of [`step`].
fn steps(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, n: usize) {
    for _ in 0..n {
        step(b, jar, sk, h);
    }
}

/// The Skipper's module list and its module, as the page would read them
/// again: what it runs now reaches the page.
fn skipper_says(sk: &Skipper, h: &mut Harness) {
    let mut msgs = vec![Msg::Got(Fetch::Modules, sk.get(&Fetch::Modules))];
    if let Some(m) = &sk.view.module {
        let what = Fetch::Module(m.name.clone());
        msgs.push(Msg::Got(what.clone(), sk.get(&what)));
    }
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, Vec::new(), now);
    h.frame(vec![]);
}

/// How the open project came to be.
enum Made<'a> {
    /// File › New project `first_time`: the starter program, never deployed.
    New,
    /// `first_time` with these files, `main.st` open.
    With(&'a [(&'a str, &'a str)]),
}

/// Alice's box-served page watching the Skipper `sk` (its token held),
/// `first_time` open; project `other` is on the box too.
fn skipper_page(b: &Bench, jar: &Jar, sk: &mut Skipper, made: &Made) -> Harness {
    let mut v = page(b, jar, Some(("alice", ALICE)));
    make(b, jar, &mut v.projects, "other", &[("main.st", OLD)]);
    if let Made::With(files) = made {
        make(b, jar, &mut v.projects, "first_time", files);
        v.projects.open_file("main.st");
    }
    v.watches_node = true;
    v.node_token = true;
    v.projects.to_node = true;
    v.state.io_map = Some(sk.view.io_map.clone());
    v.state.io_map_node = true;
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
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
        h.bv().files_ui.input = "first_time".into();
        h.press("name ok");
        steps(b, jar, sk, &mut h, 20);
        let o = h.bv().projects.open.as_ref().map(|o| o.name.clone());
        assert_eq!(o.as_deref(), Some("first_time"), "setup: the new project is open");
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
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), "");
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
    sk.view.module.as_mut().unwrap().source = OLD.replace("motor_run := di_00;", "motor_run := NOT di_00;");
    skipper_says(&sk, &mut h);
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
    skipper_says(&sk, &mut h);
    h.wait(0.2);
    if asking(&h) {
        h.press(ASK_ANYWAY);
    }
    steps(&b, &jar, &mut sk, &mut h, 5);
    assert!(sk.runs() <= 1, "{:?}", sk.controls());
}

/// Run sent with the programs the same, and the Skipper's program changes
/// before the run's answer comes: one run, no crash, and the line shows.
#[test]
fn a_run_sent_on_a_match_survives_the_skipper_changing_before_its_answer() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), "");
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    h.press("run");
    h.frame(vec![]);
    let held: Vec<PReq> = std::mem::take(&mut h.bv().psent);
    assert!(
        held.iter().any(|q| q.url == "/api/modules/main/run"),
        "setup: the run is on its way: {held:?}"
    );
    sk.view.module.as_mut().unwrap().source = OLD.into();
    skipper_says(&sk, &mut h);
    let answers: Vec<(crate::box_projects::PCall, Answer)> = held
        .into_iter()
        .map(|q| {
            let a = if q.call.on_node() {
                sk.answer(&q)
            } else {
                b.send(&jar, &q)
            };
            (q.call, a)
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, Vec::new(), answers, now);
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    assert_eq!(sk.runs(), 1, "{:?}", sk.controls());
    assert!(
        mismatch(&h).is_some(),
        "the Skipper runs another program now: the line shows"
    );
}

// ---- C. a refused deploy stays in front of the user ----

/// The recording's refusal: the project's `di_00` is the Skipper's
/// `iologik_e1213_di_00`. The page with that deploy refused.
fn refused(b: &Bench, jar: &Jar) -> (Harness, Skipper, String) {
    let main = "PROGRAM main\nVAR_INPUT\n  di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := di_00;\nEND_PROGRAM\n";
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), SKIPPER_E1213);
    let files = [
        ("main.st", main),
        ("io.map", PROJ_E1213),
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
        why.contains("di_00 is the Skipper's iologik_e1213_di_00"),
        "setup: the recording's refusal: {why}"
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
    assert!(
        shown.contains("di_00 is the Skipper's iologik_e1213_di_00"),
        "the reason: {shown:?}"
    );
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
    let rest = rest.replace("di_00 is the Skipper's iologik_e1213_di_00", "");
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
    assert!(q[0].contains("iologik_e1213_di_00"), "about the refusal: {q:?}");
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
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk, _) = refused(&b, &jar);
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.3);
    // The widths with nothing new on screen: the project is the Skipper's.
    h.bv().projects.deploy = Deploy::Idle;
    let o = h
        .bv()
        .projects
        .open
        .as_ref()
        .map(crate::box_projects::node_source)
        .unwrap();
    sk.view.module.as_mut().unwrap().source = o;
    skipper_says(&sk, &mut h);
    h.wait(0.3);
    assert_eq!(mismatch(&h), None, "setup: the same program");
    let (left, right) = (h.rect("left"), h.rect("right"));
    let held = |h: &Harness, what: &str| {
        let l = h.rect("left").right() - left.right();
        let r = right.left() - h.rect("right").left();
        assert!((-0.5..=8.0).contains(&l), "with {what} the left pane grew {l} pt");
        assert!(
            (-0.5..=8.0).contains(&r),
            "with {what} the right panel grew {r} pt"
        );
    };
    // The mismatch line.
    sk.view.module.as_mut().unwrap().source = OLD.into();
    sk.view.module.as_mut().unwrap().state = State::Stopped;
    skipper_says(&sk, &mut h);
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
/// program, so no "different program" line may show meanwhile.
fn fails_closed(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, case: &str, equal: bool) {
    assert_eq!(
        sk.view.module.as_ref().map(|m| m.state.clone()),
        Some(State::Stopped),
        "setup: {case}: the Skipper's module is stopped"
    );
    let before = sk.controls().len();
    press_run(b, jar, sk, h);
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
    sk.view.module.as_mut().unwrap().state = State::Running;
    skipper_lists(sk, h);
    steps(b, jar, sk, h, 3);
    h.wait(0.2);
    press_run(b, jar, sk, h);
    assert_eq!(
        sk.controls()[before..].to_vec(),
        [("main".to_string(), "stop".to_string())],
        "{case}: Stop is sent at once"
    );
    assert!(!asking(h), "{case}: no question for a stop");
    skipper_lists(sk, h);
    steps(b, jar, sk, h, 3);
    h.wait(0.2);
}

/// Case 1: a file of the open project has not loaded yet (the page was
/// opening it), though the Skipper runs exactly that program. Once the
/// file is in, Run goes at once.
#[test]
fn run_asks_while_a_file_of_the_open_project_has_not_loaded() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), "");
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
    fails_closed(&b, &jar, &mut sk, &mut h, "a file not loaded", true);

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
    let mut sk = Skipper::new(Some(("main", PROJ, State::Stopped)), "");
    sk.hold_source = true;
    let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&[("main.st", PROJ)]));
    {
        let s = &h.bv().state;
        assert!(!s.modules.is_empty(), "setup: the Skipper lists its module");
        assert!(s.lowered.is_none(), "setup: its source is not read");
    }
    fails_closed(&b, &jar, &mut sk, &mut h, "the source not read", true);

    // Space, the toolbar's key, asks the same.
    space(&mut h);
    steps(&b, &jar, &mut sk, &mut h, 3);
    if h.drew("Start the machine?") {
        h.key(egui::Key::Enter);
        h.wait(0.2);
        steps(&b, &jar, &mut sk, &mut h, 3);
    }
    assert_eq!(sk.runs(), 0, "Space runs nothing while the page cannot tell");
    assert!(asking(&h), "Space asks");
    h.press(ASK_CANCEL);
    steps(&b, &jar, &mut sk, &mut h, 3);
    h.wait(0.2);
    assert_eq!(sk.runs(), 0);

    sk.hold_source = false;
    skipper_says(&sk, &mut h);
    steps(&b, &jar, &mut sk, &mut h, 5);
    h.wait(0.2);
    assert!(h.bv().state.lowered.is_some(), "setup: the source is read now");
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
    fails_closed(&b, &jar, &mut sk, &mut h, "the source will not lower", false);
}

/// An ordinary load where the two turn out the same: no mismatch line at
/// any step, and Run goes at once (a project made with the page, and a
/// new project from File › New beside a Skipper running the starter).
#[test]
fn an_ordinary_load_of_the_same_program_never_shows_a_mismatch_line_and_run_goes_at_once() {
    for (way, made, src) in [
        (
            "a project made with the page",
            Made::With(&[("main.st", PROJ)]),
            PROJ,
        ),
        ("File › New project", Made::New, crate::sim_projects::STARTER),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", src, State::Stopped)), "");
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
