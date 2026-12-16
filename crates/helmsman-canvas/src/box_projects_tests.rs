//! The Editor's projects and forcing against the real box: helmsman-plc's
//! API with projects, forces and accounts (alice an engineer, bob an
//! operator) over a runtime scanning on its own thread and a real store.
//! Every request is the [`PReq`] the page made, carried out over a socket
//! the way the browser's `fetch` does (same origin, the session cookie,
//! `X-Helmsman-Request`); the clicks go through egui, headless.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use helmsman_iec::{ImageSizes, compile};
use helmsman_io::local::Channels;
use helmsman_plc::api::swap::Scene;
use helmsman_plc::api::{
    Api, Approval, Catalog, Config, Devices, Extras, Limits, Live, MemAudit, MemProposals, ModuleInfo, More,
    Plant, Publisher, Shared, swap,
};
use helmsman_plc::force::{self, Forces};
use helmsman_plc::link::LinkSet;
use helmsman_plc::manifest::ModuleDir;
use helmsman_plc::policy::account::{Accounts, Logins};
use helmsman_plc::policy::pin::{Gate, Pins};
use helmsman_plc::policy::{FLOOR, Role};
use helmsman_plc::project::Projects;
use helmsman_plc::record::{RecordConfig, Recorder};
use helmsman_plc::spec::Defaults;
use helmsman_plc::store::{ChangeSet, Meta, ModuleFiles, Store};
use helmsman_plc::{Runtime, SignalTable, Window};
use serde_json::Value as Json;

use crate::app::App;
use crate::box_projects::{Answer, BoxProjects, Buf, Deploy, PReq, Pending};
use crate::box_tests::sse;
use crate::box_view::BoxView;
use crate::projects::{Act, Workspace};
use crate::remote::{Cmd, Msg, Stream};
use crate::review::Session;
use crate::review_view::ReviewView;

pub(crate) const ALICE: &str = "alice-engineer-pw";
pub(crate) const BOB: &str = "bob-operator-pw";

const MANIFEST: &str = "\
name     conveyor
author   Test
scan_ms  2
reads    start
drives   lamp
";

const SOURCE: &str = "PROGRAM conveyor
VAR_INPUT
  start : BOOL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
END_VAR
lamp := start;
END_PROGRAM
";

const MAP: &str = "\
in  start bool box di:0
out lamp  bool box do:0 safe=false
out horn  bool box do:1 safe=false
";

/// A function block in one file, used by the PROGRAM in another.
const BLOCKS: &str = "\
FUNCTION_BLOCK Latch
VAR_INPUT
  set : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  q : BOOL;
END_VAR
q := (q OR set) AND NOT reset;
END_FUNCTION_BLOCK
";

const MAIN: &str = "\
PROGRAM conveyor
VAR_INPUT
  start : BOOL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
END_VAR
VAR
  l : Latch;
END_VAR
l(set := start, reset := FALSE);
lamp := l.q;
END_PROGRAM
";

fn running() -> ChangeSet {
    ChangeSet {
        modules: BTreeMap::from([("conveyor".to_string(), ModuleFiles::st(MANIFEST, SOURCE))]),
        io_map: Some(MAP.into()),
        calendar: None,
    }
}

fn tmp(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "helmsman-canvas-projects-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if ok() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

/// The box, as `helmsman-plc --projects --api` runs it with accounts.
pub struct Bench {
    api: Option<Api>,
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    scan: Option<JoinHandle<()>>,
    dirs: Vec<PathBuf>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.api.take();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.scan.take() {
            let _ = t.join();
        }
        for d in &self.dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// A browser: its session cookie.
#[derive(Default)]
pub struct Jar(Mutex<Option<String>>);

impl Jar {
    fn get(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn set(&self, v: Option<String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = v;
    }
}

impl Bench {
    #[allow(clippy::too_many_lines)]
    pub fn new() -> Self {
        Self::build(false)
    }

    /// `links`: run device links, so a deploy may change the map.
    pub fn build(links: bool) -> Self {
        Self::build_with(links, None)
    }

    /// A box whose device library is the index at `library` (no network
    /// scan), as `--devices-index URL` runs it.
    pub fn with_library(library: &str) -> Self {
        Self::build_with(false, Some(library.to_string()))
    }

    fn build_with(links: bool, library: Option<String>) -> Self {
        let d = Defaults {
            period: Duration::from_millis(2),
            i: Window::new(0, 0),
            q: Window::new(0, 0),
            m: 16,
        };
        let md = ModuleDir::from_text(Path::new("conveyor"), MANIFEST, SOURCE.into(), &d).unwrap();
        let sizes = ImageSizes {
            i: md.spec.i.len,
            q: md.spec.q.len,
            m: md.spec.m,
        };
        let module = md.module(compile(SOURCE, sizes).unwrap()).unwrap();
        let parsed = helmsman_io::text::parse(MAP).unwrap();
        let table = SignalTable::new(&parsed.map, &parsed.safe).unwrap();
        let mut rt = Runtime::with_signals(32, 32, vec![module], &table).unwrap();
        let start = table.index("start").unwrap();
        let modules = vec![
            ModuleInfo::of(
                &rt,
                "conveyor",
                "conveyor".into(),
                SOURCE.into(),
                Some(md.manifest.clone()),
            )
            .unwrap(),
        ];
        let catalog = Catalog {
            signals: Catalog::signals(&table, Some(&parsed.map), &modules),
            modules,
        };
        let meta = Meta {
            author: "Test".into(),
            prompt: String::new(),
            approver: None,
            time_ms: 1,
        };
        let store = tmp("store");
        Store::open(&store).unwrap().commit(&running(), &meta).unwrap();
        let state = tmp("state");
        let mut a = Accounts::default();
        a.add("alice", Role::Engineer, ALICE, 1, [1; 16]).unwrap();
        a.add("bob", Role::Operator, BOB, 1, [2; 16]).unwrap();
        a.save(&state).unwrap();
        let recorder = Recorder::new(&table, RecordConfig::default(), None);
        let plant_table = table.clone();
        let table = Arc::new(Mutex::new(table));
        let devices = Arc::new(Devices::new(["box".to_string()]));
        let (handle, swapper) = swap::channel(Duration::from_secs(5));
        // As the real binary does: a deploy may change the map, and the
        // device links follow. Off otherwise, so `start` stays as held below.
        let handle = if links {
            let dv = Arc::clone(&devices);
            let mut set = LinkSet::new(
                Arc::clone(&table),
                Arc::new(helmsman_io::open),
                Arc::new(|| Box::new(Channels::new())),
                Arc::new(move |r: &helmsman_plc::link::LinkReport| {
                    dv.set(&r.name, r.error.clone());
                }),
            );
            set.start(&parsed.map).unwrap();
            handle.with_links(Arc::new(Mutex::new(set)))
        } else {
            handle
        };
        let t0 = Instant::now();
        let approval =
            Approval {
                policy: FLOOR,
                gate: Gate::new(Pins::default(), FLOOR.lockout, Arc::new(Instant::now)).with_logins(
                    Logins::new(state.clone(), 1, FLOOR.lockout, Arc::new(Instant::now)),
                ),
                plant: Plant {
                    table: plant_table,
                    i_len: 32,
                    q_len: 32,
                    defaults: d,
                    record: Some(recorder.tap()),
                },
                swap: handle,
            };
        let live = Arc::new(Live::default());
        let cfg = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            token: crate::box_tests::TOKEN.into(),
            limits: Limits::default(),
            stream_every: Duration::from_millis(20),
            memory: 16,
            log: Arc::new(|_: &str| {}),
        };
        let shared = Shared {
            catalog,
            live: Arc::clone(&live),
            devices,
            audit: Box::new(MemAudit::new(100_000)),
            proposals: Box::new(MemProposals::new(1000)),
            running: Some(running()),
            snapshots: Some(Mutex::new(Store::open(&store).unwrap())),
            approval: Some(approval),
            chat: None,
        };
        let forces = Arc::new(Forces::default());
        let more = More {
            projects: Some(Projects::in_state_dir(&state).unwrap()),
            forces: Some(Arc::clone(&forces)),
            discovery: helmsman_plc::api::discover::Discovery {
                library,
                ..helmsman_plc::api::discover::Discovery::default()
            },
            ..More::default()
        };
        let api = Api::start_box(cfg, shared, Extras::default(), None, more).unwrap();
        let addr = api.addr();
        let stop = Arc::new(AtomicBool::new(false));
        let ticks = Arc::new(AtomicU64::new(0));
        let scan = {
            let (stop, table, ticks) = (Arc::clone(&stop), Arc::clone(&table), Arc::clone(&ticks));
            let mut publisher = Publisher::new(live, Duration::from_millis(5));
            let mut reader = force::Reader::default();
            let mut scene = Scene {
                calendar: None,
                recorder: Some(recorder),
                wall: None,
            };
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    {
                        let mut t = table.lock().unwrap_or_else(PoisonError::into_inner);
                        // The I/O read: start is held on.
                        if !links {
                            t.set_input(start, Some(helmsman_io::Value::Bool(true)));
                        }
                        let mut inputs = vec![0u8; 32];
                        swapper.serve_scene(&mut rt, &mut t, Some(&mut scene));
                        reader.apply(&forces, &mut inputs, &mut t);
                        let now = t0.elapsed();
                        if let Some(r) = &mut scene.recorder {
                            r.observe(now, &t);
                        }
                        rt.tick_with(now, &inputs, &mut t);
                        publisher.publish(now, &rt, &t);
                    }
                    ticks.fetch_add(1, Ordering::Relaxed);
                    thread::sleep(Duration::from_millis(1));
                }
            })
        };
        wait("a recorded window", || ticks.load(Ordering::Relaxed) > 20);
        Self {
            api: Some(api),
            addr,
            stop,
            scan: Some(scan),
            dirs: vec![store, state],
        }
    }

    /// Sends `head` and `body`; the status, `Set-Cookie`s and body.
    fn raw(&self, head: &str, body: &[u8]) -> (u16, Vec<String>, Vec<u8>) {
        let mut s = TcpStream::connect(self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        s.write_all(head.as_bytes()).unwrap();
        // A box that refuses a body too large for it may answer and close
        // before the whole body is sent: the answer is still read.
        let _ = s.write_all(body);
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(out.len());
        let head = String::from_utf8_lossy(&out[..split]).into_owned();
        let body = out.get(split + 4..).unwrap_or_default().to_vec();
        let cookies = head
            .lines()
            .filter_map(|l| l.strip_prefix("Set-Cookie: "))
            .map(str::to_string)
            .collect();
        (
            head.get(9..12).and_then(|s| s.parse().ok()).unwrap_or(0),
            cookies,
            body,
        )
    }

    /// Carries out `req` the way `web::ProjHttp` does in the browser whose
    /// cookies are `jar`.
    pub fn send(&self, jar: &Jar, req: &PReq) -> Answer {
        let body = req.body.clone().unwrap_or_default();
        let mut head = format!("{} {} HTTP/1.1\r\nHost: box\r\n", req.method, req.url);
        if req.method != "GET" {
            head.push_str("X-Helmsman-Request: 1\r\nOrigin: http://box\r\n");
        }
        if let Some(c) = jar.get() {
            let _ = write!(head, "Cookie: helmsman_session={c}\r\n");
        }
        if req.body.is_some() {
            let _ = write!(
                head,
                "Content-Type: {}\r\nContent-Length: {}\r\n",
                req.ctype,
                body.len()
            );
        }
        head.push_str("\r\n");
        let (status, cookies, body) = self.raw(&head, &body);
        for c in cookies {
            let v = c
                .strip_prefix("helmsman_session=")
                .and_then(|r| r.split(';').next())
                .unwrap_or_default();
            jar.set((!c.contains("Max-Age=0") && !v.is_empty()).then(|| v.to_string()));
        }
        Answer {
            status,
            retry_after: None,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    /// Signs `user` in, as the header's panel does: the cookie lands in
    /// `jar`; the session as the page knows it.
    pub fn login(&self, jar: &Jar, user: &str, password: &str) -> Session {
        let body = serde_json::json!({ "user": user, "password": password }).to_string();
        let head = format!(
            "POST /api/login HTTP/1.1\r\nHost: box\r\nX-Helmsman-Request: 1\r\nOrigin: http://box\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (status, cookies, out) = self.raw(&head, body.as_bytes());
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&out));
        let c = cookies.iter().find_map(|c| {
            c.strip_prefix("helmsman_session=")
                .and_then(|r| r.split(';').next())
        });
        jar.set(c.map(str::to_string));
        let j: Json = serde_json::from_slice(&out).unwrap();
        Session {
            user: j["user"].as_str().map(str::to_string),
            role: j["role"].as_str().unwrap().to_string(),
        }
    }

    /// `GET path` as the page in `jar` reads: its session cookie and
    /// nothing else (every read needs a session, card read-lock: signed
    /// out, this is a 401).
    pub fn get_in(&self, jar: &Jar, path: &str) -> (u16, Vec<u8>) {
        let cookie = jar
            .get()
            .map(|s| format!("Cookie: helmsman_session={s}\r\n"))
            .unwrap_or_default();
        let (s, _, b) = self.raw(&format!("GET {path} HTTP/1.1\r\nHost: box\r\n{cookie}\r\n"), b"");
        (s, b)
    }

    /// The first `n` events of the stream at `path`, as the page in `jar`
    /// opens it (its cookie alone, as an `EventSource` sends it).
    pub fn events_in(&self, jar: &Jar, path: &str, n: usize) -> Vec<(String, String)> {
        let cookie = jar
            .get()
            .map(|s| format!("Cookie: helmsman_session={s}\r\n"))
            .unwrap_or_default();
        self.events_with(path, n, &cookie)
    }

    /// `GET path` as the test itself looks at the box: the box token.
    pub fn get(&self, path: &str) -> (u16, Vec<u8>) {
        let (s, _, b) = self.raw(
            &format!(
                "GET {path} HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {}\r\n\r\n",
                crate::box_tests::TOKEN
            ),
            b"",
        );
        (s, b)
    }

    pub fn json(&self, path: &str) -> Json {
        serde_json::from_slice(&self.get(path).1).unwrap()
    }

    /// The first `n` events of the stream at `path`, with the box token.
    pub fn events(&self, path: &str, n: usize) -> Vec<(String, String)> {
        let auth = format!("Authorization: Bearer {}\r\n", crate::box_tests::TOKEN);
        self.events_with(path, n, &auth)
    }

    fn events_with(&self, path: &str, n: usize, headers: &str) -> Vec<(String, String)> {
        let mut s = TcpStream::connect(self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: box\r\n{headers}\r\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut buf = String::new();
        let mut chunk = [0u8; 8192];
        loop {
            // A refused stream (401 signed out) is no events at all.
            if let Some(head) = buf.split_once("\r\n\r\n").map(|(h, _)| h)
                && !head.starts_with("HTTP/1.1 200")
            {
                return Vec::new();
            }
            let events = sse(&buf);
            if events.len() >= n {
                return events.into_iter().take(n).collect();
            }
            assert!(Instant::now() < deadline, "{n} events from {path}");
            if let Ok(k) = s.read(&mut chunk) {
                if k == 0 {
                    return Vec::new();
                }
                buf.push_str(&String::from_utf8_lossy(&chunk[..k]));
            }
        }
    }
}

/// Sends everything `p` has queued, and what that queues, until quiet.
pub fn settle(b: &Bench, jar: &Jar, p: &mut BoxProjects) {
    for _ in 0..40 {
        let reqs = p.poll();
        if reqs.is_empty() {
            return;
        }
        for q in reqs {
            let a = b.send(jar, &q);
            p.answer(q.call, &a);
        }
    }
    panic!("the projects never went quiet");
}

/// A page with projects open, signed in as `who` (`None`: signed out).
pub(crate) fn page(b: &Bench, jar: &Jar, who: Option<(&str, &str)>) -> BoxView {
    let mut v = BoxView::new();
    v.session = who.map(|(u, p)| b.login(jar, u, p));
    settle(b, jar, &mut v.projects);
    v
}

/// One request queue of `v` (state and projects) carried out, as the
/// browser's transports would, at page time `now`.
pub(crate) fn pump(b: &Bench, jar: &Jar, v: &mut BoxView, ctx: &egui::Context, now: f64) {
    let cmds = std::mem::take(&mut v.sent);
    let reqs = std::mem::take(&mut v.psent);
    let mut msgs = Vec::new();
    for c in cmds {
        match c {
            Cmd::Get(what, url) => {
                let (s, body) = b.get_in(jar, &url);
                let body = String::from_utf8_lossy(&body).into_owned();
                msgs.push(Msg::Got(
                    what,
                    if s == 200 {
                        Ok(body)
                    } else {
                        Err(format!("HTTP {s}"))
                    },
                ));
            }
            Cmd::Listen(stream, url) => {
                // Signed out the box refuses the stream (401): the browser
                // would report it failed.
                let events = b.events_in(jar, &url, 1);
                if events.is_empty() {
                    msgs.push(Msg::Failed(stream));
                    continue;
                }
                msgs.push(Msg::Opened(stream));
                for (name, data) in events {
                    msgs.push(Msg::Event(stream, name, data));
                }
            }
            Cmd::Close(_) => {}
        }
    }
    let answers = reqs
        .into_iter()
        .map(|q| {
            let a = b.send(jar, &q);
            (q.call, a)
        })
        .collect();
    v.step_all(ctx, msgs, answers, now);
}

/// A fresh values event from the box, into `v`.
fn values(b: &Bench, v: &mut BoxView, now: f64) {
    for (name, data) in b.events("/api/events", 1) {
        v.state.apply(Msg::Event(Stream::Values, name, data), now);
    }
}

fn files(p: &BoxProjects) -> Vec<String> {
    p.open.as_ref().unwrap().bufs.keys().cloned().collect()
}

/// Makes project `name` with `files` through the page, as an engineer.
pub(crate) fn make(b: &Bench, jar: &Jar, p: &mut BoxProjects, name: &str, with: &[(&str, &str)]) {
    p.create(name, None);
    settle(b, jar, p);
    assert_eq!(
        p.open.as_ref().map(|o| o.name.as_str()),
        Some(name),
        "{:?}",
        p.notice
    );
    for (f, text) in with {
        p.new_file(f);
        settle(b, jar, p);
        p.open_file(f);
        p.current_mut().unwrap().text = (*text).to_string();
    }
    assert!(p.dirty() || with.is_empty());
    p.save();
    settle(b, jar, p);
    assert!(!p.dirty(), "{:?}", p.notice);
}

// ---- the headless app ----

struct Harness {
    ctx: egui::Context,
    app: App,
    time: f64,
    shapes: Vec<egui::epaint::ClippedShape>,
    /// How soon the last frame asked to be drawn again, unasked
    /// (`Duration::MAX`): a real page draws nothing more until then, or
    /// until an event comes.
    repaint: Duration,
}

impl Harness {
    fn new(bv: BoxView, session: Option<Session>) -> Self {
        let mut app = App::boxed();
        let mut r = ReviewView::new();
        r.state.session = session;
        app.review = Some(r);
        app.boxv = Some(bv);
        // The Messages are folded here: the tabs' tests want the left
        // pane's whole height (`h.app.chrome.msgs = true` opens them).
        app.chrome.msgs = false;
        let mut h = Self {
            ctx: egui::Context::default(),
            app,
            time: 0.0,
            shapes: Vec::new(),
            repaint: Duration::MAX,
        };
        h.frame(vec![]);
        h.frame(vec![]);
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.time += 1.0 / 60.0;
        let Self { ctx, app, .. } = self;
        let mut out = ctx.run_ui(input, |ui| app.show(ui));
        out.textures_delta.clear();
        self.repaint = out
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);
        self.shapes = out.shapes;
    }

    /// Whether the last frame drew a piece of text containing `needle`.
    fn drew(&self, needle: &str) -> bool {
        fn walk(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Vec(v) => v.iter().any(|s| walk(s, needle)),
                egui::Shape::Text(t) => t.galley.job.text.contains(needle),
                _ => false,
            }
        }
        self.shapes.iter().any(|c| walk(&c.shape, needle))
    }

    fn click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
    }

    /// A right click at `at` (opens a context menu).
    fn right_click(&mut self, at: Pos2) {
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![press(true)]);
        self.frame(vec![press(false)]);
        self.frame(vec![]);
    }

    fn key(&mut self, key: egui::Key) {
        self.chord(Modifiers::NONE, key);
    }

    fn chord(&mut self, modifiers: Modifiers, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            }]);
        }
    }

    #[track_caller]
    fn rect(&self, key: &str) -> Rect {
        self.app.chrome.rect(key).unwrap_or_else(|| {
            let keys: Vec<&String> = self.app.chrome.hits.iter().map(|(k, _)| k).collect();
            panic!("no {key} on screen: {keys:?}")
        })
    }

    #[track_caller]
    fn press(&mut self, key: &str) {
        // File, Edit, View and Help are the submenus of the one menu.
        if key.starts_with("bar ") && key != "bar menu" {
            // A menu an item just closed is gone a frame later.
            self.frame(vec![]);
        }
        if key.starts_with("bar ") && key != "bar menu" && self.app.chrome.rect(key).is_none() {
            let at = self.rect("bar menu").center();
            self.click(at);
        }
        let at = self.rect(key).center();
        self.click(at);
    }

    fn bv(&mut self) -> &mut BoxView {
        self.app.boxv.as_mut().unwrap()
    }

    fn has(&self, key: &str) -> bool {
        self.app.chrome.rect(key).is_some()
    }

    /// Applies the held change the one way the Describe row offers while
    /// a deploy can follow: the green arrow at the row's right end. It
    /// applies the change as a version in History and goes on to deploy
    /// it (runs it in the page; on a box, opens "What changes on the
    /// machine" once the save lands). The held change has no Apply tick
    /// beside it then, and Send is not drawn with the arrow (docs/UI.md,
    /// Nick 2026-12-05: "even having 2 to me is tacky").
    #[track_caller]
    fn apply_by_arrow(&mut self) {
        assert!(
            self.app.chrome.rect("agent apply").is_none(),
            "no Apply tick while the arrow can apply"
        );
        assert!(
            self.app.chrome.rect("agent send").is_none(),
            "one button at the row's end: the arrow, not Send"
        );
        self.press("agent deploy");
    }

    /// What the page sent: a click queues, the next frame sends.
    fn sent(&mut self) -> Vec<PReq> {
        self.frame(vec![]);
        std::mem::take(&mut self.bv().psent)
    }

    /// Frames for `secs` of page time (panels slide open).
    fn wait(&mut self, secs: f64) {
        let end = self.time + secs;
        while self.time < end {
            self.frame(vec![]);
        }
    }
}

/// Presses `key` on the page `v` is, the Describe tab up, as a click
/// does; what it asks of the box stays queued in `v` for [`pump`]. The
/// page is drawn by itself, so what the test set on it (a watched node)
/// stays as it was.
pub(crate) fn press_on_box(v: &mut BoxView, key: &str) {
    on_box_page(v, key, true);
}

/// Whether `key` is drawn on the page `v` is, the Describe tab up.
pub(crate) fn drawn_on_box(v: &mut BoxView, key: &str) -> bool {
    on_box_page(v, key, false)
}

fn on_box_page(v: &mut BoxView, key: &str, press: bool) -> bool {
    let ctx = egui::Context::default();
    let mut chrome = crate::editor::Chrome::default();
    chrome.msgs = false;
    chrome.dock(crate::editor::Pane::Claude, true);
    let mut time = 0.0;
    let mut frame = |v: &mut BoxView, chrome: &mut crate::editor::Chrome, events: Vec<Event>| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 1180.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        time += 1.0 / 60.0;
        chrome.hits.clear();
        let mut out = ctx.run_ui(input, |ui| v.show(ui, chrome));
        out.textures_delta.clear();
    };
    frame(v, &mut chrome, vec![]);
    frame(v, &mut chrome, vec![]);
    if chrome.rect("agent instruction").is_none()
        && let Some(r) = chrome.rect("tab claude")
    {
        let at = r.center();
        for e in [
            vec![Event::PointerMoved(at)],
            vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
            vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }],
            vec![],
        ] {
            frame(v, &mut chrome, e);
        }
    }

    if !press {
        return chrome.rect(key).is_some();
    }
    let at = chrome
        .rect(key)
        .unwrap_or_else(|| {
            let keys: Vec<&String> = chrome.hits.iter().map(|(k, _)| k).collect();
            panic!("no {key} on screen: {keys:?}")
        })
        .center();
    for e in [
        vec![Event::PointerMoved(at)],
        vec![Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }],
        vec![Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }],
        vec![],
    ] {
        frame(v, &mut chrome, e);
    }
    true
}

/// The answer is held on the box's page too (docs/UI.md "Show Changes"):
/// nothing was sent to be written. The green arrow by Send, as a person
/// presses it: it applies the change, and the PUT it queues goes with the
/// next [`pump`]; the deploy sheet waits for that save and a second press.
/// While the arrow can apply there is no Apply tick (docs/UI.md, Nick
/// 2026-12-05: "even having 2 to me is tacky").
#[track_caller]
pub(crate) fn apply_on_box(v: &mut BoxView) {
    assert!(
        v.instruct.pending.is_some(),
        "a change is held: {:?}",
        v.instruct.outcome
    );
    assert!(
        !v.psent.iter().any(|q| q.method == "PUT"),
        "nothing is written before Apply: {:?}",
        v.psent
    );
    let refusal = v.instruct.pending.as_ref().and_then(|p| p.summary.refusal());
    assert!(!drawn_on_box(v, "agent apply"), "no Apply tick beside the arrow");
    assert!(!drawn_on_box(v, "agent send"), "the arrow, not Send");
    press_on_box(v, "agent deploy");
    assert!(
        v.instruct.pending.is_none(),
        "Apply took the held change: {:?} {refusal:?}",
        v.instruct.outcome
    );
}

/// Apply by its tick, where the green arrow cannot apply and deploy the
/// held change (a deploy under way): the tick shows with its why.
#[track_caller]
pub(crate) fn apply_by_tick_on_box(v: &mut BoxView) {
    assert!(
        v.instruct.pending.is_some(),
        "a change is held: {:?}",
        v.instruct.outcome
    );
    press_on_box(v, "agent apply");
}

// ---- the tests ----

/// Nick 2026-11-01 (project-history): the page lists the box's revisions
/// after each save, reads one whole, and restores it as an engineer.
#[test]
fn the_page_lists_reads_and_restores_the_boxs_revisions() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    settle(&b, &jar, p);
    let base = p.history.len();
    assert!(base >= 1, "{:?}", p.history);
    assert_eq!(p.history[0].what, "saved main.st");
    assert_eq!(p.history[0].by, "alice (engineer)");
    p.open_file("main.st");
    let edited = MAIN.replace("reset := FALSE", "reset := NOT start");
    p.current_mut().unwrap().text.clone_from(&edited);
    p.save();
    settle(&b, &jar, p);
    assert_eq!(p.history.len(), base + 1, "a save is a revision");
    // The last revision `make` wrote holds MAIN (its first is the empty file).
    let last = u32::try_from(base).unwrap();
    p.read_revision("line", last);
    settle(&b, &jar, p);
    let view = p.revision.clone().expect("the revision on view");
    assert_eq!(view.row.n, last);
    assert_eq!(view.files["main.st"], MAIN);
    assert_eq!(view.page, None);
    p.restore("line", last);
    settle(&b, &jar, p);
    assert!(p.revision.is_none(), "shut after the restore");
    assert_eq!(p.current().unwrap().text, MAIN, "the file came back");
    assert_eq!(p.history.len(), base + 2);
    assert_eq!(p.history[base + 1].what, format!("restored revision {last}"));
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], MAIN);
    // An operator sees the history and cannot restore.
    let jar2 = Jar::default();
    let mut w = page(&b, &jar2, Some(("bob", BOB)));
    let q = &mut w.projects;
    q.open_project("line");
    settle(&b, &jar2, q);
    assert_eq!(q.history.len(), base + 2);
    q.restore("line", 2);
    settle(&b, &jar2, q);
    assert_eq!(q.history.len(), base + 2, "nothing restored");
    assert!(
        q.notice
            .as_ref()
            .is_some_and(|(n, err)| *err && n.contains("not restored")),
        "{:?}",
        q.notice
    );
}

#[test]
fn an_engineer_lists_opens_edits_saves_and_deploys_a_project_on_the_box() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    assert_eq!(p.available, Some(true));
    assert!(p.projects.is_empty() && p.open.is_none(), "{:?}", p.projects);

    make(
        &b,
        &jar,
        p,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    assert_eq!(files(p), ["blocks.st", "io.map", "main.st"]);
    assert_eq!(
        p.projects.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["line"]
    );
    // Saved on the box, as typed.
    let on_box = b.json("/api/projects/line/files/main.st");
    assert_eq!(on_box["text"], MAIN);

    // Another page (signed in: every read needs a session, card read-lock)
    // lists it and opens it with every file.
    let mut other = BoxProjects::new();
    let jar2 = Jar::default();
    b.login(&jar2, "bob", BOB);
    settle(&b, &jar2, &mut other);
    assert_eq!(other.open.as_ref().unwrap().name, "line");
    assert_eq!(files(&other), ["blocks.st", "io.map", "main.st"]);
    assert_eq!(other.current().unwrap().text, MAIN, "main.st first");
    assert!(!other.dirty());

    // An edit is dirty until saved, and saving it carries the version read.
    p.open_file("main.st");
    let edited = MAIN.replace("reset := FALSE", "reset := NOT start");
    p.current_mut().unwrap().text.clone_from(&edited);
    assert!(p.dirty());
    p.save();
    settle(&b, &jar, p);
    assert!(!p.dirty());
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        edited.as_str()
    );

    // Deploy: check, the replay the floor wants, deploy; what runs is said.
    p.deploy();
    settle(&b, &jar, p);
    let Deploy::Done(what) = &p.deploy else {
        panic!("not deployed: {:?} {:?}", p.deploy, p.diags);
    };
    assert!(what.starts_with("line is running: conveyor"), "{what}");
    assert_eq!(p.running.as_deref(), Some("line"));
    assert!(p.projects[0].running);
    let running = b.json("/api/running");
    assert_eq!(
        (running["project"].as_str(), running["current"].as_bool()),
        (Some("line"), Some(true))
    );
    v.step_all(&egui::Context::default(), vec![], vec![], 0.0);
    assert!(
        v.sent
            .iter()
            .any(|c| matches!(c, Cmd::Get(_, u) if u == "/api/modules")),
        "the module list is read again after a deploy: {:?}",
        v.sent
    );

    // Unsaved edits are saved first when deploying.
    let p = &mut v.projects;
    p.current_mut().unwrap().text = MAIN.to_string();
    p.deploy();
    assert_eq!(p.deploy, Deploy::Saving);
    settle(&b, &jar, p);
    assert!(matches!(p.deploy, Deploy::Done(_)), "{:?}", p.deploy);
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], MAIN);

    // Files: new, renamed, deleted; projects: copied, renamed, deleted.
    p.new_file("extra.st");
    settle(&b, &jar, p);
    p.current_mut().unwrap().text = "FUNCTION_BLOCK x\nEND_FUNCTION_BLOCK\n".into();
    p.save();
    settle(&b, &jar, p);
    p.rename_file("extra.st", "more.st");
    settle(&b, &jar, p);
    assert!(files(p).contains(&"more.st".to_string()) && !files(p).contains(&"extra.st".to_string()));
    assert_eq!(
        b.json("/api/projects/line/files/more.st")["text"],
        "FUNCTION_BLOCK x\nEND_FUNCTION_BLOCK\n"
    );
    assert_eq!(b.get("/api/projects/line/files/extra.st").0, 404);
    p.delete_file("more.st");
    settle(&b, &jar, p);
    assert_eq!(files(p), ["blocks.st", "io.map", "main.st"]);
    p.create("line-b", Some("line"));
    settle(&b, &jar, p);
    assert_eq!(p.open.as_ref().unwrap().name, "line-b");
    assert_eq!(files(p), ["blocks.st", "io.map", "main.st"]);
    p.rename("line-b", "line-c");
    settle(&b, &jar, p);
    assert_eq!(p.open.as_ref().unwrap().name, "line-c");
    p.delete("line");
    settle(&b, &jar, p);
    let (msg, err) = p.notice.clone().unwrap();
    assert!(
        err && msg.contains("not deleted"),
        "the running project stays: {msg}"
    );
    p.delete("line-c");
    settle(&b, &jar, p);
    let names: Vec<&str> = p.projects.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["line"]);
    assert_eq!(p.open.as_ref().unwrap().name, "line", "back to the one running");

    // Download is the box's own zip; upload it back as another project.
    p.download();
    assert_eq!(p.downloads, ["/api/projects/line/zip"]);
    let (status, zip) = b.get("/api/projects/line/zip");
    assert_eq!(status, 200);
    p.upload("Line Copy.zip", zip.clone(), false);
    settle(&b, &jar, p);
    assert_eq!(p.open.as_ref().unwrap().name, "line-copy", "{:?}", p.notice);
    assert_eq!(files(p), ["blocks.st", "io.map", "main.st"]);
    assert_eq!(b.get("/api/projects/line-copy/zip").1, zip, "byte for byte");
    // Again: taken, so the page offers to replace it.
    p.upload("line copy.zip", zip, false);
    settle(&b, &jar, p);
    assert!(p.pending.is_some(), "{:?}", p.notice);
    p.replace();
    settle(&b, &jar, p);
    assert!(
        p.pending.is_none() && !p.notice.as_ref().unwrap().1,
        "{:?}",
        p.notice
    );
    // A single .st goes into the open project; an L5X the box cannot
    // convert is refused, in the box's words.
    p.upload(
        "Extra.st",
        b"FUNCTION f : INT\n  f := 1;\nEND_FUNCTION\n".to_vec(),
        false,
    );
    settle(&b, &jar, p);
    assert!(files(p).contains(&"Extra.st".to_string()), "{:?}", p.notice);
    assert_eq!(
        p.current().unwrap().text,
        "FUNCTION f : INT\n  f := 1;\nEND_FUNCTION\n"
    );
    p.upload("plant.L5X", b"<RSLogix5000Content/>".to_vec(), false);
    settle(&b, &jar, p);
    let (msg, err) = p.notice.clone().unwrap();
    assert!(err && msg.contains("plant.L5X is not converted"), "{msg}");
}

#[test]
fn a_stale_save_is_a_409_and_reload_brings_the_boxs_text() {
    let b = Bench::new();
    let (ja, jb) = (Jar::default(), Jar::default());
    let mut a = page(&b, &ja, Some(("alice", ALICE)));
    make(&b, &ja, &mut a.projects, "line", &[("main.st", MAIN)]);
    // A second engineer's page, the same project open.
    let mut c = page(&b, &jb, Some(("alice", ALICE)));
    assert_eq!(c.projects.current().unwrap().text, MAIN);

    a.projects.current_mut().unwrap().text = format!("(* first *)\n{MAIN}");
    a.projects.save();
    settle(&b, &ja, &mut a.projects);
    assert!(!a.projects.dirty());

    c.projects.current_mut().unwrap().text = format!("(* second *)\n{MAIN}");
    c.projects.save();
    settle(&b, &jb, &mut c.projects);
    assert_eq!(c.projects.conflict.as_deref(), Some("main.st"));
    let (msg, err) = c.projects.notice.clone().unwrap();
    assert!(err && msg.contains("Someone else saved main.st"), "{msg}");
    assert!(c.projects.dirty(), "the edits stay until reloaded");
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        format!("(* first *)\n{MAIN}"),
        "the first save stands"
    );
    // The toolbar offers Reload; it brings the box's text.
    let mut h = Harness::new(c, None);
    h.app.chrome.msgs = true;
    h.frame(vec![]);
    // The notice is long in a narrow pane: it scrolls inside the Messages
    // and Reload is under it.
    let at = h.rect("notice").center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: Vec2::new(0.0, -600.0),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
    }]);
    h.wait(0.2);
    h.press("reload");
    let reqs = h.sent();
    for q in reqs {
        let ans = b.send(&jb, &q);
        h.bv().projects.answer(q.call, &ans);
    }
    let p = &h.bv().projects;
    assert_eq!(p.conflict, None);
    assert_eq!(p.current().unwrap().text, format!("(* first *)\n{MAIN}"));
    assert!(!p.dirty());
    // Saving now carries the new version and lands.
    let p = &mut h.bv().projects;
    p.current_mut().unwrap().text = format!("(* second *)\n{MAIN}");
    p.save();
    settle(&b, &jb, p);
    assert_eq!(p.conflict, None, "{:?}", p.notice);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        format!("(* second *)\n{MAIN}")
    );
}

/// A requirement test that wants the lamp off while start is held: red
/// against MAIN (the latch turns the lamp on).
const TEST_RED: &str = "\
(* The lamp stays off while start is held. *)
PROGRAM test_lamp
VAR_INPUT
  lamp : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  done : BOOL;
END_VAR
VAR
  t : TON;
  lamp_stays_off : ASSERT;
END_VAR
start := TRUE;
t(IN := TRUE, PT := T#50ms);
IF t.Q THEN
  lamp_stays_off(COND := NOT lamp);
  done := TRUE;
END_IF;
END_PROGRAM
";

/// The same test, wanting the lamp on: green against MAIN.
const TEST_GREEN: &str = "\
(* The lamp is on within 50 ms of start. *)
PROGRAM test_lamp
VAR_INPUT
  lamp : BOOL;
END_VAR
VAR_OUTPUT
  start : BOOL;
  done : BOOL;
END_VAR
VAR
  t : TON;
  lamp_follows_start : ASSERT;
END_VAR
start := TRUE;
t(IN := TRUE, PT := T#50ms);
IF t.Q THEN
  lamp_follows_start(COND := lamp);
  done := TRUE;
END_IF;
END_PROGRAM
";

/// Requirement tests on a box (TODO.md spec-tests): opening a project runs
/// its `test_*.st` files on the box, red or green with why; a red one
/// refuses no deploy (Nick, 2026-11-15) and is named beside what runs; a
/// save runs them again, and green, the deploy says nothing of them. (The
/// tab that listed them is archived, 2026-11-08.)
#[test]
fn requirement_tests_show_on_the_box_and_a_red_one_is_named_by_the_deploy_it_does_not_refuse() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(
        &b,
        &jar,
        p,
        "line",
        &[
            ("main.st", MAIN),
            ("blocks.st", BLOCKS),
            ("io.map", MAP),
            ("test_lamp.st", TEST_RED),
        ],
    );
    settle(&b, &jar, p);
    assert!(p.tests.ran, "opening the project ran its tests on the box");
    assert_eq!(p.tests.rows.len(), 1, "{:?}", p.tests);
    assert!(!p.tests.rows[0].passed());
    assert_eq!(
        p.tests.rows[0].requirement,
        "The lamp stays off while start is held."
    );
    assert!(
        p.tests.rows[0].why.starts_with("lamp stays off failed at "),
        "{:?}",
        p.tests
    );
    assert_eq!(p.tests.red().len(), 1);

    // Deploy: it runs, and what is said of it names the red test.
    p.deploy();
    settle(&b, &jar, p);
    let Deploy::Done(what) = &p.deploy else {
        panic!("a red test refused the deploy: {:?}", p.deploy);
    };
    assert!(
        what.contains("line is running")
            && what.contains("Requirement test test_lamp")
            && what.contains("is red"),
        "{what}"
    );
    assert_eq!(p.running.as_deref(), Some("line"));

    // Fixed and saved: the box runs them again, green, and deploys.
    let p = &mut v.projects;
    p.open_file("test_lamp.st");
    p.current_mut().unwrap().text = TEST_GREEN.to_string();
    p.save();
    settle(&b, &jar, p);
    assert!(p.tests.rows[0].passed(), "{:?}", p.tests);
    p.deploy();
    settle(&b, &jar, p);
    let Deploy::Done(what) = &p.deploy else {
        panic!("{:?} {:?}", p.deploy, p.tests);
    };
    assert!(!what.contains("red"), "green says nothing of tests: {what}");
    assert_eq!(p.running.as_deref(), Some("line"));
}

#[test]
fn compile_errors_name_file_and_line_and_a_click_opens_it_there() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let broken = MAIN.replace("lamp := l.q;", "lamp := l.q +;");
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("blocks.st", BLOCKS), ("main.st", &broken), ("io.map", MAP)],
    );
    let before = b.json("/api/running");
    v.projects.deploy();
    settle(&b, &jar, &mut v.projects);
    let Deploy::Failed(why) = &v.projects.deploy else {
        panic!("{:?}", v.projects.deploy);
    };
    assert!(why.contains("does not build"), "{why}");
    let d = v.projects.diags.first().expect("a diagnostic").clone();
    assert_eq!(
        (d.file.as_str(), d.line),
        ("main.st", 12),
        "{:?}",
        v.projects.diags
    );
    assert_eq!(b.json("/api/running"), before, "nothing changed");

    // In the app: the error under the editor, a click opens main.st at 12.
    let session = v.session.clone();
    v.projects.open_file("blocks.st");
    let mut h = Harness::new(v, session);
    h.app.chrome.show_code();
    h.wait(0.5);
    assert_eq!(
        h.bv().projects.open.as_ref().unwrap().current.as_deref(),
        Some("blocks.st")
    );
    h.press("diag 0");
    assert_eq!(
        h.bv().projects.open.as_ref().unwrap().current.as_deref(),
        Some("main.st")
    );
    assert_eq!(h.app.chrome.line, Some(12));
    h.app.chrome.msgs = true;
    h.frame(vec![]);
    assert!(h.app.chrome.rect("deploy failed").is_some());
}

#[test]
fn signed_out_or_below_engineer_everything_is_read_only() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut eng = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut eng.projects,
        "line",
        &[("main.st", MAIN), ("io.map", MAP)],
    );

    for who in [None, Some(("bob", BOB))] {
        let jar = Jar::default();
        let v = page(&b, &jar, who);
        let why = v.writable().unwrap_err();
        match who {
            None => {
                assert!(why.contains("Sign in as an engineer"), "{why}");
                // Signed out, the box answers no read (card read-lock):
                // nothing is listed or opened until a sign-in.
                assert!(v.projects.open.is_none(), "nothing listed or opened");
                continue;
            }
            Some(_) => assert!(
                why.contains("bob (operator)") && why.contains("only an engineer"),
                "{why}"
            ),
        }
        let session = v.session.clone();
        let mut h = Harness::new(v, session);
        h.app.chrome.show_code();
        h.wait(0.5);
        assert!(h.app.chrome.rect("read-only").is_some(), "the ST says why");
        // The editor takes no typing.
        let st = h.rect("read-only");
        h.click(st.left_bottom() + Vec2::new(60.0, 40.0));
        h.frame(vec![Event::Text("x".into())]);
        assert!(!h.bv().projects.dirty(), "typing changes nothing");
        // Save, Deploy, New, Delete do nothing; nothing is sent.
        h.bv()
            .projects
            .current_mut()
            .unwrap()
            .text
            .push_str("(* not mine *)");
        // The sidebar's buttons are on the Files tab; Rename and Delete
        // are its right-click menu's (disabled here) and the Delete key's
        // (nothing happens without write access).
        h.app.chrome.show_files();
        h.wait(0.3);
        for k in ["save", "new file"] {
            h.press(k);
        }
        let row = h.rect("project line").center();
        h.right_click(row);
        h.press("menu rename project");
        h.right_click(row);
        h.press("menu delete project");
        h.key(egui::Key::Backspace);
        assert_eq!(h.bv().files_ui.confirm, None, "no delete asked for");
        // New project is the File menu's (disabled here; pressing it is nothing).
        h.press("bar file");
        h.press("file new");
        // Deploy is the File menu's (disabled here; pressing it is nothing).
        h.press("bar file");
        h.press("file deploy");
        // ... and a file's right-click menu's (disabled here too).
        h.right_click(h.rect("file main.st").center());
        h.press("menu deploy");
        // ... and the arrow by the Structured Text header (disabled here).
        h.app.chrome.show_code();
        h.wait(0.3);
        h.press("code deploy");
        // Reads (the Trend's pins) go; no write does.
        let sent: Vec<PReq> = h.sent().into_iter().filter(|q| q.method != "GET").collect();
        assert!(sent.is_empty(), "{sent:?}");
        assert_eq!(h.app.chrome.rect("name"), None, "no name asked for");
        // A force asked for in code is not sent either; the box would
        // refuse it anyway.
        h.bv().force("start", helmsman_iec::Value::Bool(false));
        let sent: Vec<PReq> = h.sent().into_iter().filter(|q| q.method != "GET").collect();
        assert!(sent.is_empty(), "{sent:?}");
    }
    // As the engineer, the same page writes.
    let mut h = Harness::new(
        eng,
        Some(Session {
            user: Some("alice".into()),
            role: "engineer".into(),
        }),
    );
    // Right-click a file › Deploy starts the deploy, the check first
    // (Nick, 2026-11-05), into the sheet that says what changes on the
    // machine; nothing deploys from the menu (docs/UI.md "Show Changes":
    // "never deploys straight from the button").
    h.app.chrome.show_files();
    h.wait(0.3);
    h.right_click(h.rect("file main.st").center());
    h.press("menu deploy");
    let mut sent = Vec::new();
    for _ in 0..30 {
        h.frame(vec![]);
        let (ctx, now) = (h.ctx.clone(), h.time);
        if h.bv().psent.is_empty() && h.bv().sent.is_empty() {
            break;
        }
        sent.extend(h.bv().psent.iter().cloned());
        pump(&b, &jar, h.bv(), &ctx, now);
    }
    assert!(
        sent.iter()
            .any(|q| q.method == "POST" && q.url.ends_with("/check")),
        "{sent:?}"
    );
    assert!(
        !sent.iter().any(|q| q.url.ends_with("/deploy")),
        "the menu deploys nothing: {sent:?}"
    );
    h.frame(vec![]);
    assert!(h.app.chrome.rect("deploy sheet").is_some(), "the sheet is up");
    h.press("deploy sheet cancel");
    h.bv().projects.deploy = Deploy::Idle;
    h.bv().projects.current_mut().unwrap().text.push_str("(* mine *)");
    h.frame(vec![]);
    assert!(h.app.chrome.rect("dirty").is_some(), "the header marks it");
    h.press("save");
    let sent = h.sent();
    assert!(sent.iter().any(|q| q.method == "PUT"), "{sent:?}");
    // The arrow right of the Structured Text header deploys too (Nick,
    // 2026-11-08). That save is still on its way (the arrow waits while
    // one is); done, the edit is still dirty, so the deploy saves first.
    h.bv().projects.deploy = Deploy::Idle;
    for b in h.bv().projects.open.as_mut().unwrap().bufs.values_mut() {
        b.saving = None;
    }
    h.app.chrome.show_code();
    h.wait(0.3);
    h.press("code deploy");
    // Saves first, then the sheet shows what changes; it deploys only
    // from the sheet (docs/UI.md "Show Changes").
    let sent = h.sent();
    assert!(sent.iter().any(|q| q.method == "PUT"), "{sent:?}");
    assert!(
        !sent.iter().any(|q| q.url.ends_with("/deploy")),
        "the arrow deploys nothing: {sent:?}"
    );
}

/// Nick, 2026-11-26: a save or a deploy that went through is a popup under
/// the header's save glyph for `FLASH_S` (2.5 s), "Saved" or "Deployed",
/// and one info line in the log; it is no notice. Driven on the bench box
/// through the page, the requests carried out as the browser would.
#[test]
fn a_save_and_a_deploy_that_went_through_flash_under_the_save_glyph_and_log_one_line() {
    use crate::box_projects::FLASH_S;
    use crate::messages::Level;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    v.projects.open_file("main.st");
    let session = Some(b.login(&jar, "alice", ALICE));
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    // Carries out what the page asked the box until it is quiet.
    let settle_page = |h: &mut Harness| {
        for _ in 0..30 {
            h.frame(vec![]);
            let (ctx, now) = (h.ctx.clone(), h.time);
            if h.bv().psent.is_empty() && h.bv().sent.is_empty() {
                return;
            }
            pump(&b, &jar, h.bv(), &ctx, now);
        }
        panic!("the page never went quiet");
    };
    settle_page(&mut h);
    let lines = |h: &mut Harness, text: &str| {
        h.bv()
            .log
            .iter()
            .filter(|m| m.text == text && m.level == Level::Info)
            .count()
    };
    let flash_up = |h: &Harness| h.app.chrome.rect("save flash");
    // What `make` saved before the page was drawn is past.
    h.wait(FLASH_S + 0.2);
    assert!(flash_up(&h).is_none(), "nothing flashes at rest");

    // A save.
    let edited = MAIN.replace("reset := FALSE", "reset := NOT start");
    h.bv().projects.current_mut().unwrap().text.clone_from(&edited);
    h.frame(vec![]);
    let before = lines(&mut h, "Saved line.");
    h.press("save");
    let saved_at = h.time;
    settle_page(&mut h);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        edited.as_str()
    );
    let f = h.bv().projects.flash.clone().expect("the save flashes");
    assert_eq!((f.word, f.line.as_str()), ("Saved", "Saved line."));
    assert!(
        (f.at - saved_at).abs() < 1.0,
        "flashed at page time {} not {saved_at}",
        f.at
    );
    h.frame(vec![]);
    let pop = flash_up(&h).expect("the popup is up");
    let save = h.rect("save");
    assert!(
        pop.top() >= save.bottom() - 1.0 && pop.right() > save.left() && pop.left() < save.right(),
        "the popup {pop:?} is under the save glyph {save:?}"
    );
    assert!(h.drew("Saved"), "the popup says Saved");
    assert!(
        !h.bv()
            .projects
            .notice
            .as_ref()
            .is_some_and(|(n, _)| n.contains("Saved line")),
        "no notice: {:?}",
        h.bv().projects.notice
    );
    h.wait(1.0);
    assert!(flash_up(&h).is_some(), "still up a second on");
    h.wait(FLASH_S);
    assert!(flash_up(&h).is_none(), "gone after {FLASH_S} s");
    assert_eq!(lines(&mut h, "Saved line."), before + 1, "one line in the log");

    // A deploy.
    let before: usize = h
        .bv()
        .log
        .iter()
        .filter(|m| m.text.starts_with("Deployed "))
        .count();
    // The Code tab's deploy arrow, as a user deploys.
    h.app.chrome.show_code();
    h.wait(0.3);
    h.press("code deploy");
    settle_page(&mut h);
    // The arrow opens what changes on the machine; Deploy there sends it
    // (docs/UI.md "Show Changes").
    h.frame(vec![]);
    assert!(
        matches!(h.bv().projects.deploy, Deploy::Idle),
        "nothing deployed from the arrow: {:?}",
        h.bv().projects.deploy
    );
    h.press("deploy sheet deploy");
    let deployed_at = h.time;
    settle_page(&mut h);
    let p = &h.bv().projects;
    assert!(
        matches!(p.deploy, Deploy::Done(_)),
        "{:?} {:?}",
        p.deploy,
        p.diags
    );
    let f = h.bv().projects.flash.clone().expect("the deploy flashes");
    assert_eq!(f.word, "Deployed");
    assert!(
        f.line.starts_with("Deployed ") && f.line.ends_with('.') && f.line.contains("line"),
        "{:?}",
        f.line
    );
    assert!((f.at - deployed_at).abs() < 1.0);
    h.frame(vec![]);
    assert!(flash_up(&h).is_some(), "the popup is up");
    assert!(h.drew("Deployed"), "the popup says Deployed");
    assert!(h.app.chrome.rect("deployed").is_none(), "no deploy notice");
    assert!(
        !h.drew("is running the version deployed from here"),
        "no deploy notice"
    );
    h.wait(FLASH_S + 0.3);
    assert!(flash_up(&h).is_none(), "gone after {FLASH_S} s");
    let after: Vec<String> = h
        .bv()
        .log
        .iter()
        .filter(|m| m.text.starts_with("Deployed "))
        .map(|m| m.text.clone())
        .collect();
    assert_eq!(after.len(), before + 1, "one line in the log: {after:?}");
    assert_eq!(after.last(), Some(&f.line));
}

/// Alice's page on the bench box, watched until the running module is
/// drawn with a scan.
fn drawn(b: &Bench, jar: &Jar) -> BoxView {
    let ctx = egui::Context::default();
    let mut v = page(b, jar, Some(("alice", ALICE)));
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut now = 0.0;
    while v.view.is_none() || v.state.scan.is_none() {
        assert!(Instant::now() < deadline, "never drawn: {:?}", v.state.problem);
        v.step_all(&ctx, vec![], vec![], now);
        pump(b, jar, &mut v, &ctx, now);
        if let Some(name) = v.state.selected.clone() {
            for (ev, data) in b.events(&crate::remote::trace_url(&name), 1) {
                v.state.apply(Msg::Event(Stream::Trace, ev, data), now);
            }
        }
        now += 0.1;
    }
    v
}

#[test]
fn an_engineer_forces_an_input_from_the_diagram_and_releases_all() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = drawn(&b, &jar);
    let start = |v: &BoxView| {
        v.state
            .signals
            .iter()
            .find(|s| s.name == "start")
            .cloned()
            .unwrap()
    };
    assert_eq!(
        start(&v).value,
        Some(helmsman_iec::Value::Bool(true)),
        "held on by the I/O"
    );
    assert!(!start(&v).forced);

    // The click: start's block on the diagram flips it, forced.
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.frame(vec![]);
    h.press("force start");
    let reqs = h.sent();
    assert!(
        reqs.iter().any(|q| q.url == "/api/forces" && q.method == "POST"),
        "{reqs:?}"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    settle(&b, &jar, &mut h.bv().projects);
    h.frame(vec![]);
    let f = h.bv().state.forces.clone();
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].signal.as_deref(), Some("start"));
    assert_eq!(f[0].value, Some(helmsman_iec::Value::Bool(false)));
    assert_eq!(f[0].by, "alice (engineer)");
    // The box's live data marks it: the values stream says forced, and
    // the input reads FALSE though the I/O holds it on.
    let t = h.time;
    wait("start forced off on the box", || {
        values(&b, h.app.boxv.as_mut().unwrap(), t);
        let s = start(h.app.boxv.as_ref().unwrap());
        s.forced && s.value == Some(helmsman_iec::Value::Bool(false))
    });
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.app.chrome.rect("forced start").is_some(), "FORCED on its block");
    assert!(h.app.chrome.rect("forces").is_some(), "the banner");
    // Release all from the banner.
    h.press("release all");
    let reqs = h.sent();
    assert!(
        reqs.iter()
            .any(|q| q.url == "/api/forces" && q.method == "DELETE"),
        "{reqs:?}"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    settle(&b, &jar, &mut h.bv().projects);
    h.frame(vec![]);
    assert_eq!(h.bv().state.forces, []);
    assert_eq!(b.json("/api/forces")["forces"], serde_json::json!([]));
    let t = h.time;
    wait("start back to the I/O", || {
        values(&b, h.app.boxv.as_mut().unwrap(), t);
        let s = start(h.app.boxv.as_ref().unwrap());
        !s.forced && s.value == Some(helmsman_iec::Value::Bool(true))
    });
    h.frame(vec![]);
    assert!(h.app.chrome.rect("forced start").is_none());
    assert!(h.app.chrome.rect("forces").is_none());
}

#[test]
fn ctrl_shift_f_forces_the_picked_input_and_ctrl_shift_u_releases_all() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = drawn(&b, &jar);
    let view = v.view.as_mut().expect("drawn");
    let read = view
        .diagram()
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, helmsman_diagram::NodeKind::Read { path } if path.eq_ignore_ascii_case("start")))
        .expect("a read of start")
        .id;
    view.pick = Some(crate::st_view::Pick::Node(read));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.frame(vec![]);
    h.chord(Modifiers::ALT.plus(Modifiers::SHIFT), egui::Key::F);
    let reqs = h.sent();
    let post = reqs
        .iter()
        .find(|q| q.url == "/api/forces" && q.method == "POST")
        .unwrap_or_else(|| panic!("{reqs:?}"));
    let body = String::from_utf8_lossy(post.body.as_deref().unwrap_or_default()).into_owned();
    assert!(body.contains("false"), "start (on) flips to FALSE: {body}");
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    settle(&b, &jar, &mut h.bv().projects);
    h.frame(vec![]);
    assert_eq!(h.bv().state.forces.len(), 1);
    h.chord(Modifiers::ALT.plus(Modifiers::SHIFT), egui::Key::U);
    let reqs = h.sent();
    assert!(
        reqs.iter()
            .any(|q| q.url == "/api/forces" && q.method == "DELETE"),
        "{reqs:?}"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    settle(&b, &jar, &mut h.bv().projects);
    assert_eq!(b.json("/api/forces")["forces"], serde_json::json!([]));
}

/// A stopped or faulted program reads no input (Nick, 2026-11-16): the
/// click on an input's block says so and sends no force; any other state
/// forces as before.
#[test]
fn forcing_an_input_of_a_program_that_is_not_running_reminds_and_sends_nothing() {
    for (state, forces) in [
        ("stopped", false),
        ("faulted", false),
        ("STOPPED", true),
        ("held", true),
        ("running", true),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut v = drawn(&b, &jar);
        let shown = v.state.selected.clone().expect("a module is shown");
        for m in &mut v.state.modules {
            if m.name == shown {
                m.state = state.into();
            }
        }
        let session = v.session.clone();
        let mut h = Harness::new(v, session);
        h.frame(vec![]);
        h.sent();
        h.press("force start");
        let reqs = h.sent();
        assert_eq!(
            reqs.iter().any(|q| q.url.starts_with("/api/forces")),
            forces,
            "{state}: {reqs:?}"
        );
        let note = h.bv().projects.notice.clone();
        if forces {
            assert!(
                !note.as_ref().is_some_and(|(n, _)| n.contains("forcing")),
                "{state}: {note:?}"
            );
        } else {
            let (text, error) = note.expect("a reminder");
            assert!(
                text.contains(&format!("{shown} is {state}")) && text.contains("forcing start"),
                "{text}"
            );
            assert!(!error, "a reminder, not an error");
        }
    }
}

#[test]
fn ctrl_shift_f_sends_nothing_without_an_engineer_signed_in() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = drawn(&b, &jar);
    let view = v.view.as_mut().expect("drawn");
    let read = view
        .diagram()
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, helmsman_diagram::NodeKind::Read { path } if path.eq_ignore_ascii_case("start")))
        .expect("a read of start")
        .id;
    view.pick = Some(crate::st_view::Pick::Node(read));
    v.session = None;
    let mut h = Harness::new(v, None);
    h.frame(vec![]);
    h.sent();
    h.chord(Modifiers::ALT.plus(Modifiers::SHIFT), egui::Key::F);
    h.chord(Modifiers::ALT.plus(Modifiers::SHIFT), egui::Key::U);
    let reqs = h.sent();
    assert!(!reqs.iter().any(|q| q.url.starts_with("/api/forces")), "{reqs:?}");
}

#[test]
fn a_box_without_projects_keeps_the_module_view() {
    let b = crate::box_tests::Bench::new();
    let mut p = BoxProjects::new();
    for q in p.poll() {
        let (status, body) = b.get(&q.url);
        p.answer(
            q.call,
            &Answer {
                status,
                retry_after: None,
                body,
            },
        );
    }
    assert_eq!(p.available, Some(false));
    let mut v = BoxView::new();
    v.projects = p;
    assert!(!v.has_projects());
    assert!(v.writable().is_err());
}

#[test]
fn a_session_the_box_ended_signs_the_header_out() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    // Signed out elsewhere: the box forgets the cookie.
    let head = "POST /api/logout HTTP/1.1\r\nHost: box\r\nX-Helmsman-Request: 1\r\nOrigin: http://box\r\n";
    let c = jar.get().unwrap();
    let _ = b.raw(&format!("{head}Cookie: helmsman_session={c}\r\n\r\n"), b"");
    v.projects.current_mut().unwrap().text.push_str("(* x *)");
    v.projects.save();
    settle(&b, &jar, &mut v.projects);
    assert!(v.projects.ended);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.frame(vec![]);
    assert_eq!(h.app.session(), None, "the header shows Sign in again");
    assert!(h.app.chrome.rect("sign in").is_some());
}

/// A browser's storage two page loads share (`localStorage`).
#[derive(Clone, Default)]
struct Slot(std::rc::Rc<std::cell::RefCell<Option<String>>>);

impl crate::sim_projects::Storage for Slot {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.borrow().clone())
    }

    fn save(&mut self, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.to_string());
        Ok(())
    }
}

/// A trend page: signed in as `who`, its browser's pins in `slot`, run
/// until its requests are answered.
fn trend_page(b: &Bench, jar: &Jar, who: Option<(&str, &str)>, slot: &Slot) -> BoxView {
    let mut v = BoxView::with_pins(Box::new(slot.clone()));
    v.session = who.map(|(u, p)| b.login(jar, u, p));
    let ctx = egui::Context::default();
    for k in 0..6 {
        pump(b, jar, &mut v, &ctx, f64::from(k));
    }
    v
}

/// Card `box-trend-source`: pins follow the signed-in person (or stay in
/// the browser signed out), and a Trend opens with the box's history.
#[test]
fn the_trend_on_a_box_opens_with_history_and_pins_follow_the_person() {
    let b = Bench::new();
    let ctx = egui::Context::default();
    let jar = Jar::default();
    let mut a = trend_page(&b, &jar, Some(("alice", ALICE)), &Slot::default());
    assert_eq!(a.trend.pins, Vec::<String>::new());
    let session = a.session.clone();
    a.trend.toggle("lamp", session.as_ref(), 10.0);
    for k in 10..14 {
        pump(&b, &jar, &mut a, &ctx, f64::from(k));
    }
    assert_eq!(a.trend.notice, None);
    assert_eq!(b.json("/api/trends?signals=lamp")["signals"][0]["name"], "lamp");

    // Alice on another screen: her pins, and the history before any
    // values event of that page.
    let jar2 = Jar::default();
    let mut v = BoxView::with_pins(Box::new(Slot::default()));
    v.session = Some(b.login(&jar2, "alice", ALICE));
    // Only the page's own requests are answered: no values stream.
    v.step_all(&ctx, vec![], vec![], 0.0);
    for _ in 0..4 {
        let answers: Vec<_> = std::mem::take(&mut v.psent)
            .into_iter()
            .map(|q| {
                let a = b.send(&jar2, &q);
                (q.call, a)
            })
            .collect();
        v.step_all(&ctx, vec![], answers, 1.0);
    }
    assert_eq!(v.trend.pins, ["lamp"], "her pins follow her");
    wait("lamp's history on open", || {
        let r = b.send(
            &jar2,
            &PReq::get(
                crate::box_projects::PCall::Trend,
                "/api/trends?signals=lamp".into(),
            ),
        );
        v.trend.answer(&crate::box_projects::PCall::Trend, &r, 2.0);
        v.trend
            .series
            .get("lamp")
            .is_some_and(|s| s.iter().any(|p| (p.1 - 1.0).abs() < 1e-9))
    });
    assert_eq!(v.state.seq, None, "no values event yet: it is the box's history");

    // Bob's pins are his own.
    let bob = trend_page(&b, &Jar::default(), Some(("bob", BOB)), &Slot::default());
    assert_eq!(bob.trend.pins, Vec::<String>::new());

    // Signed out: this browser keeps the pins, across a reload.
    let slot = Slot::default();
    let jar3 = Jar::default();
    let mut anon = trend_page(&b, &jar3, None, &slot);
    anon.trend.toggle("start", None, 20.0);
    assert!(anon.psent.is_empty() || anon.psent.iter().all(|q| q.method == "GET"));
    let anon = trend_page(&b, &jar3, None, &slot);
    assert_eq!(anon.trend.pins, ["start"]);

    // Hostile pin lists: too many, unknown signals, no session.
    let send = |jar: &Jar, body: Json| {
        b.send(
            jar,
            &PReq::json(
                crate::box_projects::PCall::SavePins,
                "PUT",
                "/api/trends/pins".into(),
                &body,
            ),
        )
    };
    let many: Vec<String> = (0..17).map(|k| format!("s{k}")).collect();
    assert_eq!(send(&jar, serde_json::json!({ "signals": many })).status, 400);
    let r = send(&jar, serde_json::json!({ "signals": ["lamp", "nosuch"] }));
    assert_eq!(r.status, 422, "{r:?}");
    assert!(r.body.contains("nosuch"));
    assert_eq!(send(&jar, serde_json::json!({ "signals": "lamp" })).status, 400);
    assert_eq!(
        send(&Jar::default(), serde_json::json!({ "signals": ["lamp"] })).status,
        401
    );
    assert!(b.json("/api/trends/pins")["error"].is_string());
}

/// Card `arrangement-persist`: an engineer saves the diagram's arrangement
/// as the running project's default (its `diagram.layout`, so it travels
/// in the `.zip`); every page reads it; an operator cannot save one.
#[test]
fn the_shared_layout_round_trips_through_the_running_project_for_an_engineer_only() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut eng = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut eng.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    // Nothing deployed from a project yet: no project to keep it in.
    assert!(eng.projects.running.is_none());
    eng.projects.save_layout("helmsman-layout 1\n".into());
    assert!(eng.projects.poll().is_empty() && eng.projects.notice.as_ref().unwrap().1);
    eng.projects.deploy();
    settle(&b, &jar, &mut eng.projects);
    assert_eq!(eng.projects.running.as_deref(), Some("line"));
    let none = eng.projects.layout.clone().expect("read after the deploy");
    assert_eq!((none.text.as_str(), none.version), ("", None), "no default yet");

    let text = "helmsman-layout 1\nmove\tconveyor\t0\t0\t120\tLAMP :=\tLAMP := L.Q\nmove\tLatch\t0\t40\t0\tQ :=\tQ := (Q OR SET) AND NOT RESET\n";
    eng.projects.save_layout(text.into());
    settle(&b, &jar, &mut eng.projects);
    assert_eq!(
        eng.projects.layout_saved.as_deref(),
        Some(text),
        "{:?}",
        eng.projects.notice
    );
    assert_eq!(eng.projects.shared_layout(), text);
    assert_eq!(
        b.json("/api/projects/line/files/diagram.layout")["text"],
        text,
        "kept on the box"
    );
    let (_, zip) = b.get("/api/projects/line/zip");
    let files = helmsman_project::read_zip(&zip).unwrap();
    assert_eq!(files.get("diagram.layout"), Some(text), "in the .zip");
    // The layout is no program change: what runs is still the project.
    assert_eq!(b.json("/api/running")["current"], true);

    // Another page, any signed-in role, starts from it; signed out, the
    // box answers no read (card read-lock), so there is nothing to start
    // from.
    for who in [None, Some(("bob", BOB))] {
        let jar = Jar::default();
        let mut v = page(&b, &jar, who);
        if who.is_none() {
            // Nothing read, so nothing to start from and nothing to save.
            assert_eq!(v.projects.shared_layout(), "", "nothing read signed out");
            continue;
        }
        assert_eq!(v.projects.shared_layout(), text);
        // An operator's page offers no Save as default and sends nothing.
        v.save_layout();
        assert_eq!(v.projects.poll(), Vec::<PReq>::new());
        // Asked for anyway, the box refuses it and keeps the engineer's.
        v.projects.save_layout("helmsman-layout 1\n".into());
        settle(&b, &jar, &mut v.projects);
        let (msg, err) = v.projects.notice.clone().unwrap();
        // Signed out, a 401 (sign in again); an operator, a 403.
        let want = if who.is_some() {
            "not saved"
        } else {
            "Sign in again"
        };
        assert!(err && msg.contains(want), "{msg}");
        assert!(v.projects.layout_saved.is_none());
        assert_eq!(b.json("/api/projects/line/files/diagram.layout")["text"], text);
    }

    // A stale save (someone else saved since) is a 409, read again.
    let jar2 = Jar::default();
    let mut other = page(&b, &jar2, Some(("alice", ALICE)));
    let newer = "helmsman-layout 1\nmove\tconveyor\t0\t0\t300\tLAMP :=\tLAMP := L.Q\n";
    other.projects.save_layout(newer.into());
    settle(&b, &jar2, &mut other.projects);
    eng.projects.save_layout("helmsman-layout 1\n".into());
    settle(&b, &jar, &mut eng.projects);
    let (msg, err) = eng.projects.notice.clone().unwrap();
    assert!(err && msg.contains("Someone else saved"), "{msg}");
    assert_eq!(eng.projects.shared_layout(), newer, "read again");
    // A layout that does not read is refused by the box.
    let bad = PReq {
        call: crate::box_projects::PCall::SaveLayout("line".into()),
        method: "PUT",
        url: "/api/projects/line/files/diagram.layout".into(),
        body: Some(
            serde_json::json!({ "text": "move\tx\n", "version": null })
                .to_string()
                .into_bytes(),
        ),
        ctype: "application/json",
    };
    assert_eq!(b.send(&jar, &bad).status, 422);
}

/// Every example arrives on the box as a project of its own, named as asked,
/// and deploys there against the real API as it stands.
#[test]
fn a_new_project_from_any_example_deploys_on_the_box() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    for e in &crate::playground::EXAMPLES {
        let (from, file) = crate::sim_projects::example_project(e.src);
        let name = format!("my-{from}").replace('_', "-");
        p.create_from(&name, &from);
        settle(&b, &jar, p);
        assert_eq!(p.open.as_ref().unwrap().name, name, "{:?}", p.notice);
        let mut want = vec![file.as_str(), "io.map"];
        want.sort_unstable();
        assert_eq!(files(p), want);
        assert_eq!(p.current().unwrap().text, e.src, "{from}");
        p.deploy();
        settle(&b, &jar, p);
        assert!(
            matches!(p.deploy, Deploy::Done(_)),
            "{from}: {:?} {:?}",
            p.deploy,
            p.diags
        );
        assert_eq!(p.running.as_deref(), Some(name.as_str()));
        // It runs there, with nothing wired: not held for a missing input.
        wait("the program scanning", || {
            b.events("/api/events", 1).iter().any(|(_, data)| {
                let j: Json = serde_json::from_str(data).unwrap_or_default();
                j["modules"].as_array().is_some_and(|m| {
                    m.iter().any(|m| {
                        m["status"]["state"] == "running" && m["stats"]["scans"].as_u64().unwrap_or(0) > 0
                    })
                })
            })
        });
    }
    // A name that is taken is not overwritten without asking.
    p.create_from("my-blink", "counter");
    settle(&b, &jar, p);
    let (msg, err) = p.notice.clone().unwrap();
    assert!(err && msg.contains("Replace it?"), "{msg}");
    assert!(
        b.json("/api/projects/my-blink/files/blink.st")["text"]
            .as_str()
            .unwrap()
            .contains("PROGRAM blink"),
        "still blink"
    );
}

/// The list is an engineer's: anyone else sees it disabled and sends nothing.
#[test]
fn only_an_engineer_can_start_a_project_from_the_list() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = page(&b, &jar, Some(("alice", ALICE)));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    // The box opens on the Agent (2026-11-13); the list is the Files tab.
    h.app.chrome.show_files();
    h.wait(0.2);
    h.press("starter latch");
    h.wait(0.1);
    assert!(h.app.chrome.rect("name").is_some(), "the name is asked for");
    h.press("name ok");
    let sent = h.sent();
    let up = sent
        .iter()
        .find(|q| q.method == "POST")
        .unwrap_or_else(|| panic!("nothing sent: {sent:?}"));
    assert_eq!(up.url, "/api/projects/latch/zip");
    assert_eq!(up.ctype, "application/zip");
    for q in sent {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    assert_eq!(b.get("/api/projects/latch/files/latch.st").0, 200);
    assert_eq!(b.get("/api/projects/latch/files/io.map").0, 200);

    let jar = Jar::default();
    let v = page(&b, &jar, Some(("bob", BOB)));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.2);
    h.press("starter latch");
    h.wait(0.1);
    assert_eq!(h.app.chrome.rect("name"), None, "disabled for an operator");
    let writes: Vec<PReq> = h.sent().into_iter().filter(|q| q.method != "GET").collect();
    assert!(writes.is_empty(), "{writes:?}");
}

/// Nick, 2026-11-07: "the interface and inputs need to be more
/// persistent so they don't just disappear during a refresh". A page
/// reloaded on the same browser comes back on the project and file it
/// showed, with its unsaved edit and its half-typed inputs; an edit made
/// against a file someone has saved since is refused as stale on save
/// rather than overwriting their change.
#[test]
fn a_reload_puts_back_the_project_the_file_the_edits_and_the_inputs() {
    use crate::desk::{Desk, MAX_BYTES};
    use crate::sim_projects::MemStorage;
    let b = Bench::new();
    let (ja, jb) = (Jar::default(), Jar::default());
    let mut a = page(&b, &ja, Some(("alice", ALICE)));
    make(&b, &ja, &mut a.projects, "aaa", &[("main.st", MAIN)]);
    make(
        &b,
        &ja,
        &mut a.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS)],
    );
    a.projects.open_project("line");
    settle(&b, &ja, &mut a.projects);
    a.projects.open_file("blocks.st");
    let edited = format!("{BLOCKS}\n(* half done *)\n");
    a.projects.current_mut().unwrap().text = edited.clone();
    a.instruct.draft = "make the lamp blink at 2 Hz".into();
    let (kept, dropped) = a.desk().text_within(MAX_BYTES);
    assert_eq!(dropped, Vec::<String>::new());
    assert!(!kept.contains(ALICE), "no password in the desk");

    // The reload: a new page on the same browser.
    let mut r = BoxView::new().with_desk(Box::new(MemStorage(Some(kept.clone()))));
    r.session = Some(b.login(&ja, "alice", ALICE));
    settle(&b, &ja, &mut r.projects);
    let o = r.projects.open.as_ref().expect("a project open");
    assert_eq!(o.name, "line", "the project it showed, not the first");
    assert_eq!(o.current.as_deref(), Some("blocks.st"));
    assert_eq!(o.bufs["blocks.st"].text, edited);
    assert!(r.projects.dirty(), "still an edit to save");
    assert!(
        r.projects
            .notice
            .as_ref()
            .unwrap()
            .0
            .contains("blocks.st are back")
    );
    assert_eq!(r.instruct.draft, "make the lamp blink at 2 Hz");
    // Saved, the draft is gone from the desk.
    r.projects.save();
    settle(&b, &ja, &mut r.projects);
    assert_eq!(
        b.json("/api/projects/line/files/blocks.st")["text"],
        edited.as_str()
    );
    assert!(r.desk().drafts.is_empty(), "{:?}", r.desk().drafts);

    // Someone saves the file while this page's edit waits in the desk.
    let mut stale = Desk::parse(&kept);
    stale
        .drafts
        .get_mut("line")
        .unwrap()
        .get_mut("blocks.st")
        .unwrap()
        .text = format!("{BLOCKS}\n(* mine *)\n");
    let mut other = page(&b, &jb, Some(("alice", ALICE)));
    other.projects.open_project("line");
    settle(&b, &jb, &mut other.projects);
    other.projects.open_file("blocks.st");
    other.projects.current_mut().unwrap().text = format!("{BLOCKS}\n(* theirs *)\n");
    other.projects.save();
    settle(&b, &jb, &mut other.projects);
    let mut r = BoxView::new().with_desk(Box::new(MemStorage(Some(stale.text_within(MAX_BYTES).0))));
    r.session = Some(b.login(&ja, "alice", ALICE));
    settle(&b, &ja, &mut r.projects);
    assert!(r.projects.notice.as_ref().unwrap().0.contains("changed since"));
    r.projects.save();
    settle(&b, &ja, &mut r.projects);
    assert_eq!(
        r.projects.conflict.as_deref(),
        Some("blocks.st"),
        "{:?}",
        r.projects.notice
    );
    assert!(
        b.json("/api/projects/line/files/blocks.st")["text"]
            .as_str()
            .unwrap()
            .contains("theirs"),
        "their save stands"
    );

    // Signed in as an operator (a read needs a session, card read-lock),
    // the edit still comes back; saving it waits for an engineer's sign-in.
    let mut r = BoxView::new().with_desk(Box::new(MemStorage(Some(stale.text_within(MAX_BYTES).0))));
    let jar3 = Jar::default();
    b.login(&jar3, "bob", BOB);
    settle(&b, &jar3, &mut r.projects);
    assert!(r.projects.dirty());
}

/// The screen and the sign-in name come back after a reload too; a
/// password typed into the form is never kept.
#[test]
fn a_reload_comes_back_on_the_monitor_with_the_sign_in_name() {
    use crate::app::Screen;
    use crate::desk::{Desk, MAX_BYTES};
    use crate::sim_projects::MemStorage;
    let d = Desk {
        screen: Some("monitor".into()),
        user: "alice".into(),
        ..Desk::default()
    };
    let bv = BoxView::new().with_desk(Box::new(MemStorage(Some(d.text_within(MAX_BYTES).0))));
    let mut h = Harness::new(bv, None);
    assert_eq!(h.app.screen, Screen::Monitor);
    let r = h.app.review.as_mut().unwrap();
    assert_eq!(r.user_input, "alice");
    r.password_input = "hunter2-secret".into();
    h.app.screen = Screen::Editor;
    h.frame(vec![]);
    let kept = h.bv().desk();
    assert_eq!(kept.screen.as_deref(), Some("editor"));
    assert_eq!(kept.user, "alice");
    assert!(!kept.text_within(MAX_BYTES).0.contains("hunter2"), "no password");
}

/// The box's Agent tab takes the page's path (`crate::instruct`, Nick
/// 2026-11-05): the instruction goes to `POST /api/chat` with the answer
/// format and the whole file in a new conversation; a checked answer is
/// saved on the box with its History entry and its scenario as a test;
/// Undo restores the revision before it; a follow-up carries the earlier
/// instruction, read back from the box's History; a red answer is sent
/// back in the same conversation and, still red, never written.
#[test]
fn the_agent_on_a_box_saves_a_checked_answer_with_its_history_and_undo_restores_it() {
    use crate::box_agent::Incoming;
    use crate::instruct::{BOX_RULES, Kind};
    use crate::instruct_tests::{LAMP, st};
    use serde_json::json;

    /// The agent's turn for the last message: its words, then done.
    fn answer(v: &mut BoxView, text: &str) {
        let seq = v.chat_sent.last().expect("a message").seq;
        let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
        let body = [
            ev("session", json!({"id": "s1"})),
            ev("text", json!({ "delta": text })),
            ev("done", json!({"stop": "end_turn", "why": null})),
        ]
        .concat();
        v.agent.apply(Incoming::Chunk { seq, text: body });
        v.agent.apply(Incoming::End { seq });
    }
    /// A frame, then the box's answers carried out until quiet.
    fn run(b: &Bench, jar: &Jar, v: &mut BoxView, ctx: &egui::Context) {
        v.tick(ctx);
        for _ in 0..20 {
            pump(b, jar, v, ctx, 1.0);
            if v.psent.is_empty() {
                return;
            }
        }
        panic!("the box never went quiet");
    }
    fn body(v: &BoxView, k: usize) -> Json {
        serde_json::from_str(&v.chat_sent[k].body).unwrap()
    }

    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    run(&b, &jar, &mut v, &ctx);
    let before = v.projects.history.last().map(|r| r.n).expect("revisions");

    v.instruct.draft = "comment it".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let m = body(&v, 0);
    assert_eq!(m["session"], Json::Null);
    let message = m["message"].as_str().unwrap();
    assert!(message.starts_with(BOX_RULES));
    assert!(
        message.contains("\n\ncomment it\n\n<current_program>"),
        "{message}"
    );
    assert!(
        message.contains(&format!("text:\n{LAMP}</edit_scope>")),
        "{message}"
    );
    let new = LAMP.replace("lamp := start;", "lamp := start; (* follows start *)");
    answer(&mut v, &st(&new));
    run(&b, &jar, &mut v, &ctx);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        LAMP,
        "held: nothing is written on the box before Apply"
    );
    apply_on_box(&mut v);
    run(&b, &jar, &mut v, &ctx);
    // The arrow saved the change and opened "What changes on the
    // machine"; the engineer cancels it: saved, nothing deployed.
    assert!(
        drawn_on_box(&mut v, "deploy sheet"),
        "the sheet is up after the save"
    );
    press_on_box(&mut v, "deploy sheet cancel");
    assert!(!drawn_on_box(&mut v, "deploy sheet"), "Cancel shut the sheet");
    let o = v.instruct.outcome.clone().unwrap();
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert_eq!(o.status, "Updated main.st: 1 scenario passed, kept as a test.");
    assert_eq!(o.why.as_deref(), Some("it says so."));
    assert_eq!(o.undo.as_ref().map(|u| u.revision), Some(before));
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], new.as_str());
    assert!(
        b.json("/api/projects/line/files/test_lamp_follows.st")["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("(* The lamp follows start. *)")),
        "the scenario is a test on the box"
    );
    let saved = v
        .projects
        .history
        .iter()
        .find(|r| r.what == "Described: comment it")
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "the change's revision says what was asked: {:?}",
                v.projects.history.iter().map(|r| &r.what).collect::<Vec<_>>()
            )
        });
    assert!(saved.page);
    let page = b.json(&format!("/api/projects/line/history/{}", saved.n));
    assert!(
        page["page"]
            .as_str()
            .is_some_and(|p| p.starts_with("Instruction: comment it\nFile: main.st\nWhy: it says so.\n")),
        "{page}"
    );
    assert_eq!(v.projects.current().unwrap().text, new, "the editor shows it");

    // Undo: the box restores the revision before it.
    v.undo_change();
    run(&b, &jar, &mut v, &ctx);
    assert_eq!(v.instruct.outcome.as_ref().map(|o| o.kind), Some(Kind::Undone));
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], LAMP);
    assert_eq!(
        v.projects.history.last().map(|r| r.what.clone()),
        Some(format!("restored revision {before}"))
    );

    // A follow-up: the earlier instruction comes from the box's History;
    // a red answer goes back in the same conversation; still red after
    // the retries, it is written with what did not pass said.
    run(&b, &jar, &mut v, &ctx);
    // The lamp named: the change switches it (docs/UI.md "Show Changes").
    v.instruct.draft = "now invert the lamp".into();
    v.send_instruction(&ctx);
    let m = body(&v, 1);
    assert_eq!(m["session"], Json::Null, "a new conversation per instruction");
    assert!(
        m["message"]
            .as_str()
            .unwrap()
            .contains("<earlier_instructions>\n- comment it\n  why: it says so.\n  result: Updated main.st"),
        "{m}"
    );
    let red = st(&LAMP.replace("lamp := start;", "lamp := NOT start;"));
    answer(&mut v, &red);
    run(&b, &jar, &mut v, &ctx);
    assert_eq!(v.chat_sent.len(), 3);
    let m = body(&v, 2);
    assert_eq!(m["session"], "s1", "the retry continues the conversation");
    assert!(
        m["message"]
            .as_str()
            .unwrap()
            .starts_with("The page checked your answer before showing it"),
        "{m}"
    );
    answer(&mut v, &red);
    run(&b, &jar, &mut v, &ctx);
    answer(&mut v, &red);
    run(&b, &jar, &mut v, &ctx);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        LAMP,
        "held: nothing is written on the box before Apply"
    );
    apply_on_box(&mut v);
    run(&b, &jar, &mut v, &ctx);
    let o = v.instruct.outcome.clone().unwrap();
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert!(o.status.contains("did not pass"), "{o:?}");
    assert!(o.problems.iter().any(|p| p.contains("lamp on failed")), "{o:?}");
    assert!(
        b.json("/api/projects/line/files/main.st")["text"]
            .as_str()
            .unwrap()
            .contains("lamp := NOT start;"),
        "written: a red test refuses nothing"
    );
}

/// A program file of realistic size (60 KiB) goes to the box's agent once,
/// with the answer format and its tests, inside what the box takes; before,
/// the format and two copies of the file went over 8000 characters at
/// about 2.5 KB (review 2026-11-08).
#[test]
fn a_realistic_file_reaches_the_box_agent_once() {
    use crate::box_agent::MAX_MESSAGE;
    use crate::instruct::BOX_RULES;
    use crate::instruct_tests::{FOLLOWS, LAMP};
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let big = format!("{}{LAMP}", "(* plant notes for the next shift *)\n".repeat(1_600));
    assert!(big.len() > 58_000, "{}", big.len());
    make(
        &b,
        &jar,
        &mut v.projects,
        "big",
        &[("main.st", big.as_str()), ("test_lamp.st", FOLLOWS)],
    );
    v.projects.open_file("main.st");
    v.tick(&ctx);
    v.instruct.draft = "comment it".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let m: Json = serde_json::from_str(&v.chat_sent[0].body).unwrap();
    let message = m["message"].as_str().unwrap();
    assert!(message.chars().count() < MAX_MESSAGE / 2, "{}", message.len());
    assert!(message.starts_with(BOX_RULES));
    assert_eq!(message.matches("lamp := start;").count(), 1, "the file goes once");
    assert!(message.contains("<requirement_tests>"));
}

/// The Agent checks an answer against the box's own image sizes and scan
/// period, not the page's simulation (8 bytes of I and Q, 64 of M, 10 ms):
/// a valid program that reads an input at byte 20 (the page has 8) failed
/// to compile there and the model was told to fix it (review 2026-11-08).
#[test]
fn the_agent_on_a_box_checks_against_the_boxs_sizes_and_period() {
    use crate::box_agent::Incoming;
    use crate::instruct::Kind;
    use crate::instruct_tests::LAMP;
    use serde_json::json;
    let big = "PROGRAM lamp\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\n  kept : BOOL;\nEND_VAR\nVAR\n  sensor AT %IX20.0 : BOOL;\nEND_VAR\nlamp := start;\nkept := start OR sensor;\nEND_PROGRAM\n";
    let scenario = "```st scenario\n(* The kept flag follows start. *)\nPROGRAM test_kept\nVAR_INPUT\n  kept : BOOL;\nEND_VAR\nVAR_OUTPUT\n  start : BOOL;\n  done : BOOL;\nEND_VAR\nVAR\n  n : INT;\n  kept_on : ASSERT;\nEND_VAR\nstart := TRUE;\nn := n + 1;\nIF n > 3 THEN\n  kept_on(COND := kept);\n  done := TRUE;\nEND_IF;\nEND_PROGRAM\n```\n";
    // The page's simulation cannot hold it; the box can.
    assert!(helmsman_iec::compile(big, crate::playground::SIZES).is_err());
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    v.tick(&ctx);
    let runs = v
        .projects
        .open
        .as_ref()
        .and_then(|o| o.runs)
        .expect("the box reported its sizes");
    assert_eq!((runs.sizes.i, runs.sizes.q), (32, 32), "{runs:?}");
    assert_eq!(
        runs.period,
        Duration::from_millis(2),
        "the bench box scans at 2 ms"
    );
    // The new output named: the change switches it (docs/UI.md "Show
    // Changes").
    v.instruct.draft = "keep a counter word in kept".into();
    v.send_instruction(&ctx);
    let seq = v.chat_sent.last().expect("a message").seq;
    let answer = format!("Why: it keeps a word.\n\n```st\n{big}```\n\n{scenario}");
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let body = [
        ev("session", json!({"id": "s1"})),
        ev("text", json!({ "delta": answer })),
        ev("done", json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    v.agent.apply(Incoming::Chunk { seq, text: body });
    v.agent.apply(Incoming::End { seq });
    v.tick(&ctx);
    // Checked against the box's sizes, it passed and is held; Apply lands it.
    apply_on_box(&mut v);
    v.tick(&ctx);
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
}

/// An instruction belongs to the project it was typed in: opening another
/// while the box's agent answers ends the run, and a failing first answer
/// is not sent back with the other project's files.
#[test]
fn opening_another_project_ends_the_boxs_run_and_sends_no_retry() {
    use crate::box_agent::Incoming;
    use crate::instruct::Kind;
    use crate::instruct_tests::LAMP;
    use serde_json::json;
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    make(&b, &jar, &mut v.projects, "second", &[("main.st", LAMP)]);
    v.projects.open_project("line");
    for _ in 0..20 {
        pump(&b, &jar, &mut v, &ctx, 1.0);
        if v.psent.is_empty() {
            break;
        }
    }
    v.projects.open_file("main.st");
    v.instruct.draft = "comment it".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let seq = v.chat_sent[0].seq;
    v.projects.open_project("second");
    v.tick(&ctx);
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let body = [
        ev("session", json!({"id": "s1"})),
        ev(
            "text",
            json!({ "delta": "Why: x.\n\n```st\nPROGRAM broken\n```\n" }),
        ),
        ev("done", json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    v.agent.apply(Incoming::Chunk { seq, text: body });
    v.agent.apply(Incoming::End { seq });
    v.tick(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "no retry from the other project");
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, Kind::Failed, "{o:?}");
    assert!(o.status.contains("project changed"), "{}", o.status);
}

/// An answer that arrives after its project was deleted is not written
/// ("The project is no longer open.") and leaves the tab ready: no longer
/// working, never "stopped", and the next instruction, in another
/// project, goes (Nick's review, 2026-11-29).
#[test]
fn an_answer_after_its_project_is_gone_leaves_the_tab_ready() {
    use crate::box_agent::Incoming;
    use crate::instruct_tests::{LAMP, st};
    use serde_json::json;
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    v.instruct.draft = "comment it".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let seq = v.chat_sent[0].seq;
    v.projects.delete("line");
    for _ in 0..20 {
        pump(&b, &jar, &mut v, &ctx, 1.0);
        if v.psent.is_empty() {
            break;
        }
    }
    assert!(v.projects.open.is_none(), "line is gone");
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let body = [
        ev("session", json!({"id": "s1"})),
        ev("text", json!({ "delta": st(&crate::verify_tests::commented()) })),
        ev("done", json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    v.agent.apply(Incoming::Chunk { seq, text: body });
    v.agent.apply(Incoming::End { seq });
    v.tick(&ctx);
    assert!(
        !v.instruct.busy(),
        "the tab is no longer working: {:?}",
        v.instruct.outcome
    );
    let status = v
        .instruct
        .outcome
        .as_ref()
        .map(|o| o.status.clone())
        .unwrap_or_default();
    assert!(!status.contains("stopped"), "{status:?}");
    make(&b, &jar, &mut v.projects, "second", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    v.tick(&ctx);
    v.instruct.draft = "comment it".into();
    assert_eq!(v.instruct.refusal(), None, "the next instruction may go");
    v.send_instruction(&ctx);
    assert_eq!(
        v.chat_sent.len(),
        2,
        "the next instruction went: {:?}",
        v.instruct.outcome
    );
}

/// A turn the box ended early (`budget`) with a whole-looking answer in
/// it is cut off, not complete: nothing is written (review 2026-11-08).
#[test]
fn an_answer_the_box_cut_off_is_never_written() {
    use crate::box_agent::Incoming;
    use crate::instruct::Kind;
    use crate::instruct_tests::{LAMP, st};
    use serde_json::json;
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    v.tick(&ctx);
    v.instruct.draft = "comment it".into();
    v.send_instruction(&ctx);
    let seq = v.chat_sent.last().expect("a message").seq;
    let new = LAMP.replace("lamp := start;", "lamp := start; (* follows start *)");
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let body = [
        ev("session", json!({"id": "s1"})),
        ev("text", json!({ "delta": st(&new) })),
        ev("done", json!({"stop": "budget", "why": null})),
    ]
    .concat();
    v.agent.apply(Incoming::Chunk { seq, text: body });
    v.agent.apply(Incoming::End { seq });
    v.tick(&ctx);
    let o = v.instruct.outcome.clone().expect("an outcome");
    assert_eq!(o.kind, Kind::Failed, "{o:?}");
    assert!(o.status.contains("cut off"), "{}", o.status);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        LAMP,
        "never written"
    );
}

// ---- the Monitor's Stop, Run and Restart on a box (card monitor-box-run-stop) ----

/// The page on the Monitor, its requests carried out against the box until
/// the conveyor is in the header (its status card went, 2026-11-26).
fn monitor(b: &Bench, jar: &Jar, who: Option<(&str, &str)>) -> Harness {
    let v = page(b, jar, who);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.open_monitor();
    let deadline = Instant::now() + Duration::from_secs(20);
    while h.app.chrome.rect("monitor program 0").is_none() {
        assert!(
            Instant::now() < deadline,
            "no conveyor in the header: {:?}",
            h.app.chrome.hits
        );
        monitor_pump(b, jar, &mut h);
    }
    h
}

/// One frame, then every request the page queued answered by the box.
fn monitor_pump(b: &Bench, jar: &Jar, h: &mut Harness) {
    h.frame(vec![]);
    let Harness { ctx, app, time, .. } = h;
    pump(b, jar, app.boxv.as_mut().unwrap(), ctx, *time);
    values(b, app.boxv.as_mut().unwrap(), *time);
    h.frame(vec![]);
}

fn run_of(h: &Harness) -> crate::monitor::Run {
    use crate::monitor::Feed as _;
    let bv = h.app.boxv.as_ref().unwrap();
    bv.state.programs(h.time).remove(0).run
}

#[test]
fn an_engineer_stops_runs_and_restarts_the_box_program_from_the_monitor() {
    use crate::monitor::Run;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = monitor(&b, &jar, Some(("alice", ALICE)));
    assert!(h.app.chrome.rect("run").is_some(), "Stop/Run for an engineer");
    assert!(h.app.chrome.rect("restart").is_some(), "Restart for an engineer");
    assert!(h.app.chrome.rect("step").is_none(), "a box has no step");
    assert_eq!(run_of(&h), Run::Running);

    // Stop: the box stops the module, the tile says who.
    h.press("run");
    let reqs = h.sent();
    assert_eq!(
        reqs.iter()
            .map(|q| (q.method, q.url.as_str()))
            .collect::<Vec<_>>(),
        [("POST", "/api/modules/conveyor/stop")],
        "{reqs:?}"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        assert_eq!(a.status, 200, "{a:?}");
        h.bv().projects.answer(q.call, &a);
    }
    wait("the box reports it stopped", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "stopped"
    });
    wait("the tile says stopped, by alice", || {
        monitor_pump(&b, &jar, &mut h);
        run_of(&h) == Run::Stopped(Some("alice (engineer)".into()))
    });
    // It says stopped, and nothing of the outputs, which the reply does
    // not tell (card stop-press-page, 2026-11-30).
    let (msg, err) = h.bv().projects.notice.clone().unwrap();
    assert!(!err && msg.contains("stopped") && !msg.contains("safe"), "{msg}");

    // The same button runs it again, once the Stop press is two seconds
    // old (card stop-press-page).
    let end = h.time + 2.2;
    while h.time < end {
        monitor_pump(&b, &jar, &mut h);
    }
    h.press("run");
    let reqs = h.sent();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(reqs[0].url, "/api/modules/conveyor/run");
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    wait("running again", || {
        monitor_pump(&b, &jar, &mut h);
        run_of(&h) == Run::Running
    });

    // Restart.
    h.press("restart");
    let reqs = h.sent();
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(reqs[0].url, "/api/modules/conveyor/restart");
    for q in reqs {
        let a = b.send(&jar, &q);
        assert_eq!(a.status, 200, "{a:?}");
        h.bv().projects.answer(q.call, &a);
    }
    wait("the box reports it running", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "running"
    });
    let audit = b.json("/api/audit?limit=1000");
    for want in [
        "module conveyor stopped",
        "module conveyor run",
        "module conveyor restarted",
    ] {
        assert!(
            audit.as_array().unwrap().iter().any(|e| e["detail"] == want),
            "{want} not audited"
        );
    }
}

#[test]
fn signed_out_or_an_operator_sees_no_stop_and_sends_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    for who in [None, Some(("bob", BOB))] {
        let mut h = monitor(&b, &jar, who);
        assert!(h.app.chrome.rect("run").is_none(), "{who:?}: no Stop");
        assert!(h.app.chrome.rect("restart").is_none(), "{who:?}: no Restart");
        // The hotkey for Run/Stop on the Monitor does nothing on a box either.
        h.chord(Modifiers::CTRL, egui::Key::Enter);
        let reqs = h.sent();
        assert!(reqs.iter().all(|q| q.method == "GET"), "{who:?}: {reqs:?}");
        assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
    }
}

#[test]
fn the_editor_has_the_box_run_stop_and_restart_for_an_engineer() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = drawn(&b, &jar);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.frame(vec![]);
    assert!(h.app.chrome.rect("step").is_none(), "a box has no step");
    // Ctrl+Enter, the simulation's Run/Stop, never stops a machine.
    h.chord(Modifiers::CTRL, egui::Key::Enter);
    let reqs = h.sent();
    assert!(reqs.iter().all(|q| q.method == "GET"), "{reqs:?}");

    h.press("run");
    let reqs = h.sent();
    assert_eq!(
        reqs.iter()
            .map(|q| (q.method, q.url.as_str()))
            .collect::<Vec<_>>(),
        [("POST", "/api/modules/conveyor/stop")],
        "{reqs:?}"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        assert_eq!(a.status, 200, "{a:?}");
        h.bv().projects.answer(q.call, &a);
    }
    wait("the box reports it stopped", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "stopped"
    });
    let t = h.time;
    wait("the page sees it stopped", || {
        values(&b, h.app.boxv.as_mut().unwrap(), t);
        h.app.boxv.as_ref().unwrap().state.modules[0].state == "stopped"
    });
    // Run is back two seconds after the Stop press (card stop-press-page).
    h.wait(2.2);
    let _ = h.sent();
    h.press("run");
    let reqs = h.sent();
    assert_eq!(reqs[0].url, "/api/modules/conveyor/run", "{reqs:?}");
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    wait("the box reports it running", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "running"
    });
    h.press("restart");
    let reqs = h.sent();
    assert_eq!(reqs[0].url, "/api/modules/conveyor/restart", "{reqs:?}");
}

#[test]
fn the_editor_offers_no_box_run_stop_to_anyone_else() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = page(&b, &jar, Some(("bob", BOB)));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.2);
    assert!(h.app.chrome.rect("run").is_none());
    assert!(h.app.chrome.rect("restart").is_none());
    h.chord(Modifiers::CTRL, egui::Key::Enter);
    let reqs = h.sent();
    assert!(reqs.iter().all(|q| q.method == "GET"), "{reqs:?}");
}
/// Card `desk-on-box`: a draft started on one screen (the Studio) is there
/// on another (the Air) once the person signs in, though that browser held
/// an older desk of its own; signed out, the other screen keeps its own
/// and asks the box nothing. A role switch on the same account keeps the
/// desk, and the box never holds a password.
#[test]
fn a_draft_started_on_one_screen_is_there_on_another_after_signing_in() {
    use crate::box_projects::PCall;
    use crate::desk::{Desk, MAX_BYTES};
    use crate::sim_projects::MemStorage;
    let b = Bench::new();
    let ctx = egui::Context::default();
    let (studio_jar, air_jar) = (Jar::default(), Jar::default());
    let mut studio = page(&b, &studio_jar, Some(("alice", ALICE)));
    make(
        &b,
        &studio_jar,
        &mut studio.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS)],
    );
    studio.projects.open_project("line");
    settle(&b, &studio_jar, &mut studio.projects);
    studio.projects.open_file("blocks.st");
    let edited = format!("{BLOCKS}\n(* started on the Studio *)\n");
    studio.projects.current_mut().unwrap().text = edited.clone();
    studio.instruct.draft = "make the lamp blink at 2 Hz".into();
    let mut now = 0.0;
    let box_desk = |jar: &Jar| -> Json {
        let a = b.send(jar, &PReq::get(PCall::Desk, "/api/desk".into()));
        serde_json::from_str(&a.body).unwrap()
    };
    for _ in 0..20 {
        now += 1.5;
        pump(&b, &studio_jar, &mut studio, &ctx, now);
        if box_desk(&studio_jar)["desk"]["agent"] == "make the lamp blink at 2 Hz" {
            break;
        }
    }
    let held = box_desk(&studio_jar);
    assert_eq!(held["owner"], "user:alice");
    assert_eq!(
        held["desk"]["drafts"]["line"]["blocks.st"]["text"],
        edited.as_str()
    );
    assert!(!held.to_string().contains(ALICE), "no password on the box");

    // The Air: its browser holds an older desk of its own.
    let old = Desk {
        saved_at: 5,
        agent: "yesterday's note".into(),
        ..Desk::default()
    };
    let mut air = BoxView::new().with_desk(Box::new(MemStorage(Some(old.text_within(MAX_BYTES).0))));
    for _ in 0..3 {
        now += 1.5;
        pump(&b, &air_jar, &mut air, &ctx, now);
        assert!(
            !air.psent.iter().any(|q| q.url == "/api/desk"),
            "signed out: the box is not asked"
        );
    }
    assert_eq!(
        air.instruct.draft, "yesterday's note",
        "signed out: this browser's"
    );
    air.session = Some(b.login(&air_jar, "alice", ALICE));
    for _ in 0..20 {
        now += 1.5;
        pump(&b, &air_jar, &mut air, &ctx, now);
        let back = air
            .projects
            .open
            .as_ref()
            .and_then(|o| o.bufs.get("blocks.st"))
            .is_some_and(|f| f.text == edited);
        if back {
            break;
        }
    }
    assert_eq!(air.instruct.draft, "make the lamp blink at 2 Hz");
    let o = air.projects.open.as_ref().expect("the Studio's project open");
    assert_eq!(o.name, "line");
    assert_eq!(o.current.as_deref(), Some("blocks.st"));
    assert_eq!(o.bufs["blocks.st"].text, edited);
    assert!(air.projects.dirty(), "still an edit to save");

    // The same account in another role: the same desk, nothing asked.
    air.session = air.session.take().map(|s| Session {
        role: "operator".into(),
        ..s
    });
    now += 1.5;
    pump(&b, &air_jar, &mut air, &ctx, now);
    assert!(
        !air.psent.iter().any(|q| q.call == PCall::Desk),
        "{:?}",
        air.psent
    );
    assert_eq!(air.instruct.draft, "make the lamp blink at 2 Hz");
    assert_eq!(air.projects.open.as_ref().unwrap().bufs["blocks.st"].text, edited);
}

/// 2026-11-08 review: two screens of one account, each with an unsaved
/// edit to a different file. The screen whose desk the box refuses as older
/// reads the other's and takes it, and its own edit is still there, still
/// unsaved, next to the other screen's.
#[test]
fn taking_a_newer_desk_from_another_screen_keeps_this_screens_unsaved_edit() {
    use crate::box_projects::PCall;
    use crate::sim_projects::wall_ms;
    let b = Bench::new();
    let ctx = egui::Context::default();
    let (ja, js) = (Jar::default(), Jar::default());
    let mut a = page(&b, &ja, Some(("alice", ALICE)));
    make(
        &b,
        &ja,
        &mut a.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS)],
    );
    let mut s = page(&b, &js, Some(("alice", ALICE)));
    for (v, j) in [(&mut a, &ja), (&mut s, &js)] {
        v.projects.open_project("line");
        settle(&b, j, &mut v.projects);
    }
    let mut now = 0.0;
    for _ in 0..3 {
        now += 1.5;
        pump(&b, &ja, &mut a, &ctx, now);
        pump(&b, &js, &mut s, &ctx, now);
    }
    a.projects.open_file("blocks.st");
    let from_a = format!("{BLOCKS}\n(* from the first screen *)\n");
    a.projects.current_mut().unwrap().text = from_a.clone();
    s.projects.open_file("main.st");
    let from_s = format!("{MAIN}\n(* from the second screen *)\n");
    s.projects.current_mut().unwrap().text = from_s.clone();
    s.instruct.draft = "the second screen's note".into();

    // The second screen dates its desk first but its PUT is slow; the
    // first screen's, dated later, lands before it.
    now += 1.5;
    s.step_all(&ctx, vec![], vec![], now);
    let held = std::mem::take(&mut s.psent);
    let put = held.iter().find(|q| q.call == PCall::SaveDesk).expect("a PUT");
    let dated: Json = serde_json::from_slice(put.body.as_ref().unwrap()).unwrap();
    let t = dated["saved_at"].as_u64().unwrap();
    wait("the clock to move on", || wall_ms() > t);
    a.step_all(&ctx, vec![], vec![], now);
    let first = std::mem::take(&mut a.psent);
    let kept = first
        .iter()
        .find(|q| q.call == PCall::SaveDesk)
        .expect("the first screen's PUT");
    let ans = b.send(&ja, kept);
    assert_eq!(ans.status, 200, "{}", ans.body);
    for q in held {
        let ans = b.send(&js, &q);
        if q.call == PCall::SaveDesk {
            assert_eq!(ans.status, 409, "{}", ans.body);
        }
        s.step_all(&ctx, vec![], vec![(q.call, ans)], now);
    }
    for _ in 0..10 {
        now += 1.5;
        pump(&b, &js, &mut s, &ctx, now);
    }
    let o = s.projects.open.as_ref().expect("the project stays open");
    assert_eq!(o.name, "line");
    assert_eq!(o.current.as_deref(), Some("main.st"), "the file it was on");
    assert_eq!(o.bufs["main.st"].text, from_s, "its own edit is not discarded");
    assert!(o.bufs["main.st"].dirty());
    assert_eq!(
        o.bufs["blocks.st"].text, from_a,
        "the other screen's edit arrived"
    );
    assert_eq!(
        s.instruct.draft, "the second screen's note",
        "the typed input stays"
    );
    let box_desk = |jar: &Jar| -> Json {
        let a = b.send(jar, &PReq::get(PCall::Desk, "/api/desk".into()));
        serde_json::from_str(&a.body).unwrap()
    };
    let held = box_desk(&js);
    assert_eq!(held["desk"]["drafts"]["line"]["main.st"]["text"], from_s.as_str());
    assert_eq!(
        held["desk"]["drafts"]["line"]["blocks.st"]["text"],
        from_a.as_str()
    );
}

/// 2026-11-08 review: another person signing in on the same page does not
/// inherit the last one's open project, unsaved edits and inputs, and the
/// last one's desk does not go over theirs on the box.
#[test]
fn another_person_signing_in_on_the_page_does_not_inherit_the_last_ones_desk() {
    use crate::box_projects::PCall;
    let b = Bench::new();
    let ctx = egui::Context::default();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS)],
    );
    v.projects.open_project("line");
    settle(&b, &jar, &mut v.projects);
    v.projects.open_file("blocks.st");
    let edited = format!("{BLOCKS}\n(* alice's *)\n");
    v.projects.current_mut().unwrap().text = edited.clone();
    v.instruct.draft = "alice's note".into();
    let box_desk = |jar: &Jar| -> Json {
        let a = b.send(jar, &PReq::get(PCall::Desk, "/api/desk".into()));
        serde_json::from_str(&a.body).unwrap()
    };
    let mut now = 0.0;
    for _ in 0..20 {
        now += 1.5;
        pump(&b, &jar, &mut v, &ctx, now);
        if box_desk(&jar)["desk"]["agent"] == "alice's note" {
            break;
        }
    }
    assert_eq!(box_desk(&jar)["desk"]["agent"], "alice's note");

    // Bob has an older desk of his own on the box, from another screen.
    let jb = Jar::default();
    b.login(&jb, "bob", BOB);
    let ans = b.send(
        &jb,
        &PReq {
            call: PCall::SaveDesk,
            method: "PUT",
            url: "/api/desk".into(),
            body: Some(br#"{"saved_at":5,"agent":"bob's note"}"#.to_vec()),
            ctype: "application/json",
        },
    );
    assert!(ans.status < 300, "{}", ans.body);

    // Alice signs out and Bob signs in on the same page.
    v.session = Some(b.login(&jar, "bob", BOB));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jar, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "bob's note", "his own desk, not alice's input");
    assert!(!v.projects.dirty(), "alice's unsaved edit is not on his screen");
    assert!(v.desk().drafts.is_empty(), "{:?}", v.desk().drafts);
    assert_eq!(box_desk(&jb)["desk"]["agent"], "bob's note");
    assert_eq!(box_desk(&jb)["desk"]["drafts"], serde_json::json!({}));
    // Alice's desk on the box is hers still.
    let ja = Jar::default();
    b.login(&ja, "alice", ALICE);
    let hers = box_desk(&ja);
    assert_eq!(
        hers["desk"]["drafts"]["line"]["blocks.st"]["text"],
        edited.as_str()
    );
}

/// One browser's `localStorage`: every slot a page opens on it, shared
/// across page loads.
#[derive(Clone, Default)]
struct LocalStore(std::rc::Rc<std::cell::RefCell<BTreeMap<String, String>>>);

struct StoreSlot(LocalStore, String);

impl crate::sim_projects::Storage for StoreSlot {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.0.borrow().get(&self.1).cloned())
    }

    fn save(&mut self, text: &str) -> Result<(), String> {
        self.0.0.borrow_mut().insert(self.1.clone(), text.to_string());
        Ok(())
    }

    fn keyed(&self, suffix: &str) -> Option<Box<dyn crate::sim_projects::Storage>> {
        Some(Box::new(Self(self.0.clone(), format!("{}/{suffix}", self.1))))
    }
}

impl LocalStore {
    /// A page load on this browser.
    fn page(&self) -> BoxView {
        BoxView::new().with_desk(Box::new(StoreSlot(self.clone(), crate::desk::SLOT.into())))
    }

    /// Everything this browser holds, to look for a person's text in.
    fn everything(&self) -> String {
        format!("{:?}", self.0.borrow())
    }
}

/// `person` on `v`, the box's session cookie in `jar`.
fn sign_in(b: &Bench, jar: &Jar, v: &mut BoxView, person: (&str, &str)) {
    v.session = Some(b.login(jar, person.0, person.1));
}

/// The box's desk for the person `jar` is signed in as.
fn desk_on_box(b: &Bench, jar: &Jar) -> Json {
    let a = b.send(
        jar,
        &PReq::get(crate::box_projects::PCall::Desk, "/api/desk".into()),
    );
    serde_json::from_str(&a.body).unwrap()
}

/// A page whose person is alice, `line` open on `blocks.st` with an unsaved
/// edit and a note typed, on `browser`; `now` is where the clock stands.
fn alice_with_a_draft(b: &Bench, jar: &Jar, browser: &LocalStore, now: &mut f64) -> (BoxView, String) {
    let ctx = egui::Context::default();
    let mut v = browser.page();
    sign_in(b, jar, &mut v, ("alice", ALICE));
    make(
        b,
        jar,
        &mut v.projects,
        "line",
        &[("main.st", MAIN), ("blocks.st", BLOCKS)],
    );
    v.projects.open_project("line");
    settle(b, jar, &mut v.projects);
    v.projects.open_file("blocks.st");
    let edited = format!("{BLOCKS}\n(* alice's draft *)\n");
    v.projects.current_mut().unwrap().text.clone_from(&edited);
    v.instruct.draft = "alice's note".into();
    for _ in 0..20 {
        *now += 1.5;
        pump(b, jar, &mut v, &ctx, *now);
        if desk_on_box(b, jar)["desk"]["agent"] == "alice's note" {
            break;
        }
    }
    assert_eq!(desk_on_box(b, jar)["desk"]["agent"], "alice's note");
    (v, edited)
}

/// Card `desk-person-switch`: alice leaves a draft unsaved and signs out,
/// bob signs in on the same browser with nothing on the box. Bob's screen
/// is empty, his desk on the box never holds alice's text, and alice's
/// draft is back when she signs in again.
#[test]
fn a_second_person_on_the_browser_never_gets_the_firsts_draft() {
    let b = Bench::new();
    let ctx = egui::Context::default();
    let browser = LocalStore::default();
    let mut now = 0.0;
    let ja = Jar::default();
    let (mut v, edited) = alice_with_a_draft(&b, &ja, &browser, &mut now);

    v.session = None;
    for _ in 0..3 {
        now += 1.5;
        pump(&b, &ja, &mut v, &ctx, now);
    }
    let jb = Jar::default();
    sign_in(&b, &jb, &mut v, ("bob", BOB));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "", "not alice's note");
    assert!(!v.projects.dirty(), "alice's unsaved edit is not on bob's screen");
    assert!(v.desk().drafts.is_empty(), "{:?}", v.desk().drafts);
    let bobs = desk_on_box(&b, &jb);
    assert!(!bobs.to_string().contains("alice"), "{bobs}");

    // Bob types his own; alice signs in again and has hers back.
    v.instruct.draft = "bob's note".into();
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }
    assert_eq!(desk_on_box(&b, &jb)["desk"]["agent"], "bob's note");
    sign_in(&b, &ja, &mut v, ("alice", ALICE));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &ja, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "alice's note");
    assert_eq!(
        v.desk().drafts["line"]["blocks.st"].text,
        edited,
        "alice's draft is back"
    );
    assert_eq!(desk_on_box(&b, &jb)["desk"]["agent"], "bob's note");
}

/// The box keeping no desk for alice (it did not answer), this browser's
/// is hers: bob signing in on it does not wipe or inherit it, and it is
/// back for alice after a reload.
#[test]
fn each_person_has_their_own_desk_in_the_browser() {
    let b = Bench::new();
    let ctx = egui::Context::default();
    let browser = LocalStore::default();
    let mut now = 0.0;
    let ja = Jar::default();
    let (v, edited) = alice_with_a_draft(&b, &ja, &browser, &mut now);
    drop(v);

    // Bob, on a page loaded after alice left.
    let jb = Jar::default();
    let mut v = browser.page();
    sign_in(&b, &jb, &mut v, ("bob", BOB));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "");
    assert!(v.desk().drafts.is_empty(), "{:?}", v.desk().drafts);
    assert!(!desk_on_box(&b, &jb).to_string().contains("alice"));
    v.instruct.draft = "bob's note".into();
    for _ in 0..4 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }

    // Alice again after a reload, her box not answering: the browser's.
    let mut v = browser.page();
    sign_in(&b, &ja, &mut v, ("alice", ALICE));
    for _ in 0..4 {
        now += 1.5;
        v.step_all(&ctx, Vec::new(), Vec::new(), now);
        v.psent.clear();
    }
    assert_eq!(v.instruct.draft, "alice's note");
    assert_eq!(v.desk().drafts["line"]["blocks.st"].text, edited);
}

/// Bob has a desk of his own on the box: he gets that one, not alice's
/// from the same browser.
#[test]
fn a_second_person_with_a_desk_on_the_box_gets_that_one() {
    let b = Bench::new();
    let ctx = egui::Context::default();
    let browser = LocalStore::default();
    let mut now = 0.0;
    let ja = Jar::default();
    let (mut v, _) = alice_with_a_draft(&b, &ja, &browser, &mut now);
    let jb = Jar::default();
    b.login(&jb, "bob", BOB);
    let ans = b.send(
        &jb,
        &PReq {
            call: crate::box_projects::PCall::SaveDesk,
            method: "PUT",
            url: "/api/desk".into(),
            body: Some(br#"{"saved_at":5,"agent":"bob's note"}"#.to_vec()),
            ctype: "application/json",
        },
    );
    assert!(ans.status < 300, "{}", ans.body);
    v.session = None;
    pump(&b, &ja, &mut v, &ctx, now + 1.5);
    sign_in(&b, &jb, &mut v, ("bob", BOB));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "bob's note");
    assert!(!v.projects.dirty());
    assert!(!desk_on_box(&b, &jb).to_string().contains("alice"));
}

/// Signed out, with no account: the desk is the browser's one slot,
/// `helmsman-canvas/desk`, as before person desks.
#[test]
fn signed_out_the_desk_is_the_one_browser_slot() {
    let b = Bench::new();
    let ctx = egui::Context::default();
    let browser = LocalStore::default();
    let jar = Jar::default();
    let mut v = browser.page();
    v.instruct.draft = "typed before signing in".into();
    let mut now = 0.0;
    for _ in 0..3 {
        now += 1.5;
        pump(&b, &jar, &mut v, &ctx, now);
    }
    assert!(
        browser.0.borrow()["helmsman-canvas/desk"].contains("typed before signing in"),
        "{}",
        browser.everything()
    );
    assert_eq!(browser.page().instruct.draft, "typed before signing in");
}

/// Work typed signed out is taken by the first person to sign in, and
/// leaves the signed-out slot: the next person does not get it.
#[test]
fn signed_out_work_goes_to_the_first_person_to_sign_in_only() {
    let b = Bench::new();
    let ctx = egui::Context::default();
    let browser = LocalStore::default();
    let mut v = browser.page();
    v.instruct.draft = "typed before signing in".into();
    let jar = Jar::default();
    let mut now = 0.0;
    for _ in 0..3 {
        now += 1.5;
        pump(&b, &jar, &mut v, &ctx, now);
    }
    let ja = Jar::default();
    sign_in(&b, &ja, &mut v, ("alice", ALICE));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &ja, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "typed before signing in", "alice's now");
    assert_eq!(desk_on_box(&b, &ja)["desk"]["agent"], "typed before signing in");
    assert!(
        !browser.0.borrow()["helmsman-canvas/desk"].contains("typed before"),
        "{}",
        browser.everything()
    );
    let jb = Jar::default();
    let mut v = browser.page();
    sign_in(&b, &jb, &mut v, ("bob", BOB));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "");
    assert!(!desk_on_box(&b, &jb).to_string().contains("typed before"));
}

/// A desk an earlier release left in the one slot, kept for alice: bob
/// does not get it, alice does.
#[test]
fn a_desk_left_in_the_old_slot_goes_only_to_its_owner() {
    use crate::desk::Desk;
    use crate::sim_projects::Storage as _;
    let b = Bench::new();
    let ctx = egui::Context::default();
    let browser = LocalStore::default();
    let old = Desk {
        saved_at: 9,
        agent: "alice's old note".into(),
        owner: Some("user:alice".into()),
        user: "alice".into(),
        ..Desk::default()
    };
    StoreSlot(browser.clone(), crate::desk::SLOT.into())
        .save(&old.text_within(crate::desk::MAX_BYTES).0)
        .unwrap();
    let mut now = 0.0;
    let jb = Jar::default();
    let mut v = browser.page();
    sign_in(&b, &jb, &mut v, ("bob", BOB));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &jb, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "");
    assert!(!desk_on_box(&b, &jb).to_string().contains("alice"));
    let ja = Jar::default();
    let mut v = browser.page();
    sign_in(&b, &ja, &mut v, ("alice", ALICE));
    for _ in 0..8 {
        now += 1.5;
        pump(&b, &ja, &mut v, &ctx, now);
    }
    assert_eq!(v.instruct.draft, "alice's old note");
}

/// An instruction under way on the box's agent, with a proposal stored
/// and the answer still streaming: `v` signed in, `line` open on
/// `main.st`.
fn mid_conversation(b: &Bench, jar: &Jar, ctx: &egui::Context) -> BoxView {
    use crate::box_agent::Incoming;
    let mut v = page(b, jar, Some(("alice", ALICE)));
    make(b, jar, &mut v.projects, "line", &[("main.st", MAIN)]);
    v.projects.open_file("main.st");
    v.instruct.draft = "make the lamp blink at 2 Hz".into();
    v.send_instruction(ctx);
    let seq = v.chat_sent.last().expect("sent").seq;
    v.agent.apply(Incoming::Chunk {
        seq,
        text: "event: session\ndata: {\"id\":\"s1\"}\n\n\
               event: text\ndata: {\"delta\":\"Looking at the lamp\"}\n\n\
               event: proposal\ndata: {\"ids\":[3,4],\"summary\":\"speed to 2\"}\n\n"
            .into(),
    });
    assert!(v.instruct.busy() && v.agent.busy());
    v
}

/// Card `desk-agent-and-forms`: a reload while the Agent answers shows the
/// same turns, the instruction over with nothing written, and the
/// proposals that turn stored still offered for review; one decided since
/// (applied on the Proposals screen) shows as decided and is not offered
/// again.
#[test]
fn a_reload_mid_conversation_shows_the_turns_and_offers_only_the_undecided_proposal() {
    use crate::box_agent::End;
    use crate::desk::{MAX_BYTES, TURN_USER};
    use crate::instruct::Kind;
    use crate::review::Row;
    use crate::sim_projects::MemStorage;
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let v = mid_conversation(&b, &jar, &ctx);
    let before = v.agent.turns.clone();
    let (kept, dropped) = v.desk().text_within(MAX_BYTES);
    assert!(dropped.is_empty(), "{dropped:?}");
    assert!(!kept.contains(ALICE), "no password in the desk");

    let r = BoxView::new().with_desk(Box::new(MemStorage(Some(kept))));
    assert_eq!(r.agent.turns.len(), before.len());
    let (was, is) = (&before[0], &r.agent.turns[0]);
    assert!(
        was.user.starts_with(&is.user[..TURN_USER - 8]),
        "the message, cut"
    );
    assert_eq!(is.text, "Looking at the lamp");
    assert_eq!(is.items, was.items);
    assert!(matches!(&is.end, Some(End::Failed(w)) if w.contains("reloaded")));
    assert!(
        !r.instruct.busy() && !r.agent.busy(),
        "nothing under way after a reload"
    );
    let o = r.instruct.outcome.clone().unwrap();
    assert_eq!(o.kind, Kind::Failed);
    assert_eq!(o.review, [3, 4]);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        MAIN,
        "nothing written"
    );

    let session = Some(b.login(&jar, "alice", ALICE));
    let mut h = Harness::new(r, session);
    h.press("tab claude");
    h.frame(vec![]);
    assert!(h.app.chrome.rect("agent result").is_some());
    let reviews = |h: &Harness| {
        h.app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k == "agent review")
            .count()
    };
    assert_eq!(reviews(&h), 2, "both offered while the list is not in");
    // Proposal 3 was applied since; 4 still waits.
    h.app.review.as_mut().unwrap().state.list = [(3, "applied"), (4, "draft")]
        .into_iter()
        .map(|(id, status)| Row {
            id,
            title: "speed to 2".into(),
            status: status.into(),
            tier: None,
        })
        .collect();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(reviews(&h), 1, "the decided one is not offered again");
    assert!(h.app.chrome.rect("agent decided").is_some());
    h.press("agent review");
    h.frame(vec![]);
    let asked: Vec<String> = h
        .app
        .review
        .as_ref()
        .unwrap()
        .sent
        .iter()
        .map(|q| q.url.clone())
        .collect();
    assert!(asked.iter().any(|u| u == "/api/proposals/4"), "{asked:?}");
}

/// The Agent's conversation and a half-filled New device form ride the
/// box's desk: kept by the box for the person (without the credential
/// typed into the form's settings) and there on another screen after
/// signing in. The box reads back every field the page's desk has.
#[test]
fn the_conversation_and_the_device_form_follow_the_person_to_another_screen() {
    use crate::box_projects::PCall;
    use crate::desk::{Desk, MAX_BYTES, form_of};
    use crate::devices::NewDevice;
    let b = Bench::new();
    let ctx = egui::Context::default();
    let (studio_jar, air_jar) = (Jar::default(), Jar::default());
    let mut studio = mid_conversation(&b, &studio_jar, &ctx);
    let mut f = NewDevice::from_eds("e1213.eds", "[Device]\nProdName = \"E1213\";\n");
    f.endpoint = "192.168.1.60".into();
    f.points.push(crate::device_form::PointRow::custom(
        crate::device_form::Dir::In,
        2,
    ));
    f.params = format!("{} password=hunter2-device", f.params);
    studio.devices_ui.adding = Some(f.clone());

    // Every field of the page's desk survives the box's reading of it.
    let text = studio.desk().text_within(MAX_BYTES).0;
    let on_box = helmsman_plc::api::desk::Desk::read(text.as_bytes()).expect("the box reads it");
    assert_eq!(
        Desk::parse(&serde_json::to_string(&on_box).unwrap()),
        Desk::parse(&text),
        "the box keeps every field"
    );

    let box_desk = |jar: &Jar| -> Json {
        let a = b.send(jar, &PReq::get(PCall::Desk, "/api/desk".into()));
        serde_json::from_str(&a.body).unwrap()
    };
    let mut now = 0.0;
    for _ in 0..20 {
        now += 1.5;
        pump(&b, &studio_jar, &mut studio, &ctx, now);
        if box_desk(&studio_jar)["desk"]["device"]["endpoint"] == "192.168.1.60" {
            break;
        }
    }
    let held = box_desk(&studio_jar);
    assert_eq!(
        held["desk"]["conversation"]["turns"][0]["text"],
        "Looking at the lamp"
    );
    assert!(!held.to_string().contains("hunter2"), "no credential on the box");
    assert!(!held.to_string().contains(ALICE), "no password on the box");

    let mut air = BoxView::new();
    air.session = Some(b.login(&air_jar, "alice", ALICE));
    for _ in 0..20 {
        now += 1.5;
        pump(&b, &air_jar, &mut air, &ctx, now);
        if air.devices_ui.adding.is_some() {
            break;
        }
    }
    assert_eq!(air.devices_ui.adding, Some(form_of(&f)));
    assert_eq!(air.agent.turns.len(), 1);
    assert_eq!(air.agent.turns[0].text, "Looking at the lamp");
    assert_eq!(air.instruct.outcome.as_ref().unwrap().review, [3, 4]);
    assert_eq!(air.instruct.draft, "", "the instruction went out on the Studio");
}
// ---- answers matched to what was asked ----

/// The text of `file` in the open project's editor.
fn text_of(p: &BoxProjects, file: &str) -> String {
    p.open.as_ref().unwrap().bufs[file].text.clone()
}

/// Sends `reqs` to the box and answers each, in order.
fn deliver(b: &Bench, jar: &Jar, p: &mut BoxProjects, reqs: Vec<PReq>) {
    for q in reqs {
        let a = b.send(jar, &q);
        p.answer(q.call, &a);
    }
}

/// Bug 1: a file made with text (a duplicate, a paste, an imported EDS,
/// the io.map a first device makes) holds that text in the editor, so the
/// next device or keystroke builds on it and Save cannot wipe it.
#[test]
fn a_file_made_with_text_holds_that_text_and_a_save_keeps_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    p.new_file_with("io.map", MAP);
    settle(&b, &jar, p);
    let buf = &p.open.as_ref().unwrap().bufs["io.map"];
    assert_eq!((buf.text.as_str(), buf.base.as_str()), (MAP, MAP));
    assert!(!p.dirty());

    p.new_file_with("main-2.st", MAIN);
    settle(&b, &jar, p);
    assert_eq!(text_of(p, "main-2.st"), MAIN, "the duplicate shows the copy");
    p.current_mut().unwrap().text.push_str("(* x *)");
    p.save();
    settle(&b, &jar, p);
    assert_eq!(
        b.json("/api/projects/line/files/main-2.st")["text"],
        helmsman_iec::tidy::format(&format!("{MAIN}(* x *)")),
        "the save sends the edited file in the one layout (Nick, 2026-11-11)"
    );
}

/// Bug 2: a rename marks clean only the text it sent; what was typed
/// during the round trip stays an edit.
#[test]
fn a_rename_keeps_what_was_typed_while_it_was_on_its_way() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    p.rename_file("main.st", "moved.st");
    let typed = format!("{MAIN}(* typed meanwhile *)");
    p.current_mut().unwrap().text.clone_from(&typed);
    settle(&b, &jar, p);
    let buf = &p.open.as_ref().unwrap().bufs["moved.st"];
    assert_eq!(buf.base, MAIN);
    assert_eq!(buf.text, typed);
    assert!(p.dirty(), "the typing still has to be saved");
    p.save();
    settle(&b, &jar, p);
    assert_eq!(
        b.json("/api/projects/line/files/moved.st")["text"],
        helmsman_iec::tidy::format(&typed),
        "what was typed is saved, in the one layout (Nick, 2026-11-11)"
    );
}

/// Bug 2: a file not read yet has no text to move; renaming it would write
/// an empty file under the new name and delete the original.
#[test]
fn a_file_not_read_yet_is_not_renamed() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    p.open
        .as_mut()
        .unwrap()
        .bufs
        .insert("unread.st".into(), Buf::default());
    p.rename_file("unread.st", "other.st");
    assert!(p.poll().is_empty(), "nothing goes to the box");
    assert!(matches!(&p.notice, Some((_, true))), "{:?}", p.notice);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        MAIN,
        "the box is as it was"
    );
}

/// Bug 2: signed out between the write and the delete, the new name is on
/// the box; the note says so rather than "nothing was changed".
#[test]
fn a_rename_cut_short_by_a_sign_out_says_where_the_file_is() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    p.rename_file("main.st", "moved.st");
    let write = p.poll();
    deliver(&b, &jar, p, write);
    let del = p.poll();
    assert_eq!(del.len(), 1, "{del:?}");
    deliver(&b, &Jar::default(), p, del);
    assert!(p.ended);
    let (msg, error) = p.notice.clone().unwrap();
    assert!(error && !msg.contains("nothing was changed"), "{msg}");
    assert!(msg.contains("moved.st") && msg.contains("main.st"), "{msg}");
}

/// Bug 3: a save answered after its project was left must not leave the
/// Deploy waiting for it for ever.
#[test]
fn a_deploy_whose_save_lands_after_a_project_switch_does_not_hang() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    make(&b, &jar, p, "other", &[]);
    p.open_project("line");
    settle(&b, &jar, p);
    p.current_mut().unwrap().text.push_str("(* edit *)");
    p.deploy();
    assert_eq!(p.deploy, Deploy::Saving);
    p.open_project("other");
    settle(&b, &jar, p);
    assert!(!p.deploy.busy(), "{:?}", p.deploy);
    assert!(matches!(p.deploy, Deploy::Failed(_)), "{:?}", p.deploy);
}

/// Bug 3: renaming the open project while a save is on its way would
/// leave that save unanswered for the project's new name; the rename waits.
#[test]
fn a_project_is_not_renamed_while_a_save_is_on_its_way() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    let typed = format!("{MAIN}(* typed *)");
    p.current_mut().unwrap().text.clone_from(&typed);
    p.save();
    let saving = p.poll();
    p.rename("line", "renamed");
    assert!(p.poll().is_empty(), "no rename goes out");
    assert!(matches!(&p.notice, Some((_, true))), "{:?}", p.notice);
    deliver(&b, &jar, p, saving);
    assert!(!p.dirty());
    assert!(p.open.as_ref().unwrap().bufs["main.st"].saving.is_none());
    // Idle, the rename goes through and the files are all there, read.
    p.rename("line", "renamed");
    settle(&b, &jar, p);
    let o = p.open.as_ref().unwrap();
    assert_eq!(o.name, "renamed");
    assert!(o.bufs["main.st"].loaded);
    p.current_mut().unwrap().text.push('\n');
    p.save();
    settle(&b, &jar, p);
    assert!(!p.dirty(), "{:?}", p.notice);
}

/// Bug 4: Save, keep typing, Deploy: the box deploys what was typed last.
#[test]
fn a_deploy_after_a_save_still_on_its_way_saves_the_later_typing_too() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(
        &b,
        &jar,
        p,
        "line",
        &[("blocks.st", BLOCKS), ("io.map", MAP), ("main.st", MAIN)],
    );
    p.current_mut().unwrap().text = format!("(* one *)\n{MAIN}");
    p.save();
    let first = p.poll();
    let second = format!("(* two *)\n{MAIN}");
    p.current_mut().unwrap().text.clone_from(&second);
    p.deploy();
    assert_eq!(p.deploy, Deploy::Saving);
    deliver(&b, &jar, p, first);
    settle(&b, &jar, p);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        second.as_str(),
        "the box holds the latest typing"
    );
    assert!(!p.dirty());
    assert!(matches!(p.deploy, Deploy::Done(_)), "{:?}", p.deploy);
}

/// Bug 5: the Replace offer belongs to its own notice: another note, or
/// another project, ends it, and it never writes into the project open now.
#[test]
fn the_replace_offer_ends_with_its_notice_and_stays_with_its_project() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    make(&b, &jar, p, "other", &[("main.st", MAIN)]);
    p.open_project("line");
    settle(&b, &jar, p);
    p.upload("main.st", b"(* replaced *)".to_vec(), false);
    settle(&b, &jar, p);
    assert!(p.replace_offered(), "{:?}", p.notice);

    // A project switch ends the offer.
    p.open_project("other");
    settle(&b, &jar, p);
    assert!(!p.replace_offered());
    p.replace();
    assert!(p.poll().is_empty(), "the project switch dropped the offer");
    assert_eq!(b.json("/api/projects/other/files/main.st")["text"], MAIN);

    // So does any other note.
    p.open_project("line");
    settle(&b, &jar, p);
    p.upload("main.st", b"(* replaced *)".to_vec(), false);
    settle(&b, &jar, p);
    assert!(p.replace_offered());
    p.note("something else failed", true);
    assert!(!p.replace_offered());

    // An offer for a project that is not the open one is not taken.
    p.open_project("other");
    settle(&b, &jar, p);
    p.pending = Some(Pending {
        file: "main.st".into(),
        bytes: b"(* replaced *)".to_vec(),
        project: "line".into(),
        offered: true,
    });
    p.replace();
    assert!(p.poll().is_empty(), "no upload goes to the wrong project");
    assert!(matches!(&p.notice, Some((_, true))), "{:?}", p.notice);
    assert_eq!(b.json("/api/projects/other/files/main.st")["text"], MAIN);
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], MAIN);
}

/// A zip of one project, as an upload.
fn zip_of(main: &str) -> Vec<u8> {
    helmsman_project::Files(BTreeMap::from([("main.st".to_string(), main.to_string())]))
        .to_zip()
        .unwrap()
}

/// Bug 6: every way of replacing the open project's files keeps an
/// unsaved edit: it comes back when the project is opened again, and the
/// desk holds it meanwhile.
#[test]
fn a_restore_a_new_project_a_copy_and_an_upload_keep_the_unsaved_edit() {
    use crate::desk::Desk;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    let mine = format!("{MAIN}(* mine *)");
    let held = |p: &BoxProjects| {
        let mut d = Desk::default();
        p.to_desk(&mut d);
        d.drafts
            .get("line")
            .and_then(|m| m.get("main.st"))
            .map(|d| d.text.clone())
    };

    // Restore: the project is read again, the edit put back over it.
    let n = p.history[0].n;
    p.current_mut().unwrap().text.clone_from(&mine);
    p.restore("line", n);
    settle(&b, &jar, p);
    assert_eq!(text_of(p, "main.st"), mine, "restore: {:?}", p.notice);
    assert!(p.dirty());

    // New project, copy of a project, upload of a zip: each opens another
    // project; the edit waits in the desk and returns with `line`.
    for step in 0..3 {
        match step {
            0 => p.create(&format!("fresh{step}"), None),
            1 => p.create(&format!("copy{step}"), Some("line")),
            _ => p.upload(&format!("zipped{step}.zip"), zip_of(MAIN), false),
        }
        settle(&b, &jar, p);
        assert_ne!(p.open.as_ref().unwrap().name, "line", "step {step}");
        assert_eq!(held(p).as_deref(), Some(mine.as_str()), "step {step}");
        p.open_project("line");
        settle(&b, &jar, p);
        assert_eq!(text_of(p, "main.st"), mine, "step {step}: {:?}", p.notice);
        assert!(p.dirty(), "step {step}");
    }
}

/// Bug 7: the Delete key deletes what was last clicked; once that is gone
/// it does not turn into a delete of the open project.
#[test]
fn the_delete_key_does_not_fall_through_to_the_open_project() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", MAIN), ("extra.st", BLOCKS)],
    );
    let session = Some(Session {
        user: Some("alice".into()),
        role: "engineer".into(),
    });
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.3);
    h.press("file extra.st");
    h.key(egui::Key::Backspace);
    assert_eq!(h.bv().files_ui.confirm, Some(Act::DeleteFile("extra.st".into())));
    h.press("confirm yes");
    let reqs = h.sent();
    deliver(&b, &jar, &mut h.bv().projects, reqs);
    h.wait(0.2);
    assert!(!files(&h.bv().projects).contains(&"extra.st".to_string()));
    h.key(egui::Key::Backspace);
    assert_eq!(h.bv().files_ui.confirm, None, "nothing is picked any more");
}

/// Bug 8: a restored edit for a file or project the box no longer has is
/// dropped, not kept and written to the desk for ever.
#[test]
fn restored_edits_for_files_and_projects_that_are_gone_are_dropped() {
    use crate::box_projects::Restore;
    use crate::desk::Draft;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    let draft = |text: &str| Draft {
        text: text.into(),
        version: None,
    };
    p.adopt(Restore {
        project: Some("line".into()),
        file: None,
        drafts: BTreeMap::from([
            (
                "line".to_string(),
                BTreeMap::from([
                    ("main.st".to_string(), draft("(* kept *)")),
                    ("gone.st".to_string(), draft("(* file gone *)")),
                ]),
            ),
            (
                "deleted".to_string(),
                BTreeMap::from([("main.st".to_string(), draft("(* project gone *)"))]),
            ),
        ]),
    });
    settle(&b, &jar, p);
    assert!(text_of(p, "main.st").contains("kept"));
    assert!(p.restore.drafts.is_empty(), "{:?}", p.restore.drafts);
}

/// Bug 8: a history list read earlier does not replace a later one.
#[test]
fn an_older_history_answer_does_not_replace_a_newer_one() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    p.read_history("line");
    let older = p.poll().pop().unwrap();
    let older_answer = b.send(&jar, &older);
    p.current_mut().unwrap().text.push_str("(* more *)");
    p.save();
    settle(&b, &jar, p);
    let newest = p.history.len();
    p.answer(older.call, &older_answer);
    assert_eq!(p.history.len(), newest, "the older list is ignored");
    settle(&b, &jar, p);
}

/// A function block that declares RETAIN: the checker warns, the project
/// builds.
const RETAIN_BLOCKS: &str = "\
FUNCTION_BLOCK Latch
VAR_INPUT
  set : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  q : BOOL;
END_VAR
VAR RETAIN
  kept : INT;
END_VAR
q := (q OR set) AND NOT reset;
kept := kept + 1;
END_FUNCTION_BLOCK
";

#[test]
fn the_boxs_warnings_show_under_the_editor_and_in_the_messages_and_never_stop_the_deploy() {
    use crate::messages::Level;
    use crate::projects::Severity;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("blocks.st", RETAIN_BLOCKS), ("main.st", MAIN), ("io.map", MAP)],
    );
    v.projects.deploy();
    settle(&b, &jar, &mut v.projects);
    let Deploy::Done(what) = &v.projects.deploy else {
        panic!(
            "a warning stopped the deploy: {:?} {:?}",
            v.projects.deploy, v.projects.diags
        );
    };
    assert!(what.starts_with("line is running"), "{what}");
    let d = &v.projects.diags;
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!((d[0].file.as_str(), d[0].line), ("blocks.st", 10), "{d:?}");
    assert_eq!(d[0].severity, Severity::Warning);
    assert!(d[0].message.contains("RETAIN inside a function block"), "{d:?}");

    // In the app: the row under the editor, the warning in the Messages,
    // and a click goes to the line.
    let session = v.session.clone();
    v.projects.open_file("main.st");
    let mut h = Harness::new(v, session);
    h.app.chrome.show_code();
    h.wait(0.5);
    assert!(h.app.chrome.rect("diag 0").is_some(), "the warning row");
    assert!(
        h.bv()
            .log
            .iter()
            .any(|m| m.level == Level::Warning && m.text.contains("do not stop a deploy")),
        "{:?}",
        h.bv().log.iter().collect::<Vec<_>>()
    );
    h.press("diag 0");
    assert_eq!(
        h.bv().projects.open.as_ref().unwrap().current.as_deref(),
        Some("blocks.st")
    );
    assert_eq!(h.app.chrome.line, Some(10));
}

#[test]
fn a_box_error_and_warning_are_both_listed_errors_first_and_only_the_error_fails() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let broken = MAIN.replace("lamp := l.q;", "lamp := nothing_here;");
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[
            ("blocks.st", RETAIN_BLOCKS),
            ("main.st", &broken),
            ("io.map", MAP),
        ],
    );
    let before = b.json("/api/running");
    v.projects.deploy();
    settle(&b, &jar, &mut v.projects);
    let Deploy::Failed(why) = &v.projects.deploy else {
        panic!("{:?}", v.projects.deploy);
    };
    assert!(
        why.contains("does not build: 1 problem(s)"),
        "only errors are counted: {why}"
    );
    let d = &v.projects.diags;
    assert_eq!(d.len(), 2, "{d:?}");
    assert!(!d[0].is_warning() && d[0].file == "main.st", "{d:?}");
    assert!(d[1].is_warning() && d[1].file == "blocks.st", "{d:?}");
    assert_eq!(b.json("/api/running"), before, "nothing changed");
}

#[test]
fn a_check_answer_without_the_warnings_field_still_reads() {
    use crate::projects::Severity;
    // An older box: errors only, no `warnings`, no `severity`.
    let old = serde_json::json!({
        "error": "the project does not build",
        "diagnostics": [{ "file": "main.st", "line": 6, "col": 3, "message": "expected ;" }],
    });
    let d = crate::box_projects::diags_of(&old);
    assert_eq!(d.len(), 1);
    assert_eq!((d[0].severity, d[0].line), (Severity::Error, 6));
    // An older box's good answer: nothing to show.
    let count = |j: serde_json::Value| crate::box_projects::diags_of(&j).len();
    assert_eq!(count(serde_json::json!({ "ok": true, "diagnostics": [] })), 0);
    assert_eq!(count(serde_json::json!({})), 0);
    // A newer box: warnings, with the optional id and blocking flag the
    // lints will add; junk in them reads as a plain warning.
    let new = serde_json::json!({
        "diagnostics": [],
        "warnings": [
            { "file": "a.st", "line": 2, "col": 1, "message": "m", "severity": "warning",
              "id": "HELMSMAN-L1", "blocking": true },
            { "file": "b.st", "line": "x", "message": 7, "id": 3, "blocking": "yes" },
        ],
    });
    let d = crate::box_projects::diags_of(&new);
    assert_eq!(d.len(), 2);
    assert!(d[0].is_warning() && d[0].id.as_deref() == Some("HELMSMAN-L1") && d[0].blocking);
    assert!(d[1].is_warning() && d[1].id.is_none() && !d[1].blocking && d[1].line == 0);
    assert!(
        d[0].label()
            .starts_with("warning HELMSMAN-L1 (holds the deploy)  a.st:2:1")
    );
}

/// A first visit, nobody signed in: the box refuses the page's own reads
/// (401), which is the box asking for a sign-in and no error. The page
/// opened with a red "the box no longer knows this page's session" and
/// "1 error" on the Messages tab (2026-11-10). A session that ends under
/// a signed-in page still says so.
#[test]
fn a_signed_out_first_visit_reports_no_ended_session() {
    use crate::box_projects::PCall;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    // The box's answer to the projects list from a page with no session.
    let refused = b.send(&Jar::default(), &PReq::get(PCall::List, "/api/projects".into()));
    assert_eq!(refused.status, 401);

    p.notice = None;
    p.answer_for(PCall::List, &refused, false);
    assert_eq!(p.notice, None, "signed out, nothing to report");
    assert!(p.ended, "the page still goes back to signing in");

    p.answer_for(PCall::List, &refused, true);
    let (msg, error) = p.notice.clone().unwrap();
    assert!(error && msg.contains("Sign in again"), "{msg}");

    // A signed-out page's own act (here a save) is still answered.
    p.notice = None;
    let save = PCall::Save {
        project: "line".into(),
        file: "main.st".into(),
    };
    p.answer_for(save, &refused, false);
    assert!(p.notice.is_some(), "an act that was refused says so");
}

// ---- Structured Text is formatted on Save and on Deploy (Nick, 2026-11-11) ----

/// `MAIN` as an engineer might type it: whole sections on a line, keywords
/// in lower case, no final line end.
fn messy_main() -> String {
    MAIN.replace(
        "VAR_INPUT\n  start : BOOL;\nEND_VAR",
        "VAR_INPUT start : BOOL; END_VAR",
    )
    .replace(
        "VAR_OUTPUT\n  lamp : BOOL;\nEND_VAR",
        "VAR_OUTPUT lamp : BOOL; END_VAR",
    )
    .replace(
        "lamp := l.q;\n",
        "if start then lamp := l.q; else lamp := false; end_if;\n",
    )
    .trim_end()
    .to_string()
}

/// A program on the box in no particular layout, which no edit touches.
const LOOSE: &str = "PROGRAM loose\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT horn : BOOL; END_VAR\nhorn := start;\nEND_PROGRAM\n";

/// The `text` of a save request.
fn sent_text(q: &PReq) -> String {
    let body: Json = serde_json::from_slice(q.body.as_deref().expect("a body")).unwrap();
    body["text"].as_str().expect("a text").to_string()
}

/// Nick, 2026-11-11: Save sends the edited `.st` file in the one layout,
/// and sends nothing for a `.st` file with no edits, however it is laid
/// out on the box; the box then holds the one and keeps the other as it
/// was.
#[test]
fn save_sends_the_formatted_text_of_an_edited_file_and_nothing_for_an_unedited_one() {
    use crate::box_projects::PCall;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    p.new_file_with("loose.st", LOOSE);
    settle(&b, &jar, p);
    assert!(!p.dirty());
    assert_eq!(b.json("/api/projects/line/files/loose.st")["text"], LOOSE);

    let typed = messy_main();
    let tidy = helmsman_iec::tidy::format(&typed);
    assert_ne!(tidy, typed, "the fixture needs formatting");
    p.open_file("main.st");
    p.current_mut().unwrap().text.clone_from(&typed);
    p.save();
    assert_eq!(text_of(p, "main.st"), tidy, "the editor shows what is sent");
    let reqs = p.poll();
    assert_eq!(reqs.len(), 1, "only the edited file: {reqs:?}");
    assert!(
        matches!(&reqs[0].call, PCall::Save { file, .. } if file == "main.st"),
        "{reqs:?}"
    );
    assert_eq!(sent_text(&reqs[0]), tidy);
    deliver(&b, &jar, p, reqs);
    settle(&b, &jar, p);
    assert!(!p.dirty());
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], tidy);
    assert_eq!(
        b.json("/api/projects/line/files/loose.st")["text"],
        LOOSE,
        "an unedited file is never rewritten"
    );
    assert_eq!(text_of(p, "loose.st"), LOOSE);

    // Saving again sends nothing.
    p.save();
    assert_eq!(p.poll().len(), 0, "saving again sends nothing");
}

/// Nick, 2026-11-11: Deploy on an edited file saves the formatted text
/// first and only then checks, so what the box checks and runs is what
/// the editor shows.
#[test]
fn deploy_saves_the_formatted_text_of_an_edited_file_before_it_checks() {
    use crate::box_projects::PCall;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(
        &b,
        &jar,
        p,
        "line",
        &[("blocks.st", BLOCKS), ("main.st", MAIN), ("io.map", MAP)],
    );
    let typed = messy_main();
    let tidy = helmsman_iec::tidy::format(&typed);
    assert_ne!(tidy, typed, "the fixture needs formatting");
    p.open_file("main.st");
    p.current_mut().unwrap().text.clone_from(&typed);
    p.deploy();
    assert!(matches!(p.deploy, Deploy::Saving), "{:?}", p.deploy);
    assert_eq!(text_of(p, "main.st"), tidy);
    let reqs = p.poll();
    assert_eq!(reqs.len(), 1, "a save, and the check waits for it: {reqs:?}");
    assert!(
        matches!(&reqs[0].call, PCall::Save { file, .. } if file == "main.st"),
        "{reqs:?}"
    );
    assert_eq!(sent_text(&reqs[0]), tidy);
    deliver(&b, &jar, p, reqs);
    settle(&b, &jar, p);
    assert!(
        matches!(p.deploy, Deploy::Done(_)),
        "{:?} {:?}",
        p.deploy,
        p.diags
    );
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], tidy);
}

/// Nick, 2026-11-11: a file that does not compile is still saved to the
/// box, laid out as far as it goes, with every character that is not
/// white space (code and comments) kept.
#[test]
fn a_file_that_does_not_compile_is_still_saved_to_the_box_with_everything_in_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    make(&b, &jar, p, "line", &[("main.st", MAIN)]);
    let broken = "(* keep me *)\nPROGRAM p\nVAR x : INT; END_VAR\nIF x > 1 THEN x := 2;\n(* and me *) x := x +;\nEND_PROGRAM";
    p.open_file("main.st");
    p.current_mut().unwrap().text = broken.to_string();
    p.save();
    settle(&b, &jar, p);
    assert!(!p.dirty(), "{:?}", p.notice);
    let stored = b.json("/api/projects/line/files/main.st")["text"]
        .as_str()
        .unwrap()
        .to_string();
    let bare = |t: &str| {
        t.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase()
    };
    assert_eq!(bare(&stored), bare(broken), "nothing lost: {stored}");
    assert_ne!(stored, broken, "and its layout was tidied: {stored}");
    assert!(stored.ends_with('\n'), "{stored:?}");
    assert_eq!(text_of(p, "main.st"), stored);
}

// ---- the agent's device profile, on the Devices tab ----

/// The E1213's profile, as the agent would propose it.
const E1213_PROFILE: &str = include_str!("../../../docs/devices/moxa-iologik-e1213.device");

impl Bench {
    /// The agent's `propose_device_profile`: the box token posts it.
    fn propose(&self, name: &str, text: &str, summary: &str) -> u16 {
        let body = serde_json::json!({ "name": name, "text": text, "summary": summary }).to_string();
        let head = format!(
            "POST /api/device-profile/proposal HTTP/1.1\r\nHost: box\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            crate::box_tests::TOKEN,
            body.len()
        );
        self.raw(&head, body.as_bytes()).0
    }
}

/// Frames and the box's answers, a poll's worth of page time at a time,
/// until `done` holds (a deadline, no sleeps).
fn pump_until(b: &Bench, jar: &Jar, h: &mut Harness, what: &str, mut done: impl FnMut(&mut Harness) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        h.frame(vec![]);
        let Harness { ctx, app, time, .. } = h;
        pump(b, jar, app.boxv.as_mut().unwrap(), ctx, *time);
        h.frame(vec![]);
        if done(h) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        // The next read of the proposal is due.
        h.time += crate::device_proposal::POLL_S + 0.1;
    }
}

#[test]
fn a_proposed_profile_is_shown_renamed_and_saved_into_the_open_project_on_a_real_box() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line3", &[("main.st", MAIN)]);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.press("pane devices");
    h.wait(0.3);

    // Nothing pending: the first read comes back 404 and nothing is shown.
    let mut rounds = 0;
    pump_until(&b, &jar, &mut h, "the first read", |_| {
        rounds += 1;
        rounds >= 2
    });
    assert!(h.app.chrome.rect("proposal").is_none());

    // The agent proposes; the tab shows it.
    assert_eq!(
        b.propose("e1213-copy", E1213_PROFILE, "Read from the E1213's manual."),
        201
    );
    pump_until(&b, &jar, &mut h, "the proposal on the tab", |h| {
        h.app.chrome.rect("proposal save").is_some()
    });
    assert!(h.app.chrome.rect("proposal channel DI-00").is_some());
    assert_eq!(
        h.bv().devices_ui.proposal.held.as_ref().unwrap().channels.len(),
        40
    );

    // The engineer renames a channel and saves.
    h.press("proposal channel DI-00");
    for pressed in [true, false] {
        h.frame(vec![Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
    }
    h.frame(vec![Event::Text("part_present".into())]);
    h.frame(vec![]);
    h.press("proposal save");
    pump_until(&b, &jar, &mut h, "the saved file in the open project", |h| {
        h.bv()
            .projects
            .open
            .as_ref()
            .and_then(|o| o.bufs.get("e1213-copy.device"))
            .is_some_and(|f| f.loaded)
    });
    let saved = b.json("/api/projects/line3/files/e1213-copy.device");
    let text = saved["text"].as_str().unwrap();
    assert!(text.contains("in part_present"), "{text}");
    assert!(!text.contains("in DI-00 "), "the old name is gone: {text}");
    assert!(text.contains("DI-01"), "the others are as proposed");
    assert_eq!(
        h.bv().projects.open.as_ref().unwrap().bufs["e1213-copy.device"].text,
        text
    );
    // The proposal is gone from the box and from the tab, and the tab
    // says what was saved.
    let (status, _) = b.get("/api/device-profile/proposal");
    assert_eq!(status, 404);
    h.frame(vec![]);
    assert!(h.app.chrome.rect("proposal save").is_none());
    assert!(
        h.app.chrome.rect("proposal done").is_some(),
        "the note of what was saved"
    );
    assert_eq!(h.bv().devices_ui.proposal.saved_file(), Some("e1213-copy.device"));

    // A second proposal under the same name: the file is not replaced.
    assert_eq!(b.propose("e1213-copy", E1213_PROFILE, "Again."), 201);
    pump_until(&b, &jar, &mut h, "the second proposal", |h| {
        h.app.chrome.rect("proposal save").is_some()
    });
    h.press("proposal save");
    pump_until(&b, &jar, &mut h, "the refusal beside the name", |h| {
        h.bv().devices_ui.proposal.refusals.name.is_some()
    });
    assert_eq!(
        b.json("/api/projects/line3/files/e1213-copy.device")["text"]
            .as_str()
            .unwrap(),
        text,
        "the file that was there is untouched"
    );
    assert!(
        h.app.chrome.rect("proposal save").is_some(),
        "kept, to save under another name"
    );
}

// ---- the vendor's file for the agent, from the New device form ----

/// The New device form opened by New device… on the Devices tab's blank
/// space (the + under the devices gave way to Scan for Device), with
/// 192.168.3.77 typed as its address (Nick, 2026-11-26).
fn vendor_form(h: &mut Harness) {
    h.right_click(h.rect("devices blank").center());
    h.press("menu new device");
    h.wait(0.2);
    let at = h.rect("device endpoint").center();
    h.click(at);
    h.frame(vec![Event::Text("192.168.3.77".into())]);
    h.frame(vec![]);
    assert!(
        h.app.chrome.rect("vendor file").is_some(),
        "the form has the button"
    );
}

#[test]
fn a_vendor_file_becomes_a_dropin_on_a_real_box_and_the_chat_carries_its_id() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line3", &[("main.st", MAIN)]);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.press("pane devices");
    h.wait(0.3);
    vendor_form(&mut h);
    assert_eq!(
        b.json("/api/dropins"),
        serde_json::json!([]),
        "the box holds none"
    );

    // The button opens the picker; the file arrives as the browser reads it.
    h.press("vendor file");
    assert!(h.bv().devices_ui.vendor.is_picking());
    let eds = "$ EZ-EDS\n[File]\n  DescText = \"Acme Rio\";\n[Device]\n  ProdName = \"Rio\";\n";
    h.bv()
        .devices_ui
        .vendor
        .picked("../Acme Rio\n.eds", eds.as_bytes().to_vec());
    // Nothing goes to the agent until the box has kept the file.
    assert!(h.bv().chat_sent.is_empty(), "the agent was not asked");
    pump_until(&b, &jar, &mut h, "the chat request", |h| {
        !h.bv().chat_sent.is_empty()
    });

    // The box holds the file, read as prose, under the safe name.
    let list: Json = b.json("/api/dropins");
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    let id = list[0]["id"].as_u64().unwrap();
    assert_eq!(list[0]["name"], "Acme_Rio_.eds");
    assert_eq!(list[0]["kind"], "prose");
    let chunk: Json = b.json(&format!("/api/dropins/{id}?chunk=0"));
    assert!(chunk.to_string().contains("Acme Rio"), "{chunk}");

    // The request to the agent is what the box's chat route reads, and
    // names that drop-in.
    let reqs = std::mem::take(&mut h.bv().chat_sent);
    assert_eq!(reqs.len(), 1, "{reqs:?}");
    assert_eq!(reqs[0].url, "/api/chat");
    let ask: helmsman_plc::api::chat::Ask = serde_json::from_str(&reqs[0].body).expect("the box reads it");
    assert_eq!(ask.dropins, Some(vec![id]));
    assert_eq!(ask.session, None);
    assert!(
        ask.message.contains(&format!("drop-in {id} (a text file)"))
            && ask.message.contains("propose_device_profile"),
        "{}",
        ask.message
    );
    assert!(
        !ask.message.contains("Acme"),
        "the file's name stays out of the message"
    );
    assert!(
        ask.message.contains("It answers at 192.168.3.77."),
        "the typed address: {}",
        ask.message
    );
    assert!(
        h.app.chrome.rect("vendor note").is_some(),
        "the note beside the button"
    );
}

#[test]
fn the_boxs_own_refusals_of_a_vendor_file_are_said_and_nothing_goes_to_the_agent() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line3", &[("main.st", MAIN)]);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.press("pane devices");
    h.wait(0.3);
    vendor_form(&mut h);
    // Bytes that are not UTF-8: the box says so (422).
    h.press("vendor file");
    h.bv()
        .devices_ui
        .vendor
        .picked("latin1.eds", vec![b'a', 0xE9, b'b']);
    pump_until(&b, &jar, &mut h, "the refusal", |h| {
        h.bv()
            .devices_ui
            .vendor
            .note
            .as_ref()
            .is_some_and(|n| n.text.contains("could not read"))
    });
    let note = h.bv().devices_ui.vendor.note.clone().unwrap().text;
    assert_eq!(
        note,
        "The box could not read latin1.eds: the document is not UTF-8 text. Nothing was sent."
    );
    // Control characters inside: 422 as well. The form grows with the
    // refusal under its button and settles a frame later: press it then.
    h.wait(0.5);
    h.press("vendor file");
    h.bv().devices_ui.vendor.picked("ctl.eds", b"a\x07b".to_vec());
    pump_until(&b, &jar, &mut h, "the second refusal", |h| {
        h.bv()
            .devices_ui
            .vendor
            .note
            .as_ref()
            .is_some_and(|n| n.text.contains("ctl.eds"))
            && h.bv().devices_ui.vendor.offer().is_ok()
    });
    assert!(h.bv().chat_sent.is_empty(), "nothing was sent to the agent");
    assert_eq!(
        b.json("/api/dropins"),
        serde_json::json!([]),
        "the box kept neither"
    );
    // A signed-out page: the box answers 401, in words.
    jar.set(None);
    h.wait(0.5);
    h.press("vendor file");
    h.bv().devices_ui.vendor.picked("ok.eds", b"fine".to_vec());
    pump_until(&b, &jar, &mut h, "the 401", |h| {
        h.bv()
            .devices_ui
            .vendor
            .note
            .as_ref()
            .is_some_and(|n| n.text.contains("no longer knows this page's session"))
    });
    assert!(h.bv().chat_sent.is_empty(), "the agent was not asked");
}

// ---- assigning a program port to a device channel (crate::assign) ----

/// The conveyor program and a map that adds a device with free channels
/// beside the box's own `start` and `lamp`.
const ASSIGN_MAP: &str = "\
device rio modbus-tcp 127.0.0.1:9 unit=1 timeout_ms=200
in  rio_di_04 bool rio di:4  # the button
in  rio_di_05 bool rio di:5
out rio_do_00 bool rio coil:0 safe=false

in  start bool box di:0
out lamp  bool box do:0 safe=false
out horn  bool box do:1 safe=false
";

/// What the box's signals say `name` is bound to, once it says it: the
/// binding's kind, device and point.
fn binding_of(b: &Bench, name: &str) -> Option<(String, String, String)> {
    let j = b.json("/api/signals");
    let all = j
        .as_array()
        .cloned()
        .or_else(|| j["signals"].as_array().cloned())?;
    let s = all.iter().find(|s| s["name"] == name)?;
    let text = |k: &str| s["binding"][k].as_str().unwrap_or_default().to_string();
    Some((text("kind"), text("device"), text("point")))
}

/// A page signed in as an engineer, drawn, with project `line` made and
/// open, and the I/O tab docked.
fn assigning(b: &Bench, jar: &Jar) -> Harness {
    let mut v = drawn(b, jar);
    make(
        b,
        jar,
        &mut v.projects,
        "line",
        &[("main.st", SOURCE), ("io.map", ASSIGN_MAP)],
    );
    values(b, &mut v, 0.0);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.3);
    h
}

fn buffer(h: &mut Harness) -> String {
    h.bv().projects.open.as_ref().unwrap().bufs["io.map"].text.clone()
}

#[test]
fn an_engineer_assigns_from_the_devices_tab_saves_deploys_and_the_box_binds_it() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut h = assigning(&b, &jar);
    h.press("pane devices");
    h.wait(0.4);
    h.right_click(h.rect("point rio_di_04").center());
    h.press("menu assign channel");
    h.wait(0.2);
    assert!(
        h.rect("assign port start").width() > 0.0,
        "the unassigned bool input"
    );
    assert!(
        h.app.chrome.rect("assign port lamp").is_none(),
        "an output is not offered to an input channel"
    );
    h.press("assign port start");
    h.wait(0.3);
    let want = ASSIGN_MAP
        .replace(
            "in  rio_di_04 bool rio di:4  # the button",
            "in  start bool rio di:4  # the button",
        )
        .replace("in  start bool box di:0\n", "");
    assert_eq!(buffer(&mut h), want);
    assert!(
        h.bv().projects.dirty(),
        "an unsaved edit: it goes to the box with Save"
    );
    assert_eq!(
        b.json("/api/projects/line/files/io.map")["text"],
        ASSIGN_MAP,
        "the box still has the old map"
    );
    // Save: the box holds what the page showed.
    h.bv().projects.save();
    settle(&b, &jar, &mut h.bv().projects);
    assert!(!h.bv().projects.dirty());
    assert_eq!(b.json("/api/projects/line/files/io.map")["text"], want.as_str());
    // Deploy: the box's signals say start is on the device.
    h.bv().projects.deploy();
    settle(&b, &jar, &mut h.bv().projects);
    let deployed = h.bv().projects.deploy.clone();
    assert!(matches!(deployed, Deploy::Done(_)), "{deployed:?}");
    wait("start bound to rio on the box", || {
        binding_of(&b, "start") == Some(("device".into(), "rio".into(), "di:4".into()))
    });
    assert_eq!(
        binding_of(&b, "lamp").map(|(k, ..)| k).as_deref(),
        Some("box"),
        "the output stayed where it was"
    );
}

#[test]
fn an_engineer_assigns_from_the_io_tab_and_goes_back_to_the_box_channel() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut h = assigning(&b, &jar);
    h.press("tab io");
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("io row start").is_some(),
        "the live row of a program input"
    );
    assert!(
        h.app.chrome.rect("io row horn").is_some(),
        "a signal the program does not have is listed too"
    );
    // `horn` is no port of the program: no menu on it.
    h.right_click(h.rect("io row horn").left_top() + egui::vec2(12.0, 12.0));
    assert!(h.app.chrome.rect("menu assign port").is_none());
    // An output port, to the device's coil.
    h.right_click(h.rect("io row lamp").left_top() + egui::vec2(12.0, 12.0));
    h.press("menu assign port");
    h.wait(0.2);
    assert!(
        h.app.chrome.rect("assign channel rio di:4").is_none(),
        "wrong direction"
    );
    h.press("assign channel rio coil:0");
    h.wait(0.3);
    let moved = ASSIGN_MAP
        .replace(
            "out rio_do_00 bool rio coil:0 safe=false",
            "out lamp bool rio coil:0 safe=false",
        )
        .replace("out lamp  bool box do:0 safe=false\n", "");
    assert_eq!(buffer(&mut h), moved);
    // And an input.
    h.right_click(h.rect("io row start").left_top() + egui::vec2(12.0, 12.0));
    h.press("menu assign port");
    h.wait(0.2);
    h.press("assign channel rio di:5");
    h.wait(0.3);
    let both = moved
        .replace("in  rio_di_05 bool rio di:5", "in  start bool rio di:5")
        .replace("in  start bool box di:0\n", "");
    assert_eq!(buffer(&mut h), both);
    h.bv().projects.save();
    settle(&b, &jar, &mut h.bv().projects);
    assert_eq!(b.json("/api/projects/line/files/io.map")["text"], both.as_str());
    h.bv().projects.deploy();
    settle(&b, &jar, &mut h.bv().projects);
    let deployed = h.bv().projects.deploy.clone();
    assert!(matches!(deployed, Deploy::Done(_)), "{deployed:?}");
    wait("start and lamp bound to rio on the box", || {
        binding_of(&b, "start") == Some(("device".into(), "rio".into(), "di:5".into()))
            && binding_of(&b, "lamp") == Some(("device".into(), "rio".into(), "coil:0".into()))
    });
    // Back to simulated I/O: the lamp goes to the box's first free output.
    h.right_click(h.rect("io row lamp").left_top() + egui::vec2(12.0, 12.0));
    assert!(h.app.chrome.rect("menu back to simulated").is_some());
    h.press("menu back to simulated");
    h.wait(0.3);
    let back = buffer(&mut h);
    assert!(
        !back.contains("coil:0"),
        "the line goes, as Remove takes it: {back}"
    );
    assert!(back.ends_with("out lamp bool box do:0 safe=false\n"), "{back}");
    assert!(h.bv().projects.dirty());
}

#[test]
fn the_diagram_of_a_box_offers_assign_on_a_port_block_with_its_code_edits_off() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut h = assigning(&b, &jar);
    h.wait(0.3);
    // The lamp's Write block on the diagram of the program running.
    let at = {
        let v = h.bv().view.as_ref().expect("the diagram");
        let n = v
            .diagram()
            .nodes
            .iter()
            .find(|n| {
                matches!(&n.kind, helmsman_diagram::NodeKind::Write { path } if path.eq_ignore_ascii_case("lamp"))
            })
            .expect("the lamp's block");
        v.cams[v.scope].to_screen(n.rect.x + n.rect.w / 2.0, n.rect.y + n.rect.h / 2.0)
    };
    h.right_click(at);
    assert!(
        h.app.chrome.rect("diagram menu assign").is_some(),
        "offered on a box"
    );
    assert!(
        h.app.chrome.rect("diagram menu rename").is_some(),
        "a name is the diagram's to change on a box too"
    );
    assert!(
        h.app.chrome.rect("diagram menu delete").is_none()
            && h.app.chrome.rect("diagram menu negate").is_none(),
        "the logic's edits stay off on a box"
    );
    h.press("diagram menu assign");
    h.wait(0.2);
    h.press("assign channel rio coil:0");
    h.wait(0.3);
    assert!(buffer(&mut h).contains("out lamp bool rio coil:0 safe=false"));
    assert!(h.bv().projects.dirty());
}

/// "Chat about this" on a box (Nick, 2026-11-16): the diagram's menu has
/// it though the code's edits are off, it collects a chip for the Agent
/// tab and sends nothing, and the chip goes with the instruction.
#[test]
fn the_diagram_of_a_box_collects_a_block_for_the_agent_and_sends_nothing() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut h = assigning(&b, &jar);
    h.wait(0.3);
    let at = {
        let v = h.bv().view.as_ref().expect("the diagram");
        let n = v
            .diagram()
            .nodes
            .iter()
            .find(|n| {
                matches!(&n.kind, helmsman_diagram::NodeKind::Write { path } if path.eq_ignore_ascii_case("lamp"))
            })
            .expect("the lamp's block");
        v.cams[v.scope].to_screen(n.rect.x + n.rect.w / 2.0, n.rect.y + n.rect.h / 2.0)
    };
    h.app.chrome.show(crate::editor::Pane::Code);
    h.wait(0.2);
    h.right_click(at);
    assert!(
        h.app.chrome.rect("diagram menu chat").is_some(),
        "offered on a box"
    );
    h.press("diagram menu chat");
    h.wait(0.3);
    assert!(
        h.app.chrome.showing(crate::editor::Pane::Claude),
        "the Agent tab opens"
    );
    let chips = h.bv().instruct.chips.clone();
    assert_eq!(chips.len(), 1, "{chips:?}");
    assert_eq!(
        (chips[0].name.as_str(), chips[0].file.as_str(), chips[0].line),
        ("lamp", "main.st", 8)
    );
    assert_eq!(chips[0].text, "lamp := start;");
    assert_eq!(chips[0].driven_by, vec!["start".to_string()]);
    assert!(h.app.chrome.rect("chat chip 0").is_some());
    // Chat about a signal by name, as the I/O rows will: a second chip.
    let mut chrome = std::mem::take(&mut h.app.chrome);
    h.bv().chat_about_signal("start", &mut chrome);
    h.app.chrome = chrome;
    assert_eq!(h.bv().instruct.chips.len(), 2);
    assert_eq!(
        (h.bv().instruct.chips[1].kind, h.bv().instruct.chips[1].line),
        (crate::chat_about::Kind::Input, 3)
    );
    // The instruction goes with both, once.
    h.bv().instruct.draft = "latch the lamp".into();
    h.bv().send_instruction(&egui::Context::default());
    assert_eq!(h.bv().instruct.chips.len(), 0);
    let sent = h.bv().instruct.run.as_ref().expect("under way").asked.clone();
    assert_eq!(sent.matches("<chat_about>").count(), 1, "{sent}");
    assert!(
        sent.contains("output `lamp` at main.st:8") || sent.contains("block `lamp` at main.st:8"),
        "{sent}"
    );
    assert!(sent.contains("input `start` at main.st:3"), "{sent}");
}

#[test]
fn an_operator_sees_the_items_off_and_nothing_is_written() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut eng = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut eng.projects,
        "line",
        &[("main.st", SOURCE), ("io.map", ASSIGN_MAP)],
    );
    let jar2 = Jar::default();
    let v = page(&b, &jar2, Some(("bob", BOB)));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    h.press("pane devices");
    h.wait(0.4);
    h.right_click(h.rect("point rio_di_04").center());
    assert!(
        h.app.chrome.rect("menu assign channel").is_some(),
        "shown, but off"
    );
    h.press("menu assign channel");
    h.wait(0.2);
    assert!(h.app.chrome.rect("assign form").is_none(), "nothing opens");
    assert_eq!(buffer(&mut h), ASSIGN_MAP);
    assert!(!h.bv().projects.dirty());
    // The reason is the neighbouring items' own: why this person cannot write.
    let why = h.bv().writable().unwrap_err();
    assert!(why.contains("only an engineer"), "{why}");
}

/// A device added alone: its line and its profile, no signal on it.
const FRESH_MAP: &str = "\
device rio device:moxa-iologik-e1213 127.0.0.1
in  start bool box di:0
out lamp  bool box do:0 safe=false
out horn  bool box do:1 safe=false
";

const E1213: &str = include_str!("../../../docs/devices/moxa-iologik-e1213.device");

#[test]
fn a_port_goes_to_a_channel_with_no_line_on_the_box_and_the_box_binds_it() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut v = drawn(&b, &jar);
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[
            ("main.st", SOURCE),
            ("io.map", FRESH_MAP),
            ("moxa-iologik-e1213.device", E1213),
        ],
    );
    values(&b, &mut v, 0.0);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.3);
    h.press("tab io");
    h.wait(0.3);
    // The I/O tab's row: the device has channels though the map has no line.
    h.right_click(h.rect("io row start").left_top() + egui::vec2(12.0, 12.0));
    h.press("menu assign port");
    h.wait(0.2);
    assert!(
        h.app.chrome.rect("assign channel rio ch:DI-04").is_some(),
        "a channel with no line"
    );
    assert!(
        h.app.chrome.rect("assign channel rio ch:DO-00").is_none(),
        "wrong direction"
    );
    h.press("assign channel rio ch:DI-04");
    h.wait(0.3);
    let got = buffer(&mut h);
    assert!(got.contains(" start bool rio ch:DI-04"), "{got}");
    assert!(!got.contains("start bool box"), "{got}");
    crate::assign::testing::loads_with(&got, E1213);
    // The lamp, from the diagram's block.
    let at = {
        let v = h.bv().view.as_ref().expect("the diagram");
        let n = v
            .diagram()
            .nodes
            .iter()
            .find(|n| {
                matches!(&n.kind, helmsman_diagram::NodeKind::Write { path } if path.eq_ignore_ascii_case("lamp"))
            })
            .expect("the lamp's block");
        v.cams[v.scope].to_screen(n.rect.x + n.rect.w / 2.0, n.rect.y + n.rect.h / 2.0)
    };
    h.right_click(at);
    h.press("diagram menu assign");
    h.wait(0.2);
    h.press("assign channel rio ch:DO-02");
    h.wait(0.3);
    let both = buffer(&mut h);
    assert!(
        both.contains(" lamp bool rio ch:DO-02") && both.contains("safe=false"),
        "{both}"
    );
    assert!(!both.contains("out lamp  bool box"), "{both}");
    crate::assign::testing::loads_with(&both, E1213);
    // Save: the box holds what the page showed; deploy: its signals say so.
    h.bv().projects.save();
    settle(&b, &jar, &mut h.bv().projects);
    assert_eq!(b.json("/api/projects/line/files/io.map")["text"], both.as_str());
    h.bv().projects.deploy();
    settle(&b, &jar, &mut h.bv().projects);
    let deployed = h.bv().projects.deploy.clone();
    assert!(
        matches!(deployed, Deploy::Done(_)),
        "{deployed:?} {:?}",
        h.bv().projects.diags
    );
    wait("start and lamp bound to rio on the box", || {
        binding_of(&b, "start") == Some(("device".into(), "rio".into(), "ch:DI-04".into()))
            && binding_of(&b, "lamp") == Some(("device".into(), "rio".into(), "ch:DO-02".into()))
    });
}

/// Nick, 2026-11-15: "a box also keeps layouts, so any browser that opens
/// it offers them". An engineer keeps a layout of theirs on the box; an
/// operator on another screen is offered it, exactly as it was (tabs,
/// hidden ones, sizes), and is refused a change of the box's list; the
/// engineer deletes it and it is gone for both.
#[test]
fn a_pane_layout_kept_on_the_box_is_offered_on_another_screen() {
    use crate::editor::{Chrome, Pane};
    let b = Bench::new();
    let ctx = egui::Context::default();
    let (jar_a, jar_b) = (Jar::default(), Jar::default());
    let mut alice = page(&b, &jar_a, Some(("alice", ALICE)));
    let mut bob = page(&b, &jar_b, Some(("bob", BOB)));
    let now = std::cell::Cell::new(0.0);
    let tick = || {
        now.set(now.get() + 0.5);
        now.get()
    };
    // What the popup does while it is open, until the box has answered.
    let read = |v: &mut BoxView, jar: &Jar| {
        v.pane_layouts.shut();
        for _ in 0..6 {
            v.pane_layouts.want();
            pump(&b, jar, v, &ctx, tick());
        }
    };
    read(&mut alice, &jar_a);
    assert_eq!(alice.pane_layouts.list, []);
    assert_eq!(alice.pane_layouts.note, None, "an empty list is no problem");

    let mut c = Chrome::default();
    c.dock(Pane::Io, true);
    c.hide(Pane::Files);
    c.place(Pane::Devices, false, Some(Pane::Claude));
    c.sizes.left = Some(400.0);
    c.sizes.bottom = Some(200.0);
    let mine = c.layout();
    let name = "Line 3 start-up / é";
    alice.pane_layouts.keep(name, &mine);
    read(&mut alice, &jar_a);
    assert_eq!(alice.pane_layouts.list, [(name.to_string(), mine.clone())]);

    // The operator's screen: offered, the same; a change is refused and
    // says why; the box's list stands.
    read(&mut bob, &jar_b);
    assert_eq!(bob.pane_layouts.list, [(name.to_string(), mine.clone())]);
    bob.pane_layouts.keep("Bob's", &mine);
    bob.pane_layouts.forget(name);
    for _ in 0..4 {
        pump(&b, &jar_b, &mut bob, &ctx, tick());
    }
    let (note, bad) = bob.pane_layouts.note.clone().expect("the refusal is said");
    assert!(bad && note.contains("engineer"), "{note}");
    read(&mut bob, &jar_b);
    assert_eq!(bob.pane_layouts.list.len(), 1);

    // Signed out: the box's reads need a sign-in, and the popup says so.
    let jar_c = Jar::default();
    let mut nobody = page(&b, &jar_c, None);
    read(&mut nobody, &jar_c);
    assert_eq!(nobody.pane_layouts.list, []);
    assert!(nobody.pane_layouts.note.clone().is_some_and(|(_, bad)| bad));

    // The same name again replaces; a name with a slash deletes by its path.
    let mut other = mine.clone();
    other.trend = !other.trend;
    // (Names match without regard to the case of ASCII letters.)
    alice.pane_layouts.keep(&name.to_ascii_uppercase(), &other);
    read(&mut alice, &jar_a);
    assert_eq!(alice.pane_layouts.list, [(name.to_ascii_uppercase(), other)]);
    alice.pane_layouts.forget(name);
    read(&mut alice, &jar_a);
    assert_eq!(alice.pane_layouts.list, []);
    read(&mut bob, &jar_b);
    assert_eq!(bob.pane_layouts.list, []);
    // Deleting what is gone already is no error.
    alice.pane_layouts.forget(name);
    for _ in 0..4 {
        pump(&b, &jar_a, &mut alice, &ctx, tick());
    }
    assert!(alice.pane_layouts.note.clone().is_some_and(|(_, bad)| !bad));
}

/// What a box answers is read as a file is: a list that is not one says
/// so and keeps the last good one, and a hostile one is held to the rules.
#[test]
fn a_boxs_pane_layouts_answer_is_read_as_hostile() {
    use crate::box_projects::{Answer, PCall};
    use crate::pane_layout::{FORMAT, MAX_LAYOUTS, OnBox};
    let answer = |status: u16, body: &str| Answer {
        status,
        retry_after: None,
        body: body.into(),
    };
    let mut o = OnBox::default();
    o.want();
    o.want();
    assert_eq!(o.poll().len(), 1, "asked once while the popup is open");
    let good = format!(
        r#"{{"format":"{FORMAT}","layouts":[{{"name":"A"}},{{"name":"a"}},{{"name":"B","left":["nope","code"]}}]}}"#
    );
    o.answer(&PCall::PaneLayouts, &answer(200, &good));
    let names: Vec<&str> = o.list.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["A", "B"], "a name once");
    assert_eq!(o.note, None);
    for (status, body) in [
        (200, "<html>a proxy's page</html>"),
        (200, r#"{"format":"helmsman-pane-layouts 9","layouts":[]}"#),
        (500, "oops"),
        (0, "connection refused"),
        (401, r#"{"error":"sign in"}"#),
    ] {
        o.answer(&PCall::PaneLayouts, &answer(status, body));
        assert!(o.note.take().is_some_and(|(_, bad)| bad), "{status} {body}");
        assert_eq!(o.list.len(), 2, "the last good list stays");
    }
    let many: Vec<String> = (0..MAX_LAYOUTS + 9)
        .map(|k| format!(r#"{{"name":"n{k}"}}"#))
        .collect();
    let body = format!(r#"{{"format":"{FORMAT}","layouts":[{}]}}"#, many.join(","));
    o.answer(&PCall::PaneLayouts, &answer(200, &body));
    assert_eq!(o.list.len(), MAX_LAYOUTS);
    // A change answered: the list is read again; a refusal is said.
    let _ = o.poll();
    o.answer(&PCall::KeepPaneLayout("A".into()), &answer(200, "{}"));
    o.want();
    assert_eq!(o.poll().len(), 1);
    o.answer(
        &PCall::KeepPaneLayout("A".into()),
        &answer(507, r#"{"error":"the box keeps at most 32"}"#),
    );
    let (note, bad) = o.note.clone().unwrap();
    assert!(
        bad && note.contains("at most 32") && note.starts_with("A was not kept"),
        "{note}"
    );
}

/// What a box's agent cannot do as written comes back as an offer; the
/// rename, clicked, is saved on the box in the program and its test with
/// a History entry, and Undo restores both (`crate::offers`).
#[test]
fn a_rename_offered_on_a_box_is_saved_in_every_file_with_its_history_and_undone() {
    use crate::box_agent::Incoming;
    use crate::instruct::Kind;
    use crate::instruct_tests::{FOLLOWS, LAMP};
    use serde_json::json;

    fn answer(v: &mut BoxView, text: &str) {
        let seq = v.chat_sent.last().expect("a message").seq;
        let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
        let body = [
            ev("session", json!({"id": "s1"})),
            ev("text", json!({ "delta": text })),
            ev("done", json!({"stop": "end_turn", "why": null})),
        ]
        .concat();
        v.agent.apply(Incoming::Chunk { seq, text: body });
        v.agent.apply(Incoming::End { seq });
    }
    fn run(b: &Bench, jar: &Jar, v: &mut BoxView, ctx: &egui::Context) {
        v.tick(ctx);
        for _ in 0..20 {
            pump(b, jar, v, ctx, 1.0);
            if v.psent.is_empty() {
                return;
            }
        }
        panic!("the box never went quiet");
    }

    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", LAMP), ("test_lamp.st", FOLLOWS)],
    );
    v.projects.open_file("main.st");
    run(&b, &jar, &mut v, &ctx);
    let before = v.projects.history.last().map(|r| r.n).expect("revisions");

    v.instruct.draft = "make the lamp orange".into();
    v.send_instruction(&ctx);
    answer(
        &mut v,
        "The lamp is an on/off output, so its colour comes from its name.\nOffer: rename lamp orange_lamp\n",
    );
    run(&b, &jar, &mut v, &ctx);
    let o = v.instruct.outcome.clone().unwrap();
    assert_eq!(o.kind, Kind::Said, "{o:?}");
    assert_eq!(o.offers.len(), 1, "{o:?}");
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        LAMP,
        "nothing yet"
    );

    v.take_offer(0, &ctx);
    run(&b, &jar, &mut v, &ctx);
    let o = v.instruct.outcome.clone().unwrap();
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert_eq!(o.status, "Renamed lamp to orange_lamp in 2 files.");
    assert_eq!(o.undo.as_ref().map(|u| u.revision), Some(before));
    let on_box = |f: &str| {
        b.json(&format!("/api/projects/line/files/{f}"))["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(on_box("main.st").contains("orange_lamp := start;"));
    assert!(on_box("test_lamp.st").contains("lamp_follows(COND := orange_lamp);"));
    let saved = v
        .projects
        .history
        .iter()
        .find(|r| r.page)
        .cloned()
        .expect("the rename's History entry");
    let page = b.json(&format!("/api/projects/line/history/{}", saved.n));
    assert!(
        page["page"]
            .as_str()
            .is_some_and(|p| p.starts_with("Instruction: Rename lamp to orange_lamp\nFile: main.st\n")),
        "{page}"
    );

    v.undo_change();
    run(&b, &jar, &mut v, &ctx);
    assert_eq!(v.instruct.outcome.as_ref().map(|o| o.kind), Some(Kind::Undone));
    assert_eq!(on_box("main.st"), LAMP);
    assert_eq!(on_box("test_lamp.st"), FOLLOWS);
}

#[test]
fn the_files_tab_names_the_box_and_has_only_my_files() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let long = "a-very-long-project-name-that-keeps-going-on-n";
    make(&b, &jar, &mut v.projects, "line", &[("main.st", MAIN)]);
    make(&b, &jar, &mut v.projects, long, &[("main.st", MAIN)]);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.3);
    let left = h.rect("left");
    // Nick, 2026-11-26: a box's Files tab has no "Files on the box"
    // heading (the simulation's says the files are in this browser).
    assert!(!h.drew("Files on the box"), "no heading on a box");
    assert!(!h.drew("in this browser"));
    assert!(h.app.chrome.rect("files head mine").is_some());
    assert!(
        h.app.chrome.rect("files head examples").is_none(),
        "a box has no examples: no empty section"
    );
    assert!(h.app.chrome.rect("project line").is_some());
    assert!(h.app.chrome.rect(&format!("project {long}")).is_some());
    // The long name leaves the pane its width.
    let grew = left.right() - h.rect("left").right();
    assert!(grew.abs() <= 8.0, "{grew}");
    // Folding My Files hides the rows and is kept.
    h.press("files head mine");
    h.wait(0.3);
    assert!(h.app.chrome.rect("project line").is_none(), "folded away");
    assert!(h.app.chrome.rect("files head mine").is_some());
    assert!(crate::editor::Chrome::restored(&h.app.chrome.saved()).files_fold_mine);
    h.press("files head mine");
    h.wait(0.3);
    assert!(h.app.chrome.rect("project line").is_some(), "unfolded");
}

/// A zip of one project holding `files`, uploaded to the box as `name`.zip
/// (the box refuses a lone unknown file name by design; a zip keeps it).
fn upload_zip(b: &Bench, jar: &Jar, p: &mut BoxProjects, name: &str, files: &[(&str, &str)]) {
    let zip = helmsman_project::Files(
        files
            .iter()
            .map(|(f, t)| ((*f).to_string(), (*t).to_string()))
            .collect(),
    )
    .to_zip()
    .unwrap();
    p.upload(&format!("{name}.zip"), zip, false);
    settle(b, jar, p);
    p.open_project(name);
    settle(b, jar, p);
    assert_eq!(
        p.open.as_ref().map(|o| o.name.as_str()),
        Some(name),
        "{:?}",
        p.notice
    );
}

impl Harness {
    /// The colour a text of exactly `text` was last drawn in.
    fn colour_of(&self, text: &str) -> Option<egui::Color32> {
        fn walk(shape: &egui::Shape, text: &str) -> Option<egui::Color32> {
            match shape {
                egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, text)),
                egui::Shape::Text(t) if t.galley.job.text == text => {
                    t.galley.job.sections.first().map(|s| s.format.color)
                }
                _ => None,
            }
        }
        self.shapes.iter().find_map(|c| walk(&c.shape, text))
    }

    /// Rest the pointer on `key` long enough for its tooltip.
    fn hover(&mut self, key: &str) {
        let at = self.rect(key).center();
        self.frame(vec![Event::PointerMoved(at)]);
        self.wait(1.5);
    }
}

/// A file Helmsman does not use is listed greyed with its tooltip,
/// and can be neither opened nor edited; ordinary files beside it still
/// open; the panels keep their width, even with a 64-char name.
#[test]
fn a_kept_file_is_listed_greyed_and_shut_in_the_files_tab() {
    let long = format!("{}.json", "k".repeat(59));
    assert_eq!(long.len(), 64);
    assert!(helmsman_project::kept_name("pump-curves.json"));
    assert!(helmsman_project::kept_name(&long));
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    upload_zip(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", MAIN), ("pump-curves.json", "{}"), (&long, "{}")],
    );
    let listed = b.json("/api/projects/line");
    assert!(
        listed["files"].to_string().contains("pump-curves.json"),
        "{listed}"
    );
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.3);
    let left = h.rect("left");
    let current = |h: &mut Harness| h.bv().projects.open.as_ref().unwrap().current.clone();
    assert_eq!(current(&mut h).as_deref(), Some("main.st"));

    // Listed, greyed, with the tooltip.
    assert!(h.app.chrome.rect("file pump-curves.json").is_some());
    assert!(h.app.chrome.rect(&format!("file {long}")).is_some());
    let grey = h.colour_of("pump-curves.json").expect("drawn");
    assert!(
        [
            crate::theme::Theme::dark().muted,
            crate::theme::Theme::light().muted
        ]
        .contains(&grey),
        "{grey:?}"
    );
    let ordinary = h.colour_of("main.st").expect("main.st drawn");
    assert_ne!(ordinary, grey, "an ordinary file is not drawn muted");
    h.hover("file pump-curves.json");
    let shown = texts(&h);
    assert!(
        shown.iter().any(|t| {
            let t = t.to_lowercase();
            t.contains("does not use") || t.contains("not used")
        }),
        "the tooltip is shown: {shown:?}"
    );

    // Neither a click nor a double click opens it.
    h.press("file pump-curves.json");
    h.wait(0.3);
    assert_eq!(current(&mut h).as_deref(), Some("main.st"), "click");
    h.press("file pump-curves.json");
    h.press("file pump-curves.json");
    h.wait(0.3);
    assert_eq!(current(&mut h).as_deref(), Some("main.st"), "double click");
    h.bv().projects.open_file("pump-curves.json");
    assert_eq!(current(&mut h).as_deref(), Some("main.st"), "open_file");

    // Ordinary files still open and stay selectable.
    h.press("file main.st");
    h.wait(0.3);
    assert_eq!(current(&mut h).as_deref(), Some("main.st"));

    // The panel keeps its width, long name included.
    let grew = left.right() - h.rect("left").right();
    assert!(grew.abs() <= 8.0, "{grew}");
}

/// A project whose only file is a kept one never makes it current.
#[test]
fn a_project_of_only_a_kept_file_never_opens_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    upload_zip(&b, &jar, &mut v.projects, "only", &[("pump-curves.json", "{}")]);
    let p = &mut v.projects;
    assert!(
        files(p).contains(&"pump-curves.json".to_string()),
        "{:?}",
        files(p)
    );
    assert_eq!(p.open.as_ref().unwrap().current, None);
    p.open_file("pump-curves.json");
    assert_eq!(p.open.as_ref().unwrap().current, None);
    assert!(p.current().is_none());
}

/// Kept files of every shape the box accepts: a dotted name that looks
/// like a program's backup, one with no extension, one that starts like a
/// device name, and the longest name the box takes. Each body is a marker
/// that must never show on the page.
const KEPT: [(&str, &str); 5] = [
    ("pump-curves.json", "KEPT-BODY-pump"),
    ("main.st.bak", "KEPT-BODY-bak"),
    ("Makefile", "KEPT-BODY-make"),
    ("con-1.json", "KEPT-BODY-con"),
    (
        "kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk.json",
        "KEPT-BODY-long",
    ),
];

/// Every text the last frame drew.
fn texts(h: &Harness) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
            _ => {}
        }
    }
    let mut out = Vec::new();
    h.shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

/// A box project holding `main.st`, `extra.st`, `io.map` and every [`KEPT`] file,
/// on the Files tab of an engineer's page.
fn kept_page(b: &Bench, jar: &Jar) -> Harness {
    let mut v = page(b, jar, Some(("alice", ALICE)));
    let mut with = vec![("main.st", MAIN), ("extra.st", BLOCKS), ("io.map", MAP)];
    with.extend(KEPT);
    upload_zip(b, jar, &mut v.projects, "line", &with);
    let on_box = b.json("/api/projects/line")["files"].to_string();
    for (f, _) in KEPT {
        assert!(
            on_box.contains(&format!("\"{f}\"")),
            "the box keeps {f}: {on_box}"
        );
    }
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.3);
    h
}

/// What a user sees of several kept files: each is a row of the open
/// project, drawn muted, whose right-click menu offers Delete alone, and a
/// click or a double
/// click shows none of its text; the project's programs beside them are
/// drawn as usual, open with a click, save and deploy, and every kept file
/// is on the box byte for byte afterwards.
#[test]
fn several_kept_files_are_muted_rows_and_the_programs_beside_them_still_open_save_and_deploy() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = kept_page(&b, &jar);
    let muted = [
        crate::theme::Theme::dark().muted,
        crate::theme::Theme::light().muted,
    ];
    let current = |h: &mut Harness| h.bv().projects.open.as_ref().unwrap().current.clone();
    for st in ["main.st", "extra.st"] {
        assert!(h.app.chrome.rect(&format!("file {st}")).is_some(), "{st} listed");
        let c = h.colour_of(st).expect("drawn");
        assert!(
            !muted.contains(&c),
            "{st} is drawn as a program, not muted: {c:?}"
        );
    }
    for (f, body) in KEPT {
        let row = format!("file {f}");
        assert!(h.app.chrome.rect(&row).is_some(), "{f} listed");
        let c = h.colour_of(f).expect("drawn");
        assert!(muted.contains(&c), "{f} is drawn muted: {c:?}");
        // The right-click menu holds Delete alone: nothing to open, copy,
        // rename, duplicate or deploy (Nick, round 2).
        h.right_click(h.rect(&row).center());
        let menu: Vec<String> = h
            .app
            .chrome
            .hits
            .iter()
            .map(|(k, _)| k.clone())
            .filter(|k| k.starts_with("menu "))
            .collect();
        assert_eq!(menu, ["menu delete"], "{f}: the menu on a kept row");
        h.key(egui::Key::Escape);
        h.wait(0.2);
        // A click and a double click open nothing and show none of it.
        h.press(&row);
        h.press(&row);
        h.wait(0.3);
        assert_eq!(current(&mut h).as_deref(), Some("main.st"), "{f}");
        assert!(!h.drew(body), "{f}: its text is on the page");
        h.app.chrome.show_files();
        h.wait(0.3);
    }

    // The programs beside them open and stay editable.
    h.press("file extra.st");
    h.wait(0.3);
    assert_eq!(current(&mut h).as_deref(), Some("extra.st"));
    h.press("file main.st");
    h.wait(0.3);
    assert_eq!(current(&mut h).as_deref(), Some("main.st"));
    let edited = format!("{MAIN}(* edited beside kept files *)\n");
    let p = &mut h.bv().projects;
    p.current_mut().unwrap().text = edited.clone();
    p.save();
    settle(&b, &jar, p);
    assert!(!p.dirty(), "{:?}", p.notice);
    p.deploy();
    settle(&b, &jar, p);
    assert!(
        matches!(p.deploy, Deploy::Done(_)),
        "a project with kept files deploys: {:?} {:?}",
        p.deploy,
        p.diags
    );
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        edited.as_str()
    );
    for (f, body) in KEPT {
        let got = b.json(&format!("/api/projects/line/files/{f}"));
        assert_eq!(got["text"], body, "{f} unchanged on the box: {got}");
    }
}

/// The Delete key deletes the row last clicked (docs/UI.md, the Files
/// tab). After a click on a kept row it deletes nothing: not another file,
/// not the whole project, and not the kept file (a kept file goes only by
/// its menu's Delete; Nick, round 2).
#[test]
fn the_delete_key_after_a_click_on_a_kept_row_asks_to_delete_nothing_else() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = kept_page(&b, &jar);
    let allowed = |c: &Option<Act>| c.is_none();
    // A program clicked first, then the kept row.
    h.press("file extra.st");
    h.press("file pump-curves.json");
    h.wait(0.2);
    h.key(egui::Key::Delete);
    let asked = h.bv().files_ui.confirm.clone();
    assert!(
        allowed(&asked),
        "clicked pump-curves.json, pressed Delete, asked: {asked:?}"
    );
    h.bv().files_ui.confirm = None;
    h.key(egui::Key::Escape);
    h.wait(0.2);

    // The kept row the only click on a fresh page.
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = kept_page(&b, &jar);
    h.press("file pump-curves.json");
    h.wait(0.2);
    h.key(egui::Key::Delete);
    let asked = h.bv().files_ui.confirm.clone();
    assert!(
        allowed(&asked),
        "clicked pump-curves.json, pressed Delete, asked: {asked:?}"
    );
    // Whatever was asked, the program files are all still on the box.
    let on_box = b.json("/api/projects/line")["files"].to_string();
    assert!(
        on_box.contains("\"main.st\"") && on_box.contains("\"extra.st\""),
        "{on_box}"
    );
}

/// The Files pane keeps its default width with kept files listed, the
/// longest name included: the same as for a project of programs only, and
/// at `LEFT_W` (CLAUDE.md: new panel content is tested at the panel's
/// default width).
#[test]
fn kept_rows_leave_the_files_pane_at_its_default_width() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    upload_zip(
        &b,
        &jar,
        &mut v.projects,
        "plain",
        &[("main.st", MAIN), ("extra.st", BLOCKS), ("io.map", MAP)],
    );
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.3);
    let plain = h.rect("left");
    let plain_diagram = h.app.chrome.diagram.left();

    let mut h = kept_page(&b, &jar);
    let kept = h.rect("left");
    let grew = kept.right() - plain.right();
    assert!(grew.abs() <= 8.0, "kept rows moved the pane edge {grew} pt");
    let left = h.app.chrome.diagram.left();
    assert!(
        (left - crate::editor::LEFT_W).abs() <= 16.0 && (left - plain_diagram).abs() <= 8.0,
        "the pane at its default width {}: {left} (programs only: {plain_diagram})",
        crate::editor::LEFT_W
    );
    // Its tooltip up, the pane still holds.
    h.hover(&format!("file {}", KEPT[4].0));
    let grew = h.rect("left").right() - plain.right();
    assert!(grew.abs() <= 8.0, "the tooltip moved the pane edge {grew} pt");
    // And with its menu open.
    h.right_click(h.rect(&format!("file {}", KEPT[4].0)).center());
    h.wait(0.3);
    assert!(h.app.chrome.rect("menu delete").is_some(), "the menu is up");
    let grew = h.rect("left").right() - plain.right();
    assert!(grew.abs() <= 8.0, "the menu moved the pane edge {grew} pt");
    let left = h.app.chrome.diagram.left();
    assert!(
        (left - crate::editor::LEFT_W).abs() <= 16.0 && (left - plain_diagram).abs() <= 8.0,
        "with the menu up the pane is {left} (default {})",
        crate::editor::LEFT_W
    );
}

/// The tooltip of a kept row is what a plant engineer reads (CLAUDE.md
/// Voice, "Errors a user meets"): it says in plain words that Helmsman does
/// not use the file, that it stays with the project and is never built or
/// run, that it cannot be opened or edited here and that a right-click
/// deletes it, with no developer words and no talk of a release.
#[test]
fn a_kept_rows_tooltip_says_in_plain_words_it_is_not_used_and_cannot_be_opened() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = kept_page(&b, &jar);
    h.wait(1.5);
    let before = texts(&h);
    h.hover("file pump-curves.json");
    let tip: Vec<String> = texts(&h).into_iter().filter(|t| !before.contains(t)).collect();
    let all = tip.join(" ");
    let low = all.to_lowercase();
    assert!(
        low.contains("does not use") || low.contains("doesn't use") || low.contains("not used"),
        "says Helmsman does not use it: {tip:?}"
    );
    assert!(
        low.contains("stays with the project") || low.contains("kept with the project"),
        "says it stays with the project: {tip:?}"
    );
    assert!(
        low.contains("never built") && low.contains("run"),
        "says it is never built or run: {tip:?}"
    );
    assert!(
        (low.contains("cannot be opened") || low.contains("can't be opened")) && low.contains("edited"),
        "says it cannot be opened or edited: {tip:?}"
    );
    assert!(
        low.contains("right-click") && low.contains("delete"),
        "says a right-click deletes it: {tip:?}"
    );
    assert!(!low.contains("this release"), "no release talk: {tip:?}");
    for jargon in [
        "kept_name",
        "api",
        "json",
        "http",
        "crate",
        "rust",
        "agent",
        "buffer",
        "schema",
        "parse",
        "unknown",
        "error",
        "null",
        "none",
    ] {
        assert!(
            !low.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|w| w == jargon),
            "{jargon:?} in the tooltip: {all}"
        );
    }
    assert!(all.len() <= 160, "a short line: {} chars: {all}", all.len());
}

/// The kept file that sorts first in [`deleted_on_screen`]'s project.
const README: (&str, &str) = ("README.md", "KEPT-README-BODY\n");

/// A PROGRAM that builds on its own, so a project keeps building whichever
/// other file is deleted beside it ([`MAIN`] needs [`BLOCKS`]).
const SOLO: &str = "\
PROGRAM conveyor
VAR_INPUT
  start : BOOL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
END_VAR
lamp := start;
END_PROGRAM
";

/// A source file with no PROGRAM in it, used by nothing.
const HELPER: &str = "FUNCTION twice : INT\nVAR_INPUT\n  n : INT;\nEND_VAR\ntwice := n * 2;\nEND_FUNCTION\n";

/// The file shown after `victim` is opened in a project of `files` (with
/// [`README`] beside them) and deleted on screen, by its menu or (`key`)
/// the Delete key, confirmed; the page left on the Code tab with one
/// letter typed into its editor, then saved and deployed. Every kept file
/// is checked untouched along the way. `builds`: the files left hold a
/// PROGRAM, so the deploy goes through; without one it is refused, as any
/// project with nothing to run is, and the kept file is still untouched.
fn deleted_on_screen(files: &[(&str, &str)], victim: &str, key: bool, builds: bool) -> Option<String> {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let mut with = vec![README];
    with.extend_from_slice(files);
    upload_zip(&b, &jar, &mut v.projects, "line", &with);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.app.chrome.show_files();
    h.wait(0.3);
    let current = |h: &mut Harness| h.bv().projects.open.as_ref().unwrap().current.clone();
    let row = format!("file {victim}");
    h.press(&row);
    h.wait(0.3);
    assert_eq!(current(&mut h).as_deref(), Some(victim), "{victim} opened");
    if key {
        h.key(egui::Key::Delete);
    } else {
        h.right_click(h.rect(&row).center());
        h.press("menu delete");
    }
    // The question settles by the click on its second frame.
    h.wait(0.2);
    assert_eq!(
        h.bv().files_ui.confirm,
        Some(Act::DeleteFile(victim.into())),
        "asked to delete {victim}"
    );
    h.press("confirm yes");
    let mut seen = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    seen.extend(settle_box(&b, &jar, &mut h));
    let on_box = b.json("/api/projects/line")["files"].to_string();
    let calls: Vec<String> = seen.iter().map(|q| format!("{} {}", q.method, q.url)).collect();
    assert!(
        !on_box.contains(&format!("\"{victim}\"")),
        "{victim} still on the box after the delete was confirmed: {on_box}\nsent: {calls:?}\nnotice: {:?}",
        h.bv().projects.notice
    );
    let shown = current(&mut h);
    assert_ne!(
        shown.as_deref(),
        Some(README.0),
        "deleting {victim} put the kept file in the editor"
    );
    assert!(!h.drew(README.1.trim()), "the kept file's text is on the page");

    // Typing in the Code tab changes no kept file.
    h.app.chrome.show_code();
    h.wait(0.5);
    if let Some(ed) = h.app.chrome.rect("st editor") {
        h.click(ed.left_top() + Vec2::new(60.0, 6.0));
        h.frame(vec![Event::Text("x".into())]);
        h.wait(0.2);
    }
    let p = &mut h.bv().projects;
    if let Some(buf) = p.open.as_ref().unwrap().bufs.get(README.0) {
        assert_eq!(buf.text, README.1, "typing reached the kept file");
        assert!(!buf.dirty(), "an edit is pending on the kept file");
    }

    // Save and Deploy still go through; the kept file is byte for byte.
    p.save();
    settle(&b, &jar, p);
    let notice = p.notice.clone();
    assert!(
        !notice.as_ref().is_some_and(|(t, _)| t.contains("was not saved")),
        "{notice:?}"
    );
    p.deploy();
    settle(&b, &jar, p);
    assert_eq!(
        matches!(p.deploy, Deploy::Done(_)),
        builds,
        "a deploy after the delete: {:?} {:?} {notice:?}",
        p.deploy,
        p.diags
    );
    assert_eq!(
        b.json(&format!("/api/projects/line/files/{}", README.0))["text"],
        README.1,
        "the kept file on the box is what was uploaded"
    );
    shown
}

/// Deleting the file on screen shows the program `main.st` next, never
/// the kept `README.md` that sorts before it (reviewer, round 2), by the
/// menu and by the Delete key alike.
#[test]
fn deleting_the_shown_file_never_puts_a_kept_file_in_the_editor() {
    let line = [("io.map", MAP), ("main.st", SOLO), ("extra.st", HELPER)];
    for key in [false, true] {
        let shown = deleted_on_screen(&line, "extra.st", key, true);
        assert_eq!(shown.as_deref(), Some("main.st"), "Delete key: {key}");
    }
}

/// With `main.st` deleted, the next program is shown; with no program
/// left, the non-kept `io.map`; never the kept `README.md`.
#[test]
fn deleting_the_shown_file_picks_a_program_then_a_plain_file_never_a_kept_one() {
    let line = [("io.map", MAP), ("main.st", HELPER), ("extra.st", SOLO)];
    let shown = deleted_on_screen(&line, "main.st", false, true);
    assert_eq!(shown.as_deref(), Some("extra.st"), "another program");
    let left = [("io.map", MAP), ("extra.st", SOLO)];
    let shown = deleted_on_screen(&left, "extra.st", true, false);
    assert_eq!(shown.as_deref(), Some("io.map"), "the plain file left");
}

/// The box's version of each file of `project`, by name, as its file
/// list reports them.
fn version_on_box(b: &Bench, project: &str) -> impl Fn(&str) -> String {
    let files = b.json(&format!("/api/projects/{project}"))["files"].clone();
    move |name: &str| {
        files
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("{name} on the box: {files}"))["version"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

/// A desk an earlier page left on the box naming a kept file (open on it,
/// with a draft of it) is taken without bringing that draft back: no edit
/// is pending on the kept file, Save warns of nothing unsaved, Deploy
/// succeeds and the kept file on the box is unchanged. The draft of the
/// program beside it comes back as before.
#[test]
fn a_desk_naming_a_kept_file_restores_no_edit_on_it() {
    use crate::box_projects::PCall;
    let b = Bench::new();
    let ctx = egui::Context::default();
    let jar = Jar::default();
    let mut setup = page(&b, &jar, Some(("alice", ALICE)));
    upload_zip(
        &b,
        &jar,
        &mut setup.projects,
        "line",
        &[README, ("io.map", MAP), ("main.st", SOLO)],
    );
    drop(setup);
    // A draft carries the box's version of the file it was made against
    // (desk::Draft), as the page that wrote it had read them.
    let version = version_on_box(&b, "line");
    let edited = format!("{SOLO}(* alice's draft *)\n");
    let desk = serde_json::json!({
        "saved_at": 5,
        "project": "line",
        "file": README.0,
        "drafts": { "line": {
            README.0: {
                "text": "a stale draft of the kept file\n",
                "version": version(README.0),
            },
            "main.st": { "text": edited, "version": version("main.st") },
        } },
        "agent": "",
    });
    let ans = b.send(
        &jar,
        &PReq {
            call: PCall::SaveDesk,
            method: "PUT",
            url: "/api/desk".into(),
            body: Some(desk.to_string().into_bytes()),
            ctype: "application/json",
        },
    );
    assert!(ans.status < 300, "{}", ans.body);

    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let mut now = 0.0;
    for _ in 0..12 {
        now += 1.5;
        pump(&b, &jar, &mut v, &ctx, now);
    }
    let p = &mut v.projects;
    settle(&b, &jar, p);
    let o = p.open.as_ref().expect("the desk's project is open");
    assert_eq!(o.name, "line");
    assert_eq!(
        o.bufs.get("main.st").map(|f| f.text.as_str()),
        Some(edited.as_str()),
        "the program's draft is back (the desk was read)"
    );
    assert_ne!(o.current.as_deref(), Some(README.0), "the kept file is not shown");
    if let Some(buf) = o.bufs.get(README.0) {
        assert_eq!(buf.text, README.1, "the stale draft came back");
        assert!(!buf.dirty(), "an edit is pending on the kept file");
    }
    p.save();
    settle(&b, &jar, p);
    let notice = p.notice.clone();
    assert!(
        !notice.as_ref().is_some_and(|(t, _)| t.contains("was not saved")),
        "{notice:?}"
    );
    p.deploy();
    settle(&b, &jar, p);
    assert!(
        matches!(p.deploy, Deploy::Done(_)),
        "{:?} {:?} {notice:?}",
        p.deploy,
        p.diags
    );
    assert_eq!(
        b.json(&format!("/api/projects/line/files/{}", README.0))["text"],
        README.1
    );
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        edited.as_str()
    );
}

/// The same desk restored on a page directly, as
/// `restored_edits_for_files_and_projects_that_are_gone_are_dropped` does.
#[test]
fn a_restored_draft_of_a_kept_file_is_not_brought_back() {
    use crate::box_projects::Restore;
    use crate::desk::Draft;
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let p = &mut v.projects;
    upload_zip(&b, &jar, p, "line", &[README, ("io.map", MAP), ("main.st", SOLO)]);
    let version = version_on_box(&b, "line");
    let draft = |text: &str| Draft {
        text: text.into(),
        version: Some(version(README.0)),
    };
    p.adopt(Restore {
        project: Some("line".into()),
        file: Some(("line".into(), README.0.into())),
        drafts: BTreeMap::from([(
            "line".to_string(),
            BTreeMap::from([(README.0.to_string(), draft("a stale draft of the kept file\n"))]),
        )]),
    });
    settle(&b, &jar, p);
    let o = p.open.as_ref().unwrap();
    assert_ne!(o.current.as_deref(), Some(README.0), "the kept file is not shown");
    if let Some(buf) = o.bufs.get(README.0) {
        assert_eq!(buf.text, README.1, "the stale draft came back");
    }
    assert!(!p.dirty(), "an edit is pending");
    p.save();
    settle(&b, &jar, p);
    let notice = p.notice.clone();
    assert!(
        !notice.as_ref().is_some_and(|(t, _)| t.contains("was not saved")),
        "{notice:?}"
    );
    p.deploy();
    settle(&b, &jar, p);
    assert!(
        matches!(p.deploy, Deploy::Done(_)),
        "{:?} {:?}",
        p.deploy,
        p.diags
    );
    assert_eq!(
        b.json(&format!("/api/projects/line/files/{}", README.0))["text"],
        README.1
    );
}

/// A kept row's right-click menu has one entry, Delete (Nick's decision,
/// round 2: a stray `main.st.bak` could always be deleted from the page).
/// It asks as deleting any file does, and on Yes that file goes from the
/// box and the list; every other file stays byte for byte.
#[test]
fn a_kept_rows_menu_deletes_that_file_after_asking_and_nothing_else() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = kept_page(&b, &jar);
    let before: Vec<(String, Json)> = ["main.st", "extra.st", "io.map"]
        .into_iter()
        .chain(KEPT.iter().map(|(f, _)| *f))
        .map(|f| {
            (
                f.to_string(),
                b.json(&format!("/api/projects/line/files/{f}"))["text"].clone(),
            )
        })
        .collect();
    let gone = "main.st.bak";
    h.right_click(h.rect(&format!("file {gone}")).center());
    assert!(h.app.chrome.rect("menu delete").is_some(), "a Delete entry");
    h.press("menu delete");
    // The question settles by the click on its second frame.
    h.wait(0.2);
    assert_eq!(
        h.bv().files_ui.confirm,
        Some(Act::DeleteFile(gone.into())),
        "asked first"
    );
    assert!(
        h.app.chrome.rect("confirm yes").is_some(),
        "the question is on screen"
    );
    h.press("confirm yes");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    settle_box(&b, &jar, &mut h);
    let on_box = b.json("/api/projects/line")["files"].to_string();
    assert!(
        !on_box.contains(&format!("\"{gone}\"")),
        "gone from the box: {on_box}"
    );
    assert!(
        h.app.chrome.rect(&format!("file {gone}")).is_none(),
        "gone from the list"
    );
    assert_eq!(
        h.bv().projects.open.as_ref().unwrap().current.as_deref(),
        Some("main.st")
    );
    for (f, text) in before.into_iter().filter(|(f, _)| f != gone) {
        let now = b.json(&format!("/api/projects/line/files/{f}"))["text"].clone();
        assert_eq!(now, text, "{f} changed");
        assert!(h.app.chrome.rect(&format!("file {f}")).is_some(), "{f} listed");
    }

    // No: nothing goes.
    let other = "pump-curves.json";
    h.right_click(h.rect(&format!("file {other}")).center());
    h.press("menu delete");
    h.press("confirm no");
    let reqs = h.sent();
    deliver(&b, &jar, &mut h.bv().projects, reqs);
    h.wait(0.3);
    let on_box = b.json("/api/projects/line")["files"].to_string();
    assert!(on_box.contains(&format!("\"{other}\"")), "{on_box}");
}

/// A value set by hand on a box's diagram is saved on the box in its file
/// with a History entry, and Undo restores the file (`crate::by_hand`).
#[test]
fn a_value_set_by_hand_on_a_box_is_saved_with_its_history_and_undone() {
    use crate::instruct::Kind;

    const TIMED: &str = "PROGRAM lamp\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nVAR\n  t : TON;\nEND_VAR\nt(IN := start, PT := T#5s);\nlamp := t.Q;\nEND_PROGRAM\n";
    fn run(b: &Bench, jar: &Jar, v: &mut BoxView, ctx: &egui::Context) {
        v.tick(ctx);
        for _ in 0..20 {
            pump(b, jar, v, ctx, 1.0);
            if v.psent.is_empty() {
                return;
            }
        }
        panic!("the box never went quiet");
    }

    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", TIMED)]);
    v.projects.open_file("main.st");
    run(&b, &jar, &mut v, &ctx);
    let before = v.projects.history.last().map(|r| r.n).expect("revisions");

    let files: crate::scope::Files = [("main.st".to_string(), TIMED.to_string())].into();
    let lit = crate::by_hand::Literal {
        text: "T#5s".into(),
        file: "main.st".into(),
        line: 11,
        col: 22,
    };
    let text = crate::by_hand::set_value(&files, &lit, "T#2s").expect("a time fits a preset");
    v.set_value(&lit, "T#2s", text);
    run(&b, &jar, &mut v, &ctx);
    let o = v.instruct.outcome.clone().unwrap();
    assert_eq!(o.kind, Kind::Applied, "{o:?}");
    assert_eq!(o.status, "Set T#5s to T#2s in main.st.");
    assert_eq!(o.undo.as_ref().map(|u| u.revision), Some(before));
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        TIMED.replace("T#5s", "T#2s").as_str()
    );
    let saved = v
        .projects
        .history
        .iter()
        .find(|r| r.page)
        .cloned()
        .expect("its History entry");
    let page = b.json(&format!("/api/projects/line/history/{}", saved.n));
    assert!(
        page["page"]
            .as_str()
            .is_some_and(|p| p.starts_with("Instruction: Set T#5s to T#2s on line 11\nFile: main.st\n")),
        "{page}"
    );

    v.undo_change();
    run(&b, &jar, &mut v, &ctx);
    assert_eq!(v.instruct.outcome.as_ref().map(|o| o.kind), Some(Kind::Undone));
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], TIMED);
}

/// A box's whole History goes with an instruction, not its last ten
/// pages (Nick, 2026-11-23, `instruct::history`): every described change
/// it keeps is read once the project is open again.
#[test]
fn a_box_reads_every_history_page_it_keeps_for_the_next_instruction() {
    use crate::instruct_tests::LAMP;

    fn run(b: &Bench, jar: &Jar, v: &mut BoxView, ctx: &egui::Context) {
        v.tick(ctx);
        for _ in 0..60 {
            pump(b, jar, v, ctx, 1.0);
            if v.psent.is_empty() {
                return;
            }
        }
        panic!("the box never went quiet");
    }

    const CHANGES: usize = 14;
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    run(&b, &jar, &mut v, &ctx);
    for k in 0..CHANGES {
        let text = LAMP.replace("lamp := start;", &format!("lamp := start; (* step {k} *)"));
        let record =
            format!("Instruction: step {k}\nFile: main.st\nWhy: reason {k}\nResult: Updated main.st.\n");
        v.projects.save_agent("main.st", &text, &record, &[]);
        run(&b, &jar, &mut v, &ctx);
    }
    // A fresh page on the same box: it has read nothing yet.
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    v.projects.open_project("line");
    run(&b, &jar, &mut v, &ctx);
    v.projects.open_file("main.st");
    run(&b, &jar, &mut v, &ctx);
    let pages: Vec<String> = v.projects.agent_pages().into_iter().map(str::to_string).collect();
    let got = crate::instruct::history(pages.iter().map(String::as_str), "main.st");
    let want: Vec<String> = (0..CHANGES)
        .map(|k| format!("step {k}\n  why: reason {k}\n  result: Updated main.st."))
        .collect();
    assert_eq!(got, want, "all {CHANGES}, oldest first");
}

/// Nick 2026-11-24 ("It's running but I can't make any changes"): on a
/// Skipper (no projects) an engineer edits the running module in the Code
/// pane and Deploy sends it; signed out it stays read-only.
#[test]
fn an_engineer_edits_and_deploys_the_running_module_on_a_skipper() {
    use crate::remote::Fetch;
    const SRC: &str = "PROGRAM drive\nVAR slew : DINT; END_VAR\nslew := 0;\nEND_PROGRAM\n";
    let skipper = || {
        let mut bv = BoxView::new();
        bv.projects.available = Some(false);
        bv.state.apply(
            Msg::Got(
                Fetch::Modules,
                Ok(
                    r#"[{"name":"drive","origin":"node","scan_ms":10.0,"status":{"state":"running"}}]"#
                        .into(),
                ),
            ),
            1.0,
        );
        bv.state.select("drive");
        let detail = serde_json::json!({ "name": "drive", "status": {"state": "running"}, "source": SRC });
        bv.state.apply(
            Msg::Got(Fetch::Module("drive".into()), Ok(detail.to_string())),
            1.1,
        );
        assert_eq!(bv.state.source(), Some(SRC));
        bv
    };
    // Signed out: read, no Deploy.
    let mut h = Harness::new(skipper(), None);
    h.app.chrome.show_code();
    h.wait(0.3);
    assert!(h.app.chrome.rect("read-only").is_some());
    assert!(h.app.chrome.rect("code deploy").is_none());
    assert!(h.drew("slew := 0;"), "the source shows without a traced scan");

    // An engineer: the text is the editor's, and Deploy sends it.
    let mut h = Harness::new(
        skipper(),
        Some(Session {
            user: None,
            role: "engineer".into(),
        }),
    );
    h.app.chrome.show_code();
    h.wait(0.3);
    assert!(h.app.chrome.rect("read-only").is_none());
    h.bv()
        .projects
        .module
        .as_mut()
        .expect("the module is in the editor")
        .text = SRC.replace("slew := 0;", "slew := 5000;");
    h.frame(vec![]);
    assert!(h.app.chrome.rect("module edited").is_some());
    h.press("code deploy");
    let sent: Vec<PReq> = h.sent().into_iter().filter(|q| q.method != "GET").collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (sent[0].method, sent[0].url.as_str()),
        ("PUT", "/api/modules/drive")
    );
    let body: Json = serde_json::from_slice(sent[0].body.as_deref().unwrap()).unwrap();
    assert!(body["source"].as_str().unwrap().contains("slew := 5000;"));
}

/// 2026-11-24, a box-served page watching a Skipper by address: the
/// project list asked for before anyone signed in was refused (401), and
/// the live view, being the Skipper's, never unlocked to ask again, so
/// the box's projects never showed. The first sign-in asks for them.
#[test]
fn the_first_sign_in_asks_for_the_projects_a_locked_box_refused() {
    let ctx = egui::Context::default();
    let mut bv = BoxView::new();
    bv.step_all(&ctx, vec![], vec![], 0.0);
    let asked = |bv: &mut BoxView| {
        std::mem::take(&mut bv.psent)
            .iter()
            .filter(|q| q.url == "/api/projects")
            .count()
    };
    let _ = asked(&mut bv);
    // Refused while nobody is signed in: nothing learned.
    bv.step_all(
        &ctx,
        vec![],
        vec![(
            crate::box_projects::PCall::List,
            Answer {
                status: 401,
                retry_after: None,
                body: r#"{"error":"sign in"}"#.into(),
            },
        )],
        0.1,
    );
    assert_eq!(bv.projects.available, None);
    let _ = asked(&mut bv);
    bv.session = Some(Session {
        user: Some("nick".into()),
        role: "engineer".into(),
    });
    bv.step_all(&ctx, vec![], vec![], 0.2);
    assert_eq!(asked(&mut bv), 1, "the sign-in asks for the projects once");
    bv.step_all(&ctx, vec![], vec![], 0.3);
    assert_eq!(asked(&mut bv), 0, "and not on every step");
}

/// Nick 2026-11-24: "there needs to be a deploy button on the agent tab as
/// well ... make it pulse or something to indicate that it's required".
/// The Agent tab has Deploy; it pulses while the Agent's edit waits (no
/// label since 2026-11-26), and pressing it sends the program as the Code
/// tab's does.
#[test]
fn the_agent_tab_deploys_and_pulses_while_a_change_is_not_running() {
    use crate::remote::Fetch;
    const SRC: &str = "PROGRAM drive\nVAR slew : DINT; END_VAR\nslew := 0;\nEND_PROGRAM\n";
    let mut bv = BoxView::new();
    bv.projects.available = Some(false);
    bv.state.apply(
        Msg::Got(
            Fetch::Modules,
            Ok(r#"[{"name":"drive","origin":"node","scan_ms":10.0,"status":{"state":"running"}}]"#.into()),
        ),
        1.0,
    );
    bv.state.select("drive");
    let detail = serde_json::json!({ "name": "drive", "status": {"state": "running"}, "source": SRC });
    bv.state.apply(
        Msg::Got(Fetch::Module("drive".into()), Ok(detail.to_string())),
        1.1,
    );
    bv.node_token = true;
    bv.watches_node = true;
    bv.projects.track_module("drive", SRC);
    let mut h = Harness::new(bv, None);
    // The Skipper's token, held as the sign-in panel holds it.
    let r = h.app.review.as_mut().unwrap();
    r.token_held = true;
    r.remote = Some("http://10.0.0.41:8088".into());
    h.wait(0.3);
    // What runs is unchanged: the row's one button is Send, and re-deploy
    // is the Code header's Deploy (docs/UI.md, Nick 2026-12-05: "even
    // having 2 to me is tacky").
    assert!(
        h.has("agent send") && !h.has("agent deploy"),
        "nothing waits: Send, no arrow"
    );
    assert!(!h.bv().agent_pending, "nothing waits: no pulse");
    h.bv().projects.module.as_mut().unwrap().text = SRC.replace("slew := 0;", "slew := 500;");
    h.wait(0.1);
    assert!(
        !h.bv().agent_pending,
        "an edit by hand does not pulse (Nick: only a successful Agent output)"
    );
    // A refusal does not either.
    let outcome = |kind| crate::instruct::Outcome {
        kind,
        status: String::new(),
        why: None,
        problems: Vec::new(),
        undo: None,
        review: Vec::new(),
        offers: Vec::new(),
    };
    h.bv().instruct.outcome = Some(outcome(crate::instruct::Kind::Refused));
    h.bv().log_agent();
    h.wait(0.1);
    assert!(!h.bv().agent_pending);
    // The Agent's answer was written: Deploy pulses. Nick, 2026-11-26: the
    // ring alone, no line saying so under it.
    h.bv().instruct.outcome = Some(outcome(crate::instruct::Kind::Applied));
    h.bv().log_agent();
    h.wait(0.1);
    assert!(h.bv().agent_pending, "the Agent's change waits: Deploy pulses");
    assert!(
        h.has("agent deploy") && !h.has("agent send"),
        "an applied change waits: the arrow, not Send"
    );
    assert!(h.app.chrome.rect("agent deploy pending").is_none(), "no label");
    assert!(!h.drew("is not running yet"), "no label");
    // Deploy sits at the tab's right edge: by the ribbon that holds the
    // pane's hide button along its inner edge (2026-11-26).
    let tab = h.rect("agent tab");
    let ribbon = h.rect("left");
    let deploy = h.rect("agent deploy");
    assert!(tab.contains_rect(deploy), "{deploy:?} in {tab:?}");
    assert!(
        deploy.right() <= ribbon.left() && ribbon.left() - deploy.right() < 24.0,
        "{deploy:?} by the ribbon {ribbon:?}"
    );
    h.press("agent deploy");
    let sent: Vec<PReq> = h.sent().into_iter().filter(|q| q.method != "GET").collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        (sent[0].method, sent[0].url.as_str()),
        ("PUT", "/api/modules/drive")
    );
    // The deploy ran: the pulse stops.
    h.bv().projects.deploy = crate::box_projects::Deploy::Done("drive deployed.".into());
    h.wait(0.1);
    assert!(!h.bv().agent_pending);
}

/// Nick 2026-11-24: File › New project makes the project with a program
/// in it, `main.st` holding the starter, saved on the box and open, so the
/// Agent has a program to work on at once. A name already taken makes
/// nothing and writes nothing into the project of that name.
#[test]
fn file_new_project_opens_a_saved_starter_program() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", MAIN)]);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    let new_project = |h: &mut Harness, name: &str| {
        h.press("bar file");
        h.press("file new");
        h.wait(0.2);
        assert!(h.app.chrome.rect("name").is_some(), "the name is asked for");
        h.bv().files_ui.input = name.to_string();
        h.press("name ok");
        // Each answer can queue the next request (create, starter, open).
        for _ in 0..10 {
            let reqs = h.sent();
            if reqs.is_empty() {
                break;
            }
            deliver(&b, &jar, &mut h.bv().projects, reqs);
            h.wait(0.1);
        }
    };

    // What the last project left (Nick, 2026-11-25: "The agent history and
    // panel should reset when a new file is created, the diagram should
    // also be cleared and the state reset").
    h.bv().instruct.draft = "make the lamp blink".into();
    h.bv().projects.deploy = crate::box_projects::Deploy::Failed("the last one's".into());
    new_project(&mut h, "fresh");
    h.wait(0.1);
    assert_eq!(h.bv().instruct.draft, "", "the Agent starts empty");
    assert_eq!(h.bv().projects.deploy, crate::box_projects::Deploy::Idle);
    assert_eq!(
        h.bv().waiting(),
        "fresh has not run yet. Deploy it to see it here.",
        "the diagram waits for it"
    );
    // Deployed, the diagram is what runs again.
    h.bv().projects.deploy = crate::box_projects::Deploy::Done("fresh is running.".into());
    h.wait(0.1);
    assert!(
        !h.bv().waiting().contains("has not run yet"),
        "{}",
        h.bv().waiting()
    );
    let p = &h.bv().projects;
    let o = p.open.as_ref().expect("the new project is open");
    assert_eq!(o.name, "fresh", "{:?}", p.notice);
    assert_eq!(o.current.as_deref(), Some("main.st"), "{:?}", o.bufs.keys());
    assert_eq!(text_of(p, "main.st"), crate::sim_projects::STARTER);
    assert!(!p.dirty(), "saved, not a draft: {:?}", p.notice);
    assert_eq!(
        b.json("/api/projects/fresh/files/main.st")["text"],
        crate::sim_projects::STARTER
    );
    let listed: Vec<String> = b.json("/api/projects/fresh")["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(listed, ["main.st"]);
    assert!(
        p.notice
            .as_ref()
            .is_some_and(|(n, err)| !*err && n == "Made project fresh."),
        "{:?}",
        p.notice
    );

    // Taken: refused, and line's main.st is still its own.
    new_project(&mut h, "line");
    let p = &h.bv().projects;
    assert!(
        p.notice
            .as_ref()
            .is_some_and(|(n, err)| *err && n.contains("was not made")),
        "{:?}",
        p.notice
    );
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], MAIN);
}

/// Nick 2026-11-24, at "start, stop, running are not in the I/O list":
/// on a Skipper's page the Agent is given the Skipper's I/O list with the
/// request, so it can use the points' names.
#[test]
fn on_a_skippers_page_the_agent_gets_its_io_list() {
    use crate::instruct_tests::LAMP;

    fn message(v: &BoxView, k: usize) -> String {
        let j: Json = serde_json::from_str(&v.chat_sent[k].body).unwrap();
        j["message"].as_str().unwrap().to_string()
    }

    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", LAMP)]);
    v.projects.open_file("main.st");
    v.watches_node = true;
    // As the Skipper's `GET /api/io_map` leaves it (each frame copies it
    // to the deploy's `node_map`).
    v.state.io_map =
        Some("device drive enip-io 192.168.33.1 config=1\nin  start bool drive in:0.0\nout lamp bool drive out:0.0\n".into());
    v.state.io_map_node = true;
    v.tick(&ctx);

    v.instruct.draft = "latch the lamp with start and stop".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let first = message(&v, 0);
    assert!(first.contains("<io_devices>\nThe Skipper's I/O list."), "{first}");
    assert!(first.contains("in  start bool drive in:0.0"), "{first}");
    assert!(first.contains("names of at most 32 characters"), "{first}");
}

/// Round 4 of the #684 salvage (the reviewer's nit): the project names
/// the drive's in:0.0 `start`, where the Skipper has `light`, and the
/// Skipper's own `start` is on in:0.1. That merge is refused (a project
/// point is a Skipper point of its name only as that very point). The
/// Agent is then told the truth: the Skipper's list as the Skipper has
/// it, `start` on in:0.1 and `light` on in:0.0, with the refusal naming
/// `start`, and never the refused line as if the Skipper had it. Without
/// the Skipper's `start` there, the Agent may reuse that name.
#[test]
fn a_refused_list_leaves_the_agent_the_skippers_own_points() {
    use crate::instruct_tests::LAMP;
    let line = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\n";
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[
            ("main.st", LAMP),
            (
                helmsman_project::IO_MAP,
                &format!("{line}in  start bool drive in:0.0\n"),
            ),
        ],
    );
    v.projects.open_file("main.st");
    settle(&b, &jar, &mut v.projects);
    v.watches_node = true;
    v.state.io_map = Some(format!(
        "{line}in  light bool drive in:0.0\nin  start bool drive in:0.1\n"
    ));
    v.state.io_map_node = true;
    v.tick(&ctx);
    let made = v
        .projects
        .for_skipper()
        .expect("setup: the Skipper's list is read");
    assert!(
        !made.refused.is_empty(),
        "setup: the merge is refused: {:?}",
        made.map
    );
    v.instruct.draft = "latch the lamp with start and stop".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let j: Json = serde_json::from_str(&v.chat_sent[0].body).unwrap();
    let message = j["message"].as_str().unwrap().to_string();
    let devices = message
        .split_once("<io_devices>")
        .and_then(|(_, r)| r.split_once("</io_devices>"))
        .map_or_else(|| panic!("no io_devices: {message}"), |(d, _)| d.to_string());
    let lines = crate::skipper_map_tests::lines_of(&devices);
    assert!(
        devices.contains("cannot go to this Skipper") && devices.contains("start"),
        "the refusal, naming start: {devices}"
    );
    for l in ["in start bool drive in:0.1", "in light bool drive in:0.0"] {
        assert!(lines.iter().any(|x| x == l), "the Skipper's own `{l}`: {devices}");
    }
    assert!(
        !lines.iter().any(|x| x == "in start bool drive in:0.0"),
        "the refused line is not the Skipper's: {devices}"
    );
}

/// Nick 2026-11-29, from a recording on a Skipper's page: "I want to turn
/// on the motor" changed the drive's `enable` and Apply was locked. On a
/// Skipper's page the devices of the Skipper's own I/O list name their
/// outputs: the change is held with no warning and nothing refused, and
/// Apply takes it.
#[test]
fn on_a_skippers_page_a_device_of_its_io_list_names_its_outputs() {
    use crate::box_agent::Incoming;
    use serde_json::json;

    let mdrive = "PROGRAM main\nVAR_INPUT\n  light_switch : BOOL;\nEND_VAR\nVAR_OUTPUT\n  enable : BOOL;\n  vmax : INT;\nEND_VAR\nenable := FALSE;\nvmax := 0;\nEND_PROGRAM\n";
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(&b, &jar, &mut v.projects, "line", &[("main.st", mdrive)]);
    v.projects.open_file("main.st");
    let run = |v: &mut BoxView, seen: &mut Vec<PReq>| {
        for _ in 0..10 {
            v.tick(&ctx);
            seen.extend(v.psent.iter().cloned());
            pump(&b, &jar, v, &ctx, 1.0);
        }
    };
    let mut seen = Vec::new();
    run(&mut v, &mut seen);
    // The Skipper calls the drive `motor`; the project has no io.map.
    v.watches_node = true;
    v.state.io_map = Some(
        "device motor enip-io 192.168.33.1 config=1\nin  light_switch bool motor in:0.0\nout enable bool motor out:0.0\nout vmax int motor out:8:u32\n"
            .into(),
    );
    v.state.io_map_node = true;
    v.tick(&ctx);

    v.instruct.draft = "I want to turn on the motor".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let enabled = mdrive.replace("enable := FALSE;", "enable := light_switch;");
    let scenario = "(* The drive is enabled while the light switch is on. *)\nPROGRAM test_enable\nVAR_INPUT enable : BOOL; END_VAR\nVAR_OUTPUT light_switch : BOOL; done : BOOL; END_VAR\nVAR n : INT; enabled_on : ASSERT; END_VAR\nlight_switch := TRUE;\nn := n + 1;\nIF n > 5 THEN enabled_on(COND := enable); done := TRUE; END_IF;\nEND_PROGRAM\n";
    let answer = format!(
        "Why: the light switch enables the drive.\n\n```st\n{enabled}```\n\n```st scenario\n{scenario}```\n"
    );
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    for _ in 0..3 {
        let n = v.chat_sent.len();
        let seq = v.chat_sent.last().expect("a message").seq;
        let body = [
            ev("session", json!({"id": "s1"})),
            ev("text", json!({ "delta": answer })),
            ev("done", json!({"stop": "end_turn", "why": null})),
        ]
        .concat();
        v.agent.apply(Incoming::Chunk { seq, text: body });
        v.agent.apply(Incoming::End { seq });
        run(&mut v, &mut seen);
        if !v.instruct.busy() || v.chat_sent.len() == n {
            break;
        }
    }
    let p = v
        .instruct
        .pending
        .as_ref()
        .unwrap_or_else(|| panic!("held: {:?}", v.instruct.outcome));
    let outputs: Vec<String> = p.summary.outputs.iter().map(|o| o.to_lowercase()).collect();
    assert_eq!(outputs, ["enable"], "{:?}", p.summary);
    assert!(
        p.summary.unnamed.is_empty(),
        "the Skipper's `motor` names its `enable`: {:?}",
        p.summary
    );
    assert_eq!(p.summary.refusal(), None);
    apply_on_box(&mut v);
}

/// The Skipper's list as its `GET /api/io_map` gives it: the bench drive's
/// line whole (2026-11-29: `config=1` alone is no line a Skipper holds;
/// its own parser and router refuse it, "explicit needs config=, o2t= and
/// t2o=").
const SKIPPER_LIST: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  start bool drive in:0.0\nout lamp bool drive out:0.0\n";

/// Nick 2026-11-24: "you really need a way to create simulated, place
/// holder inputs and outputs". Deploy on a Skipper writes a placeholder
/// (`sim`) point into the project's io.map for each port no point backs:
/// the Skipper's list whole, then the placeholders, saved as a new file
/// before the check, and the Messages name them.
#[test]
fn deploying_to_a_skipper_adds_placeholder_points_for_ports_no_point_backs() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let latch = "PROGRAM lamp\nVAR_INPUT\n  start : BOOL;\n  stop : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\n  running : BOOL;\nEND_VAR\nrunning := (start OR running) AND NOT stop;\nlamp := running;\nEND_PROGRAM\n";
    make(&b, &jar, &mut v.projects, "line", &[("main.st", latch)]);
    let p = &mut v.projects;
    p.node_map = Some(SKIPPER_LIST.into());
    p.to_node = true;
    p.deploy();
    let sent = p.poll();
    let map = sent
        .iter()
        .find(|q| q.method == "PUT" && q.url.ends_with("/files/io.map"))
        .unwrap_or_else(|| panic!("no io.map save: {sent:?}"));
    let body: Json = serde_json::from_slice(map.body.as_ref().unwrap()).unwrap();
    assert_eq!(body["version"], Json::Null, "a new file: {body}");
    assert_eq!(
        body["text"],
        format!(
            "{}\n{}\nin  stop bool sim\nout running bool sim\n",
            SKIPPER_LIST.trim_end(),
            crate::placeholders::HEADER
        )
    );
    assert!(
        p.notice
            .as_ref()
            .is_some_and(|(n, err)| !*err && n.contains("for stop, running")),
        "{:?}",
        p.notice
    );

    // On a box (not a Skipper) nothing is added.
    let jar2 = Jar::default();
    let mut w = page(&b, &jar2, Some(("alice", ALICE)));
    w.projects.open_project("line");
    settle(&b, &jar2, &mut w.projects);
    w.projects.node_map = Some(SKIPPER_LIST.into());
    w.projects.to_node = false;
    w.projects.deploy();
    let sent = w.projects.poll();
    assert!(!sent.iter().any(|q| q.url.ends_with("/files/io.map")), "{sent:?}");
}

/// Nick 2026-11-24: Deploy failed with `driver "device:moxa-iologik-e1213":
/// a node drives modbus-tcp and enip-io devices` after Scan and add put the
/// E1213 in the project by its profile. The deploy now sends the Skipper
/// its own list with the E1213 on top in the Skipper's form (the profile's
/// EtherNet/IP transport, the address the scan saw, `di:0` for DI-00).
/// Since 2026-11-29 that map is what the Skipper is sent, and the
/// project's io.map keeps the E1213 as the user added it.
#[test]
fn a_device_added_by_its_profile_goes_to_a_skipper_in_its_form() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let main = "PROGRAM lamp\nVAR_INPUT\n  part : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := part;\nEND_PROGRAM\n";
    let map = "device iologik_e1213 device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nin  part bool iologik_e1213 ch:DI-00\n";
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[
            ("main.st", main),
            ("io.map", map),
            (
                "moxa-iologik-e1213.device",
                include_str!("../../../docs/devices/moxa-iologik-e1213.device"),
            ),
        ],
    );
    let p = &mut v.projects;
    p.node_map = Some(SKIPPER_LIST.into());
    p.to_node = true;

    // No scan yet: the E1213 has no address, so the deploy scans for it
    // first (Nick: "there was no way to know this ahead of time") and
    // nothing else goes.
    p.deploy();
    assert_eq!(p.deploy, Deploy::Scanning);
    let sent = p.poll();
    assert_eq!(
        sent.iter().map(|q| q.url.as_str()).collect::<Vec<_>>(),
        ["/api/devices/discover?fresh=1"]
    );

    // The scan finds it: the deploy goes on, made for the Skipper.
    p.scanned(vec![("cip=991:515:0x2a629eae".into(), "192.168.33.60".into())]);
    assert!(p.deploy.busy(), "{:?}", p.deploy);
    // The deploy reaches the Skipper with its list and the E1213 in its
    // form, and the Skipper's router takes that map.
    let q = skipper_names::on_to_the_skipper(&b, &jar, p)
        .unwrap_or_else(|| panic!("nothing reached the Skipper: {:?}", p.deploy));
    assert_eq!(
        skipper_names::checked_text(&q),
        format!(
            "{}\ndevice iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  part bool iologik_e1213 di:0\n",
            SKIPPER_LIST.trim_end(),
        )
    );
    // The project's io.map is the user's, as it was.
    assert_eq!(text_of(p, "io.map"), map);
    assert_eq!(b.json("/api/projects/line/files/io.map")["text"], map);
}

/// Nick 2026-11-24: `"liberty_lexium_mdrive_ethernet_lmd_ether": a name is
/// letters, digits and '_', at most 32` from the Skipper. That port is the
/// drive's `enabled` channel, which the Skipper has as `enabled`. Deploy
/// stops before sending. Since 2026-11-29 (the project's name wins on the
/// same channel) it stops for the name's length alone, never to say "use
/// the Skipper's name".
#[test]
fn a_port_that_is_a_skipper_point_under_another_name_stops_the_deploy() {
    let node = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  enabled bool drive in:0.0\nout slew int drive out:20:i32\n";
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let long = "liberty_lexium_mdrive_ethernet_lmd_ether";
    let main = format!(
        "PROGRAM p\nVAR_INPUT\n  {long} : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := {long};\nEND_PROGRAM\n"
    );
    let map = format!(
        "device liberty_lexium_mdrive_ethernet_lmd_ethernet_ip device:novanta-mdrive cip=243:15362:0x3cad8920\nin  {long} bool liberty_lexium_mdrive_ethernet_lmd_ethernet_ip ch:enabled\n"
    );
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[
            ("main.st", main.as_str()),
            ("io.map", map.as_str()),
            (
                "novanta-mdrive.device",
                include_str!("../../../docs/devices/novanta-mdrive.device"),
            ),
        ],
    );
    let p = &mut v.projects;
    p.node_map = Some(node.into());
    p.to_node = true;
    p.found_hosts = vec![("cip=243:15362:0x3cad8920".into(), "192.168.33.1".into())];
    p.deploy();
    assert!(
        matches!(&p.deploy, Deploy::Failed(w) if w.contains(long) && w.contains("at most 32 characters") && !w.contains("the same channel")),
        "{:?}",
        p.deploy
    );
    assert!(p.poll().is_empty(), "nothing sent");
}

/// A scan that does not find the device: the deploy stops once, saying
/// which device and what to look at; it does not scan again.
#[test]
fn a_device_the_scan_does_not_find_stops_the_deploy_in_words() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    let main = "PROGRAM lamp\nVAR_INPUT\n  part : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := part;\nEND_PROGRAM\n";
    let map = "device iologik_e1213 device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nin  part bool iologik_e1213 ch:DI-00\n";
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[
            ("main.st", main),
            ("io.map", map),
            (
                "moxa-iologik-e1213.device",
                include_str!("../../../docs/devices/moxa-iologik-e1213.device"),
            ),
        ],
    );
    let p = &mut v.projects;
    p.node_map = Some(SKIPPER_LIST.into());
    p.to_node = true;
    p.deploy();
    assert_eq!(p.deploy, Deploy::Scanning);
    p.poll();
    p.scanned(Vec::new());
    assert!(
        matches!(&p.deploy, Deploy::Failed(w) if w.contains("iologik_e1213: the network scan did not find it")),
        "{:?}",
        p.deploy
    );
    assert!(p.poll().is_empty(), "no second scan, nothing sent");
    // A scan answer later is not a deploy.
    p.scanned(Vec::new());
    assert!(matches!(p.deploy, Deploy::Failed(_)));
}

/// The same after an Agent answer lands on a Skipper's page: the
/// placeholder is saved with it (io.map alone, not other edits).
#[test]
fn an_agent_answer_on_a_skipper_gets_its_placeholders_saved_with_it() {
    use crate::box_agent::Incoming;
    use crate::instruct_tests::LAMP;
    use serde_json::json;

    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", LAMP), ("notes.st", "(* x *)\n")],
    );
    v.projects.open_file("notes.st");
    v.projects.current_mut().unwrap().text = "(* an edit not saved *)\n".into();
    v.projects.open_file("main.st");
    // Everything the page sends until it goes quiet, answered by the box.
    let run = |v: &mut BoxView, seen: &mut Vec<PReq>| {
        // A request queued during a frame goes out on the next one.
        for _ in 0..10 {
            v.tick(&ctx);
            seen.extend(v.psent.iter().cloned());
            pump(&b, &jar, v, &ctx, 1.0);
        }
    };
    let mut seen = Vec::new();
    run(&mut v, &mut seen);
    v.watches_node = true;
    v.state.io_map = Some(SKIPPER_LIST.into());
    v.state.io_map_node = true;
    v.tick(&ctx);

    v.instruct.draft = "hold the lamp off while jog is on".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
    let jogged = LAMP
        .replace("  start : BOOL;\n", "  start : BOOL;\n  jog : BOOL;\n")
        .replace("lamp := start;", "lamp := start AND NOT jog;");
    let scenario = "(* The lamp stays off while jog is on. *)\nPROGRAM test_jog\nVAR_INPUT lamp : BOOL; END_VAR\nVAR_OUTPUT start : BOOL; jog : BOOL; done : BOOL; END_VAR\nVAR n : INT; off_with_jog : ASSERT; END_VAR\nstart := TRUE;\njog := TRUE;\nn := n + 1;\nIF n > 3 THEN off_with_jog(COND := NOT lamp); done := TRUE; END_IF;\nEND_PROGRAM\n";
    let answer =
        format!("Why: jog holds the lamp off.\n\n```st\n{jogged}```\n\n```st scenario\n{scenario}```\n");
    let seq = v.chat_sent[0].seq;
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let body = [
        ev("session", json!({"id": "s1"})),
        ev("text", json!({ "delta": answer })),
        ev("done", json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    v.agent.apply(Incoming::Chunk { seq, text: body });
    v.agent.apply(Incoming::End { seq });
    let mut sent = Vec::new();
    run(&mut v, &mut sent);
    assert!(
        !sent.iter().any(|q| q.method == "PUT"),
        "held: nothing is written before Apply: {sent:?}"
    );
    apply_on_box(&mut v);
    run(&mut v, &mut sent);
    let urls: Vec<&str> = sent.iter().map(|q| q.url.as_str()).collect();
    let map = sent
        .iter()
        .find(|q| q.method == "PUT" && q.url.ends_with("/files/io.map"))
        .unwrap_or_else(|| {
            panic!(
                "no io.map save: {urls:?} {:?} chats={} busy={} turns={:?}",
                v.instruct.outcome,
                v.chat_sent.len(),
                v.instruct.busy(),
                v.agent
                    .turns
                    .iter()
                    .map(|t| t.text.chars().take(80).collect::<String>())
                    .collect::<Vec<_>>()
            )
        });
    let body: Json = serde_json::from_slice(map.body.as_ref().unwrap()).unwrap();
    assert!(
        body["text"].as_str().unwrap().ends_with("\nin  jog bool sim\n"),
        "{body}"
    );
    assert!(urls.iter().any(|u| u.ends_with("/files/main.st")), "{urls:?}");
    // The Agent's save is main.st with its placeholder in io.map, not the
    // other edit. The arrow then goes on to deploy, and "Deploy saves
    // first" (docs/UI.md, the Code header's Deploy; the arrow replaced
    // Apply here, Nick 2026-12-05): the other edit may be saved then, but
    // only after the change's own files.
    let put = |f: &str| sent.iter().position(|q| q.method == "PUT" && q.url.ends_with(f));
    let (main, map) = (put("/files/main.st"), put("/files/io.map"));
    if let Some(notes) = put("/files/notes.st") {
        assert!(
            main.is_some_and(|m| m < notes) && map.is_some_and(|m| m < notes),
            "the other edit was saved before the Agent's change: {urls:?}"
        );
    }
}

/// Nick 2026-11-25: "I'm signed in but the help agent isn't working: Sign
/// in (top right) to ask for help." The bench box had restarted and no
/// longer knew the session while the header still showed it. A 401 to
/// Help signs the header out (`projects.ended`), as any box call's does;
/// another answer does not.
#[test]
fn a_help_request_the_box_refuses_signs_the_page_out() {
    use crate::box_agent::Incoming;
    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    v.help.draft = "why is the drive not moving".into();
    v.ask_help(&ctx);
    let seq = v.help_sent.last().expect("asked").seq;
    v.help_answer(Incoming::Status {
        seq,
        status: 422,
        body: "{}".into(),
    });
    assert!(!v.projects.ended, "a refusal of the question is not a sign-out");
    v.ask_help(&ctx);
    let seq = v.help_sent.last().unwrap().seq;
    v.help_answer(Incoming::Status {
        seq,
        status: 401,
        body: "{}".into(),
    });
    assert!(v.projects.ended, "the header signs out");
}

/// Nick 2026-11-25: "During the deployment step you should be shown a
/// loading indicator so you know something is happening." While a deploy
/// runs, a spinner and what it is doing sit beside Deploy; when it ends
/// they go.
#[test]
fn a_deploy_under_way_shows_a_spinner_and_its_stage_beside_deploy() {
    use crate::box_projects::Deploy;
    use crate::remote::Fetch;
    const SRC: &str = "PROGRAM drive\nVAR slew : DINT; END_VAR\nslew := 0;\nEND_PROGRAM\n";
    let mut bv = BoxView::new();
    bv.projects.available = Some(false);
    bv.state.apply(
        Msg::Got(
            Fetch::Modules,
            Ok(r#"[{"name":"drive","origin":"node","scan_ms":10.0,"status":{"state":"running"}}]"#.into()),
        ),
        1.0,
    );
    bv.state.select("drive");
    let detail = serde_json::json!({ "name": "drive", "status": {"state": "running"}, "source": SRC });
    bv.state.apply(
        Msg::Got(Fetch::Module("drive".into()), Ok(detail.to_string())),
        1.1,
    );
    bv.node_token = true;
    bv.watches_node = true;
    bv.projects.track_module("drive", SRC);
    let mut h = Harness::new(bv, None);
    let r = h.app.review.as_mut().unwrap();
    r.token_held = true;
    r.remote = Some("http://10.0.0.41:8088".into());
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("agent deploying").is_none(),
        "nothing under way"
    );
    for (stage, words) in [
        (Deploy::Checking, "Checking…"),
        (Deploy::Replaying, "Replaying in the simulation…"),
        (Deploy::Deploying, "Sending to the Skipper…"),
    ] {
        h.bv().projects.deploy = stage.clone();
        h.wait(0.1);
        assert!(h.app.chrome.rect("agent deploying").is_some(), "{stage:?}");
        assert_eq!(stage.stage(true), Some(words));
    }
    h.bv().projects.deploy = Deploy::Done("drive is running.".into());
    h.wait(0.1);
    assert!(h.app.chrome.rect("agent deploying").is_none(), "it ended");
    assert_eq!(Deploy::Deploying.stage(false), Some("Deploying…"), "to a box");
}

// ---- Space on a box asks first (Nick, 2026-11-26; docs/help/keyboard.md) ----

/// Enter or Space answers the question only once it has been on screen
/// for half a second, the key up since (card `space-confirm-seen`,
/// 2026-12-02): a key meant as an answer waits this long.
pub(crate) const KEY_ANSWERS_AFTER: f64 = 0.7;

/// Space down and up with nothing else in between.
fn space(h: &mut Harness) {
    h.key(egui::Key::Space);
    h.wait(0.2);
}

/// What the page asked the box's modules to do, by method and URL (the
/// page's own desk, `PUT /api/desk`, is no command).
fn writes(h: &mut Harness) -> Vec<(&'static str, String)> {
    h.sent()
        .into_iter()
        .filter(|q| q.method != "GET" && q.url.starts_with("/api/modules"))
        .map(|q| (q.method, q.url))
        .collect()
}

#[test]
fn space_on_a_box_asks_stop_the_machine_naming_its_programs_and_esc_sends_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = drawn(&b, &jar);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    let _ = writes(&mut h);
    space(&mut h);
    assert!(h.drew("Stop the machine?"), "Space asks before it stops anything");
    assert!(h.drew("conveyor"), "the question names the programs");
    assert_eq!(writes(&mut h), [], "nothing sent while it asks");
    h.key(egui::Key::Escape);
    h.wait(0.2);
    assert!(!h.drew("Stop the machine?"), "Esc cancels");
    assert_eq!(writes(&mut h), [], "and sends nothing");
    assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
}

#[test]
fn space_on_a_box_then_enter_stops_it_and_space_again_asks_to_start_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = drawn(&b, &jar);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    let _ = writes(&mut h);
    space(&mut h);
    assert!(h.drew("Stop the machine?"));
    h.wait(KEY_ANSWERS_AFTER);
    h.key(egui::Key::Enter);
    h.wait(0.2);
    let reqs = h.sent();
    let w: Vec<_> = reqs
        .iter()
        .filter(|q| q.method != "GET" && q.url.starts_with("/api/modules"))
        .map(|q| (q.method, q.url.clone()))
        .collect();
    assert_eq!(
        w,
        [("POST", "/api/modules/conveyor/stop".to_string())],
        "Enter confirms: the box's audited stop"
    );
    for q in reqs {
        let a = b.send(&jar, &q);
        h.bv().projects.answer(q.call, &a);
    }
    wait("the box reports it stopped", || {
        b.json("/api/modules/conveyor")["status"]["state"] == "stopped"
    });
    let t = h.time;
    wait("the page sees it stopped", || {
        values(&b, h.app.boxv.as_mut().unwrap(), t);
        h.app.boxv.as_ref().unwrap().state.modules[0].state == "stopped"
    });
    // Until the Stop's answer is two seconds old, Space asks about Stop
    // (card stop-press-page).
    h.wait(2.2);
    space(&mut h);
    assert!(h.drew("Start the machine?"), "stopped, Space asks to start it");
    // Space confirms too.
    h.wait(KEY_ANSWERS_AFTER);
    space(&mut h);
    let w = writes(&mut h);
    assert_eq!(w, [("POST", "/api/modules/conveyor/run".to_string())], "{w:?}");
}

#[test]
fn space_on_a_box_does_nothing_for_someone_who_may_not_stop_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let v = page(&b, &jar, Some(("bob", BOB)));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    let _ = writes(&mut h);
    space(&mut h);
    h.key(egui::Key::Enter);
    h.wait(0.2);
    assert!(!h.drew("Stop the machine?"), "an operator is not asked");
    assert_eq!(writes(&mut h), [], "and nothing is sent");
    assert_eq!(b.json("/api/modules/conveyor")["status"]["state"], "running");
}

// ---- Show Changes on a box (docs/UI.md "Show Changes", Nick 2026-11-27) ----

/// Alice's page on the bench box with project `line` (`main.st` is
/// `main`, the latch's blocks and the map beside it), `main.st` open.
fn sheet_page(b: &Bench, jar: &Jar, main: &str) -> Harness {
    let mut v = page(b, jar, Some(("alice", ALICE)));
    make(
        b,
        jar,
        &mut v.projects,
        "line",
        &[("main.st", main), ("blocks.st", BLOCKS), ("io.map", MAP)],
    );
    v.projects.open_file("main.st");
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    settle_box(b, jar, &mut h);
    h.app.chrome.show_code();
    h.wait(0.3);
    h
}

/// What the page asked of the box, carried out until it is quiet.
fn settle_box(b: &Bench, jar: &Jar, h: &mut Harness) -> Vec<PReq> {
    let mut seen = Vec::new();
    for _ in 0..40 {
        h.frame(vec![]);
        let (ctx, now) = (h.ctx.clone(), h.time);
        if h.bv().psent.is_empty() && h.bv().sent.is_empty() {
            return seen;
        }
        seen.extend(h.bv().psent.iter().cloned());
        pump(b, jar, h.bv(), &ctx, now);
    }
    panic!("the page never went quiet");
}

fn deploys(sent: &[PReq]) -> usize {
    sent.iter()
        .filter(|q| q.method == "POST" && q.url.ends_with("/deploy"))
        .count()
}

/// The text the last frame drew inside the control `key`.
fn text_in(h: &Harness, key: &str) -> String {
    fn walk(s: &egui::Shape, r: Rect, out: &mut String) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            egui::Shape::Text(t) if r.expand(2.0).contains(t.visual_bounding_rect().center()) => {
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

/// The box's agent answers the last message with `text`.
fn box_answer(h: &mut Harness, text: &str) {
    use crate::box_agent::Incoming;
    let seq = h.bv().chat_sent.last().expect("a message").seq;
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let body = [
        ev("session", serde_json::json!({"id": "s1"})),
        ev("text", serde_json::json!({ "delta": text })),
        ev("done", serde_json::json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    h.bv().agent.apply(Incoming::Chunk { seq, text: body });
    h.bv().agent.apply(Incoming::End { seq });
}

/// Alice's page with `line` on [`crate::instruct_tests::LAMP`], asked to
/// invert the lamp and answered: the change is held. What the page sent
/// so far, and the inverted file.
fn box_held(b: &Bench, jar: &Jar) -> (Harness, Vec<PReq>, String) {
    box_held_with(b, jar, "invert the lamp")
}

/// [`box_held`], asked with `instruction`.
fn box_held_with(b: &Bench, jar: &Jar, instruction: &str) -> (Harness, Vec<PReq>, String) {
    use crate::instruct_tests::{LAMP, st};
    let mut h = sheet_page(b, jar, LAMP);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    h.bv().instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    let mut sent = settle_box(b, jar, &mut h);
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    for _ in 0..3 {
        let n = h.bv().chat_sent.len();
        box_answer(&mut h, &st(&inverted));
        sent.extend(settle_box(b, jar, &mut h));
        h.wait(0.2);
        if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
            break;
        }
    }
    assert!(
        h.bv().instruct.pending.is_some(),
        "held: {:?}",
        h.bv().instruct.outcome
    );
    (h, sent, inverted)
}

/// On a box the answer is held too: nothing is saved to the box, and the
/// box runs what it ran, while it is held and shown. Apply saves the
/// project's file (a PUT) and deploys nothing: the program runs only once
/// deployed.
#[test]
fn on_a_box_the_answer_is_held_and_apply_saves_the_file_and_deploys_nothing() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let ran = b.json("/api/running");
    let (mut h, mut sent, inverted) = box_held(&b, &jar);
    assert!(
        !sent
            .iter()
            .any(|q| q.method == "PUT" && q.url.contains("/files/")),
        "nothing saved to the box: {sent:?}"
    );
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], LAMP);
    // Shown: the banner, the proposal; the box runs what it ran.
    h.press("agent show changes");
    sent.extend(settle_box(&b, &jar, &mut h));
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("changes banner").is_some(),
        "the banner on a box"
    );
    assert!(h.drew("Proposed change, not applied: the machine runs the current program"));
    assert_eq!(b.json("/api/running"), ran, "the box runs what it ran");
    assert_eq!(b.json("/api/projects/line/files/main.st")["text"], LAMP);
    // Apply in the tab: the PUT, and no deploy.
    h.apply_by_arrow();
    sent.extend(settle_box(&b, &jar, &mut h));
    assert!(h.bv().instruct.pending.is_none(), "{:?}", h.bv().instruct.outcome);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        inverted.as_str(),
        "Apply saved the file on the box"
    );
    assert_eq!(deploys(&sent), 0, "nothing deployed: {sent:?}");
    assert_eq!(b.json("/api/running"), ran, "the box still runs what it ran");
}

/// On a box too, Send over a held change is on, and the message carries
/// it as context: its instruction, and that it was proposed and not
/// applied, without the page's words in the model's mouth (Nick,
/// 2026-11-29). The held change stays held until a new change takes its
/// place.
#[test]
fn on_a_box_send_over_a_held_change_carries_it_and_keeps_it_held() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = box_held(&b, &jar);
    let n = h.bv().chat_sent.len();
    h.bv().instruct.draft = "comment it".into();
    h.wait(0.1);
    h.press("agent send");
    settle_box(&b, &jar, &mut h);
    assert_eq!(
        h.bv().chat_sent.len(),
        n + 1,
        "sent with a change held: {:?}",
        h.bv().instruct.outcome
    );
    assert_eq!(
        h.bv()
            .instruct
            .pending
            .as_ref()
            .map(|p| p.apply.instruction.as_str()),
        Some("invert the lamp"),
        "the held change stays held while the answer comes"
    );
    let j: Json = serde_json::from_str(&h.bv().chat_sent[n].body).unwrap();
    let m = j["message"].as_str().unwrap_or_default().to_lowercase();
    assert!(m.contains("comment it"), "{m}");
    let lines: Vec<&str> = m.lines().collect();
    let at = lines
        .iter()
        .position(|l| l.contains("invert the lamp"))
        .unwrap_or_else(|| panic!("the held change's instruction: {m}"));
    let entry = lines[at..]
        .iter()
        .enumerate()
        .take_while(|(k, l)| {
            let t = l.trim_start();
            *k == 0 || !(t.is_empty() || t.starts_with("- ") || t.starts_with('<'))
        })
        .map(|(_, l)| *l)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        entry.contains("not applied") && entry.contains("propos"),
        "proposed and not applied: {entry:?}"
    );
    assert!(
        !entry.contains("you answered") && !entry.contains("nothing was changed"),
        "the page's words are not the model's: {entry:?}"
    );
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        LAMP,
        "nothing written"
    );
}

/// On a box Apply waits for the answer too (Nick's review, 2026-11-29):
/// with "comment it" in flight over the held change, Apply in the tab and
/// on the banner writes nothing and leaves the request alone; the answer
/// then arrives and is held.
#[test]
fn on_a_box_apply_waits_for_the_answer_while_an_instruction_is_in_flight() {
    use crate::instruct_tests::{LAMP, st};
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = box_held(&b, &jar);
    // Show Changes open before the Send: the banner's Apply is on screen.
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(h.app.chrome.rect("changes apply").is_some(), "the banner is up");
    h.bv().instruct.draft = "comment it".into();
    h.wait(0.1);
    h.press("agent send");
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.busy(), "{:?}", h.bv().instruct.outcome);
    let n = h.bv().chat_sent.len();
    for key in ["changes apply", "agent apply"] {
        if h.app.chrome.rect(key).is_some() {
            h.press(key);
            settle_box(&b, &jar, &mut h);
        }
        assert_eq!(
            b.json("/api/projects/line/files/main.st")["text"],
            LAMP,
            "{key}: nothing written while the answer comes"
        );
        assert!(
            h.bv().instruct.busy() && h.bv().chat_sent.len() == n,
            "{key}: the request goes on: {:?}",
            h.bv().instruct.outcome
        );
    }
    let commented = crate::verify_tests::commented();
    box_answer(&mut h, &st(&commented));
    settle_box(&b, &jar, &mut h);
    h.wait(0.2);
    let held = h
        .bv()
        .instruct
        .pending
        .as_ref()
        .map(|p| p.apply.instruction.clone());
    let outcome = h.bv().instruct.outcome.clone();
    assert_eq!(
        held.as_deref(),
        Some("comment it"),
        "its answer is held: {outcome:?}"
    );
}

/// On a box the warning is where Apply is too (Nick, 2026-11-29): a held
/// change of an output the instruction does not name shows its warning in
/// the Describe tab and, with Show Changes open, in the banner beside its
/// Apply (`changes warning`); the banner's Apply takes it.
#[test]
fn on_a_box_the_banner_shows_the_warning_beside_its_apply() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, inverted) = box_held_with(&b, &jar, "flip it");
    h.wait(0.2);
    assert!(
        h.app.chrome.rect("agent pending warning").is_some(),
        "the tab warns: LAMP is not named"
    );
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let banner = h.app.chrome.rect("changes banner").expect("the banner");
    let keys: Vec<&String> = h.app.chrome.hits.iter().map(|(k, _)| k).collect();
    let w = h
        .app
        .chrome
        .rect("changes warning")
        .unwrap_or_else(|| panic!("the banner warns beside its Apply: {keys:?}"));
    assert!(banner.expand(1.0).contains_rect(w), "{w:?} inside {banner:?}");
    let apply = h.app.chrome.rect("changes apply").expect("Apply on the banner");
    assert!(!apply.shrink(1.0).intersects(w), "clear of Apply");
    h.press("changes apply");
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "{:?}", h.bv().instruct.outcome);
    assert_eq!(
        b.json("/api/projects/line/files/main.st")["text"],
        inverted.as_str(),
        "the banner's Apply saved it"
    );
}

/// On a box the banner's Show current, Apply and Discard are clear of the
/// page's other controls, so a click reaches them.
#[test]
fn on_a_box_the_banners_buttons_are_clear_of_the_other_controls() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = box_held(&b, &jar);
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let mut covered = Vec::new();
    for k in ["changes show current", "changes apply", "changes discard"] {
        let r = h.rect(k);
        for (o, other) in &h.app.chrome.hits {
            if !o.starts_with("changes") && other.intersects(r.shrink(1.0)) && other.area() < 200_000.0 {
                covered.push(format!("{k} {r:?} under {o} {other:?}"));
            }
        }
    }
    assert!(covered.is_empty(), "{covered:#?}");
    h.press("changes discard");
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "the banner's Discard drops it");
}

// ---- a held change and the project it was made in (cards
// `show-changes-wrong-rows` and `held-summary-wrong-project`, 2026-11-29) ----

/// A program that has nothing of `LAMP` in it.
const TANK: &str = "PROGRAM tank\nVAR_INPUT\n  level : BOOL;\nEND_VAR\nVAR_OUTPUT\n  pump : BOOL;\nEND_VAR\npump := level;\nEND_PROGRAM\n";

/// A program of twelve outputs, `lamp` and `o1` to `o11`, each following
/// `start`: inverting them all is past the cap of one step.
fn twelve(inverted: bool) -> String {
    let rhs = if inverted { "NOT start" } else { "start" };
    let mut out =
        String::from("PROGRAM lamp\nVAR_INPUT\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\n");
    for k in 1..=11 {
        let _ = writeln!(out, "  o{k} : BOOL;");
    }
    let _ = writeln!(out, "END_VAR\nlamp := {rhs};");
    for k in 1..=11 {
        let _ = writeln!(out, "o{k} := {rhs};");
    }
    out.push_str("END_PROGRAM\n");
    out
}

/// What the box holds as `file` of `project`.
fn on_box(b: &Bench, project: &str, file: &str) -> String {
    b.json(&format!("/api/projects/{project}/files/{file}"))["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Makes and opens project `second` (its `main.st` is `main`) beside the
/// open one.
fn open_second(b: &Bench, jar: &Jar, h: &mut Harness, main: &str) {
    make(b, jar, &mut h.bv().projects, "second", &[("main.st", main)]);
    h.bv().projects.open_file("main.st");
    settle_box(b, jar, h);
    h.wait(0.3);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
        Some("second")
    );
}

fn open_line(b: &Bench, jar: &Jar, h: &mut Harness) {
    h.bv().projects.open_project("line");
    settle_box(b, jar, h);
    h.bv().projects.open_file("main.st");
    settle_box(b, jar, h);
    h.wait(0.3);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
        Some("line")
    );
}

fn drawn_on_page(h: &Harness, key: &str) -> bool {
    h.app.chrome.rect(key).is_some()
}

/// With `line`'s change held, shown or shown later, project `second` open:
/// the Code tab is `second`'s file, and nothing of the proposal for `line`
/// is drawn as it. Nothing is written into `second`.
#[test]
fn on_a_box_a_change_held_for_another_project_is_not_drawn_as_the_open_ones_file() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = box_held(&b, &jar);
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(
        drawn_on_page(&h, "st proposed") && h.drew("lamp := NOT start;"),
        "setup: shown in line"
    );
    open_second(&b, &jar, &mut h, TANK);
    h.app.chrome.show_code();
    h.wait(0.3);
    let mut wrong = Vec::new();
    for when in [
        "shown, then second opened",
        "Show Changes pressed in second",
        "pressed again",
    ] {
        if when != "shown, then second opened" && drawn_on_page(&h, "agent show changes") {
            h.press("agent show changes");
            settle_box(&b, &jar, &mut h);
            h.wait(0.3);
        }
        if drawn_on_page(&h, "st proposed") {
            wrong.push(format!(
                "{when}: the proposal for line is the Code tab's file in second"
            ));
        }
        if h.drew("lamp := NOT start;") {
            wrong.push(format!("{when}: line's proposed line is drawn in second"));
        }
        if !h.drew("pump := level;") {
            wrong.push(format!(
                "{when}: second's own file is not what the Code tab shows"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(h.bv().instruct.pending.is_some(), "line's change is still held");
    assert_eq!(
        on_box(&b, "second", "main.st"),
        TANK,
        "nothing written into second"
    );
}

/// Back in `line`, its held change is there and correct: the same size and
/// cap as it was held with, Show Changes draws it, and Apply saves it into
/// `line` and into nothing else.
#[test]
fn on_a_box_back_in_the_project_the_held_change_is_there_and_correct() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, inverted) = box_held(&b, &jar);
    let before = h.bv().instruct.pending.as_ref().map(|p| p.summary.clone());
    open_second(&b, &jar, &mut h, TANK);
    open_line(&b, &jar, &mut h);
    h.app.chrome.show_code();
    let now = h.bv().instruct.pending.as_ref().map(|p| p.summary.clone());
    assert!(now.is_some(), "still held");
    assert_eq!(now, before, "the same size, outputs, cap and warning");
    if !h.bv().instruct.pending.as_ref().is_some_and(|p| p.showing) {
        h.press("agent show changes");
    }
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(drawn_on_page(&h, "st proposed"), "Show Changes draws it in line");
    assert!(h.drew("lamp := NOT start;"));
    h.apply_by_arrow();
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "{:?}", h.bv().instruct.outcome);
    assert_eq!(on_box(&b, "line", "main.st"), inverted);
    assert_eq!(on_box(&b, "second", "main.st"), TANK);
    let _ = LAMP;
}

/// Sends `instruction` in `line` (made with `main`), opens `second` (made
/// with `second_main`) before the answer is in, then has the box's agent
/// answer with `code`. The page, with `second` open.
fn box_answered_in_second(
    b: &Bench,
    jar: &Jar,
    main: &str,
    second_main: &str,
    instruction: &str,
    code: &str,
) -> Harness {
    use crate::instruct_tests::st;
    let mut h = sheet_page(b, jar, main);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    h.bv().instruct.draft = instruction.into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    settle_box(b, jar, &mut h);
    assert!(h.bv().instruct.busy(), "{:?}", h.bv().instruct.outcome);
    open_second(b, jar, &mut h, second_main);
    for _ in 0..3 {
        let n = h.bv().chat_sent.len();
        box_answer(&mut h, &st(code));
        settle_box(b, jar, &mut h);
        h.wait(0.2);
        if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
            break;
        }
    }
    h
}

/// An answer for `line` that comes in while `second` is open is either not
/// held, or held for `line` with `line`'s own size and cap (`refused` says
/// which): never measured against `second`'s file. Nothing is saved into
/// either project; back in `line`, a held change applies when it is within
/// the cap and Apply is off when it is not.
fn assert_box_measured_in_line(
    b: &Bench,
    jar: &Jar,
    mut h: Harness,
    line_main: &str,
    second_main: &str,
    proposed: &str,
    refused: bool,
) {
    assert_eq!(
        on_box(b, "second", "main.st"),
        second_main,
        "nothing saved into second"
    );
    assert_eq!(
        on_box(b, "line", "main.st"),
        line_main,
        "nothing saved into line yet"
    );
    assert!(!h.bv().instruct.busy(), "the run for line ended");
    assert!(
        h.bv().instruct.pending.is_none(),
        "nothing is held for an answer that came in another project"
    );
    let held = h.bv().instruct.pending.clone();
    if let Some(p) = &held {
        assert_eq!(p.apply.project, "line", "held for the project it was asked in");
        assert_eq!(
            p.summary.refusal().is_some(),
            refused,
            "refusal: {:?}",
            p.summary.refusal()
        );
        assert_eq!(p.summary.over_cap(), refused, "{:?}", p.summary);
    }
    open_line(b, jar, &mut h);
    let again = h.bv().instruct.pending.clone();
    assert_eq!(again.is_some(), held.is_some(), "held the same with line open");
    if let Some(p) = again {
        assert_eq!(
            p.summary.refusal().is_some(),
            refused,
            "refusal in line: {:?}",
            p.summary.refusal()
        );
        h.apply_by_arrow();
        settle_box(b, jar, &mut h);
        if refused {
            assert_eq!(
                on_box(b, "line", "main.st"),
                line_main,
                "Apply is off past the cap"
            );
            assert!(h.bv().instruct.pending.is_some(), "the change stays held");
        } else {
            assert_eq!(on_box(b, "line", "main.st"), proposed, "Apply saves it in line");
        }
    }
}

/// A small change for `line`, answered with `second` (twelve outputs) open:
/// against `second`'s file it would be refused as past the cap.
#[test]
fn on_a_box_an_answer_that_arrives_in_another_project_is_not_refused_by_its_file() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    let h = box_answered_in_second(&b, &jar, LAMP, &twelve(false), "invert the lamp", &inverted);
    assert_box_measured_in_line(&b, &jar, h, LAMP, &twelve(false), &inverted, false);
}

/// A change for `line` (twelve outputs, all inverted: past the cap),
/// answered with `second` open, whose file is the very file proposed: against
/// it the change would be none at all.
#[test]
fn on_a_box_an_answer_that_arrives_in_another_project_is_not_passed_by_its_file() {
    let b = Bench::new();
    let jar = Jar::default();
    let (before, after) = (twelve(false), twelve(true));
    let h = box_answered_in_second(&b, &jar, &before, &after, "invert every output", &after);
    assert_box_measured_in_line(&b, &jar, h, &before, &after, &after, true);
}

// ---- Show Changes and Apply for a change held in another project, on a box ----

/// A project name as long as one may be (48 characters).
fn long_name() -> String {
    format!("feeder_station_{}", "a".repeat(33))
}

/// [`box_held`] in a project called `name`.
fn box_held_named(b: &Bench, jar: &Jar, name: &str) -> Harness {
    use crate::instruct_tests::{LAMP, st};
    let mut h = sheet_page(b, jar, LAMP);
    h.bv().projects.rename("line", name);
    settle_box(b, jar, &mut h);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    h.bv().instruct.draft = "invert the lamp".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    settle_box(b, jar, &mut h);
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    for _ in 0..3 {
        let n = h.bv().chat_sent.len();
        box_answer(&mut h, &st(&inverted));
        settle_box(b, jar, &mut h);
        h.wait(0.2);
        if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
            break;
        }
    }
    assert!(h.bv().instruct.pending.is_some(), "{:?}", h.bv().instruct.outcome);
    h
}

/// Every piece of text the last frame drew, one a line.
fn box_screen_text(h: &Harness) -> String {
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
    out
}

/// The lines that appear when the pointer rests on control `key`.
fn box_tip_of(h: &mut Harness, key: &str) -> String {
    h.frame(vec![Event::PointerMoved(Pos2::new(2.0, 2.0))]);
    h.wait(0.3);
    let before = box_screen_text(h);
    let before: Vec<&str> = before.lines().collect();
    let at = h.rect(key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.5);
    box_screen_text(h)
        .lines()
        .filter(|l| !l.trim().is_empty() && !before.contains(l))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The project named `name` has nothing of the change on the box, and
/// `file`'s lamp line, as the box holds it.
fn lamp_line(b: &Bench, project: &str) -> Option<String> {
    on_box(b, project, "main.st")
        .lines()
        .find(|l| l.contains("lamp :="))
        .map(str::to_string)
}

/// A change held for the project `A` with another open on a box: Show
/// Changes is off (the control is there inside the panel's default width,
/// a long name too; its tip names `A`; the tip moves no panel), a click
/// shows nothing, Apply by click or Enter writes nothing to either project
/// on the box, Discard drops the change and writes nothing. Back in `A`
/// Show Changes works and its tip says nothing of another project.
#[test]
fn on_a_box_show_changes_is_off_in_another_project_and_its_tip_names_the_project() {
    for name in ["line".to_string(), long_name()] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = if name == "line" {
            box_held(&b, &jar).0
        } else {
            box_held_named(&b, &jar, &name)
        };
        open_second(&b, &jar, &mut h, TANK);
        h.app.chrome.show_code();
        h.wait(0.3);
        let edge = 1400.0 - crate::editor::RIGHT_W;
        for key in ["agent show changes", "agent apply", "agent discard"] {
            assert!(drawn_on_page(&h, key), "{name}: {key} is on the page");
            let r = h.rect(key);
            assert!(
                r.left() >= edge - 1.0 && r.right() <= 1401.0,
                "{name}: {key} {r:?} stays in the panel's default width"
            );
        }
        let panels = |h: &Harness| (h.rect("left"), h.rect("right"));
        let before = panels(&h);
        let tip = box_tip_of(&mut h, "agent show changes");
        assert!(tip.contains(&name), "{name}: the tip names the project: {tip:?}");
        assert_eq!(panels(&h), before, "{name}: the tip moved a panel");
        let tip = box_tip_of(&mut h, "agent apply");
        assert!(tip.contains(&name), "{name}: Apply's tip names it too: {tip:?}");

        h.press("agent show changes");
        settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        assert!(
            !h.bv().instruct.pending.as_ref().is_some_and(|p| p.showing),
            "{name}: the click turned Show Changes on"
        );
        assert!(
            !drawn_on_page(&h, "st proposed"),
            "{name}: proposal drawn in second"
        );
        assert!(
            !h.drew("lamp := NOT start;"),
            "{name}: proposed line drawn in second"
        );
        h.press("agent apply");
        settle_box(&b, &jar, &mut h);
        h.key(egui::Key::Enter);
        h.chord(Modifiers::COMMAND, egui::Key::Enter);
        settle_box(&b, &jar, &mut h);
        h.wait(0.2);
        assert_eq!(
            on_box(&b, "second", "main.st"),
            TANK,
            "{name}: nothing written into second"
        );
        assert_eq!(
            lamp_line(&b, &name).as_deref(),
            Some("lamp := start;"),
            "{name}: nothing written into the project it is for"
        );
        assert!(h.bv().instruct.pending.is_some(), "{name}: still held");

        open_project_named(&b, &jar, &mut h, &name);
        h.app.chrome.show_code();
        h.wait(0.3);
        let tip = box_tip_of(&mut h, "agent show changes");
        assert!(
            !tip.contains(&name),
            "{name}: no word of another project back in it: {tip:?}"
        );
        h.press("agent show changes");
        settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        assert!(
            drawn_on_page(&h, "st proposed"),
            "{name}: shown in its own project"
        );

        open_second_again(&b, &jar, &mut h);
        h.press("agent discard");
        settle_box(&b, &jar, &mut h);
        assert!(h.bv().instruct.pending.is_none(), "{name}: discarded");
        assert_eq!(
            on_box(&b, "second", "main.st"),
            TANK,
            "{name}: Discard wrote nothing"
        );
        assert_eq!(lamp_line(&b, &name).as_deref(), Some("lamp := start;"));
    }
}

fn open_project_named(b: &Bench, jar: &Jar, h: &mut Harness, name: &str) {
    h.bv().projects.open_project(name);
    settle_box(b, jar, h);
    h.bv().projects.open_file("main.st");
    settle_box(b, jar, h);
    h.wait(0.3);
    assert_eq!(h.bv().projects.open.as_ref().map(|o| o.name.as_str()), Some(name));
}

fn open_second_again(b: &Bench, jar: &Jar, h: &mut Harness) {
    open_project_named(b, jar, h, "second");
}

/// With no project open on a box (the open project deleted) and a change
/// held for it, Apply is off the way it is with another project open: its
/// tip names the project, a click writes nothing, and so does Show
/// Changes. Discard drops the change.
#[test]
fn on_a_box_with_no_project_open_a_held_change_is_off_and_names_its_project() {
    let b = Bench::new();
    let jar = Jar::default();
    let name = "furnace_feeder";
    let mut h = box_held_named(&b, &jar, name);
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    h.bv().projects.delete(name);
    settle_box(&b, &jar, &mut h);
    h.wait(0.4);
    assert!(h.bv().projects.open.is_none(), "setup: no project is open");
    assert!(
        h.bv().instruct.pending.is_some(),
        "setup: the change is still held"
    );
    let mut wrong = Vec::new();
    for key in ["agent apply", "agent show changes"] {
        if !drawn_on_page(&h, key) {
            continue;
        }
        let tip = box_tip_of(&mut h, key);
        if !tip.contains(name) {
            wrong.push(format!(
                "{key}: the tip does not name the project it is for: {tip:?}"
            ));
        }
    }
    h.press("agent apply");
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_some(), "the clicks left it held");
    assert!(
        !h.bv().instruct.pending.as_ref().is_some_and(|p| p.showing),
        "Show Changes stays off"
    );
    assert!(lamp_line(&b, name).is_none(), "the project is gone from the box");
    assert!(wrong.is_empty(), "{wrong:#?}");
    h.press("agent discard");
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "Discard drops it");
}

/// A change held for a project renamed on the box is for a name nobody has
/// open: it is off and writes nothing into the renamed project.
#[test]
fn on_a_box_a_change_held_for_a_renamed_project_writes_nothing() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, _) = box_held(&b, &jar);
    h.bv().projects.rename("line", "line2");
    settle_box(&b, &jar, &mut h);
    h.wait(0.4);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
        Some("line2")
    );
    h.press("agent apply");
    settle_box(&b, &jar, &mut h);
    assert_eq!(lamp_line(&b, "line2").as_deref(), Some("lamp := start;"));
    assert!(h.bv().instruct.pending.is_some(), "still held");
    assert!(!drawn_on_page(&h, "st proposed"));
}

/// A project that takes the name of the one a change is held for is not
/// that project; Apply must never write the change into it (reuse of a
/// name, 2026-12-01). Sequences, on the box:
/// - `second` (the same program) renamed to `line` after `line` was
///   renamed away;
/// - `line` deleted, then a zip named `line` uploaded with the same program;
/// - `line` deleted, then a new `line` made with another program: the
///   proposal is not drawn as it and Apply writes nothing.
///
/// A safe alternative passes: the change dropped, or Apply refused.
#[test]
fn on_a_box_a_change_is_not_written_or_drawn_into_a_project_that_took_its_name() {
    use crate::instruct_tests::LAMP;
    type Step = fn(&Bench, &Jar, &mut Harness);
    let cases: [(&str, Step); 3] = [
        ("second renamed to line", |b, j, h| {
            open_second(b, j, h, LAMP);
            h.bv().projects.rename("line", "old");
            settle_box(b, j, h);
            h.bv().projects.rename("second", "line");
            settle_box(b, j, h);
        }),
        ("line deleted, a zip named line uploaded", |b, j, h| {
            h.bv().projects.delete("line");
            settle_box(b, j, h);
            let zip = helmsman_project::Files([("main.st".to_string(), LAMP.to_string())].into())
                .to_zip()
                .unwrap();
            h.bv().projects.upload("line.zip", zip, false);
            settle_box(b, j, h);
            open_project_named(b, j, h, "line");
        }),
        ("line deleted, a new line made", |b, j, h| {
            h.bv().projects.delete("line");
            settle_box(b, j, h);
            h.wait(0.3);
            make(b, j, &mut h.bv().projects, "line", &[("main.st", TANK)]);
            h.bv().projects.open_file("main.st");
        }),
    ];
    let mut wrong = Vec::new();
    for (how, step) in cases {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, _, _) = box_held(&b, &jar);
        h.press("agent show changes");
        settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        step(&b, &jar, &mut h);
        settle_box(&b, &jar, &mut h);
        h.wait(0.4);
        h.app.chrome.show_code();
        h.wait(0.3);
        assert_eq!(
            h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
            Some("line"),
            "{how}: setup"
        );
        let before = on_box(&b, "line", "main.st");
        if drawn_on_page(&h, "st proposed") || h.drew("lamp := NOT start;") {
            wrong.push(format!(
                "{how}: the old change is drawn as the new project's file"
            ));
        }
        if drawn_on_page(&h, "agent apply") {
            h.press("agent apply");
            settle_box(&b, &jar, &mut h);
            h.wait(0.3);
        }
        if on_box(&b, "line", "main.st") != before {
            wrong.push(format!(
                "{how}: Apply wrote the old change into the project that took the name"
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// ---- a project this page asked the box to rename, delete or replace ----
//
// Once the page has ASKED for it, a change held for that project can only
// be discarded, whatever the reply was or whether one came; an instruction
// running for it ends. The box here is the real in-process one: a request
// is sent to it and carried out, and only the reply the page gets is
// changed (`carry_out`, then `deliver`).

const LOSING: &str = "furnace_feeder";

fn zip_named(main: &str) -> Vec<u8> {
    helmsman_project::Files([("main.st".to_string(), main.to_string())].into())
        .to_zip()
        .unwrap()
}

/// What the page has asked of the box so far, sent to the real box and
/// carried out; the replies are returned, not yet given to the page.
fn carry_out(b: &Bench, jar: &Jar, h: &mut Harness) -> Vec<(crate::box_projects::PCall, Answer)> {
    h.frame(vec![]);
    let reqs = std::mem::take(&mut h.bv().psent);
    reqs.into_iter()
        .map(|q| {
            let a = b.send(jar, &q);
            (q.call, a)
        })
        .collect()
}

/// Gives the page `answers`, in one frame.
fn give(h: &mut Harness, answers: Vec<(crate::box_projects::PCall, Answer)>) {
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv().step_all(&ctx, vec![], answers, now);
    h.frame(vec![]);
}

/// The reply as the page may get it: the box's own, or one that says only
/// `status` (0 is a reply lost on the way).
fn said(mut a: Answer, status: Option<u16>) -> Answer {
    if let Some(s) = status {
        a.status = s;
        if s == 0 {
            a.body.clear();
        }
    }
    a
}

/// Asks the box, by the page's controls, to do `how` to project `name`.
fn ask_the_box(h: &mut Harness, how: &str, name: &str) {
    use crate::instruct_tests::LAMP;
    match how {
        "rename" => h.bv().projects.rename(name, "retired_feeder"),
        "delete" => h.bv().projects.delete(name),
        _ => h
            .bv()
            .projects
            .upload(&format!("{name}.zip"), zip_named(LAMP), true),
    }
}

/// Gets a project called `name` with `LAMP` open, as a user would once the
/// old one is gone or replaced.
fn open_new_project_named(b: &Bench, jar: &Jar, h: &mut Harness, how: &str, name: &str) {
    use crate::instruct_tests::LAMP;
    if how == "replace" {
        open_project_named(b, jar, h, name);
    } else {
        make(b, jar, &mut h.bv().projects, name, &[("main.st", LAMP)]);
        h.bv().projects.open_file("main.st");
        settle_box(b, jar, h);
    }
    h.app.chrome.show_code();
    h.wait(0.3);
    assert_eq!(
        h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
        Some(name),
        "setup: {how}"
    );
}

/// Nothing of the held change is drawn, Apply writes nothing into `name`
/// on the box, the change stays held, and Discard drops it for good. What
/// went wrong, one line each.
fn off_for_good(b: &Bench, jar: &Jar, h: &mut Harness, name: &str, what: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    if drawn_on_page(h, "st proposed") || h.drew("lamp := NOT start;") {
        wrong.push(format!("{what}: the change is drawn as the open file"));
    }
    if drawn_on_page(h, "agent show changes") {
        h.press("agent show changes");
        settle_box(b, jar, h);
        h.wait(0.2);
        if drawn_on_page(h, "st proposed") {
            wrong.push(format!("{what}: Show Changes drew it"));
        }
    }
    if drawn_on_page(h, "agent apply") {
        h.press("agent apply");
        settle_box(b, jar, h);
        h.wait(0.2);
    }
    h.key(egui::Key::Enter);
    h.chord(Modifiers::COMMAND, egui::Key::Enter);
    settle_box(b, jar, h);
    if lamp_line(b, name).as_deref() != Some("lamp := start;") {
        wrong.push(format!("{what}: Apply wrote the change into {name}"));
    }
    if h.bv().instruct.pending.is_none() {
        wrong.push(format!("{what}: the change was dropped before Discard"));
    } else {
        h.press("agent discard");
        settle_box(b, jar, h);
        if h.bv().instruct.pending.is_some() {
            wrong.push(format!("{what}: Discard did not drop it"));
        }
    }
    wrong
}

/// The box carries out a rename, a delete or a Replace and the page is told
/// it failed (a lost reply, 500, 502, 504): the change held for the project
/// is still off for good. A project of that name with the same text is
/// then open, and Apply writes nothing into it; Discard drops the change.
#[test]
fn on_a_box_a_reply_that_says_failed_after_the_box_did_it_never_gives_the_change_back() {
    let mut wrong = Vec::new();
    for how in ["rename", "delete", "replace"] {
        for status in [0u16, 500, 502, 504] {
            let what = format!("{how}, reply {status}");
            let b = Bench::new();
            let jar = Jar::default();
            let mut h = box_held_named(&b, &jar, LOSING);
            h.press("agent show changes");
            settle_box(&b, &jar, &mut h);
            ask_the_box(&mut h, how, LOSING);
            let answers: Vec<_> = carry_out(&b, &jar, &mut h)
                .into_iter()
                .map(|(c, a)| (c, said(a, Some(status))))
                .collect();
            assert!(!answers.is_empty(), "{what}: the request went");
            give(&mut h, answers);
            settle_box(&b, &jar, &mut h);
            open_new_project_named(&b, &jar, &mut h, how, LOSING);
            wrong.extend(off_for_good(&b, &jar, &mut h, LOSING, &what));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The box refuses a request the page could not refuse for itself (a name
/// taken by a project made behind its back; a file that is no project): the
/// page asked, so the change is still off, and still held until it is
/// discarded, with the same project open and nothing written. A taken name
/// the page already knows is refused by the page before anything is asked
/// (`on_a_box_a_rename_the_page_can_refuse_asks_nothing_and_changes_nothing`).
#[test]
fn on_a_box_a_refused_request_still_leaves_the_change_off_until_discarded() {
    use crate::instruct_tests::LAMP;
    let mut wrong = Vec::new();
    for how in ["rename", "replace"] {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = box_held_named(&b, &jar, LOSING);
        // Made on the box behind the page's back: its list does not have it.
        let made = PReq::json(
            crate::box_projects::PCall::Create {
                name: "stranger".into(),
                starter: false,
            },
            "POST",
            "/api/projects".into(),
            &serde_json::json!({ "name": "stranger" }),
        );
        assert_eq!(b.send(&jar, &made).status, 201, "setup: made behind the page");
        let _ = LAMP;
        h.app.chrome.show_code();
        match how {
            "rename" => h.bv().projects.rename(LOSING, "stranger"),
            _ => h
                .bv()
                .projects
                .upload(&format!("{LOSING}.zip"), b"not a zip".to_vec(), true),
        }
        let answers = carry_out(&b, &jar, &mut h);
        assert!(
            answers.iter().all(|(_, a)| !(200..300).contains(&a.status)),
            "{how}: setup: the box refused: {:?}",
            answers.iter().map(|(_, a)| a.status).collect::<Vec<_>>()
        );
        give(&mut h, answers);
        settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        assert_eq!(
            h.bv().projects.open.as_ref().map(|o| o.name.as_str()),
            Some(LOSING)
        );
        wrong.extend(off_for_good(&b, &jar, &mut h, LOSING, how));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A plain upload of a zip whose name is taken gets a 409 and is no act on
/// the project: the held change still works and Apply writes it.
#[test]
fn on_a_box_a_plain_upload_that_gets_a_409_leaves_the_held_change_working() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _, inverted) = box_held(&b, &jar);
    h.bv().projects.upload("line.zip", zip_named(LAMP), false);
    let answers = carry_out(&b, &jar, &mut h);
    assert_eq!(answers[0].1.status, 409, "setup: the name is taken");
    give(&mut h, answers);
    settle_box(&b, &jar, &mut h);
    h.wait(0.2);
    h.apply_by_arrow();
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "{:?}", h.bv().instruct.outcome);
    assert_eq!(on_box(&b, "line", "main.st"), inverted, "Apply wrote it");
}

/// Two plain uploads of `line.zip` go out together (two files dropped), the
/// first 409 offers Replace and the engineer presses it while the second
/// plain upload's 409 is still on its way. The replies then arrive: the
/// second's 409, then the Replace's success. The change held for the
/// project is off for good: not written, not drawn, discardable.
#[test]
fn on_a_box_replace_pressed_while_a_plain_upload_is_still_waiting_leaves_the_change_off() {
    use crate::instruct_tests::LAMP;
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = box_held_named(&b, &jar, LOSING);
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    let name = format!("{LOSING}.zip");
    h.bv().projects.upload(&name, zip_named(LAMP), false);
    h.bv().projects.upload(&name, zip_named(LAMP), false);
    let mut plain = carry_out(&b, &jar, &mut h);
    assert_eq!(plain.len(), 2, "setup: two plain uploads");
    assert!(
        plain.iter().all(|(_, a)| a.status == 409),
        "setup: both refused as taken"
    );
    let second = plain.pop().unwrap();
    give(&mut h, plain);
    assert!(
        h.bv().projects.replace_offered(),
        "setup: the first 409 offers Replace"
    );
    h.press("replace");
    let replace = carry_out(&b, &jar, &mut h);
    assert_eq!(replace.len(), 1, "setup: Replace went out");
    assert!(
        (200..300).contains(&replace[0].1.status),
        "setup: the box replaced it"
    );
    give(&mut h, vec![second]);
    give(&mut h, replace);
    settle_box(&b, &jar, &mut h);
    open_project_named(&b, &jar, &mut h, LOSING);
    h.app.chrome.show_code();
    h.wait(0.3);
    let wrong = off_for_good(&b, &jar, &mut h, LOSING, "crossed upload replies");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The page on project `LOSING` (`LAMP`), "invert the lamp" sent and not
/// answered yet. The reply to what the page asked later, and the answer, are
/// the test's to give.
fn box_running(b: &Bench, jar: &Jar) -> Harness {
    let mut h = sheet_page(b, jar, crate::instruct_tests::LAMP);
    h.bv().projects.rename("line", LOSING);
    settle_box(b, jar, &mut h);
    h.app.chrome.dock(crate::editor::Pane::Claude, true);
    h.wait(0.2);
    if h.app.chrome.rect("agent instruction").is_none() {
        h.press("tab claude");
    }
    send_on_box(b, jar, &mut h);
    h
}

fn send_on_box(b: &Bench, jar: &Jar, h: &mut Harness) {
    h.bv().instruct.draft = "invert the lamp".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    settle_box(b, jar, h);
    assert!(
        h.bv().instruct.busy(),
        "setup: sent: {:?}",
        h.bv().instruct.outcome
    );
}

/// The box's agent answers the last message, and the page takes it in.
fn answer_on_box(b: &Bench, jar: &Jar, h: &mut Harness) {
    use crate::instruct_tests::{LAMP, st};
    box_answer(h, &st(&LAMP.replace("lamp := start;", "lamp := NOT start;")));
    settle_box(b, jar, h);
    h.wait(0.3);
    settle_box(b, jar, h);
}

/// The instruction that was running for the old project ended with nothing
/// held, written or asked again, and the page says it ended; the new
/// project holds what it holds (`text`).
fn run_ended(b: &Bench, h: &mut Harness, what: &str, asked: usize, text: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    if h.bv().instruct.busy() {
        wrong.push(format!("{what}: the instruction is still running"));
    }
    if h.bv().instruct.pending.is_some() {
        wrong.push(format!(
            "{what}: a change was held for the project that took the name"
        ));
    }
    if h.bv().instruct.outcome.is_none() {
        wrong.push(format!("{what}: the page does not say the run ended"));
    }
    if h.bv().chat_sent.len() != asked {
        wrong.push(format!(
            "{what}: the agent was asked again (a retry from the new project)"
        ));
    }
    if on_box(b, LOSING, "main.st") != text {
        wrong.push(format!("{what}: the new project's file was written"));
    }
    wrong
}

/// An instruction running for a project the page then replaced (the name is
/// the same, so nothing else tells) ends: its answer, however and whenever
/// it comes, is never held for or written into the new project, whether the
/// new project holds the same text or another.
#[test]
fn on_a_box_an_instruction_running_in_a_replaced_project_ends_and_holds_nothing() {
    use crate::instruct_tests::{LAMP, st};
    let _ = st;
    let mut all = Vec::new();
    for text in [LAMP, TANK] {
        let mut wrong = Vec::new();
        // The reply is in before the answer.
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = box_running(&b, &jar);
        let asked = h.bv().chat_sent.len();
        h.bv()
            .projects
            .upload(&format!("{LOSING}.zip"), zip_named(text), true);
        settle_box(&b, &jar, &mut h);
        answer_on_box(&b, &jar, &mut h);
        wrong.extend(run_ended(&b, &mut h, "answer after the reply", asked, text));
        // The answer is in before the reply.
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = box_running(&b, &jar);
        let asked = h.bv().chat_sent.len();
        h.bv()
            .projects
            .upload(&format!("{LOSING}.zip"), zip_named(text), true);
        let reply = carry_out(&b, &jar, &mut h);
        answer_on_box(&b, &jar, &mut h);
        give(&mut h, reply);
        settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        wrong.extend(run_ended(&b, &mut h, "answer before the reply", asked, text));
        all.extend(wrong.iter().map(|w| format!("{:?}: {w}", text.lines().next())));
    }
    assert!(all.is_empty(), "{all:#?}");
}

/// With Replace asked and no reply yet, Send is off: nothing goes to the
/// Agent, so nothing can reach the new project, whether Send is pressed a
/// frame after Replace or in the same frame. Once the reply is in and the new
/// project is open, a new instruction in it is held for it as usual.
#[test]
fn on_a_box_an_instruction_cannot_start_while_replace_waits_and_works_after_the_reply() {
    use crate::instruct_tests::{LAMP, st};
    let mut all = Vec::new();
    for text in [LAMP, TANK] {
        for same_frame in [false, true] {
            let what = format!(
                "{:?}, Send {}",
                text.lines().next(),
                if same_frame {
                    "in the frame Replace was asked"
                } else {
                    "a frame after Replace"
                }
            );
            let (b, jar) = (Bench::new(), Jar::default());
            let mut h = sheet_page(&b, &jar, LAMP);
            h.bv().projects.rename("line", LOSING);
            settle_box(&b, &jar, &mut h);
            h.app.chrome.dock(crate::editor::Pane::Claude, true);
            h.wait(0.2);
            if h.app.chrome.rect("agent instruction").is_none() {
                h.press("tab claude");
            }
            let asked = h.bv().chat_sent.len();
            h.bv()
                .projects
                .upload(&format!("{LOSING}.zip"), zip_named(text), true);
            if !same_frame {
                h.frame(vec![]);
            }
            h.bv().instruct.draft = "invert the lamp".into();
            // Typed: the row's one button is Send again.
            h.frame(vec![]);
            h.press("agent send");
            if h.bv().chat_sent.len() != asked || h.bv().instruct.busy() {
                all.push(format!("{what}: an instruction started while Replace waits"));
            }
            let reply = carry_out(&b, &jar, &mut h);
            give(&mut h, reply);
            settle_box(&b, &jar, &mut h);
            open_project_named(&b, &jar, &mut h, LOSING);
            if h.bv().chat_sent.len() != asked || h.bv().instruct.pending.is_some() {
                all.push(format!("{what}: something reached the new project"));
            }
            if on_box(&b, LOSING, "main.st") != text {
                all.push(format!("{what}: the new project's file was written"));
            }
            // After the reply a new instruction in the new project works.
            h.bv().instruct.draft = "invert the lamp".into();
            // Typed: the row's one button is Send again.
            h.frame(vec![]);
            h.press("agent send");
            settle_box(&b, &jar, &mut h);
            let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
            for _ in 0..3 {
                let n = h.bv().chat_sent.len();
                box_answer(&mut h, &st(&inverted));
                settle_box(&b, &jar, &mut h);
                h.wait(0.2);
                if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
                    break;
                }
            }
            if h.bv().chat_sent.len() == asked {
                all.push(format!("{what}: Send did not work after the reply"));
            }
        }
    }
    assert!(all.is_empty(), "{all:#?}");
}

/// The project is deleted and one of the same name uploaded, and both
/// replies reach the page in one frame; then the answer comes. Nothing is
/// held or written.
#[test]
fn on_a_box_a_delete_and_an_upload_answered_together_end_the_running_instruction() {
    use crate::instruct_tests::LAMP;
    let mut all = Vec::new();
    for text in [LAMP, TANK] {
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = box_running(&b, &jar);
        let asked = h.bv().chat_sent.len();
        h.bv().projects.delete(LOSING);
        h.bv()
            .projects
            .upload(&format!("{LOSING}.zip"), zip_named(text), false);
        let both = carry_out(&b, &jar, &mut h);
        assert_eq!(both.len(), 2, "setup: both went");
        give(&mut h, both);
        settle_box(&b, &jar, &mut h);
        answer_on_box(&b, &jar, &mut h);
        let wrong = run_ended(&b, &mut h, "delete and upload", asked, text);
        all.extend(wrong.iter().map(|w| format!("{:?}: {w}", text.lines().next())));
    }
    assert!(all.is_empty(), "{all:#?}");
}

/// The project is renamed and another renamed to its name before the answer
/// comes (each, as a person does it, with the page drawn between).
#[test]
fn on_a_box_a_rename_and_another_project_renamed_to_the_name_end_the_running_instruction() {
    use crate::instruct_tests::LAMP;
    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_running(&b, &jar);
    let asked = h.bv().chat_sent.len();
    h.bv().projects.rename(LOSING, "retired_feeder");
    settle_box(&b, &jar, &mut h);
    make(&b, &jar, &mut h.bv().projects, "stand_in", &[("main.st", LAMP)]);
    h.bv().projects.rename("stand_in", LOSING);
    settle_box(&b, &jar, &mut h);
    open_project_named(&b, &jar, &mut h, LOSING);
    answer_on_box(&b, &jar, &mut h);
    let wrong = run_ended(&b, &mut h, "rename then rename", asked, LAMP);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Replace asked of the project a change is held for, replied as usual: the
/// change is never drawn and never written, with the same text and another,
/// with Show Changes on or off when it was asked.
#[test]
fn on_a_box_replace_with_a_held_change_never_draws_or_writes_it() {
    use crate::instruct_tests::LAMP;
    let mut wrong = Vec::new();
    for text in [LAMP, TANK] {
        for shown in [true, false] {
            let what = format!("replaced with {:?}, shown {shown}", text.lines().next());
            let (b, jar) = (Bench::new(), Jar::default());
            let mut h = box_held_named(&b, &jar, LOSING);
            if shown {
                h.press("agent show changes");
                settle_box(&b, &jar, &mut h);
            }
            h.bv()
                .projects
                .upload(&format!("{LOSING}.zip"), zip_named(text), true);
            settle_box(&b, &jar, &mut h);
            open_project_named(&b, &jar, &mut h, LOSING);
            h.app.chrome.show_code();
            h.wait(0.3);
            let before = on_box(&b, LOSING, "main.st");
            let mut w = off_for_good(&b, &jar, &mut h, LOSING, &what);
            w.retain(|m| {
                !m.contains("Apply wrote the change into") || on_box(&b, LOSING, "main.st") != before
            });
            wrong.extend(w);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// After the loss: Discard clears the marked change, and a new instruction
/// in the new project is held, shown and applied as usual. The marked change
/// is never sent along with an instruction.
#[test]
fn on_a_box_after_discard_a_new_instruction_in_the_new_project_works() {
    use crate::instruct_tests::{LAMP, st};
    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_held_named(&b, &jar, LOSING);
    h.bv()
        .projects
        .upload(&format!("{LOSING}.zip"), zip_named(LAMP), true);
    settle_box(&b, &jar, &mut h);
    open_project_named(&b, &jar, &mut h, LOSING);
    // With the marked change still held, an instruction either is refused or
    // goes without it.
    h.bv().instruct.draft = "turn the horn on".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    settle_box(&b, &jar, &mut h);
    let carried = h
        .bv()
        .chat_sent
        .last()
        .is_some_and(|m| m.body.contains("invert the lamp") || m.body.contains("not applied"));
    assert!(!carried, "the marked change goes into no request");
    if h.bv().instruct.busy() {
        h.press("agent stop");
        settle_box(&b, &jar, &mut h);
    }
    h.press("agent discard");
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "Discard clears it");
    h.bv().instruct.draft = "invert the lamp".into();
    // Typed: the row's one button is Send again.
    h.frame(vec![]);
    h.press("agent send");
    settle_box(&b, &jar, &mut h);
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    for _ in 0..3 {
        let n = h.bv().chat_sent.len();
        box_answer(&mut h, &st(&inverted));
        settle_box(&b, &jar, &mut h);
        h.wait(0.2);
        if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
            break;
        }
    }
    assert!(
        h.bv().instruct.pending.is_some(),
        "held: {:?}",
        h.bv().instruct.outcome
    );
    h.app.chrome.show_code();
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(drawn_on_page(&h, "st proposed"), "shown");
    h.apply_by_arrow();
    settle_box(&b, &jar, &mut h);
    assert_eq!(on_box(&b, LOSING, "main.st"), inverted, "applied");
}

/// A rename or delete of ANOTHER project, and a file imported into the open
/// one, leave the held change alone: it is still held for the project open,
/// and Apply writes it.
#[test]
fn on_a_box_acts_on_another_project_and_an_import_leave_the_held_change_alone() {
    use crate::instruct_tests::LAMP;
    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_held_named(&b, &jar, LOSING);
    make(&b, &jar, &mut h.bv().projects, "bystander", &[("main.st", LAMP)]);
    h.bv().projects.rename("bystander", "bystander_two");
    settle_box(&b, &jar, &mut h);
    h.bv().projects.delete("bystander_two");
    settle_box(&b, &jar, &mut h);
    open_project_named(&b, &jar, &mut h, LOSING);
    h.bv()
        .projects
        .upload("extra.st", b"PROGRAM extra\nEND_PROGRAM\n".to_vec(), false);
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(h.bv().instruct.pending.is_some(), "still held");
    h.app.chrome.show_code();
    h.apply_by_arrow();
    settle_box(&b, &jar, &mut h);
    assert!(h.bv().instruct.pending.is_none(), "{:?}", h.bv().instruct.outcome);
    assert!(
        on_box(&b, LOSING, "main.st").contains("NOT start"),
        "Apply wrote it"
    );
}

/// A request the box never answers (and, for the first, never gets): the
/// change held for the project stays off until it is discarded, nothing is
/// written, and an answer that arrives meanwhile is never held or written.
#[test]
fn on_a_box_a_request_that_never_gets_a_reply_leaves_the_change_off() {
    use crate::instruct_tests::LAMP;
    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_held_named(&b, &jar, LOSING);
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    ask_the_box(&mut h, "delete", LOSING);
    h.frame(vec![]);
    drop(std::mem::take(&mut h.bv().psent));
    let wrong = off_for_good(&b, &jar, &mut h, LOSING, "request without a reply");
    assert!(wrong.is_empty(), "{wrong:#?}");

    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_running(&b, &jar);
    let asked = h.bv().chat_sent.len();
    ask_the_box(&mut h, "replace", LOSING);
    h.frame(vec![]);
    drop(std::mem::take(&mut h.bv().psent));
    answer_on_box(&b, &jar, &mut h);
    let wrong = run_ended(&b, &mut h, "answer while a request has no reply", asked, LAMP);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The page reconnects (its streams fail and open again) while a delete the
/// box has carried out waits for its reply: the change held for the project
/// stays off, and a project of the same name with the same text, made
/// meanwhile, gets nothing written.
#[test]
fn on_a_box_a_reconnect_while_a_request_waits_leaves_the_change_off() {
    use crate::instruct_tests::LAMP;
    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_held_named(&b, &jar, LOSING);
    h.press("agent show changes");
    settle_box(&b, &jar, &mut h);
    ask_the_box(&mut h, "delete", LOSING);
    let reply = carry_out(&b, &jar, &mut h);
    let (ctx, now) = (h.ctx.clone(), h.time);
    h.bv()
        .step_all(&ctx, vec![Msg::Failed(Stream::Values)], vec![], now);
    h.frame(vec![]);
    h.bv()
        .step_all(&ctx, vec![Msg::Opened(Stream::Values)], vec![], now + 1.0);
    h.frame(vec![]);
    make(&b, &jar, &mut h.bv().projects, LOSING, &[("main.st", LAMP)]);
    h.bv().projects.open_file("main.st");
    settle_box(&b, &jar, &mut h);
    h.app.chrome.show_code();
    h.wait(0.3);
    let wrong = off_for_good(&b, &jar, &mut h, LOSING, "reconnect, reply still out");
    assert!(wrong.is_empty(), "{wrong:#?}");
    give(&mut h, reply);
}

/// A rename the page can refuse for itself (to the name the project has, as
/// the dialog's Enter sends it, or to a name the page already knows is
/// taken) is refused before anything is asked: no request goes to the box,
/// the change held for the project keeps working (Apply writes it), and an
/// instruction running for it keeps running and is held when it is answered.
#[test]
fn on_a_box_a_rename_the_page_can_refuse_asks_nothing_and_changes_nothing() {
    use crate::instruct_tests::{LAMP, st};
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    let mut wrong = Vec::new();
    for to in ["same", "taken"] {
        let (b, jar) = (Bench::new(), Jar::default());
        // A change held, and the rename refused: Apply still writes it.
        let mut h = box_held_named(&b, &jar, LOSING);
        make(&b, &jar, &mut h.bv().projects, "taken_name", &[("main.st", LAMP)]);
        open_project_named(&b, &jar, &mut h, LOSING);
        h.app.chrome.show_code();
        h.wait(0.3);
        let target = if to == "same" { LOSING } else { "taken_name" };
        h.bv().projects.rename(LOSING, target);
        let asked = carry_out(&b, &jar, &mut h);
        if asked.iter().any(|(c, _)| format!("{c:?}").starts_with("Rename")) {
            wrong.push(format!(
                "{to}: the page asked the box to rename ({} request(s) went)",
                asked.len()
            ));
        }
        give(&mut h, asked);
        settle_box(&b, &jar, &mut h);
        h.apply_by_arrow();
        settle_box(&b, &jar, &mut h);
        if on_box(&b, LOSING, "main.st") != inverted {
            wrong.push(format!(
                "{to}: the held change does not apply after the refused rename"
            ));
        }
        // An instruction running, the rename refused: it keeps running.
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = box_running(&b, &jar);
        make(&b, &jar, &mut h.bv().projects, "taken_name", &[("main.st", LAMP)]);
        open_project_named(&b, &jar, &mut h, LOSING);
        if !h.bv().instruct.busy() {
            // The project switch of the setup ended it: start it again.
            send_on_box(&b, &jar, &mut h);
        }
        h.bv().projects.rename(LOSING, target);
        let asked = carry_out(&b, &jar, &mut h);
        if asked.iter().any(|(c, _)| format!("{c:?}").starts_with("Rename")) {
            wrong.push(format!(
                "{to}, running: the page asked the box to rename ({} request(s) went)",
                asked.len()
            ));
        }
        give(&mut h, asked);
        settle_box(&b, &jar, &mut h);
        if !h.bv().instruct.busy() {
            wrong.push(format!("{to}: the running instruction ended"));
        }
        for _ in 0..3 {
            let n = h.bv().chat_sent.len();
            box_answer(&mut h, &st(&inverted));
            settle_box(&b, &jar, &mut h);
            h.wait(0.2);
            if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
                break;
            }
        }
        if h.bv().instruct.pending.is_none() {
            wrong.push(format!(
                "{to}: the answer was not held: {:?}",
                h.bv().instruct.outcome
            ));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A rename to a name the box cannot accept (not a project name: spaces,
/// a leading dash, too long, empty) is refused by the page before anything
/// is asked, with a note saying why: no rename goes out, the held change
/// still applies, and an instruction running keeps running and its answer is
/// held. Today the box answers 400 and the change becomes discard-only.
#[test]
fn on_a_box_a_rename_to_a_name_the_box_cannot_accept_asks_nothing_and_changes_nothing() {
    use crate::instruct_tests::{LAMP, st};
    let inverted = LAMP.replace("lamp := start;", "lamp := NOT start;");
    let long = "a".repeat(60);
    let mut wrong = Vec::new();
    for to in ["bad name!", "-dash", long.as_str(), "", "UPPER", "dot.name"] {
        assert!(
            !helmsman_project::project_name(to),
            "setup: {to:?} is not a project name"
        );
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = box_held_named(&b, &jar, LOSING);
        h.app.chrome.show_code();
        h.wait(0.3);
        h.bv().projects.rename(LOSING, to);
        let asked = carry_out(&b, &jar, &mut h);
        if asked.iter().any(|(c, _)| format!("{c:?}").starts_with("Rename")) {
            wrong.push(format!("{to:?}: a rename went to the box"));
        }
        give(&mut h, asked);
        settle_box(&b, &jar, &mut h);
        if h.bv().projects.notice.as_ref().is_none_or(|n| n.0.is_empty()) {
            wrong.push(format!("{to:?}: the page says nothing about why"));
        }
        h.apply_by_arrow();
        settle_box(&b, &jar, &mut h);
        if on_box(&b, LOSING, "main.st") != inverted {
            wrong.push(format!("{to:?}: the held change does not apply afterwards"));
        }
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = box_running(&b, &jar);
        h.bv().projects.rename(LOSING, to);
        let asked = carry_out(&b, &jar, &mut h);
        if asked.iter().any(|(c, _)| format!("{c:?}").starts_with("Rename")) {
            wrong.push(format!("{to:?}, running: a rename went to the box"));
        }
        give(&mut h, asked);
        settle_box(&b, &jar, &mut h);
        if !h.bv().instruct.busy() {
            wrong.push(format!("{to:?}: the running instruction ended"));
        }
        for _ in 0..3 {
            let n = h.bv().chat_sent.len();
            box_answer(&mut h, &st(&inverted));
            settle_box(&b, &jar, &mut h);
            h.wait(0.2);
            if !h.bv().instruct.busy() || h.bv().chat_sent.len() == n {
                break;
            }
        }
        if h.bv().instruct.pending.is_none() {
            wrong.push(format!("{to:?}: the answer was not held"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// While a rename, a delete or a Replace of a project's name has no reply,
/// Send is off for that project with a reason the engineer can read, and no
/// request goes to the Agent. Once the reply is in, Send works again.
#[test]
fn on_a_box_send_is_off_while_an_act_on_its_project_waits_for_a_reply() {
    let mut wrong = Vec::new();
    for how in ["rename", "delete", "replace"] {
        let (b, jar) = (Bench::new(), Jar::default());
        let mut h = sheet_page(&b, &jar, crate::instruct_tests::LAMP);
        h.bv().projects.rename("line", LOSING);
        settle_box(&b, &jar, &mut h);
        h.app.chrome.dock(crate::editor::Pane::Claude, true);
        h.wait(0.2);
        if h.app.chrome.rect("agent instruction").is_none() {
            h.press("tab claude");
        }
        ask_the_box(&mut h, how, LOSING);
        h.frame(vec![]);
        let asked = h.bv().chat_sent.len();
        h.bv().instruct.draft = "invert the lamp".into();
        h.frame(vec![]);
        let why = h.bv().instruct.refusal();
        match &why {
            None => wrong.push(format!("{how}: Send is on while the request has no reply")),
            Some(w) => {
                let low = w.to_lowercase();
                if low.contains("agent") || low.contains("generation") {
                    wrong.push(format!("{how}: the reason is not for the engineer: {w:?}"));
                }
            }
        }
        h.press("agent send");
        settle_box(&b, &jar, &mut h);
        if h.bv().chat_sent.len() != asked {
            wrong.push(format!("{how}: a request went to the Agent while the act waits"));
        }
        // The reply arrives (the box did it): Send is back, when a project is open.
        if how != "delete" {
            if how == "replace" {
                open_project_named(&b, &jar, &mut h, LOSING);
            }
            h.bv().instruct.draft = "invert the lamp".into();
            // Typed: the row's one button is Send again.
            h.frame(vec![]);
            h.press("agent send");
            settle_box(&b, &jar, &mut h);
            if h.bv().chat_sent.len() == asked {
                wrong.push(format!("{how}: Send did not come back after the reply"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// After a plain upload raised the name with no request asked (the box had
/// lost the project behind the page's back and took the upload as new), the
/// change held for it is discard-only, and its tip does not name a request
/// the page asked long before (here the rename that gave the project its
/// name), nor claim a request at all.
#[test]
fn on_a_box_a_raised_name_does_not_blame_an_earlier_request() {
    use crate::instruct_tests::LAMP;
    let (b, jar) = (Bench::new(), Jar::default());
    let mut h = box_held_named(&b, &jar, LOSING);
    // The box loses the project behind the page's back.
    let gone = PReq::delete(
        crate::box_projects::PCall::Delete(LOSING.into()),
        format!("/api/projects/{LOSING}"),
    );
    assert!(
        (200..300).contains(&b.send(&jar, &gone).status),
        "setup: deleted on the box"
    );
    h.bv()
        .projects
        .upload(&format!("{LOSING}.zip"), zip_named(LAMP), false);
    settle_box(&b, &jar, &mut h);
    open_project_named(&b, &jar, &mut h, LOSING);
    h.app.chrome.show_code();
    h.wait(0.3);
    assert!(drawn_on_page(&h, "agent apply"), "setup: Apply is on the page");
    let tip = box_tip_of(&mut h, "agent apply").to_lowercase();
    assert!(!tip.is_empty(), "Apply has a tip");
    assert!(
        !tip.contains("rename") && !tip.contains("asked to") && !tip.contains("line to"),
        "the tip names a request the page did not ask: {tip:?}"
    );
    assert!(
        tip.contains("discard"),
        "it says the change can only be discarded: {tip:?}"
    );
    let before = on_box(&b, LOSING, "main.st");
    h.press("agent apply");
    settle_box(&b, &jar, &mut h);
    assert_eq!(on_box(&b, LOSING, "main.st"), before, "nothing written");
}

/// One way to ask for a deploy on the page.
type OpenSheet = fn(&mut Harness);

/// Deploy on a box never deploys from the arrow, the File menu, a file's
/// menu or Ctrl Shift Enter: each opens "What changes on the machine",
/// with the per-file diff, the counts, the outputs, the check, the tier
/// and the replay; Cancel there changes nothing.
#[test]
fn every_way_to_deploy_on_a_box_opens_the_sheet_and_sends_no_deploy() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = sheet_page(&b, &jar, MAIN);
    let ran = b.json("/api/running");
    let ways: [(&str, OpenSheet); 4] = [
        ("the arrow", |h| h.press("code deploy")),
        ("File › Deploy", |h| {
            h.press("bar file");
            h.press("file deploy");
        }),
        ("a file's menu", |h| {
            h.app.chrome.show_files();
            h.wait(0.3);
            h.right_click(h.rect("file main.st").center());
            h.press("menu deploy");
        }),
        ("Ctrl Shift Enter", |h| {
            h.chord(Modifiers::COMMAND.plus(Modifiers::SHIFT), egui::Key::Enter);
        }),
    ];
    for (way, open) in ways {
        h.app.chrome.show_code();
        h.wait(0.3);
        open(&mut h);
        let sent = settle_box(&b, &jar, &mut h);
        h.wait(0.3);
        assert_eq!(deploys(&sent), 0, "{way}: no deploy: {sent:?}");
        assert!(
            h.app.chrome.rect("deploy sheet").is_some(),
            "{way}: the sheet is up"
        );
        assert!(h.drew("What changes on the machine"), "{way}: its title");
        for k in [
            "deploy sheet deploy",
            "deploy sheet cancel",
            "deploy sheet counts",
            "deploy sheet outputs",
            "deploy sheet check",
            "deploy sheet tier",
            "deploy sheet replay",
            "deploy sheet diff main.st",
        ] {
            assert!(h.app.chrome.rect(k).is_some(), "{way}: {k} on the sheet");
        }
        h.press("deploy sheet cancel");
        let sent = settle_box(&b, &jar, &mut h);
        h.frame(vec![]);
        assert_eq!(deploys(&sent), 0, "{way}: Cancel deploys nothing: {sent:?}");
        assert!(
            h.app.chrome.rect("deploy sheet").is_none(),
            "{way}: Cancel shuts it"
        );
        assert_eq!(b.json("/api/running"), ran, "{way}: the box runs what it ran");
    }
}

/// Cancel changes nothing however early: pressed before the box has said
/// what it runs, while the check is out, and while the replay is out, no
/// deploy follows when the answers come back.
#[test]
fn cancel_while_the_check_or_the_replay_is_out_sends_no_deploy() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = sheet_page(&b, &jar, MAIN);
    let ran = b.json("/api/running");
    for wait_for in [None, Some("/check"), Some("/replay")] {
        h.press("code deploy");
        // Carry out what the page asks until `wait_for` is asked, and
        // leave that unanswered.
        let mut seen = Vec::new();
        if let Some(what) = wait_for {
            let mut asked = false;
            for _ in 0..40 {
                h.frame(vec![]);
                if h.bv().psent.iter().any(|q| q.url.ends_with(what)) {
                    asked = true;
                    break;
                }
                let (ctx, now) = (h.ctx.clone(), h.time);
                seen.extend(h.bv().psent.iter().cloned());
                pump(&b, &jar, h.bv(), &ctx, now);
            }
            assert!(asked, "{what} was asked: {seen:?}");
        }
        h.frame(vec![]);
        assert!(
            h.app.chrome.rect("deploy sheet cancel").is_some(),
            "{wait_for:?}: Cancel is there while it waits"
        );
        h.press("deploy sheet cancel");
        seen.extend(settle_box(&b, &jar, &mut h));
        h.wait(0.3);
        seen.extend(settle_box(&b, &jar, &mut h));
        assert_eq!(deploys(&seen), 0, "{wait_for:?}: no deploy: {seen:?}");
        assert!(h.app.chrome.rect("deploy sheet").is_none(), "{wait_for:?}: shut");
        assert_eq!(
            b.json("/api/running"),
            ran,
            "{wait_for:?}: the box runs what it ran"
        );
    }
}

/// Deploy on the sheet sends one deploy, a double click no more; then the
/// box runs this program, and the sheet opened again says so and has
/// Deploy off.
#[test]
fn deploy_on_the_sheet_sends_one_deploy_and_then_the_box_already_runs_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = sheet_page(&b, &jar, MAIN);
    h.press("code deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("deploy sheet same").is_none(),
        "it differs from what runs"
    );
    let at = h.rect("deploy sheet deploy").center();
    h.click(at);
    h.click(at);
    let sent = settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let sent = [sent, settle_box(&b, &jar, &mut h)].concat();
    assert_eq!(deploys(&sent), 1, "one deploy: {sent:?}");
    assert!(
        matches!(h.bv().projects.deploy, Deploy::Done(_)),
        "{:?}",
        h.bv().projects.deploy
    );
    assert!(h.app.chrome.rect("deploy sheet").is_none(), "the sheet is shut");

    // Opened again with nothing changed: the box already runs this.
    h.press("code deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(h.app.chrome.rect("deploy sheet same").is_some(), "it says so");
    assert!(h.drew("already runs this program"), "in the spec's words");
    if let Some(r) = h.app.chrome.rect("deploy sheet deploy") {
        h.click(r.center());
    }
    let sent = settle_box(&b, &jar, &mut h);
    assert_eq!(deploys(&sent), 0, "Deploy is off: {sent:?}");
}

/// The same in one file: the box runs `lamp := start;`, the project
/// inverts it.
#[test]
fn the_sheet_names_an_output_inverted_in_a_one_file_program() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = sheet_page(&b, &jar, &SOURCE.replace("lamp := start;", "lamp := NOT start;"));
    h.press("code deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let counts = text_in(&h, "deploy sheet counts");
    let outputs = text_in(&h, "deploy sheet outputs");
    assert!(
        outputs.to_ascii_uppercase().contains("LAMP"),
        "the inverted lamp is named: {outputs:?} ({counts:?})"
    );
    assert!(
        h.app.chrome.rect("deploy sheet diagram").is_some(),
        "its diagram diff"
    );
    h.press("deploy sheet deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    settle_box(&b, &jar, &mut h);
    // A comment alone changes no output's logic.
    let commented = SOURCE.replace("lamp := start;", "lamp := NOT start; (* inverted *)");
    h.bv().projects.current_mut().unwrap().text.clone_from(&commented);
    h.frame(vec![]);
    h.press("code deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("deploy sheet same").is_none(),
        "the file differs"
    );
    assert!(
        h.app.chrome.rect("deploy sheet diff main.st").is_some(),
        "its diff"
    );
    let outputs = h
        .app
        .chrome
        .rect("deploy sheet outputs")
        .map(|_| text_in(&h, "deploy sheet outputs"))
        .unwrap_or_default();
    assert!(
        !outputs.to_ascii_uppercase().contains("LAMP"),
        "a comment switches no output: {outputs:?}"
    );
}

/// The sheet names every output whose logic changes against what the box
/// runs (here the lamp latched by a block from another file), and no
/// output whose logic does not.
#[test]
fn the_sheet_names_the_outputs_whose_logic_changes() {
    let b = Bench::new();
    let jar = Jar::default();
    // The box runs `lamp := start;`; MAIN latches the lamp.
    let mut h = sheet_page(&b, &jar, MAIN);
    h.press("code deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    let outputs = text_in(&h, "deploy sheet outputs");
    let counts = text_in(&h, "deploy sheet counts");
    assert!(
        outputs.to_ascii_uppercase().contains("LAMP"),
        "the latched lamp is named: {outputs:?} ({counts:?})"
    );
    assert!(
        h.app.chrome.rect("deploy sheet diagram").is_some(),
        "its diagram diff"
    );
    h.press("deploy sheet deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    settle_box(&b, &jar, &mut h);
    // A comment alone changes no output's logic.
    let commented = MAIN.replace("lamp := l.q;", "lamp := l.q; (* the latch *)");
    h.bv().projects.current_mut().unwrap().text.clone_from(&commented);
    h.frame(vec![]);
    h.press("code deploy");
    settle_box(&b, &jar, &mut h);
    h.wait(0.3);
    assert!(
        h.app.chrome.rect("deploy sheet same").is_none(),
        "the file differs"
    );
    assert!(
        h.app.chrome.rect("deploy sheet diff main.st").is_some(),
        "its diff"
    );
    let outputs = h
        .app
        .chrome
        .rect("deploy sheet outputs")
        .map(|_| text_in(&h, "deploy sheet outputs"))
        .unwrap_or_default();
    assert!(
        !outputs.to_ascii_uppercase().contains("LAMP"),
        "a comment switches no output: {outputs:?}"
    );
}

// ---- the project's names on a Skipper's page (Nick, 2026-11-29) ----
//
// From a screen recording: a page this box served edited a new project
// `first_time` (no io.map) and watched a Skipper running `drive` (the
// MDrive, eight points), `iologik_e1213` (one point) and a `sim` group,
// which the Devices tab showed. Renaming `drive` to `motor` made io.map
// with `motor` alone and no points; the E1213 added as `IO` with DI-00
// named `light_switch` was refused on Deploy ("the same channel"), and
// the deploy wrote the Skipper's names back into io.map. The contract:
// A. the first edit starts from what is shown; B. the project's names
// survive a deploy and an Apply; C. the project's name wins on the same
// device or channel in the map sent; D. a device the library knows by
// its identity offers its points; (E, the point rows' pencil, is in
// ui_tests/device_rename.rs).

mod skipper_names {
    use super::*;
    use crate::skipper_map_tests::{DRIVE_POINTS, lines_of, recorded, renamed};

    const E1213_PROFILE: &str = include_str!("../../../docs/devices/moxa-iologik-e1213.device");
    const MDRIVE_PROFILE: &str = include_str!("../../../docs/devices/novanta-mdrive.device");

    /// The program of `first_time` in the recording's last state.
    const FIRST: &str = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := light_switch;\nEND_PROGRAM\n";

    const MOTOR_LINE: &str = "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20";
    const DRIVE_LINE: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20";
    const SKIPPER_E1213_LINE: &str =
        "device iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100";
    const SKIPPER_DI_00: &str = "in iologik_e1213_di_00 bool iologik_e1213 di:0";

    /// `first_time` open on a page this box served, signed in as an
    /// engineer, watching the recording's Skipper, the Devices tab up.
    fn skippers_page(b: &Bench, jar: &Jar, files: &[(&str, &str)]) -> Harness {
        let mut v = page(b, jar, Some(("alice", ALICE)));
        make(b, jar, &mut v.projects, "first_time", files);
        v.watches_node = true;
        // As the Skipper's `GET /api/io_map` leaves it.
        v.state.io_map = Some(recorded());
        v.state.io_map_node = true;
        let session = v.session.clone();
        let mut h = Harness::new(v, session);
        h.press("pane devices");
        h.wait(0.3);
        h
    }

    /// What the page asks of the box, answered, until it asks nothing
    /// more. A call to the watched Skipper is not the box's: dropped.
    fn quiet(b: &Bench, jar: &Jar, h: &mut Harness) {
        for _ in 0..30 {
            let reqs: Vec<PReq> = h.sent().into_iter().filter(|q| !q.call.on_node()).collect();
            if reqs.is_empty() {
                h.wait(0.2);
                return;
            }
            deliver(b, jar, &mut h.bv().projects, reqs);
        }
        panic!("the page never went quiet");
    }

    /// The project's io.map as the page holds it.
    fn io_map(h: &mut Harness) -> Option<String> {
        h.bv()
            .projects
            .open
            .as_ref()
            .and_then(|o| o.bufs.get(helmsman_project::IO_MAP))
            .map(|b| b.text.clone())
    }

    #[track_caller]
    fn has_line(map: &str, want: &str) {
        assert!(
            lines_of(map).iter().any(|l| l == want),
            "no `{want}` in io.map:\n{map}"
        );
    }

    /// No device line or point names `name` as its name or its device.
    #[track_caller]
    fn names_nothing(map: &str, name: &str) {
        for l in lines_of(map) {
            let w: Vec<&str> = l.split(' ').collect();
            let named = match w.first() {
                Some(&"device") => w.get(1) == Some(&name),
                Some(&"in" | &"out") => w.get(1) == Some(&name) || w.get(3) == Some(&name),
                _ => false,
            };
            assert!(!named, "`{l}` names {name}:\n{map}");
        }
    }

    /// Selects what `field` holds and types `text` over it.
    fn type_over(h: &mut Harness, field: &str, text: &str) {
        h.press(field);
        h.frame(vec![Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        h.frame(vec![Event::Text(text.into())]);
        h.wait(0.2);
    }

    fn rename_device(h: &mut Harness, from: &str, to: &str) {
        h.press(&format!("edit device {from}"));
        h.wait(0.3);
        assert!(
            h.app.chrome.rect("device form").is_some(),
            "Edit opens {from}'s form"
        );
        type_over(h, "device name", to);
        h.press("device ok");
        h.wait(0.3);
        assert!(
            h.app.chrome.rect("device form").is_none(),
            "the form closed: {:?}",
            h.bv().devices_ui.adding.as_ref().map(|d| &d.error)
        );
    }

    /// Everything the Skipper's list has, the drive under `drive_as`
    /// with `points` (the eight, as edited), the rest as shown.
    #[track_caller]
    fn the_shown_map_with(map: &str, drive_as: &str, points: &[String]) {
        assert_eq!(helmsman_project::iomap::skim(map).odd, 0, "{map}");
        has_line(map, &DRIVE_LINE.replace(" drive ", &format!(" {drive_as} ")));
        for p in points {
            has_line(map, p);
        }
        has_line(map, SKIPPER_E1213_LINE);
        // Nick 2026-11-29 (as on 2026-11-25): a new project does not inherit
        // another program's placeholders, so the Skipper's `sim` group and
        // its header are not copied.
        names_nothing(map, "start");
        names_nothing(map, "running");
        assert!(
            !lines_of(map).iter().any(|l| l.split(' ').nth(3) == Some("sim")),
            "no sim point of the Skipper's in the new io.map:\n{map}"
        );
        assert!(
            !map.contains(crate::placeholders::HEADER),
            "no placeholder header:\n{map}"
        );
        if drive_as != "drive" {
            names_nothing(map, "drive");
        }
    }

    fn drive_points(dev: &str) -> Vec<String> {
        DRIVE_POINTS
            .iter()
            .map(|(dir, name, ty, at)| format!("{dir} {name} {ty} {dev} {at}"))
            .collect()
    }

    /// A: the recording's first edit. The tab showed the Skipper's list;
    /// renaming `drive` makes io.map from that list with the rename:
    /// `motor` and its eight points, the E1213 and its point, the `sim`
    /// group.
    #[test]
    fn the_first_rename_on_a_skippers_map_makes_io_map_from_the_map_shown() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(&b, &jar, &[("main.st", FIRST)]);
        assert_eq!(io_map(&mut h), None, "a new project, no io.map yet");
        assert!(
            h.app.chrome.rect("edit device drive").is_some(),
            "the Skipper's drive is shown"
        );
        rename_device(&mut h, "drive", "motor");
        quiet(&b, &jar, &mut h);
        let map = io_map(&mut h).expect("the rename made io.map");
        the_shown_map_with(&map, "motor", &drive_points("motor"));
        has_line(&map, SKIPPER_DI_00);
        for k in [
            "device motor",
            "point enabled",
            "point slew",
            "device iologik_e1213",
            "point iologik_e1213_di_00",
        ] {
            assert!(h.app.chrome.rect(k).is_some(), "the tab shows {k}");
        }
        assert!(h.app.chrome.rect("device drive").is_none());
        // On the box as well: the first edit saved it.
        let on_box = b.json("/api/projects/first_time/files/io.map");
        let t = on_box["text"]
            .as_str()
            .unwrap_or_else(|| panic!("io.map was not saved on the box: {on_box}"));
        the_shown_map_with(t, "motor", &drive_points("motor"));
    }

    /// A, with a name typed with a space: saved with `_`, the eight
    /// points under it.
    #[test]
    fn the_first_rename_to_a_name_with_a_space_saves_it_with_an_underscore() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(&b, &jar, &[("main.st", FIRST)]);
        rename_device(&mut h, "drive", "my motor");
        quiet(&b, &jar, &mut h);
        let map = io_map(&mut h).expect("the rename made io.map");
        assert!(!map.contains("my motor"), "{map}");
        the_shown_map_with(&map, "my_motor", &drive_points("my_motor"));
    }

    /// A, a point renamed first (its row's menu): io.map is the shown
    /// map with the rename.
    #[test]
    fn a_first_point_rename_on_a_skippers_map_starts_from_the_map_shown() {
        {
            let b = Bench::new();
            let jar = Jar::default();
            let mut h = skippers_page(&b, &jar, &[("main.st", FIRST)]);
            h.right_click(h.rect("point moving").center());
            h.press("menu rename point");
            h.wait(0.2);
            assert!(h.app.chrome.rect("rename form").is_some());
            type_over(&mut h, "rename name", "running_now");
            h.press("rename ok");
            h.wait(0.3);
            quiet(&b, &jar, &mut h);
            let map = io_map(&mut h).expect("the rename made io.map");
            let points: Vec<String> = drive_points("drive")
                .into_iter()
                .map(|p| p.replace(" moving ", " running_now "))
                .collect();
            the_shown_map_with(&map, "drive", &points);
            has_line(&map, SKIPPER_DI_00);
            names_nothing(&map, "moving");
        }
    }

    /// A, a point removed first: io.map is the shown map without it.
    #[test]
    fn a_first_point_removal_on_a_skippers_map_starts_from_the_map_shown() {
        {
            let b = Bench::new();
            let jar = Jar::default();
            let mut h = skippers_page(&b, &jar, &[("main.st", FIRST)]);
            h.right_click(h.rect("point position").center());
            h.press("menu remove point");
            h.wait(0.2);
            h.press("remove io ok");
            h.wait(0.3);
            quiet(&b, &jar, &mut h);
            let map = io_map(&mut h).expect("the removal made io.map");
            let points: Vec<String> = drive_points("drive")
                .into_iter()
                .filter(|p| !p.contains(" position "))
                .collect();
            the_shown_map_with(&map, "drive", &points);
            has_line(&map, SKIPPER_DI_00);
            names_nothing(&map, "position");
        }
    }

    /// A, a point added first (to the Skipper's E1213): io.map is the
    /// shown map with it.
    #[test]
    fn a_first_point_added_on_a_skippers_map_starts_from_the_map_shown() {
        {
            let b = Bench::new();
            let jar = Jar::default();
            let mut h = skippers_page(&b, &jar, &[("main.st", FIRST)]);
            h.press("add io iologik_e1213");
            h.wait(0.3);
            h.press("io add DI1");
            h.wait(0.3);
            h.press("io done");
            h.wait(0.3);
            quiet(&b, &jar, &mut h);
            let map = io_map(&mut h).expect("the add made io.map");
            the_shown_map_with(&map, "drive", &drive_points("drive"));
            has_line(&map, SKIPPER_DI_00);
            assert_eq!(
                lines_of(&map)
                    .iter()
                    .filter(|l| l.starts_with("in ") && l.split(' ').nth(3) == Some("iologik_e1213"))
                    .count(),
                2,
                "DI-00 and the one added: {map}"
            );
        }
    }

    /// A, a device added from the tab: io.map is the shown map with it.
    #[test]
    fn a_first_device_added_on_a_skippers_map_keeps_the_map_shown() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(&b, &jar, &[("main.st", FIRST)]);
        h.right_click(h.rect("devices blank").center());
        h.press("menu new device");
        h.wait(0.2);
        assert!(h.app.chrome.rect("device form").is_some());
        type_over(&mut h, "device name", "IO");
        h.press("device modbus-tcp");
        h.wait(0.2);
        type_over(&mut h, "device endpoint", "192.168.33.70");
        h.press("device ok");
        h.wait(0.3);
        assert!(
            h.app.chrome.rect("device form").is_none(),
            "{:?}",
            h.bv().devices_ui.adding.as_ref().map(|d| &d.error)
        );
        quiet(&b, &jar, &mut h);
        let map = io_map(&mut h).expect("the new device made io.map");
        the_shown_map_with(&map, "drive", &drive_points("drive"));
        has_line(&map, SKIPPER_DI_00);
        assert!(
            lines_of(&map)
                .iter()
                .any(|l| l.starts_with("device IO modbus-tcp 192.168.33.70")),
            "{map}"
        );
    }

    /// io.map there but empty is the user's: the tab does not show the
    /// Skipper's devices as the project's, and a deploy does not fill it
    /// with them.
    #[test]
    fn an_empty_io_map_stays_the_users_and_is_not_filled_from_the_skipper() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(&b, &jar, &[("main.st", FIRST), (helmsman_project::IO_MAP, "")]);
        assert!(
            h.app.chrome.rect("edit device drive").is_none(),
            "the project's map is shown"
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let _ = to_the_skipper(&b, &jar, p);
        let map = io_map(&mut h).unwrap_or_default();
        assert!(
            !lines_of(&map).iter().any(|l| l.starts_with("device ")),
            "no device of the Skipper's in the user's io.map:\n{map}"
        );
        names_nothing(&map, "iologik_e1213_di_00");
        names_nothing(&map, "enabled");
    }

    /// A deploy run against the real box until its first call to the
    /// Skipper (returned) or until it stops (`None`).
    fn to_the_skipper(b: &Bench, jar: &Jar, p: &mut BoxProjects) -> Option<PReq> {
        p.deploy();
        on_to_the_skipper(b, jar, p)
    }

    /// A deploy under way, carried on as [`to_the_skipper`]. Each read of
    /// the Skipper's list (`GET /api/io_map`) is answered as a Skipper
    /// whose list is still `p.node_map` answers it, and the first write
    /// must come after such a read (dev R1, 2026-11-30: a write goes only
    /// on a read it compared): the first other call to the Skipper is
    /// returned.
    pub(super) fn on_to_the_skipper(b: &Bench, jar: &Jar, p: &mut BoxProjects) -> Option<PReq> {
        let mut read = false;
        for _ in 0..40 {
            let reqs = p.poll();
            if reqs.is_empty() {
                return None;
            }
            for q in reqs {
                if skippers_read_answered(p, &q) {
                    read = true;
                    continue;
                }
                if q.call.on_node() {
                    assert!(
                        read,
                        "a write to the Skipper with no read of its list before it: {q:?}"
                    );
                    return Some(q);
                }
                let a = b.send(jar, &q);
                p.answer(q.call, &a);
            }
        }
        panic!("the deploy never stopped: {:?}", p.deploy);
    }

    /// When `q` is a read of the Skipper's list (`GET /api/io_map`), it
    /// answered as a Skipper whose list is still `p.node_map` answers it.
    fn skippers_read_answered(p: &mut BoxProjects, q: &PReq) -> bool {
        if !(q.call.on_node() && q.method == "GET" && q.url == "/api/io_map") {
            return false;
        }
        let mut v = crate::node_api_tests::view();
        v.io_map = p.node_map.clone().unwrap_or_default();
        let a = crate::box_projects::Answer {
            status: 200,
            retry_after: None,
            body: helmsman_nodecore::api::io_map(&v).to_string(),
        };
        p.answer(q.call.clone(), &a);
        true
    }

    /// The text a Skipper's router reads from the page's map check.
    pub(super) fn checked_text(q: &PReq) -> String {
        use helmsman_nodecore::router::{Effect, Outcome};
        assert_eq!(
            (q.method, q.url.as_str()),
            ("POST", "/api/io_map/check"),
            "the map goes first: {q:?}"
        );
        match crate::node_api_tests::routed(q, crate::node_map_tests::TOKEN) {
            Outcome::Effect(Effect::CheckIoMap { text, .. }) => text,
            other => panic!("the Skipper's router did not take the map: {other:?}"),
        }
    }

    /// The user's own lines of `renamed()` are all in `map`, by their
    /// words, and none of the Skipper's names for them.
    #[track_caller]
    fn the_users_names_are_in(map: &str) {
        for l in lines_of(&renamed()) {
            has_line(map, &l);
        }
        names_nothing(map, "drive");
        names_nothing(map, "iologik_e1213");
        names_nothing(map, "iologik_e1213_di_00");
    }

    /// B and C: the recording's deploy. The project names the drive
    /// `motor` and the E1213 `IO` with `light_switch` on DI-00. Deploy is
    /// not refused, the map the Skipper is sent has the project's names
    /// (one connection a unit), and the project's io.map, on the page
    /// and on the box, still has every name the user gave.
    #[test]
    fn the_recordings_deploy_reaches_the_skipper_under_the_projects_names_and_keeps_them() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", FIRST),
                (helmsman_project::IO_MAP, &renamed()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let sent = to_the_skipper(&b, &jar, p);
        let q = sent.unwrap_or_else(|| panic!("nothing reached the Skipper: {:?}", p.deploy));
        assert!(!matches!(p.deploy, Deploy::Failed(_)), "{:?}", p.deploy);
        let text = checked_text(&q);
        has_line(&text, MOTOR_LINE);
        for l in drive_points("motor") {
            has_line(&text, &l);
        }
        has_line(&text, "in light_switch bool IO di:0");
        assert!(
            lines_of(&text)
                .iter()
                .any(|l| l.starts_with("device IO enip-io 192.168.33.60 ")),
            "{text}"
        );
        names_nothing(&text, "drive");
        names_nothing(&text, "iologik_e1213_di_00");
        assert_eq!(text.matches("192.168.33.1 ").count(), 1, "{text}");
        assert_eq!(text.matches("192.168.33.60 ").count(), 1, "{text}");

        let map = io_map(&mut h).expect("io.map");
        the_users_names_are_in(&map);
        let on_box = b.json("/api/projects/first_time/files/io.map")["text"]
            .as_str()
            .unwrap()
            .to_string();
        the_users_names_are_in(&on_box);
    }

    /// B, a deploy that is refused (a channel the E1213's profile lacks)
    /// leaves io.map with the user's names too, and nothing is sent.
    #[test]
    fn a_refused_deploy_leaves_the_users_names_in_io_map() {
        let b = Bench::new();
        let jar = Jar::default();
        let users = format!("{}in  extra bool IO ch:DI-99\n", renamed());
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", FIRST),
                (helmsman_project::IO_MAP, &users),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let sent = to_the_skipper(&b, &jar, p);
        assert!(sent.is_none(), "nothing goes to the Skipper: {sent:?}");
        let Deploy::Failed(why) = p.deploy.clone() else {
            panic!("refused: {:?}", p.deploy)
        };
        assert!(why.contains("extra") && why.contains("DI-99"), "{why}");
        assert!(!why.contains("the same channel"), "{why}");
        let map = io_map(&mut h).expect("io.map");
        the_users_names_are_in(&map);
        has_line(&map, "in extra bool IO ch:DI-99");
        let on_box = b.json("/api/projects/first_time/files/io.map")["text"]
            .as_str()
            .unwrap()
            .to_string();
        the_users_names_are_in(&on_box);
    }

    /// B, after a Describe answer is applied on the Skipper's page: the
    /// io.map written (its placeholder added) still has the user's names.
    #[test]
    fn an_applied_answer_on_a_skipper_keeps_the_users_names_in_io_map() {
        use crate::box_agent::Incoming;
        use crate::instruct_tests::LAMP;
        use serde_json::json;

        let b = Bench::new();
        let jar = Jar::default();
        let ctx = egui::Context::default();
        let mut v = page(&b, &jar, Some(("alice", ALICE)));
        make(
            &b,
            &jar,
            &mut v.projects,
            "first_time",
            &[
                ("main.st", LAMP),
                (helmsman_project::IO_MAP, &renamed()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        v.projects.open_file("main.st");
        let run = |v: &mut BoxView, seen: &mut Vec<PReq>| {
            for _ in 0..10 {
                v.tick(&ctx);
                seen.extend(v.psent.iter().cloned());
                pump(&b, &jar, v, &ctx, 1.0);
            }
        };
        let mut seen = Vec::new();
        run(&mut v, &mut seen);
        v.watches_node = true;
        v.state.io_map = Some(recorded());
        v.state.io_map_node = true;
        v.tick(&ctx);

        v.instruct.draft = "hold the lamp off while jog is on".into();
        v.send_instruction(&ctx);
        assert_eq!(v.chat_sent.len(), 1, "{:?}", v.instruct.outcome);
        let jogged = LAMP
            .replace("  start : BOOL;\n", "  start : BOOL;\n  jog : BOOL;\n")
            .replace("lamp := start;", "lamp := start AND NOT jog;");
        let scenario = "(* The lamp stays off while jog is on. *)\nPROGRAM test_jog\nVAR_INPUT lamp : BOOL; END_VAR\nVAR_OUTPUT start : BOOL; jog : BOOL; done : BOOL; END_VAR\nVAR n : INT; off_with_jog : ASSERT; END_VAR\nstart := TRUE;\njog := TRUE;\nn := n + 1;\nIF n > 3 THEN off_with_jog(COND := NOT lamp); done := TRUE; END_IF;\nEND_PROGRAM\n";
        let answer =
            format!("Why: jog holds the lamp off.\n\n```st\n{jogged}```\n\n```st scenario\n{scenario}```\n");
        let seq = v.chat_sent[0].seq;
        let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
        let body = [
            ev("session", json!({"id": "s1"})),
            ev("text", json!({ "delta": answer })),
            ev("done", json!({"stop": "end_turn", "why": null})),
        ]
        .concat();
        v.agent.apply(Incoming::Chunk { seq, text: body });
        v.agent.apply(Incoming::End { seq });
        let mut sent = Vec::new();
        run(&mut v, &mut sent);
        apply_on_box(&mut v);
        run(&mut v, &mut sent);
        for q in sent
            .iter()
            .filter(|q| q.method == "PUT" && q.url.ends_with("/files/io.map"))
        {
            let body: Json = serde_json::from_slice(q.body.as_ref().unwrap()).unwrap();
            the_users_names_are_in(body["text"].as_str().unwrap());
        }
        let map = v.projects.open.as_ref().unwrap().bufs[helmsman_project::IO_MAP]
            .text
            .clone();
        the_users_names_are_in(&map);
        let on_box = b.json("/api/projects/first_time/files/io.map")["text"]
            .as_str()
            .unwrap()
            .to_string();
        the_users_names_are_in(&on_box);
    }

    // ---- D: a device the library knows offers its points ----

    /// A static file server on loopback (`path -> body`, else 404): the
    /// device library's index and files, as helmsman-plc's
    /// tests/discover.rs serves them.
    struct Files {
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Files {
        fn serve(files: BTreeMap<&'static str, String>) -> Self {
            let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let addr = l.local_addr().unwrap();
            l.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let s2 = Arc::clone(&stop);
            let thread = thread::spawn(move || {
                while !s2.load(Ordering::Relaxed) {
                    let Ok((mut c, _)) = l.accept() else {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    // An accepted socket inherits the listener's
                    // non-blocking mode on macOS.
                    c.set_nonblocking(false).unwrap();
                    c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    let mut buf = [0u8; 4096];
                    let n = c.read(&mut buf).unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = head.split_whitespace().nth(1).unwrap_or("/");
                    let (status, body) = match files.get(path) {
                        Some(b) => ("200 OK", b.clone()),
                        None => ("404 Not Found", String::new()),
                    };
                    let _ = write!(
                        c,
                        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            Self {
                addr,
                stop,
                thread: Some(thread),
            }
        }

        fn url(&self, path: &str) -> String {
            format!("http://{}{path}", self.addr)
        }
    }

    impl Drop for Files {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// The library's entry for the `MDrive` (helmsman-project devlib.rs's
    /// fixture: vendor 243, product 15362, profile novanta-mdrive.device).
    const INDEX: &str = r#"{ "format": "helmsman-devices-index 1", "devices": [
      { "folder": "devices/novanta/lexium-mdrive-ethernet", "vendor": "Novanta IMS",
        "model": "Liberty / Lexium MDrive Ethernet (LMD), EtherNet/IP", "kind": "drive",
        "profile": "novanta-mdrive.device",
        "identity": { "enip": { "vendor_id": 243, "product_code": 15362 } },
        "protocols": { "enip": { "driver": "enip-io" } } } ] }"#;

    fn library() -> Files {
        Files::serve(BTreeMap::from([
            ("/index.json", INDEX.to_string()),
            (
                "/devices/novanta/lexium-mdrive-ethernet/novanta-mdrive.device",
                MDRIVE_PROFILE.to_string(),
            ),
        ]))
    }

    /// A page on a box with the library, `first_time` open with `map`,
    /// the Devices tab up and every ask answered.
    fn with_library(b: &Bench, jar: &Jar, map: &str) -> Harness {
        let mut v = page(b, jar, Some(("alice", ALICE)));
        make(
            b,
            jar,
            &mut v.projects,
            "first_time",
            &[("main.st", FIRST), (helmsman_project::IO_MAP, map)],
        );
        let session = v.session.clone();
        let mut h = Harness::new(v, session);
        h.press("pane devices");
        h.wait(0.3);
        settle_page(b, jar, &mut h);
        h
    }

    /// Frames and the box's answers (through the page, as the browser's
    /// transports deliver them) until a frame asks nothing more.
    fn settle_page(b: &Bench, jar: &Jar, h: &mut Harness) {
        for _ in 0..30 {
            h.frame(vec![]);
            if h.bv().psent.is_empty() && h.bv().sent.is_empty() {
                h.frame(vec![]);
                if h.bv().psent.is_empty() {
                    return;
                }
            }
            let Harness { ctx, app, time, .. } = h;
            pump(b, jar, app.boxv.as_mut().unwrap(), ctx, *time);
        }
        panic!("the page never went quiet");
    }

    /// The renamed drive by the identity a scan writes: two of its eight
    /// points in the project.
    const MOTOR_BY_IDENTITY: &str = "device motor enip-io cip=243:15362:0x3cad8920 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  enabled bool motor in:0.0\nout slew int motor out:20:i32\n";

    /// D: the `MDrive` is known to the library by its identity, so + Add
    /// I/O lists its named points (the six the project lacks), as the
    /// E1213's does, and a click adds one; no address is asked for.
    #[test]
    fn a_device_the_library_knows_by_its_identity_offers_its_named_points() {
        let lib = library();
        let b = Bench::with_library(&lib.url("/index.json"));
        let jar = Jar::default();
        let mut h = with_library(&b, &jar, MOTOR_BY_IDENTITY);
        let left = h.rect("left").right();
        assert!(h.app.chrome.rect("add io motor").is_some());
        assert!(
            h.drew("6 more available"),
            "the row counts the six the project lacks"
        );
        h.press("add io motor");
        h.wait(0.3);
        settle_page(&b, &jar, &mut h);
        assert!(h.app.chrome.rect("io form").is_some());
        assert!(
            h.app.chrome.rect("io custom point").is_none(),
            "no address asked for a device the library knows"
        );
        for c in [
            "moving",
            "position",
            "error-code",
            "max-velocity",
            "enable",
            "run-current",
        ] {
            assert!(
                h.app.chrome.rect(&format!("io add {c}")).is_some(),
                "{c} is offered"
            );
        }
        for c in ["enabled", "slew"] {
            assert!(
                h.app.chrome.rect(&format!("io add {c}")).is_none(),
                "{c} is in the project already"
            );
        }
        h.press("io add moving");
        h.wait(0.3);
        h.press("io done");
        h.wait(0.3);
        let map = io_map(&mut h).expect("io.map");
        let added: Vec<String> = lines_of(&map)
            .into_iter()
            .filter(|l| l.starts_with("in moving bool motor "))
            .collect();
        assert_eq!(added.len(), 1, "{map}");
        assert!(
            added[0].ends_with(" in:0.1") || added[0].ends_with(" ch:moving"),
            "moving at its place in the profile: {map}"
        );
        assert!(
            (h.rect("left").right() - left).abs() <= 1.0,
            "the pane kept its width"
        );
    }

    /// D, negative: an identity the library has no entry for (vendor 244)
    /// takes a point by its address, as a device nobody knows does.
    #[test]
    fn an_identity_the_library_does_not_know_takes_a_point_by_its_address() {
        let lib = library();
        let b = Bench::with_library(&lib.url("/index.json"));
        let jar = Jar::default();
        let mut h = with_library(&b, &jar, &MOTOR_BY_IDENTITY.replace("cip=243:", "cip=244:"));
        assert!(!h.drew("more available"));
        h.press("add io motor");
        h.wait(0.3);
        settle_page(&b, &jar, &mut h);
        assert!(h.app.chrome.rect("io form").is_some());
        assert!(h.app.chrome.rect("io custom point").is_some(), "by its address");
        assert!(h.app.chrome.rect("io search").is_none(), "no list");
    }
    // ---- D2: a device a scan on this page identified (Nick, 2026-11-29) ----
    //
    // The Skipper's own drive line carries no identity (`enip-io
    // 192.168.33.1 config=1 ...`), but the page had scanned and listed that
    // host as the library's `MDrive`. Such a device offers the entry's points
    // as a `cip=` line does. Without a scan result for its host it asks for
    // an address, and an `eds=` param alone identifies nothing.

    /// What a real box answered `POST /api/devices/discover` with on
    /// 2026-11-29: helmsman-plc with the library index of [`INDEX`],
    /// sweeping a simulated adapter that has the bench `MDrive`'s identity
    /// (vendor 243, device type 43, product 15362, revision 2.36, serial
    /// 0x3cad8920). The simulator answered on 127.0.0.1;
    /// [`scan_answer`] puts the unit at the recording's address.
    const RECORDED_SCAN: &str = r#"{"age_ms":3,"devices":[{"address":"127.0.0.1","cip":"cip=243:15362:0x3cad8920","device_type":43,"library":{"driver":"enip-io","eds":null,"folder":"devices/novanta/lexium-mdrive-ethernet","kind":"drive","map":null,"model":"Liberty / Lexium MDrive Ethernet (LMD), EtherNet/IP","networked":true,"products":[],"profile":null,"profile_file":"novanta-mdrive.device","vendor":"Novanta IMS","wired":"novanta/lexium-mdrive-ethernet"},"mac":null,"mapped":null,"product_code":15362,"product_name":"MDrive Ethernet","revision":"2.36","serial":"0x3cad8920","vendor_id":243}],"found":[{"address":"127.0.0.1","identities":[{"address":"127.0.0.1","device_type":43,"identity":"cip=243:15362:0x3cad8920","product_code":15362,"product_name":"MDrive Ethernet","protocol":"ethernet-ip","revision":"2.36","serial":"0x3cad8920","vendor_id":243}],"library":{"driver":"enip-io","eds":null,"folder":"devices/novanta/lexium-mdrive-ethernet","kind":"drive","map":null,"model":"Liberty / Lexium MDrive Ethernet (LMD), EtherNet/IP","networked":true,"products":[],"profile":null,"profile_file":"novanta-mdrive.device","vendor":"Novanta IMS","wired":"novanta/lexium-mdrive-ethernet"},"mac":null,"mapped":null}],"library":{"devices":1},"protocols":[{"looked":true,"protocol":"ethernet-ip"},{"looked":false,"protocol":"modbus-tcp","why":"Modbus was not looked for: this box does not probe for Modbus devices"},{"looked":false,"protocol":"profinet","why":"PROFINET was not looked for: this build cannot send raw Ethernet frames (it is built without profinet-io)"}]}"#;

    /// [`RECORDED_SCAN`] with the `MDrive` found at `host`.
    fn scan_answer(host: &str) -> String {
        RECORDED_SCAN.replace("127.0.0.1", host)
    }

    /// The recording's drive line after the rename to `motor`: the
    /// Skipper's own line (no identity), with `points` of its eight.
    fn skippers_motor(points: &[&str]) -> String {
        let mut m =
            String::from("device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\n");
        for (dir, name, ty, at) in DRIVE_POINTS.iter().filter(|p| points.contains(&p.1)) {
            let _ = writeln!(m, "{dir:<3} {name} {ty} motor {at}");
        }
        m
    }

    /// Scan for Device pressed, and the box's scan answered with `body`
    /// (the other asks go to the real box); the page then settles.
    fn scanned(b: &Bench, jar: &Jar, h: &mut Harness, body: &str) {
        h.press("devices scan");
        let mut answered = false;
        for _ in 0..10 {
            h.frame(vec![]);
            let reqs = std::mem::take(&mut h.bv().psent);
            let mut answers = Vec::new();
            for q in reqs {
                if matches!(q.call, crate::box_projects::PCall::Discover) {
                    answered = true;
                    answers.push((
                        q.call,
                        Answer {
                            status: 200,
                            retry_after: None,
                            body: body.to_string(),
                        },
                    ));
                } else if !q.call.on_node() {
                    let a = b.send(jar, &q);
                    answers.push((q.call, a));
                }
            }
            let Harness { ctx, app, time, .. } = h;
            app.boxv.as_mut().unwrap().step_all(ctx, vec![], answers, *time);
            if answered {
                break;
            }
        }
        assert!(answered, "Scan for Device asked the box nothing");
        h.wait(0.3);
        settle_page(b, jar, h);
        assert!(
            h.drew("Novanta IMS"),
            "the scan lists the MDrive by vendor and model"
        );
    }

    /// Hovers `key` until its tip would show.
    fn hover(h: &mut Harness, key: &str) {
        let at = h.rect(key).center();
        h.frame(vec![Event::PointerMoved(at)]);
        h.wait(1.0);
    }

    /// D2, the recording's case: the Skipper's drive line renamed `motor`,
    /// all eight of its points in the project. The scan identified
    /// 192.168.33.1 as the `MDrive`, whose profile has eight channels, each
    /// at the address one of the eight points has: none is left to add.
    /// The row then says nothing more is available as the E1213's does
    /// with every channel taken (no "N more available", + Add I/O opens
    /// nothing) and never asks for an address.
    #[test]
    fn the_skippers_drive_a_scan_identified_with_every_point_taken_asks_for_no_address() {
        let lib = library();
        let b = Bench::with_library(&lib.url("/index.json"));
        let jar = Jar::default();
        let all: Vec<&str> = DRIVE_POINTS.iter().map(|p| p.1).collect();
        let mut h = with_library(&b, &jar, &skippers_motor(&all));
        scanned(&b, &jar, &mut h, &scan_answer("192.168.33.1"));
        assert!(h.app.chrome.rect("add io motor").is_some());
        assert!(!h.drew("more available"), "nothing is left to add");
        hover(&mut h, "add io motor");
        assert!(
            !h.drew("by its address"),
            "a device the library knows is not added to by its address"
        );
        h.press("add io motor");
        h.wait(0.3);
        settle_page(&b, &jar, &mut h);
        assert!(
            h.app.chrome.rect("io custom point").is_none(),
            "no address asked for"
        );
        assert!(
            h.app.chrome.rect("io form").is_none(),
            "+ Add I/O is off when no channel is left, as on the E1213"
        );
    }

    /// D2 with two of the eight left out: "2 more available", and the
    /// picker offers those two by the profile's names, not the six the
    /// project has at their addresses.
    #[test]
    fn the_skippers_drive_a_scan_identified_offers_the_profiles_points_it_lacks() {
        let lib = library();
        let b = Bench::with_library(&lib.url("/index.json"));
        let jar = Jar::default();
        let six = ["enabled", "moving", "fault", "vmax", "enable", "current"];
        let mut h = with_library(&b, &jar, &skippers_motor(&six));
        let left = h.rect("left").right();
        scanned(&b, &jar, &mut h, &scan_answer("192.168.33.1"));
        assert!(h.drew("2 more available"), "position and slew are left to add");
        h.press("add io motor");
        h.wait(0.3);
        settle_page(&b, &jar, &mut h);
        assert!(h.app.chrome.rect("io form").is_some());
        assert!(
            h.app.chrome.rect("io custom point").is_none(),
            "no address asked for"
        );
        for c in ["position", "slew"] {
            assert!(
                h.app.chrome.rect(&format!("io add {c}")).is_some(),
                "{c} is offered"
            );
        }
        for c in [
            "enabled",
            "moving",
            "error-code",
            "max-velocity",
            "enable",
            "run-current",
        ] {
            assert!(
                h.app.chrome.rect(&format!("io add {c}")).is_none(),
                "{c} is in the project already, at its address"
            );
        }
        h.press("io add slew");
        h.wait(0.3);
        h.press("io done");
        h.wait(0.3);
        let map = io_map(&mut h).expect("io.map");
        let added: Vec<String> = lines_of(&map)
            .into_iter()
            .filter(|l| l.starts_with("out slew int motor "))
            .collect();
        assert_eq!(added.len(), 1, "{map}");
        assert!(
            added[0].ends_with(" out:20:i32") || added[0].ends_with(" ch:slew"),
            "slew at its place in the profile: {map}"
        );
        assert!(
            (h.rect("left").right() - left).abs() <= 1.0,
            "the pane kept its width"
        );
    }

    /// D2, negative: the scan found the `MDrive` at another host, so this
    /// device (192.168.33.1) is not known by it, and is added to by its
    /// address.
    #[test]
    fn a_scan_that_found_the_mdrive_at_another_host_does_not_identify_this_device() {
        let lib = library();
        let b = Bench::with_library(&lib.url("/index.json"));
        let jar = Jar::default();
        let six = ["enabled", "moving", "fault", "vmax", "enable", "current"];
        let mut h = with_library(&b, &jar, &skippers_motor(&six));
        scanned(&b, &jar, &mut h, &scan_answer("192.168.33.2"));
        assert!(!h.drew("more available"));
        hover(&mut h, "add io motor");
        assert!(h.drew("by its address"), "the tip says how it is added");
        h.press("add io motor");
        h.wait(0.3);
        settle_page(&b, &jar, &mut h);
        assert!(h.app.chrome.rect("io custom point").is_some(), "by its address");
        assert!(h.app.chrome.rect("io search").is_none(), "no list");
    }

    /// D2, negative: no scan on this page, and a line whose only clue is
    /// an `eds=` param: both are added to by their address.
    #[test]
    fn without_a_scan_or_with_an_eds_alone_the_skippers_drive_takes_a_point_by_its_address() {
        let lib = library();
        let six = ["enabled", "moving", "fault", "vmax", "enable", "current"];
        for map in [
            skippers_motor(&six),
            skippers_motor(&six).replacen(" rpi_ms=20\n", " rpi_ms=20 eds=SEM_MDrivever1_2.eds\n", 1),
        ] {
            let b = Bench::with_library(&lib.url("/index.json"));
            let jar = Jar::default();
            let mut h = with_library(&b, &jar, &map);
            assert!(!h.drew("more available"), "{map}");
            h.press("add io motor");
            h.wait(0.3);
            settle_page(&b, &jar, &mut h);
            assert!(
                h.app.chrome.rect("io custom point").is_some(),
                "by its address: {map}"
            );
            assert!(h.app.chrome.rect("io search").is_none(), "no list: {map}");
        }
    }
    // ---- round two (Nick, 2026-11-29, review of draft PR #684) ----

    use crate::box_projects::PCall;

    /// The recording's E1213 as `IO`, `light_switch` on DI-00, and the
    /// output's placeholder the user keeps: a project whose io.map does
    /// not name the Skipper's drive.
    fn io_only() -> String {
        "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp_on bool sim\n"
            .to_string()
    }

    /// The recording's project with its output's placeholder kept: every
    /// port of `FIRST` has a point in the project's own io.map, so a page
    /// that fell back to that map alone would send the Skipper a list
    /// without its drive.
    fn deployable() -> String {
        format!("{}out lamp_on bool sim\n", renamed())
    }

    /// A program that reads the Skipper's `enabled` (on its drive, which
    /// the project's io.map does not name) and the project's
    /// `light_switch`.
    const READS_ENABLED: &str = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\n  enabled : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp_on : BOOL;\nEND_VAR\nlamp_on := enabled AND light_switch;\nEND_PROGRAM\n";

    /// A deploy against the real box until its first call to the Skipper
    /// (returned) or until it stops, with every call the box answered and
    /// the status it answered.
    fn to_the_skipper_logged(b: &Bench, jar: &Jar, p: &mut BoxProjects) -> (Option<PReq>, Vec<(PReq, u16)>) {
        p.deploy();
        let mut log = Vec::new();
        let mut read = false;
        for _ in 0..40 {
            let reqs = p.poll();
            if reqs.is_empty() {
                return (None, log);
            }
            for q in reqs {
                if skippers_read_answered(p, &q) {
                    read = true;
                    continue;
                }
                if q.call.on_node() {
                    assert!(
                        read,
                        "a write to the Skipper with no read of its list before it: {q:?}"
                    );
                    return (Some(q), log);
                }
                let a = b.send(jar, &q);
                log.push((q.clone(), a.status));
                p.answer(q.call, &a);
            }
        }
        panic!("the deploy never stopped: {:?}", p.deploy);
    }

    /// The replays the box was asked for, by the status it answered.
    fn replays(log: &[(PReq, u16)]) -> Vec<u16> {
        log.iter()
            .filter(|(q, _)| matches!(q.call, PCall::Replay { .. }))
            .map(|(_, s)| *s)
            .collect()
    }

    /// 1: a program reading a point only the Skipper's list has goes to
    /// the Skipper only after a replay of it ran on the box and passed
    /// (201, a replay id). The replay is given a stand-in for `enabled`;
    /// none is saved: io.map ends up exactly the user's lines.
    #[test]
    fn a_skipper_only_point_is_replayed_with_a_stand_in_before_anything_goes_to_the_skipper() {
        let b = Bench::new();
        let jar = Jar::default();
        let users = io_only();
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", READS_ENABLED),
                (helmsman_project::IO_MAP, &users),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let (sent, log) = to_the_skipper_logged(&b, &jar, p);
        let rs = replays(&log);
        assert!(
            rs.last() == Some(&201),
            "a replay ran (201) before the Skipper: replays answered {rs:?}, deploy {:?}, sent {:?}",
            p.deploy,
            sent.as_ref().map(|q| &q.url)
        );
        let q = sent.unwrap_or_else(|| panic!("nothing reached the Skipper: {:?}", p.deploy));
        let text = checked_text(&q);
        has_line(&text, "in enabled bool drive in:0.0");
        has_line(&text, "in light_switch bool IO di:0");
        assert_eq!(
            io_map(&mut h).as_deref(),
            Some(users.as_str()),
            "no stand-in saved"
        );
        assert_eq!(
            b.json("/api/projects/first_time/files/io.map")["text"],
            users,
            "no stand-in saved on the box"
        );
    }

    /// 1 (owner's decision, 2026-11-29): the replay before a Skipper
    /// deploy runs on the map the Skipper will be sent, given to the box in
    /// the replay request's `io_map`. Pinned: every line of the map sent is
    /// in it; anything more is a `sim` stand-in for a port that map does
    /// not name. Here the sent map binds `enabled` itself (the drive's line
    /// loads on a box), so it needs none.
    #[test]
    fn the_replay_before_a_skipper_deploy_runs_on_the_map_the_skipper_is_sent() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", READS_ENABLED),
                (helmsman_project::IO_MAP, &io_only()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let (sent, log) = to_the_skipper_logged(&b, &jar, p);
        let passed: Vec<&PReq> = log
            .iter()
            .filter(|(q, s)| matches!(q.call, PCall::Replay { .. }) && *s == 201)
            .map(|(q, _)| q)
            .collect();
        let replay = passed
            .last()
            .unwrap_or_else(|| panic!("no replay answered 201: {log:?}"));
        let body: Json =
            serde_json::from_slice(replay.body.as_deref().unwrap_or(b"{}")).unwrap_or(Json::Null);
        let given = body["io_map"]
            .as_str()
            .unwrap_or_else(|| panic!("the replay was not given the map: {body}"))
            .to_string();
        let q = sent.unwrap_or_else(|| panic!("nothing reached the Skipper: {:?}", p.deploy));
        let text = checked_text(&q);
        let given_lines = lines_of(&given);
        for l in lines_of(&text)
            .into_iter()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            assert!(
                given_lines.contains(&l),
                "`{l}` of the map sent is not in the replay's:\n{given}"
            );
        }
        let sent_lines = lines_of(&text);
        for l in given_lines
            .iter()
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            if sent_lines.contains(l) {
                continue;
            }
            let w: Vec<&str> = l.split(' ').collect();
            assert!(
                w.len() == 4
                    && w[3] == "sim"
                    && !sent_lines.iter().any(|s| s.split(' ').nth(1) == Some(w[1])),
                "`{l}` is in the replay's map and is no stand-in:\n{given}"
            );
        }
        assert!(
            !given_lines
                .iter()
                .any(|l| l.starts_with("in enabled ") && l.ends_with(" sim")),
            "the sent map binds enabled: no stand-in for it:\n{given}"
        );
    }

    /// 1: the recording's own deploy runs its replay on the box (201)
    /// before the Skipper is sent anything.
    #[test]
    fn the_recordings_deploy_is_replayed_on_the_box_before_the_skipper() {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", FIRST),
                (helmsman_project::IO_MAP, &renamed()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let (sent, log) = to_the_skipper_logged(&b, &jar, p);
        assert!(sent.is_some(), "{:?}", p.deploy);
        assert_eq!(replays(&log).last(), Some(&201), "{log:?}");
    }

    /// 1: a replay refused for a type mismatch beside a port the
    /// Skipper's list backs stops the deploy: nothing goes to the Skipper.
    #[test]
    fn a_replay_refusal_for_a_type_mismatch_beside_a_backed_port_sends_nothing() {
        let b = Bench::new();
        let jar = Jar::default();
        let main = READS_ENABLED
            .replace("  light_switch : BOOL;", "  light_switch : INT;")
            .replace("enabled AND light_switch", "enabled AND light_switch > 0");
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", &main),
                (helmsman_project::IO_MAP, &io_only()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let (sent, log) = to_the_skipper_logged(&b, &jar, p);
        assert!(sent.is_none(), "sent to the Skipper: {sent:?} after {log:?}");
        let Deploy::Failed(why) = p.deploy.clone() else {
            panic!("refused: {:?}", p.deploy)
        };
        assert!(
            why.to_ascii_lowercase().contains("light_switch"),
            "names the port that does not fit: {why}"
        );
    }

    /// 2: a page that has not read the Skipper's list sends it nothing and
    /// says why; a read that failed (500) is not a list either; once the
    /// list is read the deploy goes as usual.
    #[test]
    fn no_deploy_to_a_skipper_before_its_list_is_read() {
        use crate::remote::Fetch;
        let b = Bench::new();
        let jar = Jar::default();
        let ctx = egui::Context::default();
        let mut v = page(&b, &jar, Some(("alice", ALICE)));
        make(
            &b,
            &jar,
            &mut v.projects,
            "first_time",
            &[
                ("main.st", FIRST),
                (helmsman_project::IO_MAP, &deployable()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        v.watches_node = true;
        let try_deploy = |v: &mut BoxView, what: &str| {
            v.tick(&ctx);
            v.projects.to_node = true;
            let (sent, log) = to_the_skipper_logged(&b, &jar, &mut v.projects);
            assert!(
                sent.is_none(),
                "{what}: the Skipper was sent {:?} after {log:?}",
                sent.as_ref().map(|q| &q.url)
            );
            let Deploy::Failed(why) = v.projects.deploy.clone() else {
                panic!("{what}: {:?}", v.projects.deploy)
            };
            assert!(
                why.contains("Skipper") && !why.contains("node_map") && !why.contains("io_map"),
                "{what}: said in plain words: {why}"
            );
        };
        // The page has just loaded: nothing read.
        try_deploy(&mut v, "unread");
        // The read failed once.
        v.state
            .apply(crate::remote::Msg::Got(Fetch::IoMap, Err("HTTP 500".into())), 1.0);
        try_deploy(&mut v, "a 500");
        // The list arrives: the deploy goes on, with the Skipper's drive.
        let body = serde_json::json!({ "text": recorded(), "snapshot": "node" }).to_string();
        v.state
            .apply(crate::remote::Msg::Got(Fetch::IoMap, Ok(body)), 2.0);
        v.tick(&ctx);
        v.projects.to_node = true;
        let (sent, _) = to_the_skipper_logged(&b, &jar, &mut v.projects);
        let q = sent.unwrap_or_else(|| panic!("read: nothing reached the Skipper: {:?}", v.projects.deploy));
        has_line(&checked_text(&q), MOTOR_LINE);
    }

    /// 2, through the page: Deploy on the sheet while the Skipper's list
    /// is unread sends the Skipper nothing; the list arrives while the
    /// sheet is open, and Deploy then goes as usual.
    #[test]
    fn the_skippers_list_arriving_while_the_sheet_is_open_lets_the_deploy_go() {
        use crate::remote::Fetch;
        let b = Bench::new();
        let jar = Jar::default();
        let mut v = page(&b, &jar, Some(("alice", ALICE)));
        make(
            &b,
            &jar,
            &mut v.projects,
            "first_time",
            &[
                ("main.st", FIRST),
                (helmsman_project::IO_MAP, &deployable()),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        v.projects.open_file("main.st");
        v.watches_node = true;
        let session = v.session.clone();
        let mut h = Harness::new(v, session);
        // A page this box served, watching the Skipper by address with its
        // token held, as the sign-in panel holds it.
        let r = h.app.review.as_mut().unwrap();
        r.token_held = true;
        r.remote = Some("http://192.168.33.10:8088".into());
        h.app.chrome.show_code();
        h.wait(0.3);
        assert!(h.bv().watches_node, "the page watches the Skipper");
        // Every call the page makes, the box's answered by the box, until
        // the first to the Skipper (returned) or quiet.
        let drive = |h: &mut Harness, reads: bool| -> Option<PReq> {
            for _ in 0..60 {
                h.frame(vec![]);
                let reqs = std::mem::take(&mut h.bv().psent);
                if reqs.is_empty() {
                    h.frame(vec![]);
                    if h.bv().psent.is_empty() {
                        return None;
                    }
                    continue;
                }
                let mut answers = Vec::new();
                for q in reqs {
                    // The Skipper's clock and uptime are read too: only a
                    // deploy's calls are what this waits for.
                    if matches!(q.call, PCall::NodeMapSend { .. } | PCall::DeployModule { .. }) {
                        return Some(q);
                    }
                    // A read of the Skipper's list before a write (dev R1)
                    // is answered with the list the Skipper has.
                    if reads && q.call.on_node() && q.method == "GET" && q.url == "/api/io_map" {
                        let mut view = crate::node_api_tests::view();
                        view.io_map = recorded();
                        let a = crate::box_projects::Answer {
                            status: 200,
                            retry_after: None,
                            body: helmsman_nodecore::api::io_map(&view).to_string(),
                        };
                        answers.push((q.call, a));
                        continue;
                    }
                    if q.call.on_node() {
                        continue;
                    }
                    let a = b.send(&jar, &q);
                    answers.push((q.call, a));
                }
                let Harness { ctx, app, time, .. } = h;
                app.boxv.as_mut().unwrap().step_all(ctx, vec![], answers, *time);
            }
            panic!("the page never went quiet");
        };
        h.press("code deploy");
        assert!(drive(&mut h, false).is_none());
        h.wait(0.3);
        assert!(h.app.chrome.rect("deploy sheet").is_some(), "the sheet is up");
        if let Some(r) = h.app.chrome.rect("deploy sheet deploy") {
            h.click(r.center());
        }
        let sent = drive(&mut h, false);
        assert!(
            sent.is_none(),
            "unread: the Skipper was sent {:?}",
            sent.as_ref().map(|q| &q.url)
        );
        // Open again, and the list arrives while it is up.
        h.wait(0.3);
        if h.app.chrome.rect("deploy sheet").is_none() {
            h.press("code deploy");
            assert!(drive(&mut h, false).is_none());
            h.wait(0.3);
        }
        assert!(
            h.app.chrome.rect("deploy sheet").is_some(),
            "the sheet is up again"
        );
        let body = serde_json::json!({ "text": recorded(), "snapshot": "node" }).to_string();
        let t = h.time;
        h.bv()
            .state
            .apply(crate::remote::Msg::Got(Fetch::IoMap, Ok(body)), t);
        h.wait(0.3);
        assert!(drive(&mut h, true).is_none());
        h.wait(0.3);
        h.press("deploy sheet deploy");
        let q = drive(&mut h, true)
            .unwrap_or_else(|| panic!("read: nothing reached the Skipper: {:?}", h.bv().projects.deploy));
        has_line(&checked_text(&q), MOTOR_LINE);
    }

    /// 3: the user adds DO-00 of `IO` as `lamp` from + Add I/O; the
    /// Skipper lists only di:0 on that unit, and the program writes
    /// `lamp`. Until 2026-11-30 (#684 round two) it was sent on `IO` at
    /// do:0; dev's W5 (main session, 2026-11-30, card
    /// `skipper-wrong-unit`) refuses a used point where the Skipper's
    /// device lists none until it is on the Skipper's own I/O list. So:
    /// refused before anything reaches the Skipper, naming `lamp`, its
    /// channel and the Skipper's own list, and no `sim` placeholder stands
    /// in for it, on the page or on the box.
    #[test]
    fn a_used_point_added_on_a_skippers_device_is_refused_by_name_never_a_placeholder() {
        let b = Bench::new();
        let jar = Jar::default();
        let users = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp bool IO ch:DO-00 safe=false\n";
        let main = "PROGRAM first_time\nVAR_INPUT\n  light_switch : BOOL;\nEND_VAR\nVAR_OUTPUT\n  lamp : BOOL;\nEND_VAR\nlamp := light_switch;\nEND_PROGRAM\n";
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", main),
                (helmsman_project::IO_MAP, users),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let (sent, log) = to_the_skipper_logged(&b, &jar, p);
        let deploy = p.deploy.clone();
        assert!(
            sent.is_none(),
            "the Skipper was sent {sent:?} ({deploy:?}) after {log:?}"
        );
        let Deploy::Failed(why) = &deploy else {
            panic!("refused: {deploy:?}")
        };
        let low = why.to_lowercase();
        assert!(
            why.contains("lamp")
                && (why.contains("DO-00") || why.contains("do:0"))
                && low.contains("skipper's own i/o list"),
            "names lamp, its channel and the Skipper's own I/O list: {why}"
        );
        assert!(crate::skipper_map_tests::rewires(why).is_none(), "{why}");
        assert_eq!(
            io_map(&mut h).as_deref(),
            Some(users),
            "no placeholder for lamp ({deploy:?})"
        );
        assert_eq!(b.json("/api/projects/first_time/files/io.map")["text"], users);
    }

    // ---- R-1 (review of the salvage, round 3): a port bound to a real
    // Skipper point is never quietly switched to a simulated one ----

    /// The project names one of the Skipper's channels `new` while the
    /// program, left alone, still reads or writes the Skipper's point by
    /// its own name `old`. The merge would rename `old` to `new`, leave
    /// port `old` with no point and fill it with a `sim` line: the
    /// program would read FALSE, or write nothing, where the real wire is.
    /// Refused before anything reaches the Skipper, naming `old`, the
    /// channel and `new`, and saying to use `new` in the program or name
    /// the point `old`; io.map on the page and the box stays the user's,
    /// with no `sim` line for `old`.
    #[track_caller]
    fn a_renamed_skipper_point_the_program_reads_is_refused(
        users: &str,
        main: &str,
        old: &str,
        new: &str,
        channel: &[&str],
    ) {
        let why = refused_with_nothing_sent(users, main, old);
        assert!(
            why.contains(old) && why.contains(new) && channel.iter().any(|c| why.contains(c)),
            "names {old}, {new} and the channel {channel:?}: {why}"
        );
        assert!(
            why.to_lowercase().contains("in the program"),
            "says to use {new} in the program (or name the point {old}): {why}"
        );
    }

    /// `main` with `users` as io.map, deployed to the recording's Skipper:
    /// refused before anything reaches it, naming `old`, with io.map on
    /// the page and on the box exactly the user's (no `sim` line added).
    /// The reason.
    #[track_caller]
    fn refused_with_nothing_sent(users: &str, main: &str, old: &str) -> String {
        let b = Bench::new();
        let jar = Jar::default();
        let mut h = skippers_page(
            &b,
            &jar,
            &[
                ("main.st", main),
                (helmsman_project::IO_MAP, users),
                ("moxa-iologik-e1213.device", E1213_PROFILE),
            ],
        );
        let p = &mut h.bv().projects;
        p.node_map = Some(recorded());
        p.to_node = true;
        let (sent, log) = to_the_skipper_logged(&b, &jar, p);
        let deploy = p.deploy.clone();
        assert!(
            sent.is_none(),
            "{old}: the Skipper was sent {sent:?} ({deploy:?}) after {log:?}"
        );
        let Deploy::Failed(why) = &deploy else {
            panic!("{old}: refused: {deploy:?}")
        };
        assert!(why.contains(old), "names {old}: {why}");
        assert_eq!(
            io_map(&mut h).as_deref(),
            Some(users),
            "{old}: io.map is the user's, no sim line ({deploy:?})"
        );
        assert_eq!(b.json("/api/projects/first_time/files/io.map")["text"], users);
        why.clone()
    }

    /// An input: the Skipper's `iologik_e1213_di_00` on di:0, named
    /// `start` by the project, read by the program as
    /// `iologik_e1213_di_00`.
    #[test]
    fn a_program_input_on_a_skipper_point_the_project_renamed_is_refused_never_simulated() {
        a_renamed_skipper_point_the_program_reads_is_refused(
            "device IO device:moxa-iologik-e1213 192.168.33.60\nin  start bool IO ch:DI-00\n",
            "PROGRAM first_time\nVAR_INPUT\n  iologik_e1213_di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  seen : BOOL;\nEND_VAR\nseen := iologik_e1213_di_00;\nEND_PROGRAM\n",
            "iologik_e1213_di_00",
            "start",
            &["DI-00", "di:0"],
        );
    }

    /// An output, which is worse: the real wire keeps its last value while
    /// the program writes a `sim`. The Skipper's drive `vmax` on
    /// out:8:u32, named `speed` by the project, written as `vmax`.
    #[test]
    fn a_program_output_on_a_skipper_point_the_project_renamed_is_refused_never_simulated() {
        a_renamed_skipper_point_the_program_reads_is_refused(
            "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout speed int drive out:8:u32\n",
            "PROGRAM first_time\nVAR_OUTPUT\n  vmax : INT;\nEND_VAR\nvmax := 5;\nEND_PROGRAM\n",
            "vmax",
            "speed",
            &["out:8"],
        );
    }

    /// R-1's dodges (round 4). The placeholder for the old name is already
    /// in io.map, saved by an earlier deploy, so the page adds nothing:
    /// the port would still read a `sim` where the real input is. Refused,
    /// naming it, nothing sent.
    #[test]
    fn a_saved_placeholder_for_a_renamed_skipper_points_old_name_is_refused_never_simulated() {
        let users = format!(
            "device IO device:moxa-iologik-e1213 192.168.33.60\nin  start bool IO ch:DI-00\n{}\nin  iologik_e1213_di_00 bool sim\n",
            crate::placeholders::HEADER
        );
        refused_with_nothing_sent(
            &users,
            "PROGRAM first_time\nVAR_INPUT\n  iologik_e1213_di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  seen : BOOL;\nEND_VAR\nseen := iologik_e1213_di_00;\nEND_PROGRAM\n",
            "iologik_e1213_di_00",
        );
    }

    /// The output renamed on a device the project renamed too (the
    /// Skipper's `drive` is the project's `motor`): refused the same way,
    /// naming both names and the channel.
    #[test]
    fn a_program_output_renamed_on_a_renamed_device_is_refused_never_simulated() {
        a_renamed_skipper_point_the_program_reads_is_refused(
            "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout speed int motor out:8:u32\n",
            "PROGRAM first_time\nVAR_OUTPUT\n  vmax : INT;\nEND_VAR\nvmax := 5;\nEND_PROGRAM\n",
            "vmax",
            "speed",
            &["out:8"],
        );
    }

    /// The project names the Skipper's di:0 `start` and gives the old
    /// name `iologik_e1213_di_00` to another point (the drive's in:0.0,
    /// the Skipper's `enabled`). FEATURES (W1): a point under a real
    /// Skipper point's name is refused unless it is that point. Refused,
    /// naming it, nothing sent.
    #[test]
    fn the_old_name_of_a_renamed_skipper_point_on_another_point_is_refused() {
        refused_with_nothing_sent(
            "device IO device:moxa-iologik-e1213 192.168.33.60\nin  start bool IO ch:DI-00\ndevice drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  iologik_e1213_di_00 bool drive in:0.0\n",
            "PROGRAM first_time\nVAR_INPUT\n  iologik_e1213_di_00 : BOOL;\nEND_VAR\nVAR_OUTPUT\n  seen : BOOL;\nEND_VAR\nseen := iologik_e1213_di_00;\nEND_PROGRAM\n",
            "iologik_e1213_di_00",
        );
    }

    /// The program uses both names: `start` is the real point, so
    /// `iologik_e1213_di_00` would be the `sim`. Refused the same way.
    #[test]
    fn a_program_using_both_names_of_a_renamed_skipper_point_is_refused() {
        a_renamed_skipper_point_the_program_reads_is_refused(
            "device IO device:moxa-iologik-e1213 192.168.33.60\nin  start bool IO ch:DI-00\n",
            "PROGRAM first_time\nVAR_INPUT\n  iologik_e1213_di_00 : BOOL;\n  start : BOOL;\nEND_VAR\nVAR_OUTPUT\n  seen : BOOL;\nEND_VAR\nseen := iologik_e1213_di_00 AND start;\nEND_PROGRAM\n",
            "iologik_e1213_di_00",
            "start",
            &["DI-00", "di:0"],
        );
    }
}

// ---- What the Skipper runs, beside the open project (2026-11-29) ----

mod skipper_running_tests;

// ---- What a deploy to a Skipper does about its running program (2026-11-29,
// re-targeted to #761's firmware) ----

mod skipper_stop_tests;

// ---- A deploy to a Skipper sends exactly what was replayed (2026-11-29) ----

mod skipper_frozen_tests;

// ---- Space over a side pane on a box (Nick, 2026-12-01) ----

mod space_snap_tests;

// ---- A change over the cap goes on in steps, on a box (Nick, 2026-12-02) ----

mod too_big_steps_tests;

// ---- A note typed while the Agent works steers the run, on a box (Nick,
// 2026-12-05) ----

mod steer_notes_lost_tests;
mod steer_notes_tests;

// ---- Enter for the deployment, on a box (Nick, 2026-12-03) ----

mod enter_deploy_tests;

// ---- The wait is one line and the most it should take, on a box (Nick,
// 2026-12-04) ----

mod wait_line_tests;

// ---- Simulated is one entry in the Devices tab, on a box (Nick,
// 2026-12-05) ----

mod simulated_device_tests;

// ---- Enter stops only the simulation, not a box (Nick, 2026-12-12) ----

mod enter_stop_tests;

// ---- Eight Describe and deploy messages that said the wrong thing or nothing
// (the cards of 2026-12-14) ----

mod describe_wording_tests;

// ---- The Monitor's controls over a Skipper's shared values (Nick,
// 2026-12-13) ----

mod hmi_controls_tests;
