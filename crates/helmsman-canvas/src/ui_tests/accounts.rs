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
use crate::accounts::{Accounts, Reply, Req};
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
    sim(&mut h).chat.take_env(Some("sk-ant-api03-test-key".into()));
    h.wait(0.2);
    let before = sim(&mut h).link.sent.len();
    describe(&mut h, "keep the lamp on");
    let sent = &sim(&mut h).link.sent;
    assert_eq!(sent.len(), before + 1, "the turn went on the visitor's key");
    assert!(sent.last().unwrap().1.header("x-account-ticket").is_none());
    assert!(!h.has("describe sign in"), "no sign-in asked for on an own key");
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
    assert!(
        told.contains("Both are kept") || told.contains("conflict"),
        "the person is told: {told}"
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

/// Signing out keeps the person's own projects in this browser and stops
/// syncing: a save afterwards makes no request to the account.
#[test]
fn signing_out_keeps_your_projects_here_and_stops_syncing() {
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
    h.press("account menu");
    h.wait(0.2);
    h.press("account sign out");
    settle(&mut h, Net::Up);
    assert!(h.has("account sign in"));
    let local = sim(&mut h)
        .proj
        .saved
        .get("line_two")
        .and_then(|f| f.get("main.st").map(str::to_string));
    assert_eq!(local.as_deref(), Some(LAMP), "the project stays here");
    save_project(&mut h, "line_two", &LAMP.replace("TRUE", "FALSE"));
    save_project(&mut h, "signed_out_new", LAMP);
    later(&mut h, 2 * 60_000);
    let sent = settle(&mut h, Net::Up);
    assert!(
        !sent.iter().any(|r| r.url.contains("/programs")),
        "nothing goes to the account signed out: {:?}",
        sent.iter().map(|r| (r.method, r.url.clone())).collect::<Vec<_>>()
    );
    // (The account still holds what it had; read with a new session.)
    let again = relay.sign_in("alice@acme.com");
    let list = relay.programs(&again, &home);
    assert_eq!(named(&list, "line_two").unwrap()["version"], 1);
    assert!(named(&list, "signed_out_new").is_none());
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
/// words: what was not done, that nothing here changed, and what to do.
/// No file-format internals (Errors a user meets).
#[test]
fn a_program_the_page_cannot_open_is_told_in_plain_words() {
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
    let before: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    let garbage = relay.create(&cookie, &home, "line_three", b"this is not a zip file");
    assert_eq!(garbage.status, 201);
    later(&mut h, 2 * 60_000);
    settle(&mut h, Net::Up);
    h.wait(0.5);
    let after: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    assert_eq!(before, after, "nothing in this browser changed");
    assert!(signed_in(&h), "still signed in");
    let text = all_text(&mut h);
    let line = text
        .lines()
        .find(|l| l.contains("line_three"))
        .unwrap_or_else(|| panic!("the person is told about line_three: {text}"));
    for jargon in ["ZIP", "zip", "central directory", "archive", "record"] {
        assert!(!line.contains(jargon), "plain words, no {jargon:?}: {line}");
    }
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
        text.contains("cannot be reached") || text.contains("did not answer"),
        "Describe says the account service cannot be reached: {text}"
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
