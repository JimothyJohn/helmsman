//! The playground's account (docs/decisions/accounts-and-orgs.md; the
//! service's contract is agent-relay's docs/accounts-protocol.md and its
//! docs/demo.md "Signed-in turns"): the header's badge and its menu,
//! Describe signed out, signed in and on the visitor's own key, the chat
//! ticket, and programs and settings kept in the account.
//!
//! Driven against the real service, never a mock: `HELMSMAN_ACCOUNTS_RELAY_BIN`
//! names an `agent-relay-local` binary and each test starts its own
//! (`demo`, which serves the accounts in the same memory) on ports of its
//! own, its upstream a closed port so no turn ever leaves the machine.
//! Without the variable each test prints why and asserts nothing.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, Rect};
use serde_json::{Value as Json, json};

use super::{App, Harness, all_text};
use crate::accounts::{Accounts, Call, Reply, Req};
use crate::claude::{Free, Incoming, Takes};
use crate::playground_view::PlaygroundView;
use crate::sim_projects::Storage;

/// The page origin every server here lists.
const ORIGIN: &str = "http://localhost:8790";
const BIN: &str = "HELMSMAN_ACCOUNTS_RELAY_BIN";
/// A program as the page writes it on save (formatted).
const LAMP: &str = "PROGRAM main\nVAR\n  lamp AT %QX0.0 : BOOL;\nEND_VAR\nlamp := TRUE;\nEND_PROGRAM\n";

// ---- the real service ----------------------------------------------------

/// One `agent-relay-local demo` of this test's own: the chat and the
/// accounts service in one memory. Stopped when dropped, and with the test
/// process too (its stdin is a pipe this process holds).
struct Relay {
    child: Child,
    stdin: Option<ChildStdin>,
    /// `http://127.0.0.1:<port>`, the accounts service.
    accounts: String,
    /// The chat's address.
    chat: String,
    mail: PathBuf,
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("a free port")
}

fn up(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

impl Relay {
    /// A server with `extra` in its environment, or `None` (said) when no
    /// binary is named.
    fn start(extra: &[(&str, &str)]) -> Option<Self> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let Ok(bin) = std::env::var(BIN) else {
            eprintln!("skipped: {BIN} is not set (an agent-relay-local binary with accounts)");
            return None;
        };
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/accounts-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
        let mail = dir.join("mail");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&mail).unwrap();
        for _ in 0..5 {
            let (chat, acc) = (free_port(), free_port());
            if chat == acc {
                continue;
            }
            let log = std::fs::File::create(dir.join("relay.log")).unwrap();
            let mut cmd = Command::new("/bin/sh");
            // The server runs until this process's end of the pipe closes.
            cmd.arg("-c")
                .arg("\"$0\" demo & p=$!; trap 'kill $p 2>/dev/null; wait $p' EXIT; cat >/dev/null")
                .arg(&bin)
                .current_dir(&dir)
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("HOME", &dir)
                .env("OPENROUTER_API_KEY", "not-a-real-key")
                .env("RELAY_UPSTREAM_URL", "http://127.0.0.1:9")
                .env("RELAY_BIND", format!("127.0.0.1:{chat}"))
                .env("RELAY_ACCOUNTS_BIND", format!("127.0.0.1:{acc}"))
                .env("RELAY_DEMO_REQUIRE", "account")
                .env("RELAY_ACCOUNTS_ORIGINS", ORIGIN)
                .env("RELAY_DEMO_ORIGINS", ORIGIN)
                .env("RELAY_ACCOUNTS_INSECURE_COOKIE", "1")
                .env("RELAY_ACCOUNTS_MAIL_DIR", &mail)
                .stdin(Stdio::piped())
                .stdout(log.try_clone().unwrap())
                .stderr(log);
            for (k, v) in extra {
                cmd.env(k, v);
            }
            let mut child = cmd.spawn().expect("the relay starts");
            let stdin = child.stdin.take();
            let deadline = Instant::now() + Duration::from_secs(15);
            while Instant::now() < deadline && !(up(chat) && up(acc)) {
                std::thread::yield_now();
                std::thread::park_timeout(Duration::from_millis(20));
            }
            let relay = Self {
                child,
                stdin,
                accounts: format!("http://127.0.0.1:{acc}"),
                chat: format!("http://127.0.0.1:{chat}"),
                mail: mail.clone(),
            };
            if up(chat) && up(acc) {
                return Some(relay);
            }
            // A port taken between choosing it and binding it: again.
            drop(relay);
        }
        panic!(
            "the relay did not come up: {}",
            std::fs::read_to_string(dir.join("relay.log")).unwrap_or_default()
        );
    }

    fn url(&self, path: &str) -> String {
        format!("{}/accounts/v1{path}", self.accounts)
    }

    /// A request to the accounts service as a browser with `cookie` makes it.
    fn call(&self, cookie: &str, method: &str, path: &str, body: Option<&Json>) -> Reply {
        let body = body.map(|b| b.to_string().into_bytes());
        http(
            method,
            &self.url(path),
            &[
                ("origin", ORIGIN),
                ("cookie", cookie),
                ("content-type", "application/json"),
            ],
            body.as_deref(),
        )
    }

    /// Signs `email` in the way the account page does (start, the mailed
    /// code, verify, in one browser): the session cookie, `name=value`.
    fn sign_in(&self, email: &str) -> String {
        let start = self.call("", "POST", "/signin/start", Some(&json!({ "email": email })));
        assert_eq!(start.status, 202, "{}", String::from_utf8_lossy(&start.body));
        let marker = cookie_pair(start.set_cookie.as_deref().expect("the sign-in marker"));
        let code = self.code_for(email);
        let done = self.call(
            &marker,
            "POST",
            "/signin/verify",
            Some(&json!({ "email": email, "code": code })),
        );
        assert_eq!(done.status, 200, "{}", String::from_utf8_lossy(&done.body));
        let session = cookie_pair(done.set_cookie.as_deref().expect("the session cookie"));
        assert!(session.starts_with("hm_session="), "{session}");
        session
    }

    /// The newest sign-in code mailed to `email`.
    fn code_for(&self, email: &str) -> String {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.mail)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.to_string_lossy().ends_with("-signin-code.txt"))
            .collect();
        files.sort();
        for f in files.iter().rev() {
            let text = std::fs::read_to_string(f).unwrap();
            if text.lines().any(|l| l.trim() == format!("To: {email}")) {
                let subject = text.lines().find(|l| l.starts_with("Subject:")).unwrap();
                return subject
                    .split_whitespace()
                    .find(|w| w.len() >= 6 && w.bytes().all(|b| b.is_ascii_digit()))
                    .expect("a sign-in code")
                    .to_string();
            }
        }
        panic!("no code mailed to {email}");
    }

    /// The home space of the person with `cookie`.
    fn home(&self, cookie: &str) -> String {
        let me = self.call(cookie, "GET", "/me", None).json();
        me["home"].as_str().expect("a home").to_string()
    }

    /// The programs in `space`, as the service lists them.
    fn programs(&self, cookie: &str, space: &str) -> Vec<Json> {
        let r = self.call(cookie, "GET", &format!("/spaces/{space}/programs"), None);
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        r.json()["programs"].as_array().cloned().unwrap_or_default()
    }

    /// A program's bytes.
    fn bytes(&self, cookie: &str, space: &str, id: &str) -> Reply {
        http(
            "GET",
            &self.url(&format!("/spaces/{space}/programs/{id}")),
            &[("origin", ORIGIN), ("cookie", cookie)],
            None,
        )
    }

    /// Saves `bytes` over program `id` at `version`, as another browser.
    fn put(&self, cookie: &str, space: &str, id: &str, version: u64, bytes: &[u8]) -> Reply {
        let tag = format!("\"{version}\"");
        http(
            "PUT",
            &self.url(&format!("/spaces/{space}/programs/{id}")),
            &[
                ("origin", ORIGIN),
                ("cookie", cookie),
                ("content-type", "application/zip"),
                ("if-match", &tag),
            ],
            Some(bytes),
        )
    }

    /// A new program in `space`, made by another browser.
    fn create(&self, cookie: &str, space: &str, name: &str, bytes: &[u8]) -> Reply {
        http(
            "POST",
            &self.url(&format!(
                "/spaces/{space}/programs?name={}",
                crate::accounts::percent_encode(name)
            )),
            &[
                ("origin", ORIGIN),
                ("cookie", cookie),
                ("content-type", "application/zip"),
            ],
            Some(bytes),
        )
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::park_timeout(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `name=value` of a `Set-Cookie`.
fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().trim().to_string()
}

/// One HTTP/1.1 exchange on its own connection. Status 0: no answer.
fn http(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Reply {
    let rest = url.strip_prefix("http://").expect("http");
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut s = match TcpStream::connect(host) {
        Ok(s) => s,
        Err(e) => {
            return Reply {
                status: 0,
                body: e.to_string().into_bytes(),
                ..Reply::default()
            };
        }
    };
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (k, v) in headers {
        if !v.is_empty() {
            let _ = write!(head, "{k}: {v}\r\n");
        }
    }
    let body = body.unwrap_or_default();
    if !body.is_empty() || !matches!(method, "GET" | "DELETE") {
        let _ = write!(head, "Content-Length: {}\r\n", body.len());
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    let Some(split) = out.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Reply {
            status: 0,
            body: b"no reply".to_vec(),
            ..Reply::default()
        };
    };
    let head = String::from_utf8_lossy(&out[..split]).to_string();
    let mut raw = out[split + 4..].to_vec();
    let mut reply = Reply {
        status: head[9..12].parse().unwrap(),
        ..Reply::default()
    };
    let mut chunked = false;
    let mut cookies = Vec::new();
    for line in head.split("\r\n").skip(1) {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim().to_string();
        match k.to_ascii_lowercase().as_str() {
            "etag" => reply.etag = Some(v),
            "x-program-name" => reply.name = Some(crate::accounts::percent_decode(&v)),
            "set-cookie" => cookies.push(v),
            "transfer-encoding" => chunked = v.eq_ignore_ascii_case("chunked"),
            _ => {}
        }
    }
    reply.set_cookie = cookies
        .iter()
        .find(|c| c.starts_with("hm_session="))
        .or_else(|| cookies.first())
        .cloned();
    if chunked {
        let mut body = Vec::new();
        let mut at = 0;
        while let Some(nl) = raw[at..].windows(2).position(|w| w == b"\r\n") {
            let size =
                usize::from_str_radix(String::from_utf8_lossy(&raw[at..at + nl]).trim(), 16).unwrap_or(0);
            if size == 0 {
                break;
            }
            body.extend_from_slice(&raw[at + nl + 2..at + nl + 2 + size]);
            at += nl + 2 + size + 2;
        }
        raw = body;
    }
    reply.body = raw;
    reply
}

/// Carries a request the page made to the service, as a browser would.
fn carry(req: &Req) -> Reply {
    let headers: Vec<(&str, &str)> = req.headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    http(req.method, &req.url, &headers, req.body.as_deref())
}

// ---- the page ------------------------------------------------------------

/// Browser storage two page loads share (one browser's `localStorage`).
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Option<String>>>);

impl Storage for Shared {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.borrow().clone())
    }

    fn save(&mut self, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.to_string());
        Ok(())
    }
}

/// One browser: its projects, its account-sync slot, its session cookie.
#[derive(Clone, Default)]
struct Browser {
    projects: Shared,
    sync: Shared,
    cookie: Option<String>,
}

/// How the page's requests reach the service.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Net {
    Up,
    /// Every request goes unanswered (the network is down).
    Down,
}

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

/// The playground loaded in `browser` against `relay`, the free chat open.
fn load(relay: &Relay, browser: &Browser) -> Harness {
    let mut v = PlaygroundView::with_storage(Box::new(browser.projects.clone()));
    v.sync = crate::account_sync::AccountSync::with_store(Box::new(browser.sync.clone()));
    v.accounts = Accounts::with_base(Some(&relay.accounts));
    v.accounts.set_origin(ORIGIN);
    v.accounts.set_cookie(browser.cookie.as_deref());
    v.chat.receive(Incoming::Proxy(false));
    v.chat.set_free_base(&relay.chat);
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    v.chat.receive(Incoming::Free(Free::Open));
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    // Natively the page's own look for a local proxy answers "found" on
    // its first frames; a page on the public site has none.
    h.wait(0.2);
    sim(&mut h).chat.receive(Incoming::Proxy(false));
    sim(&mut h).chat.receive(Incoming::Free(Free::Open));
    settle(&mut h, Net::Up);
    h
}

/// Frames, carrying every request the page makes, until it has made none
/// for 60 frames (six seconds of the accounts' clock; at most six minutes).
fn settle(h: &mut Harness, net: Net) -> Vec<Req> {
    let mut all = Vec::new();
    let mut quiet = 0;
    let mut frames = 0;
    while quiet < 60 && frames < 3600 {
        // The accounts' clock runs at 100 ms a frame: what is due every
        // few seconds comes due within the quiet second.
        let now = sim(h).wall_ms();
        sim(h).clock_ms = Some(now + 100);
        h.frame(vec![]);
        frames += 1;
        let sent = std::mem::take(&mut sim(h).acc_link.sent);
        if sent.is_empty() {
            quiet += 1;
            continue;
        }
        quiet = 0;
        for r in sent {
            let reply = match net {
                Net::Up => carry(&r),
                Net::Down => Reply {
                    status: 0,
                    body: b"Failed to fetch".to_vec(),
                    ..Reply::default()
                },
            };
            sim(h).acc_link.inbox.push((r.call.clone(), reply));
            all.push(r);
        }
    }
    all
}

/// Moves the accounts' clock on by `ms` (what is due then is due now).
fn later(h: &mut Harness, ms: u64) {
    let v = sim(h);
    let now = v.wall_ms();
    v.clock_ms = Some(now + ms);
}

/// Whether the header shows the badge of someone signed in.
fn signed_in(h: &Harness) -> bool {
    h.has("account menu") || h.has("account glyph")
}

fn show_describe(h: &mut Harness) {
    if !h.has("agent instruction") && !h.has("describe sign in") {
        h.press("tab claude");
    }
    h.wait(0.2);
}

fn tab_key() -> Event {
    Event::Key {
        key: Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn key(k: Key) -> Vec<Event> {
    vec![
        Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        Event::Key {
            key: k,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
    ]
}

/// Tabs through the page until the widget drawn at `target` has focus
/// (at most 200 presses): whether it got there.
fn tab_to(h: &mut Harness, target: Rect) -> bool {
    for _ in 0..200 {
        h.frame(vec![tab_key()]);
        h.frame(vec![]);
        let focused = h.ctx.memory(eframe::egui::Memory::focused);
        if let Some(r) = focused.and_then(|id| h.ctx.read_response(id))
            && r.rect.intersects(target)
            && (r.rect.center() - target.center()).length() < 4.0
        {
            return true;
        }
    }
    false
}

/// A project `.zip` holding `main.st` = `text` (another browser's save).
fn zip_with(text: &str) -> Vec<u8> {
    helmsman_project::zip::write(&[("main.st".to_string(), text.as_bytes().to_vec())]).expect("a zip")
}

/// The text of the `main.st` (under any folder) in a project `.zip`.
fn main_st(zip: &[u8]) -> Option<String> {
    helmsman_project::zip::read(zip)
        .ok()?
        .into_iter()
        .find(|e| e.name == "main.st" || e.name.ends_with("/main.st"))
        .map(|e| String::from_utf8_lossy(&e.data).to_string())
}

/// A program in a listing, by name.
fn named<'a>(list: &'a [Json], name: &str) -> Option<&'a Json> {
    list.iter().find(|p| p["name"] == name)
}

/// The project `name` in this browser with `main.st` set to `text`, saved.
fn save_project(h: &mut Harness, name: &str, text: &str) {
    let v = sim(h);
    if !v.proj.saved.contains_key(name) {
        v.proj.create(name, None);
    }
    v.open_project(name);
    v.proj.files.insert("main.st".into(), text.into());
    v.proj.save();
}

/// Types `text` into the Describe tab's box and presses Send.
fn describe(h: &mut Harness, text: &str) {
    show_describe(h);
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![Event::Text(text.into())]);
    h.press("agent send");
    h.wait(0.2);
}

/// Sends the page's turn `n` (0-based) to the chat at `chat` as the
/// browser would, and hands what came back to the page.
fn answer_turn(h: &mut Harness, n: usize, chat: &str) -> Reply {
    let (seq, req) = sim(h).link.sent[n].clone();
    let path = &req.url[req.url.find("/demo/").expect("a free-chat turn")..];
    let mut headers: Vec<(&str, &str)> = req.headers().iter().map(|(k, v)| (*k, v.as_str())).collect();
    headers.push(("origin", ORIGIN));
    let r = http(
        "POST",
        &format!("{chat}{path}"),
        &headers,
        Some(req.body.as_bytes()),
    );
    let body = String::from_utf8_lossy(&r.body).to_string();
    let inbox = &mut sim(h).link.inbox;
    if r.status == 200 {
        inbox.push(Incoming::Chunk { seq, text: body });
        inbox.push(Incoming::End { seq });
    } else {
        inbox.push(Incoming::Status {
            seq,
            status: r.status,
            body,
        });
    }
    r
}

fn error_type(r: &Reply) -> String {
    r.json()["error"]["type"].as_str().unwrap_or("").to_string()
}

/// What the Describe tab says of the last instruction.
fn outcome(h: &mut Harness) -> String {
    sim(h)
        .instruct
        .outcome
        .as_ref()
        .map(|o| format!("{} {}", o.status, o.problems.join(" ")))
        .unwrap_or_default()
}

fn widths(h: &Harness) -> (f32, f32) {
    (
        h.rect("left").width(),
        h.app.chrome.rect("right").map_or(0.0, |r| r.width()),
    )
}

/// Rests the pointer on `key`'s widget until its tooltip shows: the text
/// then on screen.
fn hover_text(h: &mut Harness, key: &str) -> String {
    let at = h.rect(key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.2);
    h.frame(vec![Event::PointerMoved(at)]);
    all_text(h)
}

/// The colours of every piece of text drawn containing `needle`.
fn text_colors(h: &Harness, needle: &str) -> Vec<eframe::egui::Color32> {
    fn walk(s: &eframe::egui::Shape, needle: &str, out: &mut Vec<eframe::egui::Color32>) {
        match s {
            eframe::egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, needle, out)),
            eframe::egui::Shape::Text(t) if t.galley.job.text.contains(needle) => {
                if let Some(c) = t.override_text_color {
                    out.push(c);
                }
                for sec in &t.galley.job.sections {
                    out.push(sec.format.color);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, needle, &mut out);
    }
    out
}

/// Frames until the page is quiet, every accounts request answered with
/// `status` and a body that is not the service's (a proxy or a gateway in
/// the way): the one fault the real service cannot be made to give.
fn settle_failing(h: &mut Harness, status: u16) {
    let mut quiet = 0;
    let mut frames = 0;
    while quiet < 60 && frames < 3600 {
        let now = sim(h).wall_ms();
        sim(h).clock_ms = Some(now + 100);
        h.frame(vec![]);
        frames += 1;
        let sent = std::mem::take(&mut sim(h).acc_link.sent);
        if sent.is_empty() {
            quiet += 1;
            continue;
        }
        quiet = 0;
        for r in sent {
            let reply = Reply {
                status,
                body: b"<html>Bad gateway</html>".to_vec(),
                ..Reply::default()
            };
            sim(h).acc_link.inbox.push((r.call.clone(), reply));
        }
    }
}

// ---- signed out ----------------------------------------------------------

/// Signed out with accounts on (decisions: "Signed out in the playground:
/// simulation, editing and browser-stored projects stay open. Describe and
/// the Agent need an account (or the visitor's own key)"): the header
/// offers Sign in, which opens the site's /account/ page; Describe says it
/// needs sign-in and sends nothing; the program still runs and edits.
#[test]
fn signed_out_the_header_offers_sign_in_and_describe_sends_nothing() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut h = load(&relay, &Browser::default());
    assert!(h.has("account sign in"), "the header offers Sign in");
    assert!(!h.has("account menu"), "and no badge of a person");
    h.press("account sign in");
    assert!(
        h.opened.last().is_some_and(|u| u.ends_with("account/")),
        "Sign in opens the account page: {:?}",
        h.opened
    );
    show_describe(&mut h);
    let before = sim(&mut h).link.sent.len();
    let file = sim(&mut h).proj.files.clone();
    if h.has("agent instruction") {
        describe(&mut h, "keep the lamp on");
        settle(&mut h, Net::Up);
    }
    assert_eq!(
        sim(&mut h).link.sent.len(),
        before,
        "no turn goes to the chat signed out: {:?}",
        sim(&mut h)
            .link
            .sent
            .iter()
            .map(|(_, r)| (r.url.clone(), r.header("x-account-ticket").map(str::to_string)))
            .collect::<Vec<_>>()
    );
    h.wait(0.3);
    let text = all_text(&mut h);
    assert!(
        text.contains("Sign in to use Describe") || outcome(&mut h).contains("sign"),
        "Describe says it needs sign-in: {text}"
    );
    assert!(h.has("describe sign in"), "with a way to sign in from the tab");
    assert!(
        text.contains(
            "Signing in takes your email address and a code we send to it. The editor, the \
             diagram and the simulation work without it. With your own API key, Describe works \
             without an account too."
        ),
        "the card names the other way in, the visitor's own key: {text}"
    );
    h.opened.clear();
    h.press("describe sign in");
    assert!(
        h.opened.last().is_some_and(|u| u.ends_with("account/")),
        "which opens the account page: {:?}",
        h.opened
    );
    assert_eq!(sim(&mut h).proj.files, file, "nothing was changed");
    assert!(sim(&mut h).session.running, "the simulation runs signed out");
}

/// Signed out but with a key of the visitor's own held by the page,
/// Describe is open (decisions: "Describe and the Agent need an account (or
/// the visitor's own key)"; docs/demo.md: "Own key wins"): the turn goes
/// out with no ticket and no sign-in is asked for.
#[test]
fn signed_out_on_your_own_key_describe_still_sends() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut h = load(&relay, &Browser::default());
    sim(&mut h).chat.take_env(Some(KEY.into()));
    h.wait(0.2);
    let before = sim(&mut h).link.sent.len();
    describe(&mut h, "keep the lamp on");
    let sent = &sim(&mut h).link.sent;
    assert_eq!(sent.len(), before + 1, "the turn went on the visitor's key");
    let req = &sent.last().unwrap().1;
    assert!(req.header("x-account-ticket").is_none());
    assert_eq!(req.header("x-api-key"), Some(KEY), "on the visitor's key");
    assert!(
        !req.url.contains("/demo/"),
        "straight to the API, not the free chat: {}",
        req.url
    );
    assert!(!h.has("describe sign in"), "no sign-in asked for on an own key");
}

const KEY: &str = "sk-ant-api03-test-key";

/// Signed in with a key of the visitor's own held, the own key wins
/// (docs/demo.md "Own key wins"): the turn goes on the key, with no ticket
/// asked for or sent.
#[test]
fn signed_in_your_own_key_wins() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    assert!(signed_in(&h));
    sim(&mut h).chat.take_env(Some(KEY.into()));
    h.wait(0.2);
    let before = sim(&mut h).link.sent.len();
    describe(&mut h, "keep the lamp on");
    let asked = settle(&mut h, Net::Up);
    let sent = &sim(&mut h).link.sent;
    assert_eq!(sent.len(), before + 1, "one turn");
    let req = &sent.last().unwrap().1;
    assert_eq!(req.header("x-api-key"), Some(KEY), "on the visitor's key");
    assert!(req.header("x-account-ticket").is_none(), "no ticket rides along");
    assert!(!req.url.contains("/demo/"), "not the free chat: {}", req.url);
    assert!(
        !asked.iter().any(|r| matches!(r.call, Call::Ticket)),
        "no ticket asked for"
    );
}

// ---- the badge -----------------------------------------------------------

/// Signed in, the header shows who (the name, or the address when the
/// person has none), its menu opens the account page and signs out; the
/// session is then over at the service too.
#[test]
fn the_badge_shows_the_person_and_its_menu_opens_the_account_page_and_signs_out() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut b = Browser {
        cookie: Some(cookie.clone()),
        ..Browser::default()
    };
    let mut h = load(&relay, &b);
    assert!(signed_in(&h) && !h.has("account sign in"));
    assert!(h.drew("alice@acme.com"), "no name yet: the address is shown");
    let r = relay.call(&cookie, "PATCH", "/me", Some(&json!({"name": "Alice Ng"})));
    assert_eq!(r.status, 200);
    let mut h2 = load(&relay, &b);
    assert!(h2.drew("Alice Ng"), "the person's name once they have one");
    h2.press("account menu");
    h2.wait(0.2);
    assert!(h2.has("account page") && h2.has("account sign out"));
    h2.press("account page");
    assert!(
        h2.opened.last().is_some_and(|u| u.ends_with("account/")),
        "{:?}",
        h2.opened
    );
    h2.press("account menu");
    h2.wait(0.2);
    h2.press("account sign out");
    let sent = settle(&mut h2, Net::Up);
    assert!(
        sent.iter().any(|r| r.url.ends_with("/signout")),
        "the service is told"
    );
    assert!(
        h2.has("account sign in") && !signed_in(&h2),
        "the badge is back to Sign in"
    );
    let me = relay.call(&cookie, "GET", "/me", None);
    assert_eq!(me.status, 401, "the session is over at the service");
    // The first page, still open, finds out at its next look.
    later(&mut h, 6 * 60_000);
    settle(&mut h, Net::Up);
    assert!(h.has("account sign in"), "the other tab is signed out too");
    b.cookie = None;
    drop(b);
}

/// Names the service holds (a person's, up to 80 characters; markup is
/// just text there) are drawn as text and never widen the panes or push
/// the header's controls off the page (CLAUDE.md: a panel grows to any row
/// that overflows it).
#[test]
fn a_hostile_or_long_name_is_text_and_moves_nothing() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut out = load(&relay, &Browser::default());
    let (left, right) = widths(&out);
    let cookie = relay.sign_in("mallory@example.org");
    for name in [
        "<b>Bold</b><script>window.__xss=1</script>",
        &"W".repeat(80),
        // Text-direction characters are refused by the service
        // (accounts-protocol.md, names, since agent-relay 5fd5f4e); the
        // zero-width ones it allows.
        "evil\u{200d} \u{200b}zero\u{200c}",
        &"界".repeat(80),
    ] {
        let r = relay.call(&cookie, "PATCH", "/me", Some(&json!({ "name": name })));
        assert_eq!(r.status, 200, "{name}: {}", String::from_utf8_lossy(&r.body));
        let mut h = load(
            &relay,
            &Browser {
                cookie: Some(cookie.clone()),
                ..Browser::default()
            },
        );
        h.wait(0.5);
        assert!(signed_in(&h), "{name}");
        assert_eq!(widths(&h), (left, right), "{name}: the panes keep their widths");
        let badge = h.rect("account menu");
        assert!(
            badge.right() <= h.size.x && badge.left() >= 0.0,
            "{name}: the badge is on the page: {badge:?}"
        );
        for k in ["editor", "monitor", "help", "title", "mark", "bar menu"] {
            if let Some(r) = h.app.chrome.rect(k) {
                assert!(
                    !r.intersects(badge.shrink(1.0)),
                    "{name}: the badge covers {k}: {badge:?} {r:?}"
                );
            }
        }
        assert!(h.small_text().is_empty(), "{name}: {:?}", h.small_text());
    }
    out.wait(0.1);
}

// ---- Describe signed in --------------------------------------------------

/// Signed in, a Describe turn carries the person's chat ticket and the
/// real chat takes it as theirs (not refused for sign-in or the ticket).
#[test]
fn signed_in_a_turn_carries_a_ticket_the_chat_accepts() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    describe(&mut h, "keep the lamp on");
    settle(&mut h, Net::Up);
    let n = sim(&mut h).link.sent.len();
    assert!(n >= 1, "the turn went");
    let ticket = sim(&mut h).link.sent[n - 1]
        .1
        .header("x-account-ticket")
        .map(str::to_string);
    assert!(
        ticket
            .as_deref()
            .is_some_and(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())),
        "with the ticket: {ticket:?}"
    );
    let r = answer_turn(&mut h, n - 1, &relay.chat);
    assert!(
        !matches!(
            error_type(&r).as_str(),
            "sign_in_required" | "ticket_expired" | "invalid_request"
        ),
        "the chat took the ticket: {} {}",
        r.status,
        String::from_utf8_lossy(&r.body)
    );
}

/// A ticket the chat no longer knows (`401 ticket_expired`, docs/demo.md:
/// "the page asks for a new ticket and sends the turn again"): a new ticket
/// is fetched and the turn goes again, once; refused again, the tab says
/// the sign-in ran out in plain words and nothing was changed.
#[test]
fn an_expired_ticket_is_renewed_and_the_turn_sent_again_once() {
    let Some(relay) = Relay::start(&[]) else { return };
    // Another chat, in another memory: it knows none of this one's tickets.
    let Some(stranger) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    let file = sim(&mut h).proj.files.clone();
    describe(&mut h, "keep the lamp on");
    settle(&mut h, Net::Up);
    let n = sim(&mut h).link.sent.len();
    let first = sim(&mut h).link.sent[n - 1]
        .1
        .header("x-account-ticket")
        .map(str::to_string);
    let r = answer_turn(&mut h, n - 1, &stranger.chat);
    assert_eq!((r.status, error_type(&r).as_str()), (401, "ticket_expired"));
    let asked = settle(&mut h, Net::Up);
    assert!(
        asked.iter().any(|r| r.url.ends_with("/chat-ticket")),
        "a new ticket is asked for"
    );
    let m = sim(&mut h).link.sent.len();
    assert_eq!(m, n + 1, "the turn is sent again, once");
    let second = sim(&mut h).link.sent[m - 1]
        .1
        .header("x-account-ticket")
        .map(str::to_string);
    assert!(second.is_some() && second != first, "with the new ticket");
    let r = answer_turn(&mut h, m - 1, &stranger.chat);
    assert_eq!(error_type(&r), "ticket_expired");
    settle(&mut h, Net::Up);
    h.wait(0.3);
    assert_eq!(sim(&mut h).link.sent.len(), m, "no third try");
    let said = outcome(&mut h);
    assert!(!said.is_empty(), "the tab says why");
    assert!(
        !said.contains("ticket_expired") && !said.contains("401"),
        "in plain words: {said}"
    );
    assert!(
        said.contains("Nothing was changed") || said.contains("unchanged"),
        "{said}"
    );
    assert_eq!(sim(&mut h).proj.files, file, "nothing was changed");
}

/// Today's turns used up (`429 allowance_spent` with `resets_at_ms`): the
/// tab says so in plain words with when they come back, the turn is not
/// tried again, and nothing was changed.
#[test]
fn a_spent_allowance_says_when_turns_come_back_and_changes_nothing() {
    let Some(relay) = Relay::start(&[("RELAY_DEMO_COMPANY_TURNS_PER_DAY", "1")]) else {
        return;
    };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    // The one turn of the day (its answer does not matter here).
    describe(&mut h, "keep the lamp on");
    settle(&mut h, Net::Up);
    let n = sim(&mut h).link.sent.len();
    answer_turn(&mut h, n - 1, &relay.chat);
    settle(&mut h, Net::Up);
    h.wait(0.5);
    let file = sim(&mut h).proj.files.clone();
    describe(&mut h, "keep the lamp off");
    settle(&mut h, Net::Up);
    let n = sim(&mut h).link.sent.len();
    let r = answer_turn(&mut h, n - 1, &relay.chat);
    assert_eq!(
        (r.status, error_type(&r).as_str()),
        (429, "allowance_spent"),
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    settle(&mut h, Net::Up);
    h.wait(0.3);
    assert_eq!(sim(&mut h).link.sent.len(), n, "not tried again");
    let said = outcome(&mut h);
    assert!(said.contains("used up"), "says the turns are used up: {said}");
    assert!(
        said.contains("tomorrow") || said.contains("come back"),
        "and when they come back: {said}"
    );
    assert!(
        !said.contains("allowance_spent") && !said.contains("429"),
        "{said}"
    );
    assert_eq!(sim(&mut h).proj.files, file);
}

// ---- programs ------------------------------------------------------------

/// A project made while signed in is a program in the person's home space,
/// its bytes the project; a save goes up with the version it started from
/// and the version moves on by one.
#[test]
fn a_project_made_signed_in_is_kept_in_the_account_and_each_save_moves_its_version() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let list = relay.programs(&cookie, &home);
    let p = named(&list, "line_two")
        .unwrap_or_else(|| panic!("in the account: {list:?}"))
        .clone();
    assert_eq!(p["version"], 1);
    let id = p["id"].as_str().unwrap();
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, id).body).as_deref(),
        Some(LAMP)
    );
    let edited = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, "line_two", &edited);
    let sent = settle(&mut h, Net::Up);
    let put = sent
        .iter()
        .find(|r| r.method == "PUT" && r.url.contains(id))
        .expect("a save");
    assert_eq!(
        put.header("if-match"),
        Some("\"1\""),
        "names the version it started from"
    );
    let list = relay.programs(&cookie, &home);
    assert_eq!(
        list.iter().filter(|p| p["name"] == "line_two").count(),
        1,
        "one program, not two"
    );
    assert_eq!(named(&list, "line_two").unwrap()["version"], 2);
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, id).body).as_deref(),
        Some(edited.as_str())
    );
}

/// The account is the true copy: a program changed in another browser
/// replaces this browser's copy when it has no changes of its own, and a
/// new page load in a browser that never had it brings it from the account.
#[test]
fn a_change_made_elsewhere_reaches_this_browser_and_a_fresh_browser_gets_the_program() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let b = Browser {
        cookie: Some(cookie.clone()),
        ..Browser::default()
    };
    let mut h = load(&relay, &b);
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let p = named(&relay.programs(&cookie, &home), "line_two")
        .cloned()
        .expect("uploaded");
    let id = p["id"].as_str().unwrap();
    let theirs = LAMP.replace("lamp := TRUE", "lamp := NOT lamp");
    assert_eq!(relay.put(&cookie, &home, id, 1, &zip_with(&theirs)).status, 200);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let local = sim(&mut h)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(local.as_deref(), Some(theirs.as_str()), "the newer copy is here");
    // Another browser, signed in as the same person, with nothing kept.
    let mut fresh = load(
        &relay,
        &Browser {
            cookie: Some(relay.sign_in("alice@acme.com")),
            ..Browser::default()
        },
    );
    later(&mut fresh, 2 * 60_000);
    settle(&mut fresh, Net::Up);
    let got = sim(&mut fresh)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(
        got.as_deref(),
        Some(theirs.as_str()),
        "the program comes from the account"
    );
}

/// Both copies changed (`412 version_mismatch`: "nothing is saved, and the
/// client keeps its copy as a new program"): the account's newer one stays
/// under its name, this browser's is kept beside it as `<name> (conflict,
/// <date>, <who>)` in the account and here, and the person is told.
#[test]
fn changed_here_and_elsewhere_both_copies_are_kept() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let id = named(&relay.programs(&cookie, &home), "line_two").expect("uploaded")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let theirs = LAMP.replace("lamp := TRUE", "lamp := NOT lamp");
    let mine = LAMP.replace("lamp := TRUE", "lamp := FALSE");
    assert_eq!(relay.put(&cookie, &home, &id, 1, &zip_with(&theirs)).status, 200);
    let errors_before = sim(&mut h).log.counts()[2];
    let badge_before = sim(&mut h).log.errors();
    save_project(&mut h, "line_two", &mine);
    settle(&mut h, Net::Up);
    // The refusal itself makes the client keep its copy: no list is due yet.
    let early: Vec<String> = relay
        .programs(&cookie, &home)
        .iter()
        .filter_map(|p| p["name"].as_str().map(str::to_string))
        .collect();
    assert!(
        early.iter().any(|n| n.starts_with("line_two (conflict, ")),
        "kept as a new program on the refused save, before any list: {early:?}"
    );
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let list = relay.programs(&cookie, &home);
    let names: Vec<&str> = list.iter().filter_map(|p| p["name"].as_str()).collect();
    let kept = named(&list, "line_two").expect("the account's copy keeps its name");
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, kept["id"].as_str().unwrap()).body).as_deref(),
        Some(theirs.as_str()),
        "the newer copy is not overwritten: {names:?}"
    );
    let conflict = list
        .iter()
        .find(|p| {
            p["name"].as_str().is_some_and(|n| {
                n.starts_with("line_two (conflict, ") && n.ends_with(')') && n.matches(", ").count() >= 2
            })
        })
        .unwrap_or_else(|| panic!("this browser's copy kept as a conflict: {names:?}"));
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, conflict["id"].as_str().unwrap()).body).as_deref(),
        Some(mine.as_str()),
        "with this browser's changes"
    );
    let here: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    let with_mine = sim(&mut h)
        .proj
        .saved
        .values()
        .filter(|f| f.get("main.st") == Some(mine.as_str()))
        .count();
    let with_theirs = sim(&mut h)
        .proj
        .saved
        .values()
        .filter(|f| f.get("main.st") == Some(theirs.as_str()))
        .count();
    assert!(
        with_mine >= 1 && with_theirs >= 1,
        "both copies are in this browser: {here:?}"
    );
    let told = all_text(&mut h);
    let line = told
        .lines()
        .find(|l| l.contains("Both are kept"))
        .unwrap_or_else(|| panic!("the person is told: {told}"))
        .to_string();
    let between = |a: &str, b: &str| -> String {
        let from = line.find(a).unwrap_or_else(|| panic!("{a:?} in {line}")) + a.len();
        let to = line[from..].find(b).unwrap_or_else(|| panic!("{b:?} in {line}")) + from;
        line[from..to].to_string()
    };
    assert!(
        line.starts_with("line_two was changed in your account by alice@acme.com while you changed it here."),
        "{line}"
    );
    let local = between("Both are kept: ", " now holds the account's version");
    let copy = between("your changes are in ", ", saved to your account as");
    let quoted = between("saved to your account as \"", "\"");
    let saved = &sim(&mut h).proj.saved;
    assert_eq!(
        saved.get(&local).and_then(|f| f.get("main.st")),
        Some(theirs.as_str()),
        "{local} holds the account's version, as it says: {line}"
    );
    assert_eq!(
        saved.get(&copy).and_then(|f| f.get("main.st")),
        Some(mine.as_str()),
        "{copy} holds this browser's changes, as it says: {line}"
    );
    assert_eq!(
        Some(quoted.as_str()),
        conflict["name"].as_str(),
        "the name it gives is the account's: {line}"
    );
    let notices: Vec<crate::messages::Message> = sim(&mut h)
        .log
        .iter()
        .filter(|m| m.full().contains("Both are kept"))
        .cloned()
        .collect();
    assert_eq!(notices.len(), 1, "logged once: {notices:?}");
    assert_eq!(notices[0].level, crate::messages::Level::Info, "as information");
    assert_eq!(
        sim(&mut h).log.counts()[2],
        errors_before,
        "no error counted: the Messages tab does not turn red"
    );
    assert_eq!(sim(&mut h).log.errors(), badge_before, "nor its badge");
    assert!(
        !sim(&mut h).log.take_fresh(),
        "no fresh error for the tab to flash"
    );
    let error = h.ctx.global_style().visuals.error_fg_color;
    let colors = text_colors(&h, "Both are kept");
    assert!(
        !colors.is_empty() && !colors.contains(&error),
        "information, not an error: {colors:?}"
    );
}

/// Offline, saves stay in this browser marked as not in the account yet;
/// when the page reaches the service again they go up.
#[test]
fn saves_made_offline_go_up_on_reconnect() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let offline = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, "line_two", &offline);
    settle(&mut h, Net::Down);
    save_project(&mut h, "made_offline", LAMP);
    settle(&mut h, Net::Down);
    let local = sim(&mut h)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(local.as_deref(), Some(offline.as_str()), "kept here");
    h.press("pane files");
    h.wait(0.3);
    assert!(
        h.drew(crate::account_sync::NOT_SAVED) || h.drew("not saved to your account"),
        "marked as not in the account yet"
    );
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let list = relay.programs(&cookie, &home);
    let p = named(&list, "line_two").expect("still one program");
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, p["id"].as_str().unwrap()).body).as_deref(),
        Some(offline.as_str()),
        "the offline save went up"
    );
    assert!(
        named(&list, "made_offline").is_some(),
        "and the project made offline"
    );
    h.wait(0.3);
    assert!(!h.drew("not saved to your account"), "no longer marked");
}

/// A program deleted in the account (elsewhere) never takes this browser's
/// copy with it: the copy stays and the person is told.
#[test]
fn a_program_deleted_in_the_account_keeps_this_browsers_copy() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let id = named(&relay.programs(&cookie, &home), "line_two").expect("uploaded")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let del = relay.call(&cookie, "DELETE", &format!("/spaces/{home}/programs/{id}"), None);
    assert_eq!(del.status, 204);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let local = sim(&mut h)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(local.as_deref(), Some(LAMP), "the copy here is kept");
    h.press("pane files");
    let told = all_text(&mut h);
    assert!(
        told.contains("no longer in your account"),
        "and the person is told: {told}"
    );
}

/// The first sign-in in a browser offers the projects already in it, once:
/// "Bring them in" puts each in the account (and removes nothing here);
/// the offer does not come back on the next load.
#[test]
fn the_first_sign_in_offers_this_browsers_projects_once() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut b = Browser::default();
    let mut h = load(&relay, &b);
    save_project(&mut h, "conveyor", LAMP);
    save_project(&mut h, "press", &LAMP.replace("TRUE", "FALSE"));
    settle(&mut h, Net::Up);
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    b.cookie = Some(cookie.clone());
    let mut h = load(&relay, &b);
    h.press("pane files");
    h.wait(0.3);
    assert!(h.has("account offer"), "the projects here are offered");
    assert!(
        relay.programs(&cookie, &home).is_empty(),
        "nothing goes up before the answer"
    );
    h.press("account offer bring");
    settle(&mut h, Net::Up);
    let list = relay.programs(&cookie, &home);
    for (name, text) in [
        ("conveyor", LAMP.to_string()),
        ("press", LAMP.replace("TRUE", "FALSE")),
    ] {
        let p = named(&list, name).unwrap_or_else(|| panic!("{name} brought in: {list:?}"));
        assert_eq!(
            main_st(&relay.bytes(&cookie, &home, p["id"].as_str().unwrap()).body).as_deref(),
            Some(text.as_str())
        );
        assert!(sim(&mut h).proj.saved.contains_key(name), "{name} stays here too");
    }
    let mut again = load(&relay, &b);
    again.press("pane files");
    again.wait(0.3);
    assert!(!again.has("account offer"), "offered once");
}

/// "Keep them in this browser only": nothing goes up, they stay here, the
/// offer does not come back, and a project made afterwards does go up.
#[test]
fn keeping_this_browsers_projects_sends_none_of_them() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut b = Browser::default();
    let mut h = load(&relay, &b);
    save_project(&mut h, "conveyor", LAMP);
    settle(&mut h, Net::Up);
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    b.cookie = Some(cookie.clone());
    let mut h = load(&relay, &b);
    h.press("pane files");
    h.wait(0.3);
    h.press("account offer keep");
    settle(&mut h, Net::Up);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    assert!(
        named(&relay.programs(&cookie, &home), "conveyor").is_none(),
        "kept here only"
    );
    assert!(sim(&mut h).proj.saved.contains_key("conveyor"));
    save_project(&mut h, "after", LAMP);
    settle(&mut h, Net::Up);
    assert!(
        named(&relay.programs(&cookie, &home), "after").is_some(),
        "new projects go up"
    );
    let mut again = load(&relay, &b);
    again.press("pane files");
    again.wait(0.3);
    assert!(!again.has("account offer"), "not offered again");
}

/// Signing out empties this browser's cache of the account (the ruling R1:
/// the account is the true copy): a program in step with the account
/// leaves the Files list, nothing goes to the account signed out, and at
/// the next sign-in it comes back from the account.
#[test]
fn signing_out_takes_the_accounts_programs_out_of_this_browser() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    assert_eq!(
        named(&relay.programs(&cookie, &home), "line_two").map(|p| p["version"].clone()),
        Some(serde_json::json!(1)),
        "in the account"
    );
    h.press("account menu");
    h.wait(0.2);
    h.press("account sign out");
    settle(&mut h, Net::Up);
    assert!(h.has("account sign in"));
    assert!(
        !sim(&mut h).proj.saved.contains_key("line_two"),
        "in step with the account: gone from this browser"
    );
    assert!(sim(&mut h).sync.link("line_two").is_none(), "and its link");
    h.press("pane files");
    h.wait(0.3);
    assert!(!h.has("project line_two"), "not in the Files list");
    save_project(&mut h, "signed_out_new", LAMP);
    later(&mut h, 2 * 60_000);
    let sent = settle(&mut h, Net::Up);
    assert!(
        !sent.iter().any(|r| r.url.contains("/programs")),
        "nothing goes to the account signed out: {:?}",
        sent.iter().map(|r| (r.method, r.url.clone())).collect::<Vec<_>>()
    );
    // Signed in again (the account page, then back): it returns.
    let again = relay.sign_in("alice@acme.com");
    sim(&mut h).accounts.set_cookie(Some(&again));
    sim(&mut h).accounts.recheck();
    settle(&mut h, Net::Up);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let back = sim(&mut h)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(back.as_deref(), Some(LAMP), "back from the account");
    let list = relay.programs(&again, &home);
    assert_eq!(
        named(&list, "line_two").unwrap()["version"],
        1,
        "no save on the way"
    );
    assert!(
        named(&list, "signed_out_new").is_none(),
        "made signed out: not uploaded unasked"
    );
}

/// A session that ends under the page (`401 signed_out` mid-session, here
/// ended at the service from elsewhere): the badge goes back to Sign in,
/// and the open project's edits and saved projects are all still here.
#[test]
fn a_session_ended_elsewhere_signs_the_page_out_and_loses_no_work() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let out = relay.call(&cookie, "POST", "/signout", Some(&json!({"everywhere": true})));
    assert_eq!(out.status, 204);
    // An edit not saved yet, and a save that meets the ended session.
    let unsaved = LAMP.replace("TRUE", "NOT lamp");
    save_project(&mut h, "line_two", &LAMP.replace("TRUE", "FALSE"));
    sim(&mut h).proj.files.insert("main.st".into(), unsaved.clone());
    later(&mut h, 6 * 60_000);
    settle(&mut h, Net::Up);
    assert!(
        h.has("account sign in") && !signed_in(&h),
        "the badge says signed out"
    );
    assert_eq!(
        sim(&mut h).proj.files.get("main.st").map(String::as_str),
        Some(unsaved.as_str()),
        "the open edit is still there"
    );
    let saved = sim(&mut h)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(
        saved.as_deref(),
        Some(LAMP.replace("TRUE", "FALSE").as_str()),
        "and the save"
    );
}

/// Program names the account holds (up to 120 characters, markup and
/// look-alike characters allowed) arrive as projects that are drawn as
/// text inside the Files pane without widening it.
#[test]
fn hostile_program_names_from_the_account_move_no_pane() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    h.press("pane files");
    h.wait(0.3);
    let (left, right) = widths(&h);
    let names = [
        "<img src=x onerror=alert(1)>".to_string(),
        "W".repeat(120),
        "../../etc/passwd".to_string(),
        "\u{200b}gpj.exe\u{200d}".to_string(),
        "   spaces   ".to_string(),
        "blink".to_string(),
    ];
    for n in &names {
        let r = relay.create(&cookie, &home, n, &zip_with(LAMP));
        assert_eq!(r.status, 201, "{n}: {}", String::from_utf8_lossy(&r.body));
    }
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    h.wait(0.5);
    assert_eq!(widths(&h), (left, right), "the panes keep their widths");
    let pane = h.rect("left");
    for (k, r) in &h.app.chrome.hits {
        if k.starts_with("project ") {
            assert!(
                r.right() <= pane.right() + 0.5,
                "{k:?} overflows the pane: {r:?} {pane:?}"
            );
        }
    }
    let saved: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    assert!(saved.len() >= names.len(), "each arrived: {saved:?}");
    assert!(
        !saved.iter().any(|s| s.contains('/') || s.contains('\\')),
        "no path in a local name: {saved:?}"
    );
    assert!(h.small_text().is_empty(), "{:?}", h.small_text());
}

/// A program in the account this page cannot open is named in plain
/// words: what was not done, that nothing here changed, and what to do
/// (Errors a user meets). It is said once for each version, not again at
/// every list.
#[test]
fn a_program_the_page_cannot_open_is_told_in_plain_words_once_per_version() {
    const SAID: &str = "line_three in your account is not a program this page can open, so it \
                        was not brought into this browser. Nothing here was changed. Save it to \
                        your account again from the page where it was made.";
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    h.messages();
    let before: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    let garbage = relay.create(&cookie, &home, "line_three", b"this is not a zip file");
    assert_eq!(garbage.status, 201);
    let id = String::from_utf8_lossy(&garbage.body).to_string();
    let id: Json = serde_json::from_str(&id).unwrap();
    let id = id["id"].as_str().unwrap().to_string();
    // Entries in the Messages log holding the sentence, newest last.
    let entries = |h: &mut Harness| -> Vec<crate::messages::Message> {
        sim(h)
            .log
            .iter()
            .filter(|m| m.text.contains(SAID) || m.full().contains(SAID))
            .cloned()
            .collect()
    };
    let count = |h: &mut Harness| entries(h).len();
    let errors_before = sim(&mut h).log.counts()[2];
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    h.wait(0.5);
    let after: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    assert_eq!(before, after, "nothing in this browser changed");
    assert!(signed_in(&h), "still signed in");
    let text = all_text(&mut h);
    assert_eq!(count(&mut h), 1, "said once, in these words: {text}");
    let first = entries(&mut h).remove(0);
    assert_eq!(
        first.level,
        crate::messages::Level::Error,
        "a failure is logged as an error"
    );
    assert_eq!(
        sim(&mut h).log.counts()[2],
        errors_before + 1,
        "the error count rises by one"
    );
    assert!(
        first.full().trim_end().ends_with("This was its version 1."),
        "{:?}",
        first.full()
    );
    for _ in 0..3 {
        later(&mut h, 2 * 60_000);
        settle(&mut h, Net::Up);
    }
    h.wait(0.3);
    assert_eq!(
        count(&mut h),
        1,
        "not said again at each list: {}",
        all_text(&mut h)
    );
    // A new version that still cannot be opened is said once more.
    assert_eq!(relay.put(&cookie, &home, &id, 1, b"still not a zip").status, 200);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    h.wait(0.3);
    assert_eq!(count(&mut h), 2, "a new version is said: {}", all_text(&mut h));
    let newest = entries(&mut h).pop().unwrap();
    assert!(
        newest.full().trim_end().ends_with("This was its version 2."),
        "{:?}",
        newest.full()
    );
}

/// Settings follow the person, newer wins: one browser's change reaches
/// the account; a browser with an older copy takes the account's.
#[test]
fn settings_follow_the_person_and_the_newer_copy_wins() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let b = Browser {
        cookie: Some(cookie.clone()),
        ..Browser::default()
    };
    let mut h = load(&relay, &b);
    assert!(!h.app.chrome.light);
    h.app.chrome.light = true;
    h.app.chrome.wrap = !h.app.chrome.wrap;
    let wrap = h.app.chrome.wrap;
    h.wait(0.2);
    later(&mut h, 5_000);
    settle(&mut h, Net::Up);
    let stored = relay.call(&cookie, "GET", "/me/settings", None).json();
    assert!(
        stored["saved_at_ms"].as_u64().unwrap_or(0) > 0,
        "saved to the account: {stored}"
    );
    let mut other = load(
        &relay,
        &Browser {
            cookie: Some(relay.sign_in("alice@acme.com")),
            ..Browser::default()
        },
    );
    other.wait(0.3);
    assert!(
        other.app.chrome.light,
        "the other browser takes the account's settings"
    );
    assert_eq!(other.app.chrome.wrap, wrap);
    // An older record sent by anyone does not replace a newer one.
    let old = json!({"settings": stored["settings"].clone(), "saved_at_ms": 1});
    let kept = relay.call(&cookie, "PUT", "/me/settings", Some(&old)).json();
    assert_eq!(kept["saved_at_ms"], stored["saved_at_ms"]);
    // Settings are the person's alone: another person sees none of them.
    let bob = relay.sign_in("bob@acme.com");
    let theirs = relay.call(&bob, "GET", "/me/settings", None).json();
    assert_eq!(theirs["saved_at_ms"], 0, "{theirs}");
}

// ---- the keyboard --------------------------------------------------------

/// Every new control is reached with Tab and pressed with Enter or Space
/// (CLAUDE.md: egui takes Space or Enter on a focused button as a click).
#[test]
fn the_account_controls_work_from_the_keyboard() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut h = load(&relay, &Browser::default());
    let at = h.rect("account sign in");
    assert!(tab_to(&mut h, at), "Tab reaches Sign in");
    h.frame(key(Key::Enter));
    h.wait(0.1);
    assert!(
        h.opened.iter().any(|u| u.ends_with("account/")),
        "Enter opens the account page"
    );
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    let at = h.rect("account menu");
    assert!(tab_to(&mut h, at), "Tab reaches the badge");
    h.frame(key(Key::Space));
    h.wait(0.2);
    assert!(h.has("account sign out"), "Space opens its menu");
    let at = h.rect("account sign out");
    assert!(tab_to(&mut h, at), "Tab reaches Sign out");
    h.frame(key(Key::Enter));
    settle(&mut h, Net::Up);
    assert!(h.has("account sign in"), "Enter signs out");
}

/// The accounts service does not answer: Describe says so in plain words
/// and sends nothing; the simulation and the browser's projects are as
/// they were.
#[test]
fn an_unreachable_account_service_closes_describe_and_nothing_else() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut v = PlaygroundView::new();
    v.accounts = Accounts::with_base(Some(&format!("http://127.0.0.1:{}", free_port())));
    v.accounts.set_origin(ORIGIN);
    v.chat.set_free_base(&relay.chat);
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.wait(0.2);
    sim(&mut h).chat.receive(Incoming::Proxy(false));
    sim(&mut h).chat.receive(Incoming::Free(Free::Open));
    settle(&mut h, Net::Up);
    show_describe(&mut h);
    let before = sim(&mut h).link.sent.len();
    if h.has("agent instruction") {
        describe(&mut h, "keep the lamp on");
    }
    assert_eq!(sim(&mut h).link.sent.len(), before, "no turn");
    let text = all_text(&mut h);
    assert!(
        text.contains(
            "The account service did not answer, so Describe cannot be used now. Check this \
             computer's network connection, then try again in a moment."
        ),
        "Describe says the service did not answer and what to check: {text}"
    );
    assert!(
        !text.contains("status 0") && !text.contains("Failed to fetch"),
        "{text}"
    );
    assert!(sim(&mut h).session.running, "the simulation runs");
    save_project(&mut h, "offline_only", LAMP);
    assert!(
        sim(&mut h).proj.saved.contains_key("offline_only"),
        "projects still save here"
    );
}

/// An organization holding acme.com (claimed through a role mailbox), with
/// `email` signed in as its owner: the session cookie and the org's id.
fn acme(relay: &Relay, email: &str) -> (String, String) {
    let cookie = relay.sign_in(email);
    let org = relay.call(&cookie, "POST", "/orgs", Some(&json!({"name": "Acme"})));
    assert_eq!(org.status, 201, "{}", String::from_utf8_lossy(&org.body));
    let org = org.json()["id"].as_str().unwrap().to_string();
    let claim = relay.call(
        &cookie,
        "POST",
        &format!("/orgs/{org}/domains"),
        Some(&json!({"domain": "acme.com", "method": "mailbox", "mailbox": "admin"})),
    );
    assert_eq!(claim.status, 201, "{}", String::from_utf8_lossy(&claim.body));
    let mail = std::fs::read_dir(&relay.mail)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .find(|t| t.starts_with("To: admin@acme.com") && t.contains("#confirm="))
        .expect("the confirmation mail");
    let token: String = mail[mail.find("#confirm=").unwrap() + 9..]
        .chars()
        .take_while(char::is_ascii_alphanumeric)
        .collect();
    let ok = relay.call("", "POST", "/domains/confirm", Some(&json!({ "token": token })));
    assert_eq!(ok.status, 200, "{}", String::from_utf8_lossy(&ok.body));
    assert_eq!(relay.home(&cookie), org, "the organization is home now");
    (cookie, org)
}

/// In an organization's space the author may mark a program "only me"
/// (decisions: "Org-visible is the default; the author may mark one
/// program 'only me'"): ticked, the account holds it `private`; unticked,
/// `org` again; by click or by the keyboard; the Files pane keeps its width.
#[test]
fn only_me_makes_an_organizations_program_private_and_back() {
    let Some(relay) = Relay::start(&[]) else { return };
    let (cookie, org) = acme(&relay, "alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    h.press("pane files");
    h.wait(0.3);
    let (left, right) = widths(&h);
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, Net::Up);
    let visibility = |relay: &Relay| {
        named(&relay.programs(&cookie, &org), "line_two").expect("in the organization")["visibility"].clone()
    };
    assert_eq!(
        visibility(&relay),
        "org",
        "everyone in the organization by default"
    );
    h.wait(0.3);
    assert!(h.has("account only me"), "the author is offered Only me");
    let tip = hover_text(&mut h, "account only me");
    assert!(
        tip.contains(
            "Ticked: only you, your organization's owners and admins, and people you share it with see it."
        ),
        "the tooltip is true to who can read a private program (decisions: \"Admins still see it\"): {tip}"
    );
    h.frame(vec![Event::PointerGone]);
    h.press("account only me");
    settle(&mut h, Net::Up);
    assert_eq!(visibility(&relay), "private");
    assert_eq!(widths(&h), (left, right), "the pane keeps its width");
    let at = h.rect("account only me");
    assert!(tab_to(&mut h, at), "Tab reaches Only me");
    h.frame(key(Key::Space));
    settle(&mut h, Net::Up);
    assert_eq!(visibility(&relay), "org", "Space unticks it");
}

/// The Files tab shows a program by the account's own name; the row is cut
/// short, never wrapped, and its tooltip gives the whole name and the name
/// it is kept under here. A long name moves no panel at the panels' default
/// widths (CLAUDE.md: new panel content is tested at the default width).
#[test]
fn files_rows_show_the_accounts_name_cut_short_at_the_default_width() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let long = format!("Press line {} end", "two station ".repeat(8))
        .trim()
        .to_string();
    assert!(long.chars().count() <= 120, "{}", long.len());
    assert_eq!(relay.create(&cookie, &home, &long, &zip_with(LAMP)).status, 201);
    assert_eq!(
        relay.create(&cookie, &home, "Short one", &zip_with(LAMP)).status,
        201
    );
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    let fresh = Harness::new(App::sim());
    let default = (
        fresh.rect("left").width(),
        fresh.app.chrome.rect("right").map_or(0.0, |r| r.width()),
    );
    h.press("pane files");
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    h.wait(0.5);
    assert_eq!(widths(&h), default, "the panels keep their default widths");
    let saved: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    let local = saved
        .iter()
        .find(|k| k.to_lowercase().starts_with("press"))
        .unwrap_or_else(|| panic!("the long one arrived: {saved:?}"))
        .clone();
    let short = saved
        .iter()
        .find(|k| k.to_lowercase().starts_with("short"))
        .unwrap_or_else(|| panic!("the short one arrived: {saved:?}"))
        .clone();
    assert!(h.drew("Short one"), "the account's own name is shown");
    assert!(h.elided("Press line two station"), "the long name is cut short");
    let row = h.rect(&format!("project {local}"));
    let other = h.rect(&format!("project {short}"));
    assert!(
        (row.height() - other.height()).abs() < 1.0,
        "one line, not wrapped: {row:?} vs {other:?}"
    );
    let pane = h.rect("left");
    assert!(
        row.right() <= pane.right() + 0.5,
        "inside the pane: {row:?} {pane:?}"
    );
    let tip = hover_text(&mut h, &format!("project {local}"));
    assert!(
        tip.contains(&format!("{long}, kept in this browser as {local}.")),
        "the tooltip names both: {tip}"
    );
}

/// A reply that is not the service's (a gateway's 502) while asking who is
/// signed in: told by its cause (an answer came, so not the network line),
/// in plain words with nothing changed, and the page's own work goes on.
#[test]
fn a_garbled_reply_asking_who_is_signed_in_is_said_plainly() {
    let Some(relay) = Relay::start(&[]) else { return };
    let mut v = PlaygroundView::new();
    v.accounts = Accounts::with_base(Some(&relay.accounts));
    v.accounts.set_origin(ORIGIN);
    v.chat.set_free_base(&relay.chat);
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.wait(0.2);
    sim(&mut h).chat.receive(Incoming::Proxy(false));
    sim(&mut h).chat.receive(Incoming::Free(Free::Open));
    settle_failing(&mut h, 502);
    show_describe(&mut h);
    h.messages();
    let mut text = all_text(&mut h);
    for key in ["account sign in", "account menu", "describe sign in text"] {
        if h.has(key) {
            text.push_str(&hover_text(&mut h, key));
        }
    }
    assert!(
        text.contains(
            "The account service has a problem on its side, so Describe cannot be used now. \
             Nothing was changed; try again in a moment."
        ),
        "{text}"
    );
    assert!(!text.contains("did not answer"), "an answer came: {text}");
    assert!(!text.contains("502") && !text.contains("Bad gateway"), "{text}");
    assert!(sim(&mut h).session.running, "the simulation runs");
}

/// A computer whose clock runs ahead of the service's (here by 11 minutes,
/// past a ticket's 10) still asks for chat tickets at a sane pace: the
/// service's `expires_at_ms` is its own clock, and a page that judged it by
/// the computer's would ask again on every frame.
#[test]
fn a_clock_ahead_of_the_service_does_not_flood_it_with_ticket_requests() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    later(&mut h, 11 * 60_000);
    // Thirty seconds of the page, every request answered by the service.
    let mut tickets = 0;
    for _ in 0..300 {
        let now = sim(&mut h).wall_ms();
        sim(&mut h).clock_ms = Some(now + 100);
        h.frame(vec![]);
        for r in std::mem::take(&mut sim(&mut h).acc_link.sent) {
            if matches!(r.call, Call::Ticket) {
                tickets += 1;
            }
            let reply = carry(&r);
            sim(&mut h).acc_link.inbox.push((r.call.clone(), reply));
        }
    }
    assert!(
        tickets <= 3,
        "{tickets} ticket requests in 30 s with the computer's clock 11 minutes ahead"
    );
    assert!(signed_in(&h), "still signed in");
}

/// A save the account answers with something that is not the service's
/// (a gateway's 502): said in plain words, nothing changed there, and the
/// project is still saved here.
#[test]
fn a_garbled_reply_to_a_save_is_said_plainly_and_the_project_stays() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let home = relay.home(&cookie);
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    h.messages();
    save_project(&mut h, "line_two", LAMP);
    settle_failing(&mut h, 502);
    h.press("pane files");
    h.wait(0.3);
    let mut text = all_text(&mut h);
    if h.has("project line_two") {
        text.push_str(&hover_text(&mut h, "project line_two"));
    }
    // Either is the truth told: the fault said, or the save marked as not
    // in the account yet (as with the service out of reach).
    assert!(
        text.contains(
            "The account service could not do it just now; nothing was changed there. Try again in a moment."
        ) || text.contains("not saved to your account yet"),
        "{text}"
    );
    assert!(!text.contains("502") && !text.contains("Bad gateway"), "{text}");
    assert!(sim(&mut h).proj.saved.contains_key("line_two"), "kept here");
    assert!(named(&relay.programs(&cookie, &home), "line_two").is_none());
}

/// Runs the page `frames` frames of `step_ms` each, every accounts request
/// answered by the service except chat tickets when `ticket_fault` is set
/// (answered with that status and a body that is not the service's): how
/// many tickets were asked for.
fn run_page(h: &mut Harness, frames: usize, step_ms: u64, ticket_fault: Option<u16>) -> usize {
    let mut tickets = 0;
    for _ in 0..frames {
        let now = sim(h).wall_ms();
        sim(h).clock_ms = Some(now + step_ms);
        h.frame(vec![]);
        for r in std::mem::take(&mut sim(h).acc_link.sent) {
            let is_ticket = matches!(r.call, Call::Ticket);
            if is_ticket {
                tickets += 1;
            }
            let reply = match (is_ticket, ticket_fault) {
                (true, Some(status)) => Reply {
                    status,
                    body: b"<html>Service Unavailable</html>".to_vec(),
                    ..Reply::default()
                },
                _ => carry(&r),
            };
            sim(h).acc_link.inbox.push((r.call.clone(), reply));
        }
    }
    tickets
}

/// A computer whose clock runs 30 minutes behind the service's: tickets
/// are asked for at a sane pace, renewed before they run out, and a turn
/// twelve minutes on still carries one the chat accepts.
#[test]
fn a_clock_behind_the_service_keeps_a_good_ticket_at_a_sane_pace() {
    let Some(relay) = Relay::start(&[]) else { return };
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    let now = sim(&mut h).wall_ms();
    sim(&mut h).clock_ms = Some(now - 30 * 60_000);
    let first = run_page(&mut h, 300, 100, None);
    assert!(
        first <= 2,
        "{first} ticket requests in 30 s with the clock 30 minutes behind"
    );
    // Twelve minutes of the page, a second a frame.
    let more = run_page(&mut h, 720, 1000, None);
    assert!(more <= 3, "{more} ticket requests in 12 minutes");
    describe(&mut h, "keep the lamp on");
    run_page(&mut h, 60, 100, None);
    let n = sim(&mut h).link.sent.len();
    assert!(n >= 1, "the turn went");
    assert!(
        sim(&mut h).link.sent[n - 1]
            .1
            .header("x-account-ticket")
            .is_some(),
        "with a ticket"
    );
    let r = answer_turn(&mut h, n - 1, &relay.chat);
    assert_ne!(error_type(&r), "ticket_expired", "a ticket the chat still takes");
    assert!(signed_in(&h));
}

/// A service that answers every ticket ask with an error (a gateway's
/// 503), or a network that carries none (no answer): the page keeps asking
/// at least 30 s apart and sends no turn without a ticket; Describe tells
/// the 503 as the service's own problem and only the unanswered ask as
/// the network.
#[test]
fn a_failing_ticket_service_is_asked_at_a_pace_and_describe_says_so() {
    let Some(relay) = Relay::start(&[]) else { return };
    for (status, want, not) in [
        (
            503,
            "The account service has a problem on its side, so Describe cannot be used now. \
             Nothing was changed; try again in a moment.",
            "did not answer",
        ),
        (
            0,
            "The account service did not answer, so Describe cannot be used now. Check this \
             computer's network connection, then try again in a moment.",
            "problem on its side",
        ),
    ] {
        failing_ticket_service(&relay, status, want, not);
    }
}

fn failing_ticket_service(relay: &Relay, status: u16, want: &str, not: &str) {
    let cookie = relay.sign_in("alice@acme.com");
    let mut h = load(
        relay,
        &Browser {
            cookie: Some(cookie),
            ..Browser::default()
        },
    );
    // Twelve minutes of the page, a second a frame: past the renewal and
    // the end of the ticket the page held from its load.
    let asked = run_page(&mut h, 720, 1000, Some(status));
    assert!(asked >= 1, "a ticket was asked for");
    assert!(
        asked <= 25,
        "{asked} ticket requests in 12 minutes, at least 30 s apart"
    );
    let before = sim(&mut h).link.sent.len();
    describe(&mut h, "keep the lamp on");
    // A minute more, a tenth of a second a frame.
    let then = run_page(&mut h, 600, 100, Some(status));
    assert!(then <= 3, "{then} ticket requests in the minute after a turn");
    assert!(
        sim(&mut h)
            .link
            .sent
            .iter()
            .skip(before)
            .all(|(_, r)| r.header("x-account-ticket").is_some()),
        "no turn without a ticket"
    );
    show_describe(&mut h);
    let text = all_text(&mut h);
    assert!(text.contains(want), "{status}: Describe says {want:?}: {text}");
    assert!(!text.contains(not), "{status}: {text}");
    assert!(
        !text.contains("503") && !text.contains("Service Unavailable"),
        "{text}"
    );
}

/// The conflict copy's name is cut to the service's 120 characters (the
/// program's name first, the address to at most 60, each cut marked "…"),
/// so a 120-character program changed on both sides by a person with a
/// long address still keeps both copies and nothing is refused.
#[test]
fn a_conflict_on_a_long_name_by_a_long_address_keeps_both_copies() {
    let Some(relay) = Relay::start(&[]) else { return };
    let email = format!(
        "{}@controls-engineering.example-plant.org",
        "line.supervisor.".repeat(4).trim_end_matches('.')
    );
    assert!(email.len() > 60, "{}", email.len());
    let cookie = relay.sign_in(&email);
    let home = relay.home(&cookie);
    let name: String = format!("Press line {}", "station ".repeat(20))
        .chars()
        .take(120)
        .collect();
    let name = name.trim_end().to_string();
    let made = relay.create(&cookie, &home, &name, &zip_with(LAMP));
    assert_eq!(made.status, 201, "{}", String::from_utf8_lossy(&made.body));
    let id: Json = serde_json::from_slice(&made.body).unwrap();
    let id = id["id"].as_str().unwrap().to_string();
    let mut h = load(
        &relay,
        &Browser {
            cookie: Some(cookie.clone()),
            ..Browser::default()
        },
    );
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let local = sim(&mut h)
        .proj
        .saved
        .keys()
        .find(|k| k.to_lowercase().starts_with("press"))
        .cloned()
        .unwrap_or_else(|| panic!("arrived: {:?}", sim(&mut h).proj.saved.keys().collect::<Vec<_>>()));
    let theirs = LAMP.replace("lamp := TRUE", "lamp := NOT lamp");
    let mine = LAMP.replace("lamp := TRUE", "lamp := FALSE");
    assert_eq!(relay.put(&cookie, &home, &id, 1, &zip_with(&theirs)).status, 200);
    save_project(&mut h, &local, &mine);
    let asked = settle(&mut h, Net::Up);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    let list = relay.programs(&cookie, &home);
    let names: Vec<String> = list
        .iter()
        .filter_map(|p| p["name"].as_str().map(str::to_string))
        .collect();
    let kept = named(&list, &name).unwrap_or_else(|| panic!("the account's copy keeps its name: {names:?}"));
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, kept["id"].as_str().unwrap()).body).as_deref(),
        Some(theirs.as_str())
    );
    let copy = list
        .iter()
        .find(|p| p["name"].as_str().is_some_and(|n| n.contains("(conflict, ")))
        .unwrap_or_else(|| {
            panic!(
                "the conflict copy was saved, nothing refused: {names:?} after {:?}",
                asked.iter().map(|r| r.url.clone()).collect::<Vec<_>>()
            )
        });
    let cname = copy["name"].as_str().unwrap();
    assert!(
        cname.chars().count() <= 120,
        "{} characters: {cname}",
        cname.chars().count()
    );
    assert!(cname.ends_with(')'), "{cname}");
    let (head, tail) = cname.split_once(" (conflict, ").unwrap();
    assert!(
        head.ends_with('…') && name.starts_with(head.trim_end_matches('…')),
        "the name gives way, marked: {cname}"
    );
    let who = tail.trim_end_matches(')').rsplit(", ").next().unwrap();
    assert!(who.chars().count() <= 60, "the address at most 60: {who:?}");
    assert!(
        who.ends_with('…') || who == email,
        "a cut address is marked: {who:?}"
    );
    assert_eq!(
        main_st(&relay.bytes(&cookie, &home, copy["id"].as_str().unwrap()).body).as_deref(),
        Some(mine.as_str()),
        "with this browser's changes"
    );
}
