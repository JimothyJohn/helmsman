//! What a deploy to a Skipper does about its running program.
//!
//! PR #684 first pinned the owner's decision of 2026-11-29: a deploy that
//! renames a point the Skipper's running program uses has the page stop
//! that program first, and says so on the sheet. That was never built
//! (a38f4b7a took it out of FEATURES.md: the firmware then started the
//! stored program at every boot, so a Stop from the page did not hold).
//! Since #761 (Nick, 2026-11-30, docs/EDGE.md "A Stop survives any
//! restart") the Skipper does it itself: saving an I/O list zeroes its
//! outputs, writes "stopped" down, and restarts it stopped, so the old
//! program never runs on the new list, and a Stop is never refused. The
//! tests of the page's own Stop and of a refused Stop went with that.
//!
//! The contract left:
//! - The page sends no Stop or Run of its own: the I/O list's check, its
//!   save, then the program; the new program is left as a deploy leaves
//!   it (running).
//! - A program the Skipper refuses after the list was saved leaves it
//!   stopped: the page sends no Run or Restart after it, and the deploy
//!   ends refused with the compiler's line.
//!
//! The projects are the bench box's (the real API). The Skipper is
//! helmsman-nodecore's router over a view the test holds, with what its
//! firmware does on each effect: a control changes the module's state, a
//! map check asks every device (each answers), a save replaces the map and
//! leaves the program stopped, a program compiles and runs, or is refused
//! and leaves a running program running and a stopped one stopped.

use super::*;
use helmsman_nodecore::api::{self as node, NodeView, State};
use helmsman_nodecore::check::{Check, Verdict};
use helmsman_nodecore::router::{self, Effect, Outcome};

use crate::remote::Fetch;

/// What runs on the Skipper now: it reads the E1213's input under the
/// Skipper's own name.
const RUNNING_USES_DI_00: &str = "PROGRAM first_time\nVAR_INPUT\n  iologik_e1213_di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := iologik_e1213_di_00;\nEND_PROGRAM\n";

/// What runs on the Skipper now, reading only the drive's `enabled`,
/// which the project does not rename.
const RUNNING_USES_ENABLED: &str = "PROGRAM first_time\nVAR_INPUT\n  enabled : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := enabled;\nEND_PROGRAM\n";

/// The project's program: the same input under the user's name.
const PROJECT: &str = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := light_switch;\nEND_PROGRAM\n";

/// The project's io.map: the E1213 as `IO`, DI-00 renamed `light_switch`
/// (the Skipper calls it `iologik_e1213_di_00`), the output a placeholder.
const PROJECT_MAP: &str = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp_on bool sim\n";

const E1213_PROFILE: &str = include_str!("../../../../docs/devices/moxa-iologik-e1213.device");

/// The compiler's line for a program the Skipper refuses.
const REFUSED_LINE: &str = "main.st:3:1: lamp_on is not declared";

/// How the Skipper answers, and what the page asked of it.
struct Board {
    view: NodeView,
    /// Its answer to a program: refused (does not compile) when set.
    refuse_program: bool,
    /// The deploy's calls in order: `stop`, `run`, `restart`, `check`,
    /// `save`, `program`.
    log: Vec<&'static str>,
}

impl Board {
    fn new(running: &str) -> Self {
        let mut view = crate::node_api_tests::view();
        let m = view.module.as_mut().unwrap();
        m.name = "first_time".into();
        m.source = running.into();
        m.state = State::Running;
        view.io_map = crate::skipper_map_tests::recorded();
        view.check = Some(Check::default());
        view.signals.clear();
        view.devices.clear();
        Self {
            view,
            refuse_program: false,
            log: Vec::new(),
        }
    }

    fn state(&self) -> State {
        self.view.module.as_ref().unwrap().state.clone()
    }

    fn source(&self) -> String {
        self.view.module.as_ref().unwrap().source.clone()
    }

    fn get(&self, what: &Fetch) -> Result<String, String> {
        let m = || self.view.module.as_ref().ok_or_else(|| "HTTP 404".to_string());
        match what {
            Fetch::Modules => {
                Ok(serde_json::Value::Array(self.view.module.iter().map(node::module).collect()).to_string())
            }
            Fetch::Module(_) | Fetch::Source(_) => m().map(|m| node::module_detail(m).to_string()),
            Fetch::Devices => Ok(node::devices(&self.view).to_string()),
            Fetch::IoMap => Ok(node::io_map(&self.view).to_string()),
            Fetch::Adapter => Err("HTTP 404".into()),
        }
    }

    /// `q` through the router, and what the firmware does with its effect.
    fn answer(&mut self, q: &PReq) -> Answer {
        use helmsman_nodecore::http::{Read, parse};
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
            panic!("the page sent the Skipper a request it cannot read: {q:?}");
        };
        let reply = match router::handle(&r, &self.view, &settings) {
            Outcome::Reply(r) => r,
            Outcome::Stream => {
                return Answer {
                    status: 200,
                    retry_after: None,
                    body: String::new(),
                };
            }
            Outcome::Effect(Effect::Control { name, action }) => {
                self.log.push(action.name());
                let (st, word) = match action {
                    router::Control::Stop => (State::Stopped, "stopped"),
                    _ => (State::Running, "running"),
                };
                self.view.module.as_mut().unwrap().state = st;
                router::controlled(&name, action, word)
            }
            Outcome::Effect(Effect::CheckIoMap { text, .. }) => {
                self.log.push("check");
                let map = helmsman_nodecore::iomap::parse(&text).expect("the router parsed it");
                let mut c = Check::begin(&map);
                for k in 0..map.devices.len() {
                    c.set(k, Verdict::Answered { ms: 4 });
                }
                c.finish(self.view.uptime_ms);
                self.view.check = Some(c);
                router::check_started(false)
            }
            Outcome::Effect(Effect::SaveIoMap { text, .. }) => {
                // A planned restart: "stopped" is on flash before it, and
                // no boot starts the program.
                self.log.push("save");
                self.view.io_map = text;
                self.view.check = Some(Check::default());
                self.view.module.as_mut().unwrap().state = State::Stopped;
                self.view.stopped = Some(helmsman_nodecore::runstate::Stopped {
                    why: helmsman_nodecore::runstate::Why::Recorded,
                    saved: true,
                });
                router::io_map_saved(false, true)
            }
            Outcome::Effect(Effect::Deploy { name, source }) => {
                self.log.push("program");
                let errors = [REFUSED_LINE.to_string()];
                if self.refuse_program {
                    // A running program is started again from its
                    // beginning; a stopped one stays stopped.
                    let m = self.view.module.as_ref().unwrap();
                    if m.state == State::Running {
                        router::deploy_refused_after(&m.name, &errors, "running")
                    } else {
                        router::deploy_refused(&errors)
                    }
                } else {
                    let n = source.len();
                    let m = self.view.module.as_mut().unwrap();
                    m.name.clone_from(&name);
                    m.source = source;
                    m.state = State::Running;
                    self.view.stopped = None;
                    router::deployed(&name, n)
                }
            }
            Outcome::Effect(Effect::SetTime { unix_ms }) => router::time_set(unix_ms),
            Outcome::Effect(other) => panic!("not a deploy's call: {other:?}"),
        };
        Answer {
            status: reply.status,
            retry_after: None,
            body: String::from_utf8_lossy(&reply.body).into_owned(),
        }
    }
}

/// One frame, then what the page asked: the live view and the Skipper's
/// calls answered by `sk`, the projects by the box. Page time moves on
/// half a second, so the map check's reads and the Skipper's restart come
/// due.
fn step(b: &Bench, jar: &Jar, sk: &mut Board, h: &mut Harness) {
    h.frame(vec![]);
    let cmds = std::mem::take(&mut h.bv().sent);
    let reqs = std::mem::take(&mut h.bv().psent);
    let mut msgs = Vec::new();
    for c in cmds {
        match c {
            Cmd::Get(what, _) => {
                let a = sk.get(&what);
                msgs.push(Msg::Got(what, a));
            }
            Cmd::Listen(s, _) => msgs.push(Msg::Failed(s)),
            Cmd::Close(_) => {}
        }
    }
    let answers = reqs
        .into_iter()
        .map(|q| {
            let a = if q.call.on_node() {
                sk.answer(&q)
            } else {
                b.send(jar, &q)
            };
            (q.call, a)
        })
        .collect();
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, msgs, answers, now);
    h.time += 0.5;
}

/// Alice's box-served page watching the Skipper `sk` (its token held),
/// `first_time` open with the project's program and map.
fn skipper_page(b: &Bench, jar: &Jar, sk: &mut Board) -> Harness {
    let mut v = page(b, jar, Some(("alice", ALICE)));
    make(
        b,
        jar,
        &mut v.projects,
        "first_time",
        &[
            ("main.st", PROJECT),
            (helmsman_project::IO_MAP, PROJECT_MAP),
            ("moxa-iologik-e1213.device", E1213_PROFILE),
        ],
    );
    v.projects.open_file("main.st");
    v.watches_node = true;
    v.node_token = true;
    v.projects.to_node = true;
    v.state.io_map = Some(sk.view.io_map.clone());
    v.state.io_map_node = true;
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    let r = h.app.review.as_mut().unwrap();
    r.token_held = true;
    r.remote = Some("http://192.168.33.10:8088".into());
    h.app.chrome.show_code();
    for _ in 0..20 {
        step(b, jar, sk, &mut h);
    }
    h
}

/// Deploy opens the sheet; what it says once its check and replay are in.
fn open_sheet(b: &Bench, jar: &Jar, sk: &mut Board, h: &mut Harness) -> String {
    h.press("code deploy");
    for _ in 0..20 {
        step(b, jar, sk, h);
    }
    h.frame(vec![]);
    assert!(h.app.chrome.rect("deploy sheet").is_some(), "the sheet is up");
    sheet_text(h)
}

/// Every text the last frame drew inside the sheet: the area its parts
/// (`deploy sheet ...`, the diagram and the diffs aside) cover together.
fn sheet_text(h: &Harness) -> String {
    fn walk(s: &egui::Shape, r: Rect, skip: &[Rect], out: &mut String) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, skip, out)),
            egui::Shape::Text(t)
                if r.contains(t.visual_bounding_rect().center())
                    && !skip.iter().any(|k| k.contains(t.visual_bounding_rect().center())) =>
            {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            _ => {}
        }
    }
    let skip: Vec<Rect> = h
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k.starts_with("deploy sheet") && (k.contains("diagram") || k.contains("diff")))
        .map(|(_, r)| *r)
        .collect();
    let area = h
        .app
        .chrome
        .hits
        .iter()
        // The diagram and the diffs are drawings of the programs, not what
        // the sheet says.
        .filter(|(k, _)| k.starts_with("deploy sheet") && !k.contains("diagram") && !k.contains("diff"))
        .map(|(_, r)| *r)
        .reduce(Rect::union)
        .expect("the sheet's parts")
        .expand(4.0);
    let mut out = String::new();
    for c in &h.shapes {
        walk(&c.shape, area, &skip, &mut out);
    }
    out
}

/// Deploy on the sheet, and the page and the Skipper until the deploy
/// ends (or 60 page seconds pass).
fn confirm(b: &Bench, jar: &Jar, sk: &mut Board, h: &mut Harness) {
    h.press("deploy sheet deploy");
    for _ in 0..120 {
        step(b, jar, sk, h);
        if matches!(h.bv().projects.deploy, Deploy::Done(_) | Deploy::Failed(_)) {
            break;
        }
    }
    for _ in 0..4 {
        step(b, jar, sk, h);
    }
}

/// The page's calls that change what the Skipper runs or has, in order.
fn writes(sk: &Board) -> Vec<&'static str> {
    sk.log
        .iter()
        .copied()
        .filter(|c| ["stop", "run", "restart", "check", "save", "program"].contains(c))
        .collect()
}

/// A deploy whose map renames the point the running program reads: the
/// page sends the list's check, its save, then the program, and no Stop or
/// Run of its own (the Skipper stops itself to take the list); the new
/// program runs on the new list.
#[test]
fn a_deploy_that_renames_a_point_sends_no_stop_of_its_own() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Board::new(RUNNING_USES_DI_00);
    let mut h = skipper_page(&b, &jar, &mut sk);
    let sheet = open_sheet(&b, &jar, &mut sk, &mut h);
    assert!(!sheet.to_ascii_lowercase().contains("agent"), "{sheet:?}");
    assert!(sk.log.is_empty(), "nothing sent before Deploy: {:?}", sk.log);
    confirm(&b, &jar, &mut sk, &mut h);
    assert_eq!(
        writes(&sk),
        ["check", "save", "program"],
        "the map, then the program, nothing else: {:?} ({:?})",
        sk.log,
        h.bv().projects.deploy
    );
    assert!(
        matches!(h.bv().projects.deploy, Deploy::Done(_)),
        "{:?}",
        h.bv().projects.deploy
    );
    assert_eq!(sk.state(), State::Running, "the new program runs");
    assert!(sk.source().contains("light_switch"), "{}", sk.source());
    assert!(sk.view.io_map.contains("light_switch"), "{}", sk.view.io_map);
}

/// The new program refused after the map was saved: the Skipper, stopped
/// by the save, is left stopped. The page sends no Run or Restart after
/// the refusal, never back on its old program against renamed points, and
/// the deploy ends refused with the compiler's line.
#[test]
fn a_program_refused_after_the_list_save_leaves_the_skipper_stopped() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut sk = Board::new(RUNNING_USES_DI_00);
    sk.refuse_program = true;
    let mut h = skipper_page(&b, &jar, &mut sk);
    let _ = open_sheet(&b, &jar, &mut sk, &mut h);
    confirm(&b, &jar, &mut sk, &mut h);
    for _ in 0..20 {
        step(&b, &jar, &mut sk, &mut h);
    }
    assert_eq!(
        writes(&sk),
        ["check", "save", "program"],
        "no Run or Restart after the refusal: {:?}",
        sk.log
    );
    assert_eq!(sk.state(), State::Stopped, "left stopped");
    assert!(sk.source().contains("iologik_e1213_di_00"), "{}", sk.source());
    let Deploy::Failed(why) = h.bv().projects.deploy.clone() else {
        panic!("refused: {:?}", h.bv().projects.deploy)
    };
    assert!(why.contains(REFUSED_LINE), "the compiler's line: {why}");
}
