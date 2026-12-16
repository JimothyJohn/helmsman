//! The Monitor's controls over a Skipper's shared values (card
//! `hmi-monitor-controls`, 2026-12-13): a phone on the plant network
//! replaces a physical HMI.
//!
//! The contract, as the card states it:
//! - H1. While the Monitor shows a Skipper the page reads `GET
//!   /api/registers` about once a second; not on a Skipper, or not on the
//!   Monitor, it never does. Rows with no `write` are not controls.
//! - H2. A writable BOOL offers Turn on / Turn off, a writable number a
//!   field and Set. Neither sends anything: each asks ("Turn `run_cmd` on?",
//!   "Set `fill_weight` to 120.5 g?"), and only Yes sends `PUT
//!   /api/registers/{name}`. No sends nothing; the question closes by
//!   itself after 30 s and sends nothing.
//! - H3. A number outside the row's limits, or not a number, is refused
//!   on the page with the limits in words, and nothing is sent.
//! - H4. A locked value (`write: "token"`) without the Skipper's token held
//!   says the engineer changes it, signed in with the token, and offers no
//!   way to change it; with the token held it is like an open one.
//! - H5. The answer is drawn in the value's row: 200 says it was changed;
//!   no answer says the Skipper did not answer and that it is not known
//!   whether the value changed (never "nothing changed"); 401/403 the
//!   locked words; anything else the Skipper's own error text.
//! - H6. One key press or tap never both asks and answers Yes; the
//!   keyboard reaches every button.
//! - H7. It fits a phone (390 pt) and the desk, taps at least 44 pt, text
//!   at least 16 pt, and no side panel grows.
//! - H8. Registers that stop arriving are asked for again within 15 s.
//!
//! The Skipper is the real stand-in, `helmsman-nodesim`, started as a
//! process and spoken to over loopback; the page's transport is the
//! test's (a browser's `fetch` and `EventSource`), carrying the token the
//! browser holds for the Skipper when it holds one. The page is served by
//! the bench box (`super::Bench`), as `--projects --node` serves it.

use std::io::{BufRead as _, BufReader};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;

use super::*;
use crate::box_projects::PCall;
use crate::hmi::YES_AFTER;
use crate::monitor::NARROW;
use crate::st_view::TAP;
use crate::theme::MIN_TEXT;

/// The Skipper's token in these tests.
const TOKEN: &str = "hmi-tok-5c1e";

/// The shared values: an open number with limits, an open BOOL, a locked
/// INT the program takes as an input, two the program writes (no
/// `write`), and `sp`, an open REAL with a short name and no decimals.
const MAP: &str = "\
share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1
share run_cmd     bool coil:0
share recipe      int  hr:30 locked
share level       real ir:4:f32 unit=mm min=0 max=1200
share speed       int  hr:0
share sp          real hr:40:f32
";

const FILL: &str = "\
PROGRAM fill
VAR_INPUT
  fill_weight : REAL;
  run_cmd : BOOL;
  recipe : INT;
  sp : REAL;
END_VAR
VAR_OUTPUT
  level : REAL;
  speed : INT;
END_VAR
level := fill_weight * 2.0 + sp;
IF run_cmd THEN speed := recipe + 1; ELSE speed := 0; END_IF;
END_PROGRAM
";

/// The same program, `fill_weight` no longer an input of it.
const FILL_NO_WEIGHT: &str = "\
PROGRAM fill
VAR_INPUT
  run_cmd : BOOL;
  recipe : INT;
  sp : REAL;
END_VAR
VAR_OUTPUT
  level : REAL;
  speed : INT;
END_VAR
level := sp;
IF run_cmd THEN speed := recipe + 1; ELSE speed := 0; END_IF;
END_PROGRAM
";

/// What a browser's `fetch` reports when no answer came.
const NO_ANSWER: &str = "TypeError: Failed to fetch";

/// The phone and the desk.
const PHONE: Vec2 = Vec2::new(390.0, 844.0);
const DESK: Vec2 = Vec2::new(1400.0, 1000.0);

/// Longest any wall-clock wait may take: six copies of the suite run at
/// once.
const LIMIT: Duration = Duration::from_secs(60);

/// Longest a wait for a page-time condition may take on the machine's
/// clock.
const UNTIL_WALL: Duration = Duration::from_secs(600);

// ---- the Skipper ----

/// `helmsman-nodesim`, running until dropped (its stdin is kept: it exits
/// when that closes, so a killed test leaves nothing running).
struct Skipper {
    child: Child,
    _stdin: ChildStdin,
    api: SocketAddr,
    dir: PathBuf,
}

impl Drop for Skipper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The built stand-in, in the profile directory this test binary was
/// built under (`target/debug`, whichever layout cargo gave its build
/// directory).
fn nodesim() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|d| d.join("helmsman-nodesim"))
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            panic!(
                "helmsman-nodesim is not built beside {}: `cargo build -p helmsman-nodesim` (the workspace's test run builds it)",
                exe.display()
            )
        })
}

impl Skipper {
    /// The stand-in with [`MAP`] and [`FILL`], `fill` running.
    fn start() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "hmi-controls-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hmi.map"), MAP).unwrap();
        std::fs::write(dir.join("fill.st"), FILL).unwrap();
        // `HMI_SLOW_SKIPPER=1` (macOS) runs the stand-in at background
        // priority, as a loaded CI runner does: its scans run late and the
        // Monitor's health card grows a line above the controls.
        let mut cmd = if std::env::var_os("HMI_SLOW_SKIPPER").is_some() {
            let mut c = Command::new("/usr/sbin/taskpolicy");
            c.args(["-c", "background"]).arg(nodesim());
            c
        } else {
            Command::new(nodesim())
        };
        let mut child = cmd
            .args(["--listen", "127.0.0.1:0", "--token", TOKEN, "--io-map"])
            .arg(dir.join("hmi.map"))
            .arg("--program")
            .arg(format!("fill={}", dir.join("fill.st").display()))
            .env("HELMSMAN_EXIT_WITH_STDIN", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let j: Json = serde_json::from_str(&line).unwrap_or_else(|e| panic!("first line {line:?}: {e}"));
        let api = j["api"].as_str().unwrap().parse().unwrap();
        let sk = Self {
            child,
            _stdin: stdin,
            api,
            dir,
        };
        let (s, body) = sk.call("POST", "/api/modules/fill/run", Some(TOKEN), b"{}");
        assert_eq!(s, 200, "setup: fill runs: {body}");
        sk
    }

    /// One request, as `curl` would send it: the status and body.
    fn call(&self, method: &str, path: &str, token: Option<&str>, body: &[u8]) -> (u16, String) {
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: skipper\r\n");
        if let Some(t) = token {
            let (k, v) = crate::node_token::header(t);
            let _ = write!(head, "{k}: {v}\r\n");
        }
        if method != "GET" {
            let _ = write!(
                head,
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            );
        }
        head.push_str("\r\n");
        let Ok(mut s) = TcpStream::connect(self.api) else {
            return (0, NO_ANSWER.into());
        };
        s.set_read_timeout(Some(LIMIT)).unwrap();
        if s.write_all(head.as_bytes())
            .and_then(|()| s.write_all(body))
            .is_err()
        {
            return (0, NO_ANSWER.into());
        }
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        let raw = String::from_utf8_lossy(&out).into_owned();
        // Closed with no reply: what a browser's fetch reports as no
        // answer (status 0).
        let Some((h, b)) = raw.split_once("\r\n\r\n") else {
            return (0, NO_ANSWER.into());
        };
        (h[9..12].parse().unwrap(), b.to_string())
    }

    /// `GET /api/registers`, by name: the value as JSON.
    fn value(&self, name: &str) -> Json {
        let (s, b) = self.call("GET", "/api/registers", None, b"");
        assert_eq!(s, 200, "{b}");
        let j: Json = serde_json::from_str(&b).unwrap();
        j["registers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == name)
            .unwrap_or_else(|| panic!("no {name} in {b}"))["value"]
            .clone()
    }

    /// The Skipper's write log (`GET /api/writes`), as text.
    fn writes(&self) -> String {
        self.call("GET", "/api/writes", None, b"").1
    }

    /// Opens the values stream; its events come through the channel, read
    /// on a thread of their own until the connection closes.
    ///
    /// It returns once the stand-in's first event is in the channel (the
    /// stand-in sends one as the stream opens), so the page hears it with
    /// the frame that opened the stream. Left to the machine's clock it
    /// landed that frame or several later; the Monitor's cards grow when
    /// it does, so on a loaded machine a test's tap could meet a page
    /// still moving under it (2026-12-14: the same test drew six different
    /// sequences of frames in six copies run at once, and one in two
    /// failed).
    ///
    /// The stand-in serves four connections at once and closes a fifth
    /// unread (its main.rs); a write to such a connection panicked here
    /// with a broken pipe (TODO card `hmi-controls-flakes`). The slots are
    /// this test's own, held a moment after each reply and a closed stream
    /// until its next write fails, longer on a loaded machine. A stream
    /// closed before its first event is opened again, as `EventSource`
    /// reconnects and reports `open` only once it is open.
    fn listen(&self, path: &str) -> (TcpStream, mpsc::Receiver<(String, String)>) {
        let request = format!("GET {path} HTTP/1.1\r\nHost: skipper\r\nAccept: text/event-stream\r\n\r\n");
        let end = Instant::now() + LIMIT;
        let mut chunk = [0u8; 8192];
        let (tx, rx) = mpsc::channel();
        let (mut s, mut buf, mut given) = loop {
            assert!(
                Instant::now() < end,
                "the stand-in opened no values stream within {LIMIT:?} (a hang, not a finding)"
            );
            let mut s = TcpStream::connect(self.api).unwrap();
            s.set_read_timeout(Some(LIMIT)).unwrap();
            let mut buf = String::new();
            let mut first = Vec::new();
            if s.write_all(request.as_bytes()).is_ok() {
                while first.is_empty() {
                    match s.read(&mut chunk) {
                        Ok(k) if k > 0 => buf.push_str(&String::from_utf8_lossy(&chunk[..k])),
                        _ => break,
                    }
                    first = sse(&buf);
                }
            }
            if !first.is_empty() {
                let n = first.len();
                for e in first {
                    tx.send(e).unwrap();
                }
                break (s, buf, n);
            }
            // A poll in the bounded wait for a free slot.
            thread::sleep(Duration::from_millis(5));
        };
        s.set_read_timeout(None).unwrap();
        let keep = s.try_clone().unwrap();
        thread::spawn(move || {
            while let Ok(k) = s.read(&mut chunk) {
                if k == 0 {
                    break;
                }
                buf.push_str(&String::from_utf8_lossy(&chunk[..k]));
                let events = sse(&buf);
                for e in events.into_iter().skip(given) {
                    given += 1;
                    if tx.send(e).is_err() {
                        return;
                    }
                }
            }
        });
        (keep, rx)
    }
}

// ---- the page ----

/// How the page's requests to the Skipper fare on the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Net {
    /// Carried and answered.
    Up,
    /// Never answered (held, as a fetch that hangs).
    Hang,
    /// No answer: the fetch fails, and the Skipper never saw it.
    Lost,
    /// The Skipper takes it, and its answer is lost on the way back.
    ReplyLost,
    /// Something on the way (a proxy, a gateway) answers with this
    /// status and body; the Skipper never sees it.
    Gateway(u16, &'static str),
}

/// A phone watching a Skipper on the Monitor, and the Skipper.
struct Rig {
    b: Bench,
    jar: Jar,
    sk: Skipper,
    ctx: egui::Context,
    app: App,
    time: f64,
    size: Vec2,
    shapes: Vec<egui::epaint::ClippedShape>,
    /// The token the browser keeps for the Skipper and sends with each
    /// call to it (`None`: none kept).
    token: Option<String>,
    /// The values stream, while open.
    stream: Option<(TcpStream, mpsc::Receiver<(String, String)>)>,
    /// How `GET /api/registers` and `PUT /api/registers/{name}` fare.
    reads: Net,
    writes: Net,
    /// Every register read the page sent, with the page time it was sent.
    read_times: Vec<f64>,
    /// Every register write the page sent: page time, URL and body.
    sent: Vec<(f64, String, String)>,
    /// Requests held by [`Net::Hang`].
    held: Vec<PReq>,
    /// The page time the last values event was given.
    heard: f64,
    /// Every other call the page made to the Skipper ("METHOD /url").
    others: Vec<String>,
    /// The values stream stays open and says nothing.
    quiet: bool,
    /// The page time of every register read the Skipper answered.
    answered: Vec<f64>,
    /// A row added to each register list the Skipper answers (a newer
    /// Skipper's kind of value).
    extra_row: Option<Json>,
    /// Answers to held requests, given with the next frame.
    late: Vec<(PCall, Answer)>,
}

impl Rig {
    /// The page at `size`, holding the Skipper's token or not, on the
    /// Monitor; waits until the controls are drawn.
    fn new(size: Vec2, token: bool) -> Self {
        let mut r = Self::off(size, token, true);
        r.until("the controls are drawn", 10.0, |r| r.has("hmi act run_cmd"));
        r
    }

    /// A Monitor on the box that served the page, watching no Skipper
    /// (a Skipper runs beside it all the same).
    fn on_box(size: Vec2) -> Self {
        Self::build(size, false, true, false)
    }

    /// The page, on the Monitor (`monitor`) or the Editor, before any
    /// control is waited for.
    fn off(size: Vec2, token: bool, monitor: bool) -> Self {
        Self::build(size, token, monitor, true)
    }

    fn build(size: Vec2, token: bool, monitor: bool, node: bool) -> Self {
        Self::build_quiet(size, token, [monitor, node], false)
    }

    /// As [`Rig::build`] (`[monitor, node]`), the values stream open from the start and, with
    /// `quiet`, saying nothing until `r.quiet` is cleared (the Controls
    /// drawn before the Skipper's first values event).
    fn build_quiet(size: Vec2, token: bool, [monitor, node]: [bool; 2], quiet: bool) -> Self {
        let b = Bench::new();
        let jar = Jar::default();
        let sk = Skipper::start();
        let mut v = page(&b, &jar, Some(("alice", ALICE)));
        v.watches_node = node;
        v.node_token = token;
        let session = v.session.clone();
        let mut app = App::boxed();
        let mut review = ReviewView::new();
        review.state.session = session;
        review.token_held = token;
        review.remote = node.then(|| format!("http://{}", sk.api));
        app.review = Some(review);
        app.boxv = Some(v);
        app.chrome.msgs = false;
        if monitor {
            app.open_monitor();
        }
        let mut r = Self {
            b,
            jar,
            sk,
            ctx: egui::Context::default(),
            app,
            time: 0.0,
            size,
            shapes: Vec::new(),
            token: token.then(|| TOKEN.to_string()),
            stream: None,
            reads: Net::Up,
            writes: Net::Up,
            read_times: Vec::new(),
            sent: Vec::new(),
            held: Vec::new(),
            heard: 0.0,
            others: Vec::new(),
            quiet,
            answered: Vec::new(),
            extra_row: None,
            late: Vec::new(),
        };
        r.frame(vec![]);
        r.frame(vec![]);
        r
    }

    fn bv(&mut self) -> &mut BoxView {
        self.app.boxv.as_mut().unwrap()
    }

    /// One frame with `events`; what it asked carried out before the next.
    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.time += 1.0 / 60.0;
        let Self { ctx, app, .. } = self;
        let mut out = ctx.run_ui(input, |ui| app.show(ui));
        out.textures_delta.clear();
        self.shapes = out.shapes;
        self.carry();
    }

    /// What the page asked, carried as a browser's transport carries it.
    fn carry(&mut self) {
        let cmds = std::mem::take(&mut self.bv().sent);
        let reqs = std::mem::take(&mut self.bv().psent);
        let mut msgs = Vec::new();
        for c in cmds {
            match c {
                Cmd::Get(what, url) => {
                    let path = path_of(&url);
                    let (s, body) = self.sk.call("GET", &path, self.token.as_deref(), b"");
                    msgs.push(Msg::Got(
                        what,
                        if s == 200 {
                            Ok(on_time(body))
                        } else {
                            Err(format!("HTTP {s}"))
                        },
                    ));
                }
                Cmd::Listen(Stream::Values, url) => {
                    // Opening replaces any open one, as `EventSource` does.
                    if let Some((s, _)) = self.stream.take() {
                        let _ = s.shutdown(std::net::Shutdown::Both);
                    }
                    self.stream = Some(self.sk.listen(&path_of(&url)));
                    msgs.push(Msg::Opened(Stream::Values));
                }
                // The stand-in serves no traced scans.
                Cmd::Listen(s, _) => msgs.push(Msg::Failed(s)),
                Cmd::Close(Stream::Values) => {
                    if let Some((s, _)) = self.stream.take() {
                        let _ = s.shutdown(std::net::Shutdown::Both);
                    }
                }
                Cmd::Close(_) => {}
            }
        }
        if let Some((_, rx)) = &self.stream {
            let mut got: Vec<(String, String)> = rx.try_iter().collect();
            // Page time runs ahead of the Skipper's clock: wait for its
            // next event once the page has gone a quarter second without
            // one, so the stream is as live on the page as it is.
            if self.quiet {
                got.clear();
            } else if got.is_empty()
                && self.time - self.heard > 0.25
                && let Ok(e) = rx.recv_timeout(Duration::from_secs(2))
            {
                got.push(e);
            }
            if !got.is_empty() {
                self.heard = self.time;
            }
            for (name, data) in got {
                msgs.push(Msg::Event(Stream::Values, name, on_time(data)));
            }
        }
        let now = self.time;
        let mut answers = std::mem::take(&mut self.late);
        for q in reqs {
            let a = match q.call {
                PCall::Registers => {
                    self.read_times.push(now);
                    if self.reads == Net::Up {
                        self.answered.push(now);
                    }
                    let mut a = self.over(self.reads, q);
                    if let (Some(extra), Some((_, a))) = (&self.extra_row, a.as_mut())
                        && a.status == 200
                        && let Ok(mut j) = serde_json::from_str::<Json>(&a.body)
                    {
                        j["registers"].as_array_mut().unwrap().push(extra.clone());
                        a.body = j.to_string();
                    }
                    a
                }
                PCall::Register(_) => {
                    let body = String::from_utf8_lossy(q.body.as_deref().unwrap_or_default()).into_owned();
                    self.sent.push((now, format!("{} {}", q.method, q.url), body));
                    self.over(self.writes, q)
                }
                _ if q.call.on_node() => {
                    self.others.push(format!("{} {}", q.method, q.url));
                    let a = self.to_skipper(&q);
                    Some((q.call, a))
                }
                _ => {
                    let a = self.b.send(&self.jar, &q);
                    Some((q.call, a))
                }
            };
            answers.extend(a);
        }
        let ctx = self.ctx.clone();
        self.bv().step_all(&ctx, msgs, answers, now);
    }

    fn over(&mut self, net: Net, q: PReq) -> Option<(PCall, Answer)> {
        let lost = || Answer {
            status: 0,
            retry_after: None,
            body: NO_ANSWER.into(),
        };
        match net {
            Net::Up => {
                let a = self.to_skipper(&q);
                Some((q.call, a))
            }
            Net::Hang => {
                self.held.push(q);
                None
            }
            Net::Lost => Some((q.call, lost())),
            Net::ReplyLost => {
                let _ = self.to_skipper(&q);
                Some((q.call, lost()))
            }
            Net::Gateway(status, body) => Some((
                q.call,
                Answer {
                    status,
                    retry_after: None,
                    body: body.into(),
                },
            )),
        }
    }

    /// The held requests carried now: the Skipper answers each, and the
    /// page hears it with the next frame.
    fn release_held(&mut self) {
        for q in std::mem::take(&mut self.held) {
            let a = self.to_skipper(&q);
            self.late.push((q.call, a));
        }
    }

    /// Waits out the moment Yes takes no press, then taps it.
    fn yes(&mut self) {
        self.wait(YES_AFTER + 0.1);
        self.tap("hmi yes");
    }

    fn to_skipper(&self, q: &PReq) -> Answer {
        let (status, body) = self.sk.call(
            q.method,
            &path_of(&q.url),
            self.token.as_deref(),
            q.body.as_deref().unwrap_or_default(),
        );
        Answer {
            status,
            retry_after: None,
            body: on_time(body),
        }
    }

    /// Frames until `ok`, at most `secs` of page time (and [`LIMIT`] of
    /// the machine's).
    #[track_caller]
    fn until(&mut self, what: &str, secs: f64, mut ok: impl FnMut(&Self) -> bool) {
        let end = self.time + secs;
        // Page time is what the contract counts; the machine's clock only
        // bounds a hang. A slow machine (a loaded CI runner) spends seconds
        // per page second waiting for the stand-in's values, so the wall
        // bound is generous and is reported apart.
        let wall = Instant::now() + UNTIL_WALL;
        while !ok(self) {
            assert!(
                self.time < end,
                "{what}: not within {secs} s of page time; on screen: {:?}\n{}",
                self.keys(),
                self.texts().join(" | ")
            );
            assert!(
                Instant::now() < wall,
                "{what}: the machine took over {UNTIL_WALL:?} for {:.1} s of page time (a hang, not a finding)",
                secs - (end - self.time)
            );
            self.frame(vec![]);
        }
    }

    /// Frames for `secs` of page time.
    fn wait(&mut self, secs: f64) {
        let end = self.time + secs;
        while self.time < end {
            self.frame(vec![]);
        }
    }

    fn has(&self, key: &str) -> bool {
        self.app.chrome.rect(key).is_some()
    }

    fn keys(&self) -> Vec<String> {
        self.app.chrome.hits.iter().map(|(k, _)| k.clone()).collect()
    }

    #[track_caller]
    fn rect(&self, key: &str) -> Rect {
        self.app
            .chrome
            .rect(key)
            .unwrap_or_else(|| panic!("no {key} on screen: {:?}", self.keys()))
    }

    /// Every text the last frame drew, with where and how big.
    fn seen(&self) -> Vec<Seen> {
        fn walk(s: &egui::Shape, clip: Rect, out: &mut Vec<Seen>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
                egui::Shape::Text(t) if !t.galley.job.text.trim().is_empty() => out.push(Seen {
                    text: t.galley.job.text.clone(),
                    rect: t.galley.rect.translate(t.pos.to_vec2()),
                    clip,
                    size: t
                        .galley
                        .job
                        .sections
                        .iter()
                        .map(|s| s.format.font_id.size)
                        .fold(0.0, f32::max),
                }),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for c in &self.shapes {
            walk(&c.shape, c.clip_rect, &mut out);
        }
        out
    }

    fn texts(&self) -> Vec<String> {
        self.seen().into_iter().map(|s| s.text).collect()
    }

    /// The texts drawn inside `key`'s rect, joined.
    fn text_in(&self, key: &str) -> String {
        let r = self.rect(key).expand(2.0);
        self.seen()
            .into_iter()
            .filter(|s| r.contains(s.rect.center()))
            .map(|s| s.text)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// All the page says, one line.
    fn said(&self) -> String {
        self.texts().join(" | ")
    }

    /// The part of the screen the page scrolls in: under the breadcrumb
    /// and above the bottom Log and Trend panel.
    fn view(&self) -> Rect {
        let hits = &self.app.chrome.hits;
        let top = hits
            .iter()
            // The breadcrumb, and the no-data line pinned under it.
            .filter(|(k, _)| k.starts_with("monitor crumb") || k == "monitor no data")
            .map(|(_, r)| r.bottom())
            .fold(0.0, f32::max);
        let bottom = hits
            .iter()
            .filter(|(k, _)| k.starts_with("trend ") || k.starts_with("bottom ") || k == "notice")
            .map(|(_, r)| r.top())
            .fold(self.size.y, f32::min);
        Rect::from_min_max(Pos2::new(0.0, top), Pos2::new(self.size.x, bottom))
    }

    /// Scrolls the page until `key` shows whole (or as much of it as the
    /// view holds), as a thumb would; where to tap it.
    #[track_caller]
    fn reveal(&mut self, key: &str) -> Pos2 {
        for _ in 0..80 {
            let r = self.rect(key);
            let view = self.view();
            let fits = r.height() > view.height() - 8.0;
            if (r.top() >= view.top() - 0.5 && r.bottom() <= view.bottom() + 0.5)
                || (fits && view.contains(r.center()))
            {
                return r.center();
            }
            let at = Pos2::new(view.center().x, view.center().y);
            let dy = if r.bottom() > view.bottom() { -60.0 } else { 60.0 };
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: Vec2::new(0.0, dy),
                modifiers: Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
            }]);
            self.frame(vec![]);
            self.frame(vec![]);
            if self.rect(key) == r {
                break;
            }
        }
        let r = self.rect(key);
        let shown = r.intersect(self.view());
        assert!(
            shown.is_positive(),
            "{key} cannot be scrolled into sight: {r:?}, the page shows {:?}",
            self.view()
        );
        shown.center()
    }

    /// Taps `key` once the page has stopped moving under it: a page that
    /// is still scrolling (the answers bringing themselves into view)
    /// carries a button away from where it was a frame ago, and a person
    /// aims at where it is.
    fn tap(&mut self, key: &str) {
        let mut at = self.reveal(key);
        for _ in 0..60 {
            let before = self.rect(key);
            self.frame(vec![]);
            if self.rect(key) == before {
                break;
            }
            at = self.reveal(key);
        }
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![]);
    }

    /// Taps the field of `name` and types `text` over what was there.
    fn type_in(&mut self, name: &str, text: &str) {
        self.tap(&format!("hmi field {name}"));
        self.frame(vec![Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);
        self.frame(vec![Event::Text(text.into())]);
        self.frame(vec![]);
    }

    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
        }
    }

    /// The hit key that is the focused widget itself (its rect, within
    /// half a point), if any. A widget whose centre merely lies inside a
    /// hit is another widget: a control under the bottom panel shares
    /// its screen area with that panel's buttons.
    fn focused(&self) -> Option<String> {
        let id = self.ctx.memory(egui::Memory::focused)?;
        let r = self.ctx.read_response(id)?.rect;
        let near = |a: Rect, b: Rect| (a.min - b.min).length() <= 0.5 && (a.max - b.max).length() <= 0.5;
        self.app
            .chrome
            .hits
            .iter()
            .find(|(k, h)| k.starts_with("hmi") && near(*h, r))
            .map(|(k, _)| k.clone())
    }

    /// Tab until `key` has the keyboard's focus (at most 200 presses).
    #[track_caller]
    fn tab_to(&mut self, key: &str) {
        for _ in 0..200 {
            if self.focused().as_deref() == Some(key) {
                return;
            }
            self.key(egui::Key::Tab);
        }
        panic!("Tab never reached {key}; on screen: {:?}", self.keys());
    }

    fn asking(&self) -> bool {
        self.has("hmi yes")
    }

    /// The question's words.
    fn question(&self) -> String {
        let r = self.rect("hmi yes").union(self.rect("hmi no"));
        let near = Rect::from_min_max(
            Pos2::new(0.0, r.top() - 200.0),
            Pos2::new(self.size.x, r.bottom()),
        );
        self.seen()
            .into_iter()
            .filter(|s| near.contains(s.rect.center()) && s.text.trim_end().ends_with('?'))
            .map(|s| s.text)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Writes the page sent since `from`.
    fn sent_since(&self, from: usize) -> Vec<(f64, String, String)> {
        self.sent[from..].to_vec()
    }
}

#[derive(Clone, Debug)]
struct Seen {
    text: String,
    rect: Rect,
    clip: Rect,
    size: f32,
}

thread_local! {
    /// While set, the stand-in's scan timing is reported as a late scan
    /// (three overruns, the last half a second ago) instead of on time:
    /// this test's way to make the scan card say "ran late just now" and,
    /// cleared, to take the line away again, at the frame it chooses.
    static LATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `body` with the stand-in's scan timing as an unloaded one reports it:
/// every scan on time, no overrun. The stand-in's scan loop is a host
/// thread whose lateness "says nothing about the board" (its main.rs); on
/// a loaded machine its scans start late now and then, and the Monitor's
/// health card adds a line about it ("fill ran late just now") above the
/// Controls and drops it a few seconds on, moving every control under a
/// tap that is on its way (2026-12-14, seen in failed runs of six copies
/// at once). These tests are not about the scan card. `HMI_SLOW_SKIPPER`
/// keeps the stand-in's own timing, to see the page with a late Skipper.
fn on_time(body: String) -> String {
    fn walk(j: &mut Json, late: bool) -> bool {
        let mut changed = false;
        match j {
            Json::Array(a) => a.iter_mut().for_each(|j| changed |= walk(j, late)),
            Json::Object(o) => {
                if let Some(stats) = o.get_mut("stats").and_then(Json::as_object_mut)
                    && stats.contains_key("overruns")
                {
                    if late {
                        // A scan that started after its deadline, 0.5 s ago.
                        stats.insert("overruns".into(), 3.into());
                        stats.insert("last_overrun_ms_ago".into(), 500.into());
                    } else {
                        stats.insert("overruns".into(), 0.into());
                        stats.insert("last_overrun_ms_ago".into(), Json::Null);
                    }
                    changed = true;
                }
                if let Some(late) = o
                    .get_mut("timing")
                    .and_then(|t| t.get_mut("late_us"))
                    .and_then(Json::as_object_mut)
                {
                    late.values_mut().for_each(|v| *v = 0.into());
                    changed = true;
                }
                o.values_mut().for_each(|j| changed |= walk(j, late));
            }
            _ => {}
        }
        changed
    }
    if std::env::var_os("HMI_SLOW_SKIPPER").is_some() {
        return body;
    }
    let late = LATE.with(std::cell::Cell::get);
    let Ok(mut j) = serde_json::from_str::<Json>(&body) else {
        return body;
    };
    if walk(&mut j, late) { j.to_string() } else { body }
}

/// The path of `url`, with or without its origin.
fn path_of(url: &str) -> String {
    match url.find("://") {
        Some(k) => url[k + 3..]
            .find('/')
            .map_or_else(|| "/".into(), |p| url[k + 3 + p..].to_string()),
        None => url.to_string(),
    }
}

/// The words drawn in `name`'s row (scrolled into sight first), with the
/// answer to its last change if the page drew that apart.
fn row(r: &mut Rig, name: &str) -> String {
    // A frame first: what the last frame drew is from before the answers
    // it carried.
    r.frame(vec![]);
    let key = format!("hmi {name}");
    r.reveal(&key);
    let mut t = r.text_in(&key);
    if r.has("hmi outcome") {
        t.push_str(" | ");
        t.push_str(&r.text_in("hmi outcome"));
    }
    t
}

/// Every value's row, each scrolled into sight in turn, joined: what the
/// Controls say anywhere, read the way a person reads a page taller than
/// the screen.
fn rows_text(r: &mut Rig) -> String {
    let names: Vec<String> = r
        .app
        .chrome
        .hits
        .iter()
        .filter_map(|(k, _)| k.strip_prefix("hmi "))
        .filter(|k| {
            !["act ", "field ", "yes", "no", "outcome"]
                .iter()
                .any(|p| k.starts_with(p))
        })
        .map(str::to_string)
        .collect();
    names.iter().map(|n| row(r, n)).collect::<Vec<_>>().join(" | ")
}

/// The line about the last change as the page holds it (to wait on; what
/// a person sees is read with [`row`]).
fn outcome_now(r: &Rig) -> String {
    r.app
        .boxv
        .as_ref()
        .and_then(|b| b.hmi.outcome.as_ref())
        .map(|o| o.text.clone())
        .unwrap_or_default()
}

/// What the page holds as `name`'s value, in the words it shows.
fn shown_now(r: &Rig, name: &str) -> String {
    r.app
        .boxv
        .as_ref()
        .and_then(|b| b.hmi.rows.iter().find(|row| row.name == name))
        .map(crate::hmi::Row::shown)
        .unwrap_or_default()
}

/// Whether `text` claims that nothing was changed.
fn says_nothing_changed(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "nothing changed",
        "nothing was changed",
        "not changed",
        "was not changed",
        "unchanged",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// The page with the question for turning `run_cmd` on up.
fn asked_run_cmd(size: Vec2) -> Rig {
    let mut r = Rig::new(size, true);
    r.tap("hmi act run_cmd");
    assert!(r.asking(), "setup: Turn on asks; on screen: {:?}", r.keys());
    r
}

// ---- H1. what the page reads, and when ----

#[test]
fn h1_the_monitor_on_a_skipper_reads_the_registers_about_once_a_second() {
    let mut r = Rig::new(PHONE, false);
    let from = r.read_times.len();
    let t0 = r.time;
    r.wait(6.0);
    let reads: Vec<f64> = r.read_times[from..].to_vec();
    assert!(
        (4..=9).contains(&reads.len()),
        "6 s on the Monitor: {} reads of /api/registers at {reads:?} (from {t0})",
        reads.len()
    );
    let mut last = t0;
    for t in &reads {
        assert!(
            t - last <= 2.0,
            "a gap of {} s between reads: {reads:?}",
            t - last
        );
        last = *t;
    }
}

#[test]
fn h1_off_the_monitor_the_page_reads_no_registers_and_back_on_it_does() {
    let mut r = Rig::new(PHONE, false);
    r.app.screen = crate::app::Screen::Editor;
    r.frame(vec![]);
    let from = r.read_times.len();
    r.wait(5.0);
    assert_eq!(
        r.read_times[from..].len(),
        0,
        "the Editor read /api/registers at {:?}",
        &r.read_times[from..]
    );
    r.app.open_monitor();
    r.until("reads again on the Monitor", 3.0, |r| r.read_times.len() > from);
}

#[test]
fn h1_a_page_never_on_the_monitor_reads_no_registers() {
    let mut r = Rig::off(DESK, true, false);
    r.wait(5.0);
    assert!(
        r.app.screen == crate::app::Screen::Editor,
        "setup: the desk opens on the Editor"
    );
    assert_eq!(r.read_times, Vec::<f64>::new(), "the Editor read /api/registers");
}

#[test]
fn h1_the_monitor_not_watching_a_skipper_reads_no_registers() {
    let mut r = Rig::on_box(PHONE);
    let from = r.read_times.len();
    r.wait(5.0);
    assert_eq!(
        &r.read_times[from..],
        &[] as &[f64],
        "a Monitor on a box, not a Skipper, read /api/registers"
    );
    assert!(!r.keys().iter().any(|k| k.starts_with("hmi")), "{:?}", r.keys());
}

#[test]
fn h1_values_the_program_writes_are_shown_but_never_controls() {
    let mut r = Rig::new(DESK, true);
    r.wait(1.5);
    for name in ["level", "speed"] {
        for k in [format!("hmi act {name}"), format!("hmi field {name}")] {
            assert!(!r.has(&k), "{k} is a control; {name} has no write");
        }
    }
    assert_eq!(r.sent, Vec::new(), "nothing sent unasked");
}

// ---- H2. nothing is sent until Yes ----

#[test]
fn h2_turn_on_asks_and_only_yes_sends_one_write() {
    let mut r = asked_run_cmd(PHONE);
    assert!(
        r.question().contains("Turn run_cmd on?"),
        "the question: {:?}",
        r.question()
    );
    r.wait(2.0);
    assert_eq!(r.sent, Vec::new(), "Turn on sent before Yes");
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(false), "setup");
    r.yes();
    r.wait(0.5);
    assert_eq!(r.sent.len(), 1, "one Yes, one write: {:?}", r.sent);
    let (_, call, body) = &r.sent[0];
    assert_eq!(call, "PUT /api/registers/run_cmd");
    assert_eq!(
        serde_json::from_str::<Json>(body).unwrap(),
        serde_json::json!({"value": true})
    );
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(true), "the Skipper took it");
    assert!(!r.asking(), "the question closed");
    r.until("the answer is in", 3.0, |r| {
        outcome_now(r).contains("run_cmd was changed.")
    });
    let t = row(&mut r, "run_cmd");
    assert!(
        t.contains("run_cmd was changed."),
        "the answer is not in the row: {t}"
    );
}

#[test]
fn h2_set_asks_with_the_value_and_unit_and_yes_sends_exactly_that() {
    let mut r = Rig::new(PHONE, true);
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(r.asking(), "Set asks: {:?}", r.keys());
    assert!(
        r.question().contains("Set fill_weight to 120.5 g?"),
        "the question: {:?}",
        r.question()
    );
    assert_eq!(r.sent, Vec::new(), "Set sent before Yes");
    r.yes();
    r.wait(0.5);
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
    assert_eq!(r.sent[0].1, "PUT /api/registers/fill_weight");
    assert_eq!(
        serde_json::from_str::<Json>(&r.sent[0].2).unwrap()["value"].as_f64(),
        Some(120.5)
    );
    assert_eq!(r.sk.value("fill_weight").as_f64(), Some(120.5));
}

#[test]
fn h2_a_value_typed_after_the_question_is_never_what_yes_sends() {
    let mut r = Rig::new(DESK, true);
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(r.asking(), "setup");
    // The field may still take keys while the question is up.
    if r.has("hmi field fill_weight") {
        r.type_in("fill_weight", "450");
    }
    if r.asking() {
        r.yes();
    }
    r.wait(0.5);
    for (_, _, body) in &r.sent {
        let v = serde_json::from_str::<Json>(body).unwrap()["value"].as_f64();
        assert_eq!(v, Some(120.5), "Yes to 120.5 g sent {body}");
    }
}

#[test]
fn h2_no_sends_nothing_and_turn_off_asks_too() {
    let mut r = asked_run_cmd(DESK);
    r.tap("hmi no");
    r.wait(1.0);
    assert!(!r.asking(), "No closes the question");
    assert_eq!(r.sent, Vec::new(), "No sent a write");
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(false));
    // On, then Turn off asks in its own words.
    r.tap("hmi act run_cmd");
    r.yes();
    r.until("run_cmd reads on", 5.0, |r| {
        r.sk.value("run_cmd") == Json::Bool(true) && shown_now(r, "run_cmd") == "on"
    });
    assert!(
        row(&mut r, "run_cmd").contains("Turn off"),
        "{}",
        row(&mut r, "run_cmd")
    );
    let from = r.sent.len();
    r.tap("hmi act run_cmd");
    assert!(r.question().contains("Turn run_cmd off?"), "{:?}", r.question());
    assert_eq!(r.sent_since(from), Vec::new(), "Turn off sent before Yes");
    r.tap("hmi no");
    r.wait(1.0);
    assert_eq!(r.sent_since(from), Vec::new());
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(true));
}

#[test]
fn h2_the_question_closes_by_itself_after_30_s_and_sends_nothing() {
    let mut r = asked_run_cmd(PHONE);
    r.wait(28.5);
    assert!(r.asking(), "the question closed before 30 s");
    r.until("the question closes by itself", 3.0, |r| !r.asking());
    r.wait(2.0);
    assert_eq!(r.sent, Vec::new(), "the timed-out question sent a write");
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(false));
    assert!(
        !r.sk.writes().contains("run_cmd"),
        "the Skipper logged a write: {}",
        r.sk.writes()
    );
}

#[test]
fn h2_yes_tapped_twice_sends_one_write() {
    let mut r = asked_run_cmd(PHONE);
    r.wait(YES_AFTER + 0.1);
    let at = r.reveal("hmi yes");
    for _ in 0..2 {
        for pressed in [true, false] {
            r.frame(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
    r.wait(1.0);
    assert_eq!(r.sent.len(), 1, "two taps on Yes: {:?}", r.sent);
}

#[test]
fn h2_a_double_tap_on_turn_on_never_answers_its_own_question() {
    for size in [PHONE, DESK] {
        let mut r = Rig::new(size, true);
        let at = r.reveal("hmi act run_cmd");
        r.frame(vec![Event::PointerMoved(at)]);
        for _ in 0..2 {
            for pressed in [true, false] {
                r.frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
        }
        r.wait(1.0);
        assert_eq!(r.sent, Vec::new(), "a double tap on Turn on at {size:?} wrote");
    }
}

// ---- H3. limits, on the page ----

#[test]
fn h3_a_number_outside_the_limits_or_not_a_number_is_refused_on_the_page() {
    let mut r = Rig::new(DESK, true);
    let long = "9".repeat(400);
    for typed in [
        "999",
        "49.9",
        "500.1",
        "-1",
        "0",
        "abc",
        "",
        " ",
        "1e400",
        "NaN",
        "nan",
        "inf",
        "-inf",
        "12,5",
        "0x10",
        "120.5.5",
        "\u{0661}\u{0662}\u{0660}",
        "120\u{0}",
        "1e2x",
        &long,
    ] {
        r.type_in("fill_weight", typed);
        r.tap("hmi act fill_weight");
        r.frame(vec![]);
        assert!(
            !r.asking(),
            "{typed:?} into fill_weight (50..500 g) was asked about"
        );
        // Read off the row, scrolled into sight: what the page draws
        // under the bottom panel is not on the page.
        let t = row(&mut r, "fill_weight");
        assert!(
            t.contains("Enter a number from 50.0 to 500.0 g."),
            "{typed:?}: no refusal in the row: {t}"
        );
        assert_eq!(r.sent, Vec::new(), "{typed:?} was sent");
    }
    assert_eq!(r.sk.value("fill_weight").as_f64(), Some(0.0));
    // The limits themselves are inside.
    for typed in ["50", "500"] {
        r.type_in("fill_weight", typed);
        r.tap("hmi act fill_weight");
        assert!(
            r.asking(),
            "{typed} (a limit) was refused: {}",
            row(&mut r, "fill_weight")
        );
        r.tap("hmi no");
    }
    assert_eq!(r.sent, Vec::new());
}

// ---- H4. a locked value ----

#[test]
fn h4_a_locked_value_without_the_token_says_who_changes_it_and_offers_nothing() {
    for size in [PHONE, DESK] {
        let mut r = Rig::new(size, false);
        r.wait(1.5);
        assert!(
            !r.has("hmi act recipe"),
            "a way to change recipe without the token at {size:?}"
        );
        assert!(
            !r.has("hmi field recipe"),
            "a field for recipe without the token at {size:?}"
        );
        let t = row(&mut r, "recipe");
        assert!(
            t.contains("The engineer changes this, signed in with the Skipper's token (Sign in, top right)."),
            "recipe's row at {size:?}: {t}"
        );
        // The open ones still are.
        assert!(
            r.has("hmi act run_cmd") && r.has("hmi act fill_weight"),
            "{:?}",
            r.keys()
        );
        assert_eq!(r.sent, Vec::new());
    }
}

#[test]
fn h4_with_the_token_a_locked_value_is_set_like_an_open_one() {
    let mut r = Rig::new(PHONE, true);
    r.type_in("recipe", "7");
    r.tap("hmi act recipe");
    assert!(r.question().contains("recipe"), "{:?}", r.question());
    assert_eq!(r.sent, Vec::new());
    r.yes();
    r.until("recipe is 7 on the Skipper", 5.0, |r| {
        r.sk.value("recipe") == serde_json::json!(7)
    });
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
    r.until("the answer is in", 3.0, |r| {
        outcome_now(r).contains("recipe was changed.")
    });
    let t = row(&mut r, "recipe");
    assert!(
        t.contains("recipe was changed."),
        "the answer is not in the row: {t}"
    );
}

// ---- H5. the answer, in the row ----

#[test]
fn h5_no_answer_says_so_and_never_that_nothing_changed() {
    for net in [Net::Lost, Net::ReplyLost] {
        let mut r = asked_run_cmd(PHONE);
        r.writes = net;
        r.yes();
        r.wait(1.0);
        assert_eq!(r.sent.len(), 1, "{net:?}: {:?}", r.sent);
        let t = row(&mut r, "run_cmd");
        let l = t.to_lowercase();
        assert!(l.contains("did not answer"), "{net:?}: the row says {t}");
        assert!(
            l.contains("not known") || l.contains("not know") || l.contains("cannot tell"),
            "{net:?}: the row does not say it is not known whether run_cmd changed: {t}"
        );
        assert!(
            !says_nothing_changed(&t),
            "{net:?}: the row claims nothing changed: {t}"
        );
        assert!(
            !t.replace("whether run_cmd was changed", "")
                .contains("run_cmd was changed"),
            "{net:?}: the row claims a change: {t}"
        );
    }
}

#[test]
fn h5_a_refused_token_gets_the_locked_words() {
    let mut r = Rig::new(PHONE, true);
    // The browser keeps a token the Skipper no longer takes.
    r.token = Some("not-the-token".into());
    r.type_in("recipe", "7");
    r.tap("hmi act recipe");
    r.yes();
    r.wait(1.0);
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
    assert_eq!(
        r.sk.value("recipe"),
        serde_json::json!(0),
        "setup: the Skipper refused it"
    );
    let t = row(&mut r, "recipe");
    assert!(
        t.contains("locked") && t.contains("Skipper's token") && t.contains("Sign in"),
        "a 401 on recipe: the row says {t}"
    );
    assert!(!t.contains("recipe was changed."), "{t}");
}

#[test]
fn h5_any_other_refusal_shows_the_skippers_own_words() {
    let mut r = Rig::new(DESK, true);
    // The registers stop being answered; behind the page, a program that
    // no longer takes fill_weight is deployed.
    r.reads = Net::Hang;
    let deploy = serde_json::json!({ "source": FILL_NO_WEIGHT }).to_string();
    let (s, body) =
        r.sk.call("PUT", "/api/modules/fill", Some(TOKEN), deploy.as_bytes());
    assert!((200..300).contains(&s), "setup: deploy {s} {body}");
    let (s, said) = r.sk.call(
        "PUT",
        "/api/registers/fill_weight",
        Some(TOKEN),
        br#"{"value": 120.5}"#,
    );
    assert!(
        !(200..300).contains(&s),
        "setup: the Skipper must refuse fill_weight now: {s} {said}"
    );
    let words = serde_json::from_str::<Json>(&said).unwrap()["error"]
        .as_str()
        .unwrap()
        .to_string();
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(r.asking(), "setup: {:?}", r.keys());
    r.yes();
    r.wait(1.0);
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
    let t = row(&mut r, "fill_weight");
    assert!(
        t.contains(&words),
        "a {s}: the row says {t:?}, the Skipper said {words:?}"
    );
    assert!(!t.contains("fill_weight was changed."), "{t}");
}

// ---- H6. the keyboard ----

/// Presses `key` on whatever has the focus: down and up, one frame each.
fn press_on_focus(r: &mut Rig, key: egui::Key) {
    r.key(key);
    r.frame(vec![]);
}

#[test]
fn h6_one_key_on_a_focused_turn_on_or_set_never_answers_or_touches_the_machine() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        for act in ["hmi act run_cmd", "hmi act fill_weight"] {
            let mut r = Rig::new(DESK, true);
            r.type_in("fill_weight", "120.5");
            r.tab_to(act);
            let n = r.others.len();
            press_on_focus(&mut r, key);
            r.wait(0.5);
            assert_eq!(
                r.sent,
                Vec::new(),
                "one {key:?} on {act} both asked and answered Yes"
            );
            assert_eq!(
                &r.others[n..],
                &[] as &[String],
                "{key:?} on {act} reached the machine"
            );
        }
    }
}

#[test]
fn h6_a_key_on_a_focused_turn_on_or_set_asks() {
    let mut bad = Vec::new();
    for key in [egui::Key::Enter, egui::Key::Space] {
        for act in ["hmi act run_cmd", "hmi act fill_weight"] {
            // Typed by tapping the field first, and by keyboard alone.
            for tapped in [true, false] {
                let mut r = Rig::new(DESK, true);
                if tapped {
                    r.type_in("fill_weight", "120.5");
                } else {
                    r.tab_to("hmi field fill_weight");
                    r.frame(vec![Event::Text("120.5".into())]);
                }
                r.tab_to(act);
                press_on_focus(&mut r, key);
                if !r.asking() {
                    let how = if tapped {
                        "after a tap on the field"
                    } else {
                        "keyboard only"
                    };
                    bad.push(format!("{key:?} on a focused {act} did not ask ({how})"));
                }
            }
        }
    }
    // Turn on on a page where nothing was typed or tapped.
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut r = Rig::new(DESK, true);
        r.wait(2.0);
        r.tab_to("hmi act run_cmd");
        r.wait(1.0);
        press_on_focus(&mut r, key);
        if !r.asking() {
            bad.push(format!(
                "{key:?} on a focused hmi act run_cmd did not ask (nothing typed or tapped before)"
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn h6_a_held_key_on_turn_on_never_answers() {
    let mut r = Rig::new(DESK, true);
    r.tab_to("hmi act run_cmd");
    let down = |repeat| Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    };
    r.frame(vec![down(false)]);
    for _ in 0..40 {
        r.frame(vec![down(true)]);
    }
    r.frame(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    r.wait(0.5);
    assert_eq!(r.sent, Vec::new(), "Enter held on Turn on wrote");
}

#[test]
fn h6_the_keyboard_reaches_yes_and_it_sends_once() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut r = asked_run_cmd(DESK);
        r.wait(YES_AFTER + 0.1);
        r.tab_to("hmi yes");
        press_on_focus(&mut r, key);
        r.wait(0.5);
        assert_eq!(r.sent.len(), 1, "{key:?} on Yes: {:?}", r.sent);
        assert_eq!(r.sk.value("run_cmd"), Json::Bool(true));
    }
}

#[test]
fn h6_the_keyboard_reaches_no_and_it_sends_nothing() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut r = asked_run_cmd(DESK);
        r.tab_to("hmi no");
        press_on_focus(&mut r, key);
        r.wait(0.5);
        assert!(!r.asking(), "{key:?} on No left the question up");
        assert_eq!(r.sent, Vec::new(), "{key:?} on No wrote");
        assert_eq!(r.sk.value("run_cmd"), Json::Bool(false));
    }
}

#[test]
fn h6_enter_in_the_field_never_answers_and_the_keyboard_sets_the_number() {
    let mut r = Rig::new(DESK, true);
    r.tab_to("hmi field fill_weight");
    r.frame(vec![Event::Text("120.5".into())]);
    press_on_focus(&mut r, egui::Key::Enter);
    r.wait(0.5);
    assert_eq!(r.sent, Vec::new(), "Enter in the field wrote");
    if !r.asking() {
        r.tap("hmi act fill_weight");
    }
    assert!(r.question().contains("120.5 g"), "{:?}", r.question());
    assert_eq!(r.sent, Vec::new());
    r.wait(YES_AFTER + 0.1);
    r.tab_to("hmi yes");
    press_on_focus(&mut r, egui::Key::Enter);
    r.wait(0.5);
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
    assert_eq!(r.sk.value("fill_weight").as_f64(), Some(120.5));
}

// ---- H7. it fits ----

// The phone is narrower than the Monitor's narrow layout starts.
const _: () = assert!(PHONE.x < NARROW);

/// What does not fit in the controls: a text cut sideways or under 16
/// pt, a control off the screen, or a tap target under 44 pt.
fn misfits(r: &mut Rig, what: &str) -> Vec<String> {
    let w = r.size.x;
    let mut bad = Vec::new();
    let hits: Vec<(String, Rect)> = r
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k.starts_with("hmi"))
        .cloned()
        .collect();
    assert!(!hits.is_empty(), "{what}: no controls drawn");
    for (k, h) in &hits {
        if h.left() < -1.0 || h.right() > w + 1.0 {
            bad.push(format!("{k} off the screen {h:?} (width {w})"));
        }
        let tap = ["hmi act ", "hmi field ", "hmi yes", "hmi no"]
            .iter()
            .any(|p| k.starts_with(p));
        if tap && (h.height() < TAP - 0.5 || h.width() < TAP - 0.5) {
            bad.push(format!("{k} is {}x{} pt, under {TAP}", h.width(), h.height()));
        }
    }
    // Only what the page shows: a text under the bottom panel (the
    // trend's own hint) is the panel's, not the controls'.
    let view = r.view();
    for s in r.seen() {
        if !view.contains(s.rect.center()) {
            continue;
        }
        let inside = hits.iter().any(|(_, h)| h.expand(2.0).contains(s.rect.center()));
        if !inside || !s.rect.intersect(s.clip).is_positive() {
            continue;
        }
        if s.size < MIN_TEXT - 0.01 {
            bad.push(format!("{} pt: {:?}", s.size, s.text));
        }
        if s.rect.left() < s.clip.left() - 1.0
            || s.rect.right() > s.clip.right() + 1.0
            || s.rect.right() > w + 1.0
        {
            bad.push(format!(
                "cut off sideways: {:?} at {:?} (clip {:?})",
                s.text, s.rect, s.clip
            ));
        }
    }
    bad.into_iter()
        .map(|b| format!("{what} at {w} pt: {b}"))
        .collect()
}

#[test]
fn h7_the_controls_fit_a_phone_and_the_desk_with_taps_44_and_text_16_pt() {
    let mut bad = Vec::new();
    for size in [PHONE, DESK] {
        let mut r = Rig::new(size, false);
        r.wait(1.5);
        for name in ["fill_weight", "run_cmd", "recipe"] {
            r.reveal(&format!("hmi {name}"));
            bad.extend(misfits(&mut r, &format!("{name}, no token")));
        }
        r.type_in("fill_weight", "999");
        r.tap("hmi act fill_weight");
        r.reveal("hmi fill_weight");
        bad.extend(misfits(&mut r, "the refusal"));
        r.tap("hmi act run_cmd");
        r.reveal("hmi yes");
        bad.extend(misfits(&mut r, "the question"));
        r.writes = Net::ReplyLost;
        r.yes();
        r.wait(0.5);
        r.reveal("hmi run_cmd");
        bad.extend(misfits(&mut r, "no answer"));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn h7_the_controls_arriving_leave_the_side_panels_their_width() {
    let mut r = Rig::off(DESK, true, true);
    r.reads = Net::Hang;
    r.wait(1.0);
    let before = ["left", "right"].map(|k| r.app.chrome.rect(k));
    r.reads = Net::Up;
    r.until("the controls are drawn", 5.0, |r| r.has("hmi act run_cmd"));
    r.tap("hmi act run_cmd");
    r.wait(0.5);
    let after = ["left", "right"].map(|k| r.app.chrome.rect(k));
    for (k, (a, b)) in ["left", "right"].iter().zip(before.iter().zip(&after)) {
        match (a, b) {
            (Some(a), Some(b)) => assert!(
                (a.width() - b.width()).abs() <= 8.0,
                "the {k} panel went from {} to {} pt",
                a.width(),
                b.width()
            ),
            (None, None) => {}
            _ => panic!("the {k} panel came or went: {a:?} -> {b:?}"),
        }
    }
}

// ---- H8. registers that stop arriving ----

#[test]
fn h8_registers_that_stop_arriving_are_asked_for_again_within_15_s() {
    let mut r = Rig::new(PHONE, true);
    r.reads = Net::Hang;
    r.wait(1.5);
    let from = r.read_times.len();
    assert!(from > 0, "setup");
    let hung = r.read_times[from - 1];
    r.until("the page asks again", 17.0, |r| r.read_times.len() > from);
    let again = r.read_times[from];
    assert!(
        again - hung <= 16.0,
        "asked again {} s after an unanswered read",
        again - hung
    );
}

/// What the Controls section says, from its heading on.
fn controls_text(r: &Rig) -> String {
    let all = r.said();
    all.find("Controls")
        .map_or_else(String::new, |k| all[k..].to_string())
}

/// Whether the Controls say their values are old, in their own words
/// ("These values are old (…)"). The Monitor's tiles say "stale" and "No
/// current data" of their own; those are not the Controls'.
fn says_old(r: &Rig) -> bool {
    r.said().contains("These values are old")
}

/// Taps Turn on for `run_cmd` and Yes if it asks; the writes that sent.
fn try_turn_on(r: &mut Rig) -> Vec<(f64, String, String)> {
    let from = r.sent.len();
    if r.has("hmi act run_cmd") {
        r.tap("hmi act run_cmd");
        if r.asking() {
            r.yes();
        }
    }
    r.wait(0.5);
    r.sent_since(from)
}

#[test]
fn h8_registers_not_read_for_20_s_are_marked_old() {
    for net in [Net::Hang, Net::Lost] {
        let mut r = Rig::new(PHONE, true);
        r.wait(1.5);
        assert!(
            !says_old(&r),
            "setup: live values called old: {}",
            controls_text(&r)
        );
        r.reads = net;
        r.wait(20.0);
        r.reveal("hmi fill_weight");
        assert!(
            says_old(&r),
            "{net:?}: 20 s without an answer to /api/registers (the values stream still live), the Controls say nothing of it: {}",
            controls_text(&r)
        );
    }
}

#[test]
fn h8_a_value_not_read_for_20_s_is_never_changed_without_a_sign() {
    let mut r = Rig::new(PHONE, true);
    r.wait(1.5);
    r.reads = Net::Lost;
    r.wait(20.0);
    let sign = says_old(&r);
    let sent = try_turn_on(&mut r);
    assert!(
        sent.is_empty() || sign,
        "20 s without the registers, Turn on then Yes sent {sent:?} with nothing on the page saying the value is old: {}",
        controls_text(&r)
    );
}

#[test]
fn h8_with_the_whole_skipper_silent_the_controls_say_old_and_send_nothing() {
    let mut r = Rig::new(PHONE, true);
    r.wait(1.5);
    r.reads = Net::Hang;
    r.quiet = true;
    r.wait(20.0);
    r.reveal("hmi fill_weight");
    assert!(
        says_old(&r),
        "a silent Skipper, and the Controls say nothing of it: {}",
        controls_text(&r)
    );
    let sent = try_turn_on(&mut r);
    assert_eq!(sent, Vec::new(), "a silent Skipper's old value was written");
}

/// The page with its register list last answered at the returned page
/// time, and no read answered after it (each one hangs).
fn last_answered(size: Vec2) -> (Rig, f64) {
    let mut r = Rig::new(size, true);
    r.wait(1.5);
    let n = r.answered.len();
    r.until("a fresh answer", 3.0, |r| r.answered.len() > n);
    r.reads = Net::Hang;
    let t = *r.answered.last().unwrap();
    (r, t)
}

/// Frames until page time `t`.
fn wait_until(r: &mut Rig, t: f64) {
    while r.time < t {
        r.frame(vec![]);
    }
}

#[test]
fn h8_a_list_answered_4_s_ago_is_live_and_6_s_ago_is_old_and_sends_nothing() {
    let (mut r, t) = last_answered(PHONE);
    wait_until(&mut r, t + 4.0);
    r.reveal("hmi fill_weight");
    assert!(
        !says_old(&r),
        "a list answered 4 s ago is called old: {}",
        controls_text(&r)
    );
    r.tap("hmi act run_cmd");
    assert!(
        r.asking(),
        "4 s after the last answer Turn on does not ask: {}",
        controls_text(&r)
    );
    r.tap("hmi no");
    wait_until(&mut r, t + 6.0);
    r.reveal("hmi fill_weight");
    assert!(
        says_old(&r),
        "a list answered 6 s ago is not called old: {}",
        controls_text(&r)
    );
    let sent = try_turn_on(&mut r);
    assert!(!r.asking(), "Turn on on an old list asked");
    assert_eq!(sent, Vec::new(), "an old list's Turn on wrote");
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(false));
}

#[test]
fn h8_an_open_question_closes_when_the_list_goes_old_and_sends_nothing() {
    let (mut r, t) = last_answered(DESK);
    r.tap("hmi act run_cmd");
    assert!(r.asking(), "setup");
    wait_until(&mut r, t + 6.5);
    assert!(
        !r.asking(),
        "the question stayed up over an old list: {}",
        controls_text(&r)
    );
    r.wait(1.0);
    assert_eq!(r.sent, Vec::new(), "the question closed by the old list wrote");
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(false));
}

#[test]
fn h8_controls_come_back_when_the_list_is_answered_again() {
    let (mut r, t) = last_answered(PHONE);
    wait_until(&mut r, t + 8.0);
    r.reveal("hmi fill_weight");
    assert!(says_old(&r), "setup: {}", controls_text(&r));
    r.reads = Net::Up;
    // The hung read is asked again within 15 s of being sent.
    r.until("the list is current again", 17.0, |r| !says_old(r));
    r.tap("hmi act run_cmd");
    assert!(
        r.asking(),
        "a current list again, and Turn on does not ask: {}",
        controls_text(&r)
    );
    r.yes();
    r.until("run_cmd is on at the Skipper", 5.0, |r| {
        r.sk.value("run_cmd") == Json::Bool(true)
    });
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
}

// ---- Round 3 (2026-12-13): Yes waits, a lost change times out, the
// number sent is the number asked about ----

/// Taps at `at` `n` times, `gap` page seconds apart: press and release
/// one frame each, as a finger does.
fn taps_at(r: &mut Rig, at: Pos2, n: usize, gap: f64) {
    r.frame(vec![Event::PointerMoved(at)]);
    for k in 0..n {
        if k > 0 {
            r.wait(gap);
        }
        for pressed in [true, false] {
            r.frame(vec![Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
    }
}

/// Opens the question on `act` by a tap; the page time it came up.
fn ask_by_tap(r: &mut Rig, act: &str) -> f64 {
    r.tap(act);
    assert!(r.asking(), "setup: {act} asks; on screen: {:?}", r.keys());
    r.time
}

#[test]
fn r3_a_double_or_triple_tap_on_set_or_turn_on_never_sends() {
    let mut bad = Vec::new();
    for size in [PHONE, DESK] {
        for (act, typed) in [("hmi act sp", Some(("sp", "5"))), ("hmi act run_cmd", None)] {
            for n in [2, 3] {
                for gap in [0.05, 0.15, 0.25] {
                    let mut r = Rig::new(size, true);
                    if let Some((name, v)) = typed {
                        r.type_in(name, v);
                    }
                    let at = r.reveal(act);
                    taps_at(&mut r, at, n, gap);
                    r.wait(1.0);
                    if !r.sent.is_empty() {
                        bad.push(format!(
                            "{n} taps {gap} s apart on {act} at {} pt sent {:?}",
                            size.x, r.sent
                        ));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn r3_yes_takes_no_press_at_0_3_s_and_the_same_press_at_0_8_s_sends() {
    let mut r = Rig::new(PHONE, true);
    let t0 = ask_by_tap(&mut r, "hmi act run_cmd");
    let at = r.reveal("hmi yes");
    while r.time < t0 + 0.3 {
        r.frame(vec![]);
    }
    taps_at(&mut r, at, 1, 0.0);
    r.wait(0.1);
    assert_eq!(r.sent, Vec::new(), "Yes at 0.3 s sent");
    assert!(r.asking(), "Yes at 0.3 s closed the question");
    while r.time < t0 + 0.8 {
        r.frame(vec![]);
    }
    let at = r.reveal("hmi yes");
    taps_at(&mut r, at, 1, 0.0);
    r.wait(0.5);
    assert_eq!(r.sent.len(), 1, "Yes at 0.8 s: {:?}", r.sent);
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(true));
}

#[test]
fn r3_keys_inside_the_moment_never_answer_yes() {
    for key in [egui::Key::Enter, egui::Key::Space] {
        let mut r = Rig::new(DESK, true);
        r.tab_to("hmi act run_cmd");
        r.key(key);
        assert!(r.asking(), "setup: {key:?} on Turn on asks");
        let t0 = r.time;
        // Tab through the first half second, pressing the key whenever
        // Yes has the focus (a disabled Yes may not take the focus at all).
        let mut pressed_on_yes = Vec::new();
        while r.time < t0 + 0.5 {
            r.key(egui::Key::Tab);
            if r.focused().as_deref() == Some("hmi yes") {
                pressed_on_yes.push(r.time - t0);
                r.key(key);
            }
        }
        r.wait(0.3);
        assert_eq!(
            r.sent,
            Vec::new(),
            "{key:?} on Yes at {pressed_on_yes:?} s after the question sent"
        );
    }
}

#[test]
fn r3_cancel_works_at_once() {
    let mut r = Rig::new(PHONE, true);
    let t0 = ask_by_tap(&mut r, "hmi act run_cmd");
    r.tap("hmi no");
    // Before Yes would take a press.
    assert!(r.time - t0 < 0.55, "setup: Cancel tapped at {} s", r.time - t0);
    assert!(
        !r.asking(),
        "Cancel {} s after the question did not close it",
        r.time - t0
    );
    r.wait(1.0);
    assert_eq!(r.sent, Vec::new());
}

#[test]
fn r3_a_change_unanswered_for_10_s_is_given_up_and_a_late_answer_tells_the_truth() {
    let mut r = asked_run_cmd(PHONE);
    r.writes = Net::Hang;
    r.yes();
    let t0 = r.sent.first().expect("Yes sent").0;
    while r.time < t0 + 9.0 {
        r.frame(vec![]);
    }
    let t = row(&mut r, "run_cmd");
    assert!(t.contains("Sending"), "9 s in, not Sending…: {t}");
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(!r.asking(), "9 s into an unanswered change, Set asked");
    while r.time < t0 + 11.0 {
        r.frame(vec![]);
    }
    let t = row(&mut r, "run_cmd");
    assert!(
        t.contains(
            "The Skipper did not answer in 10 seconds, so it is not known whether run_cmd was changed. \
             Check its value here before you try again."
        ),
        "11 s in: {t}"
    );
    assert!(!says_nothing_changed(&t), "{t}");
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(
        r.asking(),
        "11 s in, the controls are still off: fill_weight row {:?}; the page: {}",
        row(&mut r, "fill_weight"),
        r.said()
    );
    r.tap("hmi no");
    // The list is read again after the give-up.
    let n = r.answered.len();
    r.until("the list is read again", 3.0, |r| r.answered.len() > n);
    // The Skipper's answer arrives late: it was changed.
    r.release_held();
    r.wait(0.5);
    let t = row(&mut r, "run_cmd");
    assert!(t.contains("run_cmd was changed."), "after the late answer: {t}");
    assert!(
        !t.contains("did not answer in 10 seconds"),
        "the give-up line stayed beside the truth: {t}"
    );
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(true));
}

#[test]
fn r3_yes_sends_the_number_the_question_shows() {
    let mut r = Rig::new(DESK, true);
    for (name, typed, shown, value) in [
        ("fill_weight", "120.57", "Set fill_weight to 120.6 g?", 120.6),
        ("fill_weight", "500.04", "Set fill_weight to 500.0 g?", 500.0),
        ("fill_weight", "49.96", "Set fill_weight to 50.0 g?", 50.0),
        ("sp", "0.1", "Set sp to 0.1?", 0.1),
        ("sp", "16777217", "Set sp to 16777216?", 16_777_216.0),
    ] {
        let from = r.sent.len();
        r.type_in(name, typed);
        r.tap(&format!("hmi act {name}"));
        assert!(
            r.asking(),
            "{typed} into {name} was refused: {}",
            row(&mut r, name)
        );
        assert!(
            r.question().contains(shown),
            "{typed} into {name}: the question is {:?}",
            r.question()
        );
        r.yes();
        r.wait(0.3);
        let sent = r.sent_since(from);
        assert_eq!(sent.len(), 1, "{typed}: {sent:?}");
        let v = serde_json::from_str::<Json>(&sent[0].2).unwrap()["value"].as_f64();
        assert_eq!(
            v,
            Some(value),
            "{typed} into {name}: asked {shown:?}, sent {}",
            sent[0].2
        );
    }
}

#[test]
fn r3_a_number_32_bits_cannot_hold_or_past_a_limit_once_rounded_is_refused() {
    let mut r = Rig::new(DESK, true);
    for (name, typed, line) in [
        ("sp", "1e39", "Enter a number"),
        ("sp", "-1e39", "Enter a number"),
        ("fill_weight", "500.06", "Enter a number from 50.0 to 500.0 g."),
        ("fill_weight", "49.94", "Enter a number from 50.0 to 500.0 g."),
    ] {
        r.type_in(name, typed);
        r.tap(&format!("hmi act {name}"));
        assert!(
            !r.asking(),
            "{typed} into {name} was asked about: {:?}",
            r.question()
        );
        let t = row(&mut r, name);
        assert!(
            t.contains(line) || r.said().contains(line),
            "{typed} into {name}: row {t}; field {:?}; the page: {}",
            r.text_in(&format!("hmi field {name}")),
            r.said()
        );
    }
    assert_eq!(r.sent, Vec::new());
}

#[test]
fn r3_turn_on_closes_when_someone_else_turns_it_on_and_set_stays() {
    let mut r = asked_run_cmd(PHONE);
    let (s, b) =
        r.sk.call("PUT", "/api/registers/run_cmd", None, br#"{"value": true}"#);
    assert_eq!(s, 200, "setup: another HMI turns run_cmd on: {b}");
    r.until("the Turn on question closes", 4.0, |r| !r.asking());
    r.wait(1.0);
    assert_eq!(r.sent, Vec::new(), "the closed question sent");
    // A number's question stays up when its value moves.
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(r.asking(), "setup");
    let (s, b) =
        r.sk.call("PUT", "/api/registers/fill_weight", None, br#"{"value": 200}"#);
    assert_eq!(s, 200, "setup: {b}");
    r.until("the page reads 200 g", 4.0, |r| {
        shown_now(r, "fill_weight").contains("200.0")
    });
    assert!(r.asking(), "Set's question closed when fill_weight moved");
    r.yes();
    r.wait(0.3);
    assert_eq!(r.sk.value("fill_weight").as_f64(), Some(120.5));
}

#[test]
fn r3_an_error_status_says_it_is_not_known_and_a_4xx_shows_the_skippers_words() {
    for (status, body) in [
        (500, r#"{"error":"it broke"}"#),
        (502, "<html>Bad Gateway</html>"),
        (503, ""),
        (302, ""),
    ] {
        let mut r = asked_run_cmd(PHONE);
        r.writes = Net::Gateway(status, body);
        r.yes();
        r.wait(0.5);
        let t = row(&mut r, "run_cmd");
        let want = format!(
            "The Skipper answered with an error (HTTP {status}), so it is not known whether run_cmd was changed. \
             Check its value here before you try again."
        );
        assert!(t.contains(&want), "a {status}: the row says {t}");
        assert!(!says_nothing_changed(&t), "a {status}: {t}");
    }
    let mut r = asked_run_cmd(PHONE);
    r.writes = Net::Gateway(429, r#"{"error":"too many requests, wait a moment"}"#);
    r.yes();
    r.wait(0.5);
    let t = row(&mut r, "run_cmd");
    assert!(t.contains("too many requests, wait a moment"), "a 429: {t}");
}

#[test]
fn r3_back_on_the_monitor_no_controls_show_until_a_list_is_answered() {
    let mut r = Rig::new(PHONE, true);
    r.app.screen = crate::app::Screen::Editor;
    r.wait(3.0);
    r.reads = Net::Hang;
    r.app.open_monitor();
    let end = r.time + 8.0;
    while r.time < end {
        r.frame(vec![]);
        assert!(
            !r.keys()
                .iter()
                .any(|k| k.starts_with("hmi act") || k.starts_with("hmi field")),
            "{:.1} s back on the Monitor, before any list was answered, controls show: {:?}",
            r.time - (end - 8.0),
            r.keys()
        );
        assert!(
            !says_old(&r),
            "a list never asked for is called old: {}",
            controls_text(&r)
        );
    }
}

#[test]
fn r3_a_kind_of_value_the_page_does_not_know_gets_no_control() {
    let mut r = Rig::off(DESK, true, true);
    r.extra_row = Some(serde_json::json!({
        "access": "read/write", "address": 50, "bound": true, "count": 4, "decimals": null,
        "format": "f64", "max": null, "min": null, "name": "lreal_x", "number": 51,
        "read_fc": "3", "table": "hr", "type": "lreal", "unit": null, "value": 1.5,
        "write": "open", "write_fc": "16"
    }));
    r.until("the controls are drawn", 10.0, |r| r.has("hmi act run_cmd"));
    r.wait(1.5);
    for k in ["hmi act lreal_x", "hmi field lreal_x"] {
        assert!(!r.has(k), "{k} drawn for a type the page does not know");
    }
}

#[test]
fn r3_the_refusal_line_goes_when_the_field_changes() {
    let mut r = Rig::new(DESK, true);
    r.type_in("fill_weight", "999");
    r.tap("hmi act fill_weight");
    let t = row(&mut r, "fill_weight");
    assert!(t.contains("Enter a number from 50.0 to 500.0 g."), "setup: {t}");
    r.tap("hmi field fill_weight");
    r.frame(vec![Event::Key {
        key: egui::Key::Backspace,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    r.frame(vec![]);
    r.frame(vec![]);
    let t = row(&mut r, "fill_weight");
    assert!(
        t.contains("fill_weight") && !t.contains("Enter a number from 50.0 to 500.0 g."),
        "the refusal stayed after the field changed: {t}"
    );
}

#[test]
fn r3_focus_and_text_stay_in_a_field_when_a_row_above_it_goes() {
    let mut r = Rig::new(DESK, true);
    r.tab_to("hmi field recipe");
    r.frame(vec![Event::Text("7".into())]);
    // Behind the page, fill_weight (the row above) stops being an input.
    let deploy = serde_json::json!({ "source": FILL_NO_WEIGHT }).to_string();
    let (s, b) =
        r.sk.call("PUT", "/api/modules/fill", Some(TOKEN), deploy.as_bytes());
    assert!((200..300).contains(&s), "setup: {s} {b}");
    r.until("fill_weight is no control", 5.0, |r| {
        !r.has("hmi act fill_weight")
    });
    r.wait(0.5);
    assert_eq!(
        r.focused().as_deref(),
        Some("hmi field recipe"),
        "the focus left recipe's field when the row above went"
    );
    r.frame(vec![Event::Text("1".into())]);
    r.tap("hmi act recipe");
    assert!(
        r.question().contains("71"),
        "recipe's field lost its text: {:?}",
        r.question()
    );
}

// ---- Round 4 (2026-12-13): the answers sit below where the control was,
// and a late answer is not the next change's ----

/// The page with `run_cmd` on at the Skipper and Turn off drawn.
fn with_run_cmd_on(size: Vec2) -> Rig {
    let mut r = Rig::new(size, true);
    let (s, b) =
        r.sk.call("PUT", "/api/registers/run_cmd", None, br#"{"value": true}"#);
    assert_eq!(s, 200, "setup: {b}");
    r.until("the page reads run_cmd on", 4.0, |r| {
        r.app
            .boxv
            .as_ref()
            .unwrap()
            .hmi
            .rows
            .iter()
            .any(|row| row.name == "run_cmd" && row.value == Some(crate::hmi::Val::Bool(true)))
    });
    r.frame(vec![]);
    assert!(
        row(&mut r, "run_cmd").contains("Turn off"),
        "setup: {}",
        row(&mut r, "run_cmd")
    );
    r
}

/// The writable controls of the fixture, each as the page to start from,
/// its act key and what to type first.
/// A control to try: what it is, its act key, and what to type first.
type Writable = (&'static str, &'static str, Option<(&'static str, &'static str)>);

fn writable() -> Vec<Writable> {
    vec![
        ("Set sp", "hmi act sp", Some(("sp", "5"))),
        (
            "Set fill_weight",
            "hmi act fill_weight",
            Some(("fill_weight", "120.5")),
        ),
        ("Set recipe", "hmi act recipe", Some(("recipe", "7"))),
        ("Turn on", "hmi act run_cmd", None),
        ("Turn off", "hmi act run_cmd", None),
    ]
}

fn start(size: Vec2, what: &str, typed: Option<(&str, &str)>) -> Rig {
    let mut r = if what == "Turn off" {
        with_run_cmd_on(size)
    } else {
        Rig::new(size, true)
    };
    if let Some((name, v)) = typed {
        r.type_in(name, v);
    }
    r
}

#[test]
fn r4_slow_repeated_taps_where_the_control_was_never_answer() {
    let mut bad = Vec::new();
    for size in [PHONE, DESK] {
        for (what, act, typed) in writable() {
            if what == "Set fill_weight" || what == "Set recipe" {
                continue; // sp is the short-named number
            }
            for n in [3, 5] {
                for gap in [0.31, 0.7] {
                    let mut r = start(size, what, typed);
                    let at = r.reveal(act);
                    taps_at(&mut r, at, n, gap);
                    r.wait(1.0);
                    let how = format!("{n} taps {gap} s apart on {what} at {} pt", size.x);
                    if !r.sent.is_empty() {
                        bad.push(format!("{how} sent {:?}", r.sent));
                    } else if !r.asking() {
                        bad.push(format!("{how} answered the question (it closed)"));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn r4_yes_is_never_where_the_control_was() {
    let mut bad = Vec::new();
    for size in [PHONE, DESK] {
        for (what, act, typed) in writable() {
            let mut r = start(size, what, typed);
            let at = r.reveal(act);
            r.frame(vec![Event::PointerMoved(at)]);
            let was = r.rect(act);
            for pressed in [true, false] {
                r.frame(vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            if !r.asking() {
                r.frame(vec![]);
            }
            assert!(r.asking(), "setup: {what} at {} pt asks: {:?}", size.x, r.keys());
            for k in ["hmi yes", "hmi no"] {
                let o = r.rect(k).intersect(was);
                if o.width() > 0.0 && o.height() > 0.0 {
                    bad.push(format!(
                        "{what} at {} pt: {k} {:?} overlaps where the control was {was:?}",
                        size.x,
                        r.rect(k)
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn r4_after_set_at_the_bottom_of_the_view_the_answers_come_into_view_by_themselves() {
    let mut bad = Vec::new();
    for size in [PHONE, DESK] {
        for (what, act, typed) in writable() {
            let mut r = start(size, what, typed);
            // Scrolled down just far enough: the control sits at the
            // bottom of what the page shows.
            r.reveal(act);
            let gap = r.view().bottom() - r.rect(act).bottom();
            if gap > 120.0 {
                bad.push(format!(
                    "setup: {what} at {} pt is {gap} pt above the bottom",
                    size.x
                ));
                continue;
            }
            let at = r.rect(act).center();
            taps_at(&mut r, at, 1, 0.0);
            r.wait(0.5);
            assert!(r.asking(), "setup: {what} asks");
            let view = r.view();
            for k in ["hmi yes", "hmi no"] {
                if !view.contains_rect(r.rect(k)) {
                    bad.push(format!(
                        "{what} at {} pt: {k} {:?} is outside the view {view:?} with no scroll by the person",
                        size.x,
                        r.rect(k)
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The held writes of `name`, answered now: by the Skipper (`real`), or
/// lost on the way back after the Skipper took them.
fn release_writes(r: &mut Rig, name: &str, real: bool) {
    let (mine, rest): (Vec<PReq>, Vec<PReq>) = std::mem::take(&mut r.held)
        .into_iter()
        .partition(|q| matches!(&q.call, PCall::Register(n) if n == name));
    r.held = rest;
    assert!(!mine.is_empty(), "setup: no held write of {name}");
    for q in mine {
        let a = r.to_skipper(&q);
        let a = if real {
            a
        } else {
            Answer {
                status: 0,
                retry_after: None,
                body: NO_ANSWER.into(),
            }
        };
        r.late.push((q.call, a));
    }
}

#[test]
fn r4_a_late_answer_to_a_change_given_up_on_is_not_the_next_changes() {
    for real in [false, true] {
        let mut r = asked_run_cmd(PHONE);
        r.writes = Net::Hang;
        r.yes();
        let t_a = r.sent.last().expect("A sent").0;
        while r.time < t_a + 12.0 {
            r.frame(vec![]);
        }
        let t = row(&mut r, "run_cmd");
        assert!(
            t.contains("did not answer in 10 seconds"),
            "setup: A given up: {t}"
        );
        r.type_in("fill_weight", "120.5");
        r.tap("hmi act fill_weight");
        r.yes();
        let t_b = r.sent.last().unwrap().0;
        assert_eq!(r.sent.len(), 2, "setup: {:?}", r.sent);
        r.wait(0.5);
        // A's answer arrives now.
        release_writes(&mut r, "run_cmd", real);
        r.wait(0.5);
        let how = if real { "A's 200" } else { "A's lost answer" };
        let t = row(&mut r, "fill_weight");
        assert!(t.contains("Sending"), "after {how}, B is no longer Sending…: {t}");
        r.tap("hmi act run_cmd");
        assert!(
            !r.asking(),
            "after {how}, the controls are on while B is on its way"
        );
        if real {
            let t = row(&mut r, "run_cmd");
            assert!(
                t.contains("run_cmd was changed."),
                "after {how}: run_cmd's line is {t}"
            );
        }
        // B keeps its own wait.
        while r.time < t_b + 9.0 {
            r.frame(vec![]);
        }
        let t = row(&mut r, "fill_weight");
        assert!(t.contains("Sending"), "{how}: 9 s after B, not Sending…: {t}");
        while r.time < t_b + 11.0 {
            r.frame(vec![]);
        }
        let t = row(&mut r, "fill_weight");
        assert!(
            t.contains("The Skipper did not answer in 10 seconds, so it is not known whether fill_weight was changed."),
            "{how}: 11 s after B: {t}"
        );
        // Then B's own answer: the truth.
        release_writes(&mut r, "fill_weight", true);
        r.wait(0.5);
        let t = row(&mut r, "fill_weight");
        assert!(
            t.contains("fill_weight was changed."),
            "{how}: after B's answer: {t}"
        );
        assert_eq!(r.sk.value("fill_weight").as_f64(), Some(120.5));
    }
}

// ---- Round 5 (2026-12-13): the answers sit clear of the button that
// opened the question, at every width and scale ----

/// Narrow phones (where the answers may fall back to one place), a wide
/// desk and televisions (the Monitor's text scale grows with the screen).
const SIZES: [Vec2; 6] = [
    Vec2::new(300.0, 844.0),
    Vec2::new(320.0, 844.0),
    Vec2::new(360.0, 844.0),
    Vec2::new(2560.0, 1000.0),
    Vec2::new(1920.0, 1080.0),
    Vec2::new(3840.0, 2160.0),
];

/// Where the answers to `what` sit, opened by a tap on `act` at the
/// bottom of the view; what is wrong with it.
fn placement(size: Vec2, what: &str, act: &str, typed: Option<(&str, &str)>) -> Vec<String> {
    let mut bad = Vec::new();
    let mut r = start(size, what, typed);
    let at = r.reveal(act);
    r.frame(vec![Event::PointerMoved(at)]);
    let was = r.rect(act);
    taps_at(&mut r, at, 1, 0.0);
    r.frame(vec![]);
    let how = format!("{what} at {}x{}", size.x, size.y);
    if !r.asking() {
        return vec![format!("{how}: the tap did not ask")];
    }
    r.wait(0.3);
    let view = r.view();
    for k in ["hmi yes", "hmi no"] {
        let h = r.rect(k);
        if h.intersect(was).is_positive() {
            bad.push(format!("{how}: {k} {h:?} overlaps where the control was {was:?}"));
        }
        if !view.contains_rect(h) {
            bad.push(format!("{how}: {k} {h:?} is not in view {view:?}"));
        }
        if h.left() < -1.0 || h.right() > size.x + 1.0 {
            bad.push(format!("{how}: {k} {h:?} off the screen"));
        }
    }
    // The finger, still where the control was, taps again and again.
    for _ in 0..3 {
        r.wait(0.7);
        taps_at(&mut r, at, 1, 0.0);
    }
    r.wait(0.5);
    if !r.sent.is_empty() {
        bad.push(format!("{how}: taps where the control was sent {:?}", r.sent));
    } else if !r.asking() {
        bad.push(format!("{how}: taps where the control was closed the question"));
    }
    bad
}

#[test]
fn r5_at_narrow_wide_and_tv_sizes_the_answers_stay_clear_and_repeated_taps_land_on_nothing() {
    let mut bad = Vec::new();
    for size in SIZES {
        for (what, act, typed) in writable() {
            bad.extend(placement(size, what, act, typed));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn r5_the_controls_and_their_question_fit_at_narrow_wide_and_tv_sizes() {
    let mut bad = Vec::new();
    for size in SIZES {
        for (what, act, typed) in writable() {
            let mut r = start(size, what, typed);
            r.reveal(act);
            bad.extend(misfits(&mut r, &format!("{what} before")));
            r.tap(act);
            r.wait(0.3);
            if r.asking() {
                r.reveal("hmi yes");
                bad.extend(misfits(&mut r, &format!("{what}'s question")));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn r5_the_keyboard_reaches_yes_and_cancel_on_a_phone() {
    for (what, act, typed) in writable() {
        for key in [egui::Key::Enter, egui::Key::Space] {
            // Yes: one write.
            let mut r = start(PHONE, what, typed);
            r.tap(act);
            assert!(r.asking(), "setup: {what}");
            r.wait(YES_AFTER + 0.1);
            r.tab_to("hmi yes");
            r.key(key);
            r.wait(0.5);
            assert_eq!(
                r.sent.len(),
                1,
                "{key:?} on Yes for {what} at 390 pt: {:?}",
                r.sent
            );
            // Cancel: nothing.
            let mut r = start(PHONE, what, typed);
            r.tap(act);
            r.tab_to("hmi no");
            r.key(key);
            r.wait(0.5);
            assert!(
                !r.asking(),
                "{key:?} on Cancel for {what} at 390 pt left the question up"
            );
            assert_eq!(r.sent, Vec::new(), "{key:?} on Cancel for {what} wrote");
        }
    }
}

#[test]
fn r5_a_key_that_opens_the_question_on_a_phone_never_answers_it() {
    for (what, act, typed) in writable() {
        for key in [egui::Key::Enter, egui::Key::Space] {
            let mut r = start(PHONE, what, typed);
            r.tab_to(act);
            r.key(key);
            assert!(r.asking(), "setup: {key:?} on {what} asks");
            // The same key again, at once and after the moment.
            r.key(key);
            r.wait(YES_AFTER + 0.2);
            r.key(key);
            r.wait(0.5);
            assert_eq!(
                r.sent,
                Vec::new(),
                "{key:?} pressed again after opening {what} at 390 pt wrote"
            );
        }
    }
}

// ---- Round 6 (2026-12-13): the same change tried again after a give-up
// is not confused with the first ----

/// The held writes of `name`, answered now as no answer at all: the
/// Skipper never saw them.
fn drop_writes(r: &mut Rig, name: &str) {
    let (mine, rest): (Vec<PReq>, Vec<PReq>) = std::mem::take(&mut r.held)
        .into_iter()
        .partition(|q| matches!(&q.call, PCall::Register(n) if n == name));
    r.held = rest;
    assert!(!mine.is_empty(), "setup: no held write of {name}");
    for q in mine {
        r.late.push((
            q.call,
            Answer {
                status: 0,
                retry_after: None,
                body: NO_ANSWER.into(),
            },
        ));
    }
}

/// Turn on for `run_cmd` sent and held until it is given up at 10 s;
/// the page time it was sent.
fn given_up_run_cmd() -> (Rig, f64) {
    let mut r = asked_run_cmd(DESK);
    r.writes = Net::Hang;
    r.yes();
    let t = r.sent.last().expect("Turn on sent").0;
    while r.time < t + 10.5 {
        r.frame(vec![]);
    }
    let line = row(&mut r, "run_cmd");
    assert!(
        line.contains("did not answer in 10 seconds"),
        "setup: given up: {line}"
    );
    r.writes = Net::Up;
    (r, t)
}

#[test]
fn r6_after_a_give_up_that_value_takes_no_press_until_its_answer_and_others_do() {
    let (mut r, t) = given_up_run_cmd();
    while r.time < t + 12.0 {
        r.frame(vec![]);
    }
    // By tap.
    r.tap("hmi act run_cmd");
    assert!(
        !r.asking(),
        "12 s in, before the given-up change's answer, Turn on asked"
    );
    // By key, if it can take the focus at all.
    for _ in 0..60 {
        if r.focused().as_deref() == Some("hmi act run_cmd") {
            r.key(egui::Key::Enter);
            break;
        }
        r.key(egui::Key::Tab);
    }
    assert!(!r.asking(), "12 s in, Enter on Turn on asked");
    // Another value is not held.
    r.type_in("fill_weight", "120.5");
    r.tap("hmi act fill_weight");
    assert!(
        r.asking(),
        "fill_weight is held by run_cmd's give-up: {}",
        r.said()
    );
    r.tap("hmi no");
    assert_eq!(r.sent.len(), 1, "{:?}", r.sent);
    // The given-up change's answer: it never reached the Skipper.
    drop_writes(&mut r, "run_cmd");
    r.wait(0.5);
    r.tap("hmi act run_cmd");
    assert!(
        r.asking(),
        "after the given-up change's answer, Turn on is still off"
    );
    r.yes();
    r.wait(0.5);
    assert_eq!(r.sent.len(), 2, "{:?}", r.sent);
    assert_eq!(r.sk.value("run_cmd"), Json::Bool(true));
    let t2 = row(&mut r, "run_cmd");
    assert!(t2.contains("run_cmd was changed."), "the second try's 200: {t2}");
    let all = rows_text(&mut r);
    assert!(
        !all.contains("Sending"),
        "still Sending… after the second try's 200: {all}"
    );
}

/// The given-up change held with no answer past the hold, and a second
/// try made then; the page with its answer in.
fn second_try_after_the_hold() -> Rig {
    let (mut r, t) = given_up_run_cmd();
    // 10 s after the give-up the control works without the first's answer.
    while r.time < t + 20.6 {
        r.frame(vec![]);
    }
    r.tap("hmi act run_cmd");
    assert!(r.asking(), "10 s after the give-up, Turn on is still off");
    r.yes();
    r.wait(0.5);
    assert_eq!(r.sent.len(), 2, "{:?}", r.sent);
    assert_eq!(
        r.sk.value("run_cmd"),
        Json::Bool(true),
        "setup: the Skipper took the second try"
    );
    r
}

#[test]
fn r6_a_second_try_after_the_hold_is_reported_as_its_own() {
    let mut r = second_try_after_the_hold();
    let t2 = row(&mut r, "run_cmd");
    assert!(
        t2.contains("run_cmd was changed."),
        "the second try's 200 is not its own: {t2}"
    );
    let all = rows_text(&mut r);
    assert!(
        !all.contains("Sending"),
        "still Sending… after the second try's 200: {all}"
    );
}

#[test]
fn r6_the_first_tries_late_answer_after_the_hold_is_never_shown_as_the_seconds() {
    let mut r = second_try_after_the_hold();
    // The first try's answer comes at last: no answer at all.
    drop_writes(&mut r, "run_cmd");
    r.wait(0.5);
    let t3 = row(&mut r, "run_cmd");
    assert!(
        !t3.contains("not known whether run_cmd was changed"),
        "the first try's late no-answer was shown for the second, which the Skipper made: {t3}"
    );
    assert!(
        t3.contains("run_cmd was changed."),
        "after the first's late answer: {t3}"
    );
}

// ---- Round 7 (2026-12-13): a late refusal is shown, and a held value
// says what it waits for ----

/// What the Skipper says to a `fill_weight` outside its limits (captured
/// from helmsman-nodesim, 422).
const OUTSIDE: &str =
    r#"{"error":"fill_weight takes 50 to 500 g; the value sent is outside that. Nothing was changed."}"#;

const WAITING: &str = "Waiting for the Skipper's answer to the last change.";

/// The held writes of `name`, answered now with `status` and `body`, as
/// the Skipper (or the way back) gave them.
fn answer_held(r: &mut Rig, name: &str, status: u16, body: &str) {
    let (mine, rest): (Vec<PReq>, Vec<PReq>) = std::mem::take(&mut r.held)
        .into_iter()
        .partition(|q| matches!(&q.call, PCall::Register(n) if n == name));
    r.held = rest;
    assert!(!mine.is_empty(), "setup: no held write of {name}");
    for q in mine {
        r.late.push((
            q.call,
            Answer {
                status,
                retry_after: None,
                body: body.into(),
            },
        ));
    }
}

/// `name` set to `typed` with Yes, held, and given up on at 10 s.
fn given_up_set(name: &str, typed: &str, token: bool) -> Rig {
    let mut r = Rig::new(DESK, true);
    if !token {
        // The browser keeps a token the Skipper no longer takes.
        r.token = Some("not-the-token".into());
    }
    r.type_in(name, typed);
    r.tap(&format!("hmi act {name}"));
    assert!(r.asking(), "setup: {name} asks");
    r.writes = Net::Hang;
    r.yes();
    let t = r.sent.last().expect("sent").0;
    while r.time < t + 10.5 {
        r.frame(vec![]);
    }
    assert!(
        row(&mut r, name).contains(&format!("not known whether {name} was changed")),
        "setup: given up: {}",
        row(&mut r, name)
    );
    r
}

#[test]
fn r7_a_late_real_answer_replaces_the_not_known_line_with_what_the_skipper_said() {
    // A 401: the token is refused.
    let mut r = given_up_set("recipe", "7", false);
    r.release_held();
    r.wait(0.5);
    let t = row(&mut r, "recipe");
    assert!(
        t.contains("recipe is locked. Changing it takes the Skipper's token")
            && t.contains("Nothing was changed."),
        "a late 401: {t}"
    );
    assert!(
        !t.contains("not known whether recipe was changed"),
        "a late 401 kept not known: {t}"
    );
    assert_eq!(
        r.sk.value("recipe"),
        serde_json::json!(0),
        "setup: the Skipper refused it"
    );
    // A 422 with the Skipper's own words.
    let mut r = given_up_set("fill_weight", "120.5", true);
    answer_held(&mut r, "fill_weight", 422, OUTSIDE);
    r.wait(0.5);
    let t = row(&mut r, "fill_weight");
    assert!(
        t.contains("fill_weight takes 50 to 500 g; the value sent is outside that. Nothing was changed."),
        "a late 422: {t}"
    );
    assert!(
        !t.contains("not known whether fill_weight was changed"),
        "a late 422 kept not known: {t}"
    );
    // A 200.
    let mut r = given_up_set("fill_weight", "120.5", true);
    r.release_held();
    r.wait(0.5);
    let t = row(&mut r, "fill_weight");
    assert!(t.contains("fill_weight was changed."), "a late 200: {t}");
    assert!(!t.contains("not known"), "a late 200 kept not known: {t}");
}

#[test]
fn r7_a_late_no_answer_keeps_the_not_known_line() {
    let mut r = given_up_set("fill_weight", "120.5", true);
    drop_writes(&mut r, "fill_weight");
    r.wait(0.5);
    let t = row(&mut r, "fill_weight");
    assert!(
        t.contains("not known whether fill_weight was changed"),
        "a late status 0: {t}"
    );
    assert!(!says_nothing_changed(&t), "{t}");
}

#[test]
fn r7_a_phone_woken_after_yes_ends_on_the_refusal() {
    let mut r = Rig::new(PHONE, true);
    r.token = Some("not-the-token".into());
    r.type_in("recipe", "7");
    r.tap("hmi act recipe");
    r.writes = Net::Hang;
    r.yes();
    assert_eq!(r.sent.len(), 1, "setup: {:?}", r.sent);
    // The phone sleeps; the Skipper's refusal waits in the queue, and the
    // first frame back is 30 s later.
    let q = r.held.pop().expect("held");
    let a = r.to_skipper(&q);
    assert_eq!(a.status, 401, "setup: the Skipper refuses: {}", a.body);
    r.late.push((q.call, a));
    r.time += 30.0;
    r.frame(vec![]);
    r.wait(0.3);
    let t = row(&mut r, "recipe");
    assert!(
        t.contains("recipe is locked. Changing it takes the Skipper's token"),
        "woken after Yes, the row ends on: {t}"
    );
    assert!(
        !t.contains("not known whether recipe was changed"),
        "woken after Yes: {t}"
    );
}

#[test]
fn r7_a_held_value_says_what_it_waits_for_until_the_hold_ends() {
    // Ended by the answer.
    let mut r = given_up_set("fill_weight", "120.5", true);
    r.wait(1.0);
    let t = row(&mut r, "fill_weight");
    assert!(t.contains(WAITING), "held after the give-up: {t}");
    assert!(
        !row(&mut r, "run_cmd").contains(WAITING),
        "run_cmd is not held: {}",
        row(&mut r, "run_cmd")
    );
    drop_writes(&mut r, "fill_weight");
    r.wait(0.5);
    let t = row(&mut r, "fill_weight");
    assert!(
        !t.contains(WAITING),
        "the answer came, and the row still waits: {t}"
    );
    // Ended by the 10 s.
    let mut r = given_up_set("fill_weight", "120.5", true);
    let t0 = r.time;
    r.wait(1.0);
    assert!(row(&mut r, "fill_weight").contains(WAITING), "setup");
    while r.time < t0 + 10.5 {
        r.frame(vec![]);
    }
    let t = row(&mut r, "fill_weight");
    assert!(
        !t.contains(WAITING),
        "10 s after the give-up the row still waits: {t}"
    );
    r.type_in("fill_weight", "130");
    r.tap("hmi act fill_weight");
    assert!(r.asking(), "the hold is over, and Set does not ask: {t}");
}

// ---- Round 8 (2026-12-15): nothing above the Controls moves them ----

/// Where every control, row and answer button of the Controls is.
fn layout(r: &Rig) -> Vec<(String, Rect)> {
    let mut v: Vec<(String, Rect)> = r
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k.starts_with("hmi"))
        .cloned()
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// Whether the page holds a recent late scan for the Skipper's program
/// (what the scan card draws "ran late just now" from; the card itself is
/// scrolled out of the frame when the Controls are in view).
fn reports_late(r: &Rig) -> bool {
    r.app
        .boxv
        .as_ref()
        .is_some_and(|b| b.state.modules.iter().any(|m| m.overrun_ago.is_some()))
}

/// What moved between two layouts, in words.
fn moved(was: &[(String, Rect)], now: &[(String, Rect)]) -> Vec<String> {
    let mut out = Vec::new();
    for (k, a) in was {
        match now.iter().find(|(n, _)| n == k) {
            None => out.push(format!("{k} is gone (was {a:?})")),
            Some((_, b)) if b != a => out.push(format!(
                "{k} moved from {a:?} to {b:?} (dx {}, dy {}, dh {})",
                b.min.x - a.min.x,
                b.min.y - a.min.y,
                b.height() - a.height()
            )),
            _ => {}
        }
    }
    for (k, b) in now {
        if !was.iter().any(|(n, _)| n == k) {
            out.push(format!("{k} appeared at {b:?}"));
        }
    }
    out
}

/// Frames for `secs` of page time, each checked against `was`: what moved
/// at the first frame it did, and `stop` ends the run early.
fn hold_still(
    r: &mut Rig,
    was: &[(String, Rect)],
    secs: f64,
    mut stop: impl FnMut(&mut Rig) -> bool,
) -> Vec<String> {
    let end = r.time + secs;
    let mut bad = Vec::new();
    while r.time < end && !stop(r) {
        r.frame(vec![]);
        // The first frame that differs is the finding; the frames after it
        // only run the clock on.
        if !bad.is_empty() {
            continue;
        }
        let now = layout(r);
        let m = moved(was, &now);
        if !m.is_empty() {
            bad.push(format!("at page time {:.2} s: {}", r.time, m.join("; ")));
            continue;
        }
        if r.asking() {
            let (view, y, n) = (r.view(), r.rect("hmi yes"), r.rect("hmi no"));
            if !view.contains_rect(y) || !view.contains_rect(n) {
                bad.push(format!(
                    "at page time {:.2} s: yes {y:?} / no {n:?} not in view {view:?}",
                    r.time
                ));
            }
        }
    }
    bad
}

#[test]
fn m1_a_late_scan_line_coming_and_going_never_moves_a_control_or_an_open_question() {
    let mut bad = Vec::new();
    for size in [Vec2::new(320.0, 844.0), Vec2::new(360.0, 844.0)] {
        for (what, act, typed) in [
            ("Turn off", "hmi act run_cmd", None),
            ("Set sp", "hmi act sp", Some(("sp", "5"))),
        ] {
            LATE.with(|l| l.set(false));
            let how = format!("{what} at {}x{}", size.x, size.y);
            let mut r = start(size, what, typed);
            r.reveal(act);
            r.tap(act);
            assert!(r.asking(), "{how}: setup: the tap did not ask");
            r.wait(2.0);
            assert!(!reports_late(&r), "{how}: setup: late before the script");
            let calm = layout(&r);
            let view = r.view();
            assert!(
                view.contains_rect(r.rect("hmi yes")) && view.contains_rect(r.rect("hmi no")),
                "{how}: setup: yes/no not in view before any late scan"
            );

            // The Skipper reports a late scan.
            LATE.with(|l| l.set(true));
            let mut shown = false;
            let m = hold_still(&mut r, &calm, 20.0, |r| {
                shown = reports_late(r);
                shown
            });
            bad.extend(m.into_iter().map(|b| format!("{how}, late line coming: {b}")));
            assert!(
                shown,
                "{how}: the late-scan line never showed (the script is dead)"
            );
            let m = hold_still(&mut r, &calm, 1.5, |_| false);
            bad.extend(m.into_iter().map(|b| format!("{how}, late line showing: {b}")));

            // On time again.
            LATE.with(|l| l.set(false));
            let mut gone = false;
            let m = hold_still(&mut r, &calm, 60.0, |r| {
                gone = !reports_late(r);
                gone
            });
            bad.extend(m.into_iter().map(|b| format!("{how}, late line going: {b}")));
            assert!(gone, "{how}: the late-scan line never went");
            let m = hold_still(&mut r, &calm, 1.5, |_| false);
            bad.extend(m.into_iter().map(|b| format!("{how}, late line gone: {b}")));
        }
    }
    LATE.with(|l| l.set(false));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn m2_the_first_values_event_landing_after_the_controls_never_moves_a_control() {
    let mut bad = Vec::new();
    for size in [Vec2::new(320.0, 844.0), Vec2::new(360.0, 844.0), PHONE, DESK] {
        LATE.with(|l| l.set(false));
        let how = format!("{}x{}", size.x, size.y);
        let mut r = Rig::build_quiet(size, true, [true, true], true);
        r.until("the controls are drawn", 10.0, |r| r.has("hmi act run_cmd"));
        r.wait(1.0);
        assert!(
            r.quiet && r.heard == 0.0,
            "{how}: setup: a values event came already"
        );
        let before = layout(&r);
        r.quiet = false;
        let m = hold_still(&mut r, &before, 5.0, |r| r.heard > 0.0 && r.time > r.heard + 1.0);
        bad.extend(m.into_iter().map(|b| format!("{how}: {b}")));
        assert!(r.heard > 0.0, "{how}: the values event never came");
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The Skipper's page with `down` devices that do not answer and `forced`
/// signals set by hand listed beside the program (standing issues).
fn stand(r: &mut Rig, down: usize, forced: usize) {
    let b = r.bv();
    b.state.devices = (0..down)
        .map(|i| crate::remote::DeviceRow {
            name: format!("dev{i}"),
            state: "down".into(),
            error: Some("no answer".into()),
            address: None,
            transport: None,
            health: None,
        })
        .collect();
    b.state.signals = (0..forced)
        .map(|i| crate::remote::SignalRow {
            name: format!("sig{i}"),
            dir: "in".into(),
            unit: None,
            value: None,
            quality: "good".into(),
            point_error: None,
            forced: true,
            sim: false,
        })
        .collect();
}

/// Late scan on, off, as m1 does it, against `calm`; what moved.
fn late_cycle(r: &mut Rig, calm: &[(String, Rect)], how: &str, standing: (usize, usize)) -> Vec<String> {
    let mut bad = Vec::new();
    LATE.with(|l| l.set(true));
    let mut shown = false;
    let m = hold_still(r, calm, 20.0, |r| {
        stand(r, standing.0, standing.1);
        shown = reports_late(r);
        shown
    });
    bad.extend(m.into_iter().map(|b| format!("{how}, late line coming: {b}")));
    assert!(
        shown,
        "{how}: the late-scan line never showed (the script is dead)"
    );
    let m = hold_still(r, calm, 1.5, |r| {
        stand(r, standing.0, standing.1);
        false
    });
    bad.extend(m.into_iter().map(|b| format!("{how}, late line showing: {b}")));
    LATE.with(|l| l.set(false));
    let mut gone = false;
    let m = hold_still(r, calm, 60.0, |r| {
        stand(r, standing.0, standing.1);
        gone = !reports_late(r);
        gone
    });
    bad.extend(m.into_iter().map(|b| format!("{how}, late line going: {b}")));
    assert!(gone, "{how}: the late-scan line never went");
    let m = hold_still(r, calm, 1.5, |r| {
        stand(r, standing.0, standing.1);
        false
    });
    bad.extend(m.into_iter().map(|b| format!("{how}, late line gone: {b}")));
    bad
}

#[test]
fn m3_with_other_issues_standing_a_late_scan_coming_and_going_moves_no_control() {
    let mut bad = Vec::new();
    // (devices down, signals forced): with the late scan, 2, 3, 4 and
    // many issues listed.
    for (down, forced) in [(1, 0), (1, 1), (2, 1), (3, 6)] {
        for size in [Vec2::new(320.0, 844.0), Vec2::new(360.0, 844.0)] {
            LATE.with(|l| l.set(false));
            let how = format!("{down} devices down, {forced} forced at {}x{}", size.x, size.y);
            let mut r = Rig::new(size, true);
            stand(&mut r, down, forced);
            r.wait(1.0);
            r.type_in("sp", "5");
            r.tap("hmi act sp");
            stand(&mut r, down, forced);
            r.frame(vec![]);
            assert!(r.asking(), "{how}: setup: the tap did not ask");
            let issues = r.keys().iter().filter(|k| k.starts_with("monitor issue")).count();
            eprintln!("M3 {how}: {issues} issues drawn, more={}", r.has("monitor more"));
            // Frames with the standing issues put back before each (the page
            // replaces its signals whenever an event carries them), so the
            // calm layout is taken with them drawn.
            let end = r.time + 2.0;
            while r.time < end {
                stand(&mut r, down, forced);
                r.frame(vec![]);
            }
            stand(&mut r, down, forced);
            r.frame(vec![]);
            let standing = usize::from(down > 0) + usize::from(forced > 0);
            let drawn = r.keys().iter().filter(|k| k.starts_with("monitor issue")).count();
            assert!(
                drawn >= standing,
                "{how}: setup: {drawn} issues drawn, {standing} standing ones expected: {:?}",
                r.keys()
            );
            let calm = layout(&r);
            bad.extend(late_cycle(&mut r, &calm, &how, (down, forced)));
        }
    }
    LATE.with(|l| l.set(false));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn m4_after_a_width_change_a_late_line_coming_and_going_moves_no_control() {
    let mut bad = Vec::new();
    for (name, widths) in [
        ("320 to 700 and back", [320.0, 700.0, 320.0]),
        ("360 to 900 and back", [360.0, 900.0, 360.0]),
    ] {
        LATE.with(|l| l.set(false));
        let mut r = Rig::new(Vec2::new(widths[0], 844.0), true);
        for w in &widths[1..] {
            r.size = Vec2::new(*w, 844.0);
            r.wait(2.0);
        }
        r.type_in("sp", "5");
        r.tap("hmi act sp");
        assert!(r.asking(), "{name}: setup: the tap did not ask");
        r.wait(2.0);
        let calm = layout(&r);
        bad.extend(late_cycle(&mut r, &calm, name, (0, 0)));
    }
    LATE.with(|l| l.set(false));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// What origin/dev (4fcf1206, before the Controls kept their place) draws
/// for a box that watches no Skipper, at the sizes tried, with and
/// without a late scan: the verdict card, its issues and the cards under
/// it, as `key=rect` (measured by running this test's probe there).
const BOX_ONLY: &[(&str, bool, &str)] = &[
    (
        "320x844",
        false,
        "monitor card devices=[[12.0 578.0] - [308.0 651.0]] ; monitor card programs=[[12.0 485.0] - [308.0 558.0]] ; monitor card scan=[[12.0 764.0] - [308.0 837.0]] ; monitor card signals=[[12.0 671.0] - [308.0 744.0]] ; monitor health=[[12.0 207.0] - [308.0 465.0]] ; monitor issue 0=[[107.0 327.0] - [296.0 449.0]]",
    ),
    (
        "320x844",
        true,
        "monitor card devices=[[12.0 734.0] - [308.0 807.0]] ; monitor card programs=[[12.0 641.0] - [308.0 714.0]] ; monitor card scan=[[12.0 920.0] - [308.0 993.0]] ; monitor card signals=[[12.0 827.0] - [308.0 900.0]] ; monitor health=[[12.0 207.0] - [308.0 621.0]] ; monitor issue 0=[[107.0 327.0] - [296.0 449.0]] ; monitor issue 1=[[107.0 461.0] - [296.0 605.0]]",
    ),
    (
        "390x844",
        false,
        "monitor card devices=[[201.0 421.0] - [378.0 515.0]] ; monitor card programs=[[12.0 421.0] - [189.0 515.0]] ; monitor card scan=[[201.0 535.0] - [378.0 632.0]] ; monitor card signals=[[12.0 535.0] - [189.0 632.0]] ; monitor health=[[12.0 207.0] - [378.0 401.0]] ; monitor issue 0=[[107.0 304.0] - [366.0 385.0]]",
    ),
    (
        "390x844",
        true,
        "monitor card devices=[[201.0 536.0] - [378.0 630.0]] ; monitor card programs=[[12.0 536.0] - [189.0 630.0]] ; monitor card scan=[[201.0 650.0] - [378.0 747.0]] ; monitor card signals=[[12.0 650.0] - [189.0 747.0]] ; monitor health=[[12.0 207.0] - [378.0 516.0]] ; monitor issue 0=[[107.0 304.0] - [366.0 385.0]] ; monitor issue 1=[[107.0 397.0] - [366.0 500.0]]",
    ),
    (
        "1400x1000",
        false,
        "monitor card devices=[[361.3 365.3] - [692.4 457.5]] ; monitor card programs=[[15.0 365.3] - [346.0 457.5]] ; monitor card scan=[[1054.0 365.3] - [1385.0 457.5]] ; monitor card signals=[[707.6 365.3] - [1038.7 457.5]] ; monitor health=[[15.0 173.0] - [1385.0 342.0]] ; monitor issue 0=[[135.9 266.1] - [1369.7 321.6]]",
    ),
    (
        "1400x1000",
        true,
        "monitor card devices=[[361.3 436.1] - [692.4 528.3]] ; monitor card programs=[[15.0 436.1] - [346.0 528.3]] ; monitor card scan=[[1054.0 436.1] - [1385.0 528.3]] ; monitor card signals=[[707.6 436.1] - [1038.7 528.3]] ; monitor health=[[15.0 173.0] - [1385.0 412.8]] ; monitor issue 0=[[135.9 266.1] - [1369.7 321.6]] ; monitor issue 1=[[135.9 336.9] - [1369.7 392.5]]",
    ),
];

#[test]
fn m5_a_box_without_a_skipper_lays_the_monitor_out_as_it_always_did() {
    let mut bad = Vec::new();
    for size in [Vec2::new(320.0, 844.0), PHONE, DESK] {
        for late in [false, true] {
            LATE.with(|l| l.set(late));
            let mut r = Rig::on_box(size);
            r.wait(3.0);
            let mut v: Vec<String> = r
                .app
                .chrome
                .hits
                .iter()
                .filter(|(k, _)| {
                    k.starts_with("monitor health")
                        || k.starts_with("monitor issue")
                        || k == "monitor more"
                        || k == "monitor no data"
                        || k.starts_with("monitor card")
                })
                .map(|(k, h)| format!("{k}={h:?}"))
                .collect();
            v.sort();
            let want = BOX_ONLY
                .iter()
                .find(|(s, l, _)| *s == format!("{}x{}", size.x, size.y) && *l == late)
                .unwrap()
                .2;
            let got = v.join(" ; ");
            if got != want {
                bad.push(format!(
                    "{}x{} late={late}:\n  drawn  {got}\n  was    {want}",
                    size.x, size.y
                ));
            }
        }
    }
    LATE.with(|l| l.set(false));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

// ---- Round 9 (2026-12-16): the reconnect notice sits below the Controls ----

/// The link to the box drops: the stream fails twice (a blip is retried at
/// once, the second failure is the box being gone), as the page hears it.
fn drop_link(r: &mut Rig) {
    let now = r.time;
    for _ in 0..2 {
        r.bv().state.apply(Msg::Failed(Stream::Values), now);
    }
}

#[test]
fn n1_the_reconnect_notice_coming_and_going_never_moves_the_controls() {
    let mut bad = Vec::new();
    for size in [Vec2::new(320.0, 844.0), Vec2::new(360.0, 844.0), PHONE, DESK] {
        let how = format!("{}x{}", size.x, size.y);
        let mut r = Rig::new(size, true);
        r.wait(2.0);
        assert!(!r.has("popup hide"), "{how}: setup: a notice before the drop");
        let calm = layout(&r);
        assert!(
            calm.iter().any(|(k, _)| k == "hmi act run_cmd"),
            "{how}: setup: no Controls: {:?}",
            r.keys()
        );
        let calm_page: Vec<(String, Rect)> = r
            .app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("monitor health") || k.starts_with("monitor card"))
            .cloned()
            .collect();
        assert!(!calm_page.is_empty(), "{how}: setup: no verdict or cards");

        // The link drops.
        r.quiet = true;
        drop_link(&mut r);
        r.until("the notice is drawn", 10.0, |r| r.has("popup hide"));
        let down = layout(&r);
        let m = moved(&calm, &down);
        if !m.is_empty() {
            bad.push(format!("{how}, notice shown: {}", m.join("; ")));
        }
        let down_page: Vec<(String, Rect)> = r
            .app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("monitor health") || k.starts_with("monitor card"))
            .cloned()
            .collect();
        let m = moved(&calm_page, &down_page);
        if !m.is_empty() {
            bad.push(format!("{how}, notice shown, verdict/cards: {}", m.join("; ")));
        }

        // The link returns.
        r.quiet = false;
        r.until("the notice goes", 30.0, |r| {
            !r.has("popup hide") && r.app.monitor.notice.is_none()
        });
        r.wait(1.0);
        let back = layout(&r);
        let m = moved(&calm, &back);
        if !m.is_empty() {
            bad.push(format!("{how}, notice gone: {}", m.join("; ")));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
