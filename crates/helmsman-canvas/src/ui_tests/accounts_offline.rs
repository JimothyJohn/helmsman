//! The playground's account with no relay and no network: the rules of
//! docs/FEATURES.md "The playground's account" driven against an in-memory
//! service whose every reply is shaped after agent-relay's
//! docs/accounts-protocol.md (each shape cites its section), so CI checks
//! them. The real service is `ui_tests::accounts` (`HELMSMAN_ACCOUNTS_RELAY_BIN`):
//! the proof of the wire; this is the proof of the rules.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use eframe::Storage as _;
use eframe::egui::{Event, Key, Modifiers};
use serde_json::{Value as Json, json};

use super::{App, Harness, all_text};
use crate::account_sync::{fit, free_local, local_name};
use crate::accounts::{Accounts, Call, Reply, Req};
use crate::claude::Gate;
use crate::claude::{Free, Incoming, Takes};
use crate::messages::Level;
use crate::playground_view::PlaygroundView;
use crate::sim_projects::Storage;

const BASE: &str = "http://accounts.invalid";
const CHAT: &str = "http://chat.invalid";
const ORIGIN: &str = "http://localhost:8790";
const LAMP: &str = "PROGRAM main\nVAR\n  lamp AT %QX0.0 : BOOL;\nEND_VAR\nlamp := TRUE;\nEND_PROGRAM\n";
/// A ticket is good for 10 minutes (protocol, "Chat tickets").
const TICKET_MS: u64 = 600_000;

// ---- the service, as the protocol document describes it -----------------

#[derive(Clone)]
struct Person {
    id: String,
    email: String,
    name: String,
    /// `home` (protocol, "GET /accounts/v1/me").
    home: String,
    /// (org id, org name, role).
    orgs: Vec<(String, String, String)>,
}

#[derive(Clone)]
struct Prog {
    id: String,
    space: String,
    name: String,
    version: u64,
    bytes: Vec<u8>,
    visibility: String,
    author: String,
    deleted: bool,
    /// Addresses it is shared with (protocol, "Programs": `shared_with`).
    shared_with: Vec<String>,
}

/// The accounts service in memory.
#[derive(Default)]
struct Svc {
    /// The service's clock (its own, not the page's).
    now_ms: u64,
    people: Vec<Person>,
    /// Session cookie (`hm_session=…`) → person id.
    sessions: BTreeMap<String, String>,
    progs: Vec<Prog>,
    /// Person id → (settings, `saved_at_ms`).
    settings: BTreeMap<String, (Json, u64)>,
    next: u64,
    /// Every request answered: (method, path).
    seen: Vec<(String, String)>,
}

fn hex32(n: u64) -> String {
    format!("{n:032x}")
}

/// An error in the relay's shape (protocol, "Conventions" and "Errors").
fn error(status: u16, kind: &str, message: &str) -> Reply {
    Reply {
        status,
        body: json!({
            "type": "error",
            "error": {"type": kind, "message": message, "retryable": status == 429 || status >= 500},
            "request_id": "req_offline"
        })
        .to_string()
        .into_bytes(),
        ..Reply::default()
    }
}

fn ok_json(status: u16, v: &Json) -> Reply {
    Reply {
        status,
        body: v.to_string().into_bytes(),
        ..Reply::default()
    }
}

impl Svc {
    fn new() -> Self {
        Self {
            now_ms: 1_800_000_000_000,
            ..Self::default()
        }
    }

    fn id(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}_{}", hex32(self.next))
    }

    /// A person with their own space as home; their session cookie.
    fn person(&mut self, email: &str, name: &str) -> (String, String) {
        let id = self.id("p");
        self.people.push(Person {
            id: id.clone(),
            email: email.into(),
            name: name.into(),
            home: id.clone(),
            orgs: Vec::new(),
        });
        let cookie = self.session(&id);
        (id, cookie)
    }

    /// A new session for person `id` (a sign-in on the account page).
    fn session(&mut self, id: &str) -> String {
        let c = format!("hm_session={}", self.id("s"));
        self.sessions.insert(c.clone(), id.into());
        c
    }

    /// An organization `name` whose home is `owner`'s (a domain claim moves
    /// the owner's programs into it: protocol, "GET /accounts/v1/me": "what
    /// they made before the claim moved into the organization").
    fn claim(&mut self, owner: &str, name: &str) -> String {
        let org = self.id("o");
        for p in &mut self.progs {
            if p.space == owner {
                p.space.clone_from(&org);
            }
        }
        let who = self.people.iter_mut().find(|p| p.id == owner).unwrap();
        who.home.clone_from(&org);
        who.orgs.push((org.clone(), name.into(), "owner".into()));
        org
    }

    fn who(&self, req: &Req) -> Option<Person> {
        let id = self.sessions.get(req.header("cookie")?)?;
        self.people.iter().find(|p| &p.id == id).cloned()
    }

    fn may_read(p: &Person, space: &str) -> bool {
        // A member of a domain organization has no personal space
        // (protocol, "Programs").
        (space == p.id && p.home == p.id) || p.orgs.iter().any(|(o, _, _)| o == space)
    }

    /// A program's meta (protocol, "Programs", the JSON under the table).
    fn meta(&self, g: &Prog) -> Json {
        let a = self.people.iter().find(|p| p.id == g.author);
        json!({
            "id": g.id, "space": g.space, "name": g.name, "version": g.version,
            "size": g.bytes.len(), "visibility": g.visibility, "shared_with": g.shared_with,
            "author": {
                "person_id": g.author,
                "name": a.map_or("", |a| a.name.as_str()),
                "email": a.map_or("", |a| a.email.as_str()),
            },
            "created_at_ms": 0, "updated_at_ms": self.now_ms,
            "updated_by": a.map_or("", |a| if a.name.is_empty() { a.email.as_str() } else { a.name.as_str() }),
            "deleted_at_ms": null
        })
    }

    /// `GET /accounts/v1/me` (protocol, "The person").
    fn me_body(p: &Person) -> Json {
        json!({
            "person": {"id": p.id, "email": p.email, "name": p.name, "created_at_ms": 0},
            "home": p.home,
            "memberships": p.orgs.iter().map(|(o, n, r)| json!({
                "org": {"id": o, "name": n, "domains": [], "require_org_sign_in": false},
                "role": r, "joined_at_ms": 0
            })).collect::<Vec<_>>(),
            "invitations": [],
            "allowance": {"class": "company", "turns_per_day": 60}
        })
    }

    /// A program made by another browser of `person`'s.
    fn create(&mut self, person: &str, space: &str, name: &str, bytes: Vec<u8>) -> String {
        let id = self.id("g");
        self.progs.push(Prog {
            id: id.clone(),
            space: space.into(),
            name: name.into(),
            version: 1,
            bytes,
            visibility: "org".into(),
            author: person.into(),
            deleted: false,
            shared_with: Vec::new(),
        });
        id
    }

    /// Saved over by another browser.
    fn put(&mut self, id: &str, bytes: Vec<u8>) {
        let g = self.progs.iter_mut().find(|g| g.id == id).unwrap();
        g.version += 1;
        g.bytes = bytes;
    }

    fn live(&self, space: &str) -> Vec<&Prog> {
        self.progs
            .iter()
            .filter(|g| g.space == space && !g.deleted)
            .collect()
    }

    fn answer(&mut self, req: &Req) -> Reply {
        let rest = req.url.strip_prefix(BASE).unwrap_or(&req.url);
        let rest = rest.strip_prefix("/accounts/v1").unwrap_or(rest);
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        self.seen.push((req.method.to_string(), path.to_string()));
        let Some(p) = self.who(req) else {
            return error(401, "signed_out", "You are not signed in.");
        };
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (req.method, parts.as_slice()) {
            ("GET", ["me"]) => ok_json(200, &Self::me_body(&p)),
            // `POST /signout`: the session ends ("Signing in").
            ("POST", ["signout"]) => {
                if let Some(c) = req.header("cookie") {
                    self.sessions.remove(c);
                }
                Reply {
                    status: 204,
                    ..Reply::default()
                }
            }
            // "Chat tickets": `{}` → the ticket and the allowance.
            ("POST", ["chat-ticket"]) => ok_json(
                200,
                &json!({
                    "ticket": format!("{}{}", hex32(self.now_ms), hex32(self.next)),
                    "expires_at_ms": self.now_ms + TICKET_MS,
                    "allowance": {"class": "company", "turns_per_day": 60, "turns_today": 0,
                                  "resets_at_ms": self.now_ms + 86_400_000}
                }),
            ),
            // "Settings and habits".
            ("GET", ["me", "settings"]) => {
                let (s, at) = self.settings.get(&p.id).cloned().unwrap_or((json!({}), 0));
                ok_json(200, &json!({"settings": s, "saved_at_ms": at}))
            }
            ("PUT", ["me", "settings"]) => {
                let v: Json =
                    serde_json::from_slice(req.body.as_deref().unwrap_or_default()).unwrap_or(Json::Null);
                let at = v["saved_at_ms"].as_u64().unwrap_or(0);
                let held = self.settings.get(&p.id).map_or(0, |(_, t)| *t);
                if at > held {
                    self.settings.insert(p.id.clone(), (v["settings"].clone(), at));
                }
                let (s, at) = self.settings.get(&p.id).cloned().unwrap_or((json!({}), 0));
                ok_json(200, &json!({"settings": s, "saved_at_ms": at}))
            }
            ("GET", ["me", "habits"]) => ok_json(200, &json!({"habits": []})),
            ("PUT", ["me", "habits", _]) => ok_json(200, &json!({})),
            // "Programs".
            // `GET /shared`: programs in organizations where the caller is
            // a guest, shared with them.
            ("GET", ["shared"]) => {
                let list: Vec<Json> = self
                    .progs
                    .iter()
                    .filter(|g| !g.deleted && g.shared_with.contains(&p.email))
                    .map(|g| self.meta(g))
                    .collect();
                ok_json(200, &json!({ "programs": list }))
            }
            ("GET", ["spaces", space, "programs"]) => {
                if !Self::may_read(&p, space) {
                    return error(404, "not_found", "There is no such thing here.");
                }
                let list: Vec<Json> = self.live(space).iter().rev().map(|g| self.meta(g)).collect();
                ok_json(200, &json!({ "programs": list }))
            }
            ("POST", ["spaces", space, "programs"]) => {
                if !Self::may_read(&p, space) {
                    return error(404, "not_found", "There is no such thing here.");
                }
                let name = query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix("name="))
                    .map(crate::accounts::percent_decode)
                    .unwrap_or_default();
                let n = name.chars().count();
                if n == 0 || n > 120 || name.chars().any(char::is_control) {
                    return error(
                        400,
                        "invalid_request",
                        "That name cannot be used. Nothing was saved.",
                    );
                }
                let id = self.create(&p.id, space, &name, req.body.clone().unwrap_or_default());
                let g = self.progs.iter().find(|g| g.id == id).unwrap().clone();
                ok_json(201, &self.meta(&g))
            }
            ("GET", ["spaces", space, "programs", id]) => {
                match self
                    .progs
                    .iter()
                    .find(|g| g.id == *id && g.space == *space && !g.deleted)
                {
                    Some(g) if Self::may_read(&p, space) || g.shared_with.contains(&p.email) => Reply {
                        status: 200,
                        etag: Some(format!("\"{}\"", g.version)),
                        name: Some(g.name.clone()),
                        body: g.bytes.clone(),
                        ..Reply::default()
                    },
                    _ => error(404, "not_found", "There is no such thing here."),
                }
            }
            ("PUT", ["spaces", space, "programs", id]) => {
                let Some(tag) = req
                    .header("if-match")
                    .and_then(|t| t.trim_matches('"').parse::<u64>().ok())
                else {
                    return error(
                        400,
                        "invalid_request",
                        "A save names the version it started from.",
                    );
                };
                let now = self.now_ms;
                let may = Self::may_read(&p, space);
                let who = p.id.clone();
                let Some(g) = self
                    .progs
                    .iter_mut()
                    .find(|g| g.id == *id && g.space == *space && !g.deleted)
                else {
                    return error(404, "not_found", "There is no such thing here.");
                };
                if !may {
                    return error(404, "not_found", "There is no such thing here.");
                }
                if g.version != tag {
                    let current = json!({"version": g.version, "updated_at_ms": now, "updated_by": who});
                    let mut r = error(
                        412,
                        "version_mismatch",
                        "The program changed since. Nothing was saved.",
                    );
                    let mut v: Json = serde_json::from_slice(&r.body).unwrap();
                    v["error"]["current"] = current;
                    r.body = v.to_string().into_bytes();
                    return r;
                }
                g.version += 1;
                g.bytes = req.body.clone().unwrap_or_default();
                let g = g.clone();
                ok_json(200, &self.meta(&g))
            }
            ("PATCH", ["spaces", space, "programs", id]) => {
                let v: Json =
                    serde_json::from_slice(req.body.as_deref().unwrap_or_default()).unwrap_or(Json::Null);
                let Some(g) = self
                    .progs
                    .iter_mut()
                    .find(|g| g.id == *id && g.space == *space && !g.deleted)
                else {
                    return error(404, "not_found", "There is no such thing here.");
                };
                if let Some(n) = v["name"].as_str() {
                    g.name = n.into();
                }
                if let Some(vis) = v["visibility"].as_str() {
                    g.visibility = vis.into();
                }
                let g = g.clone();
                ok_json(200, &self.meta(&g))
            }
            ("DELETE", ["spaces", space, "programs", id]) => {
                if let Some(g) = self.progs.iter_mut().find(|g| g.id == *id && g.space == *space) {
                    g.deleted = true;
                }
                Reply {
                    status: 204,
                    ..Reply::default()
                }
            }
            _ => error(404, "not_found", "There is no such thing here."),
        }
    }
}

// ---- the page --------------------------------------------------------------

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

/// One browser: its projects and its account-sync slot.
#[derive(Clone, Default)]
struct Browser {
    projects: Shared,
    sync: Shared,
}

fn sim(h: &mut Harness) -> &mut PlaygroundView {
    h.app.sim.as_mut().expect("the simulation")
}

/// What becomes of one request.
enum Answer {
    /// The service answers it.
    Svc,
    /// This reply instead.
    With(Reply),
    /// None ever comes.
    Drop,
}

/// The playground in `browser`, `cookie` its session, the free chat open.
fn load(svc: &mut Svc, browser: &Browser, cookie: Option<&str>) -> Harness {
    let mut v = PlaygroundView::with_storage(Box::new(browser.projects.clone()));
    v.sync = crate::account_sync::AccountSync::with_store(Box::new(browser.sync.clone()));
    v.accounts = Accounts::with_base(Some(BASE));
    v.accounts.set_origin(ORIGIN);
    v.accounts.set_cookie(cookie);
    v.chat.receive(Incoming::Proxy(false));
    v.chat.set_free_base(CHAT);
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    v.chat.receive(Incoming::Free(Free::Open));
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.wait(0.2);
    sim(&mut h).chat.receive(Incoming::Proxy(false));
    sim(&mut h).chat.receive(Incoming::Free(Free::Open));
    settle(&mut h, svc);
    h
}

/// Frames at 100 ms of the page's and the service's clocks, every request
/// answered as `how` says, until none for 60 frames: every request made.
fn settle_with(h: &mut Harness, svc: &mut Svc, how: &mut dyn FnMut(&Req) -> Answer) -> Vec<Req> {
    let mut all = Vec::new();
    let (mut quiet, mut frames) = (0, 0);
    while quiet < 60 && frames < 3600 {
        step(h, svc, 100);
        frames += 1;
        let sent = std::mem::take(&mut sim(h).acc_link.sent);
        if sent.is_empty() {
            quiet += 1;
            continue;
        }
        quiet = 0;
        for r in sent {
            match how(&r) {
                Answer::Svc => {
                    let reply = svc.answer(&r);
                    sim(h).acc_link.inbox.push((r.call.clone(), reply));
                }
                Answer::With(reply) => sim(h).acc_link.inbox.push((r.call.clone(), reply)),
                Answer::Drop => {}
            }
            all.push(r);
        }
    }
    all
}

fn settle(h: &mut Harness, svc: &mut Svc) -> Vec<Req> {
    settle_with(h, svc, &mut |_| Answer::Svc)
}

/// One frame `ms` on, both clocks moved.
fn step(h: &mut Harness, svc: &mut Svc, ms: u64) {
    // The page's clock and its frame time move together, a frame at a time.
    let (clock, start) = (sim(h).wall_ms(), h.time);
    #[allow(clippy::cast_precision_loss)]
    let end = start + ms as f64 / 1000.0;
    while h.time < end {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let gone = ((h.time - start) * 1000.0) as u64;
        sim(h).clock_ms = Some(clock + gone);
        h.frame(vec![]);
    }
    sim(h).clock_ms = Some(clock + ms);
    svc.now_ms += ms;
}

/// Both clocks `ms` on (what is due then is due now).
fn later(h: &mut Harness, svc: &mut Svc, ms: u64) {
    let now = sim(h).wall_ms();
    sim(h).clock_ms = Some(now + ms);
    svc.now_ms += ms;
}

fn signed_in(h: &Harness) -> bool {
    h.has("account menu") || h.has("account glyph")
}

fn zip_with(text: &str) -> Vec<u8> {
    helmsman_project::zip::write(&[("main.st".to_string(), text.as_bytes().to_vec())]).expect("a zip")
}

fn main_st(zip: &[u8]) -> Option<String> {
    helmsman_project::zip::read(zip)
        .ok()?
        .into_iter()
        .find(|e| e.name == "main.st" || e.name.ends_with("/main.st"))
        .map(|e| String::from_utf8_lossy(&e.data).to_string())
}

fn save_project(h: &mut Harness, name: &str, text: &str) {
    let v = sim(h);
    if !v.proj.saved.contains_key(name) {
        v.proj.create(name, None);
    }
    v.open_project(name);
    v.proj.files.insert("main.st".into(), text.into());
    v.proj.save();
}

fn local_text(h: &mut Harness, name: &str) -> Option<String> {
    sim(h)
        .proj
        .saved
        .get(name)
        .and_then(|f| f.get("main.st").map(str::to_string))
}

/// Signs out from the badge's menu, every request answered as `how` says,
/// for 15 s of the page's clock: how many tenths of a second until the
/// header read Sign in again (`None`: it never did).
fn sign_out(h: &mut Harness, svc: &mut Svc, how: &mut dyn FnMut(&Req) -> Answer) -> Option<usize> {
    h.press("account menu");
    h.wait(0.2);
    h.press("account sign out");
    let mut out = None;
    for f in 0..150 {
        step(h, svc, 100);
        for r in std::mem::take(&mut sim(h).acc_link.sent) {
            match how(&r) {
                Answer::Svc => {
                    let reply = svc.answer(&r);
                    sim(h).acc_link.inbox.push((r.call.clone(), reply));
                }
                Answer::With(reply) => sim(h).acc_link.inbox.push((r.call.clone(), reply)),
                Answer::Drop => {}
            }
        }
        if out.is_none() && h.has("account sign in") && !signed_in(h) {
            out = Some(f);
        }
    }
    out
}

/// Signs `cookie` in on the page already open (a sign-in on the account
/// page, then back): the page asks again who it is.
fn sign_in_here(h: &mut Harness, svc: &mut Svc, cookie: &str) {
    sim(h).accounts.set_cookie(Some(cookie));
    sim(h).accounts.recheck();
    settle(h, svc);
}

/// The request is a save or an upload of local project `name`.
fn upload_of(r: &Req, name: &str) -> bool {
    matches!(&r.call, Call::Save { local, .. } | Call::Create { local, .. } if local == name)
}

/// No answer at all (status 0: the network failed under it).
fn no_answer() -> Reply {
    Reply {
        status: 0,
        body: b"Failed to fetch".to_vec(),
        ..Reply::default()
    }
}

fn log_text(h: &mut Harness) -> String {
    sim(h).log.full_text()
}

fn show_describe(h: &mut Harness) {
    if !h.has("agent instruction") && !h.has("describe sign in") {
        h.press("tab claude");
    }
    h.wait(0.2);
}

fn describe(h: &mut Harness, text: &str) {
    show_describe(h);
    let at = h.rect("agent instruction").center();
    h.click(at);
    h.frame(vec![Event::Text(text.into())]);
    h.press("agent send");
    h.wait(0.2);
}

fn outcome(h: &mut Harness) -> String {
    sim(h)
        .instruct
        .outcome
        .as_ref()
        .map(|o| format!("{} {}", o.status, o.problems.join(" ")))
        .unwrap_or_default()
}

/// Everything the page says: the screen, the Describe outcome, the log.
fn said(h: &mut Harness) -> String {
    let mut t = all_text(h);
    t.push('\n');
    t.push_str(&outcome(h));
    t.push('\n');
    t.push_str(&log_text(h));
    t
}

// ---- names (pure) ----------------------------------------------------------

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

    /// Any account name (protocol, "Programs": 1 to 120 characters, here
    /// also the ones the service refuses) makes a project name, the same
    /// one each time, never a path.
    #[test]
    fn a_local_name_is_always_a_project_name(name in "\\PC{0,130}|[<>/\\\\.\\- a-zA-Z0-9\u{202e}\u{0}]{0,130}") {
        let local = local_name(&name);
        proptest::prop_assert!(helmsman_project::project_name(&local), "{name:?} -> {local:?}");
        proptest::prop_assert!(!local.contains('/') && !local.contains('\\') && local != ".." && local != ".");
        proptest::prop_assert_eq!(local_name(&name), local);
    }

    /// `fit` keeps the suffix whole and the result a project name;
    /// `free_local` finds a project name not taken.
    #[test]
    fn fitted_and_free_names_are_project_names(raw in "[a-zA-Z0-9_]{1,200}", n in 2u32..40) {
        let base = local_name(&raw);
        let suffix = format!("-{n}");
        let fitted = fit(&base, &suffix);
        proptest::prop_assert!(helmsman_project::project_name(&fitted), "{fitted:?}");
        proptest::prop_assert!(fitted.ends_with(&suffix), "{fitted:?}");
        let taken: Vec<String> = std::iter::once(base.clone())
            .chain((2..n).map(|k| fit(&base, &format!("-{k}"))))
            .collect();
        let free = free_local(&base, &|s: &str| taken.iter().any(|t| t == s));
        proptest::prop_assert!(helmsman_project::project_name(&free), "{free:?}");
        proptest::prop_assert!(!taken.contains(&free), "{free:?} is taken");
    }
}

// ---- Describe, by cause ------------------------------------------------------

/// The account service's trouble closes Describe as its cause says: no
/// answer, too many requests, a fault on its side, a refusal.
#[test]
fn the_gate_tells_trouble_apart_by_status() {
    assert_eq!(Gate::trouble(0), Gate::Unreachable);
    assert_eq!(Gate::trouble(429), Gate::Busy);
    for s in [500, 502, 503, 504] {
        assert_eq!(Gate::trouble(s), Gate::Fault, "{s}");
    }
    for s in [400, 403] {
        assert_eq!(Gate::trouble(s), Gate::Refused, "{s}");
    }
}

const NETWORK: &str = "The account service did not answer, so Describe cannot be used now. Check this \
                       computer's network connection, then try again in a moment.";
const BUSY: &str = "Too many requests went to the account service just now, so Describe cannot be used yet. \
                    Nothing was changed; wait a minute, then try again.";
const FAULT: &str = "The account service has a problem on its side, so Describe cannot be used now. Nothing \
                     was changed; try again in a moment.";
const REFUSED: &str = "The account service refused Describe for this sign-in. Nothing was changed; sign \
                       out, then sign in again.";

/// What Describe says when the service answers `call` with `fault` (and
/// everything else as it should).
fn describe_after(fault: &Reply, on_ticket: bool) -> String {
    let mut svc = Svc::new();
    let (_a, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut v = PlaygroundView::with_storage(Box::new(b.projects.clone()));
    v.sync = crate::account_sync::AccountSync::with_store(Box::new(b.sync.clone()));
    v.accounts = Accounts::with_base(Some(BASE));
    v.accounts.set_origin(ORIGIN);
    v.accounts.set_cookie(Some(&cookie));
    v.chat.set_free_base(CHAT);
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.wait(0.2);
    sim(&mut h).chat.receive(Incoming::Proxy(false));
    sim(&mut h).chat.receive(Incoming::Free(Free::Open));
    settle_with(&mut h, &mut svc, &mut |r| {
        let hit = if on_ticket {
            matches!(r.call, Call::Ticket)
        } else {
            matches!(r.call, Call::Me)
        };
        if hit {
            Answer::With(fault.clone())
        } else {
            Answer::Svc
        }
    });
    show_describe(&mut h);
    all_text(&mut h)
}

/// Each cause in its own words, whether the ticket or who is signed in met
/// it; never a status code or a gateway's text (CLAUDE.md, "Errors a user
/// meets"). The network line only for a request that got no answer.
#[test]
fn describe_says_why_the_account_service_cannot_be_used() {
    let gateway = |status| Reply {
        status,
        body: b"<html>Bad gateway</html>".to_vec(),
        ..Reply::default()
    };
    let cases = [
        ("no answer", no_answer(), NETWORK),
        // Protocol, "Errors": `429 rate_limited`, `retry-after`.
        (
            "429",
            error(429, "rate_limited", "Too many requests. Wait a minute."),
            BUSY,
        ),
        ("502 from a gateway", gateway(502), FAULT),
        ("503 from a gateway", gateway(503), FAULT),
        // Protocol, "Errors": `500 internal`.
        ("500", error(500, "internal", "Something went wrong."), FAULT),
        // Protocol, "Errors": `403 forbidden`.
        ("403", error(403, "forbidden", "You may not do that."), REFUSED),
    ];
    for on_ticket in [true, false] {
        for (case, reply, want) in &cases {
            if !on_ticket && *want == REFUSED {
                // Asking who is signed in and being refused is not a
                // refusal of Describe for a sign-in: judged below.
                continue;
            }
            let text = describe_after(reply, on_ticket);
            let at = if on_ticket {
                "the ticket"
            } else {
                "who is signed in"
            };
            assert!(text.contains(want), "{case} on {at}: {text}");
            for not in [NETWORK, BUSY, FAULT, REFUSED] {
                if not != *want {
                    assert!(!text.contains(not), "{case} on {at} also says {not:?}: {text}");
                }
            }
            for code in [
                "429",
                "500",
                "502",
                "503",
                "403",
                "Bad gateway",
                "Failed to fetch",
            ] {
                assert!(!text.contains(code), "{case} on {at} shows {code:?}: {text}");
            }
        }
    }
}

/// A refusal of who is signed in (a 403 on `GET /me`, nobody known to be
/// signed in) is not said as a refusal "for this sign-in" with "sign out":
/// the page does not know there is a sign-in (CLAUDE.md, "Errors a user
/// meets": never claim what is not known).
#[test]
fn a_refused_who_is_signed_in_claims_no_sign_in() {
    let text = describe_after(&error(403, "origin_not_allowed", "This page may not ask."), false);
    assert!(!text.contains(REFUSED), "{text}");
    assert!(
        text.contains(
            "The account service refused this page, so Describe cannot be used here now. Nothing was \
             changed, and it is not something you can fix from here."
        ),
        "{text}"
    );
}

/// The header says the same of signing in, with nobody shown signed in.
#[test]
fn a_refused_page_says_signing_in_does_not_work_here() {
    let mut svc = Svc::new();
    let (_a, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load_with(&mut svc, &b, Some(&cookie), &mut |r| {
        if matches!(r.call, Call::Me) {
            Answer::With(error(403, "origin_not_allowed", "This page may not ask."))
        } else {
            Answer::Svc
        }
    });
    assert!(!signed_in(&h), "nobody is shown signed in");
    let mut text = all_text(&mut h);
    if h.has("account sign in") {
        let at = h.rect("account sign in").center();
        h.frame(vec![Event::PointerMoved(at)]);
        h.wait(1.2);
        h.frame(vec![Event::PointerMoved(at)]);
        text.push_str(&all_text(&mut h));
    }
    assert!(text.contains("so signing in does not work here now"), "{text}");
    assert!(!text.contains("sign out"), "no Sign out to press: {text}");
}

/// A turn held for a ticket that does not come in 20 s says the wait timed
/// out and nothing was changed, and is not sent; the page says "again" only
/// of a turn that was sent once.
#[test]
fn a_turn_held_for_a_ticket_times_out_in_twenty_seconds() {
    // Sent once, refused `ticket_expired` (docs/demo.md, "Signed-in
    // turns"; protocol, "Chat tickets"), and the new ticket never comes.
    let mut svc = Svc::new();
    let (_a, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    describe(&mut h, "keep the lamp on");
    settle(&mut h, &mut svc);
    let sent = sim(&mut h).link.sent.len();
    assert!(sent >= 1, "the turn went");
    let refused_at = h.time;
    let (seq, _) = sim(&mut h).link.sent[sent - 1].clone();
    sim(&mut h).link.inbox.push(Incoming::Status {
        seq,
        status: 401,
        body: json!({"type": "error", "error": {"type": "ticket_expired",
                "message": "That ticket has run out.", "retryable": false}})
        .to_string(),
    });
    // From the refusal, in seconds: when the new ticket was asked for, and
    // when the page said it timed out.
    let (mut asked, mut fired) = (None, None);
    for _ in 0..250 {
        step(&mut h, &mut svc, 100);
        for r in std::mem::take(&mut sim(&mut h).acc_link.sent) {
            if matches!(r.call, Call::Ticket) {
                asked.get_or_insert(h.time - refused_at);
            } else {
                let reply = svc.answer(&r);
                sim(&mut h).acc_link.inbox.push((r.call.clone(), reply));
            }
        }
        if fired.is_none() && said(&mut h).contains("timed out") {
            fired = Some(h.time - refused_at);
        }
    }
    let asked = asked.expect("a new ticket was asked for");
    let fired = fired.expect("the wait timed out");
    let held = fired - asked;
    assert!(
        (19.5..=21.0).contains(&held),
        "held {held:.1} s for the ticket (asked {asked:.1} s, timed out {fired:.1} s after the refusal): 20 s"
    );
    let text = said(&mut h);
    assert!(
        text.contains(
            "the wait for the account service timed out, so the instruction was not sent again. Nothing \
             was changed; try again in a moment"
        ),
        "{text}"
    );
    assert_eq!(sim(&mut h).link.sent.len(), sent, "not sent again");
}

/// Signed in, the first ticket is asked for and never answered: Describe
/// does not wait on it forever (CLAUDE.md, "Errors a user meets": a wait
/// that runs out says it timed out) and does not claim a turn was sent.
#[test]
fn a_first_ticket_that_never_comes_is_not_waited_on_forever() {
    let mut svc = Svc::new();
    let (_a, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load_with(&mut svc, &b, Some(&cookie), &mut |r| {
        if matches!(r.call, Call::Ticket) {
            Answer::Drop
        } else {
            Answer::Svc
        }
    });
    show_describe(&mut h);
    let waiting = all_text(&mut h);
    assert!(
        waiting.contains("Waiting for the account service to let Describe run for this sign-in…"),
        "while the first ticket is awaited: {waiting}"
    );
    assert!(
        !waiting.contains("Checking who is signed in"),
        "Alice is known: {waiting}"
    );
    assert!(
        h.has("agent instruction"),
        "the instruction can be written meanwhile"
    );
    describe(&mut h, "keep the lamp on");
    for _ in 0..250 {
        step(&mut h, &mut svc, 100);
        for r in std::mem::take(&mut sim(&mut h).acc_link.sent) {
            if !matches!(r.call, Call::Ticket) {
                let reply = svc.answer(&r);
                sim(&mut h).acc_link.inbox.push((r.call.clone(), reply));
            }
        }
    }
    let text = said(&mut h);
    assert!(
        text.contains(
            "The wait for the account service timed out, so the instruction was not sent. Nothing was \
             changed; try again in a moment."
        ),
        "25 s on, the ticket never answered: {}",
        text.lines().take(12).collect::<Vec<_>>().join(" | ")
    );
    assert!(
        !text.contains("not sent again"),
        "it was never sent: \"again\" claims a first send: {text}"
    );
    assert!(sim(&mut h).link.sent.is_empty(), "no turn without a ticket");
}

/// The playground loaded with every request answered as `how` says.
fn load_with(
    svc: &mut Svc,
    browser: &Browser,
    cookie: Option<&str>,
    how: &mut dyn FnMut(&Req) -> Answer,
) -> Harness {
    let mut v = PlaygroundView::with_storage(Box::new(browser.projects.clone()));
    v.sync = crate::account_sync::AccountSync::with_store(Box::new(browser.sync.clone()));
    v.accounts = Accounts::with_base(Some(BASE));
    v.accounts.set_origin(ORIGIN);
    v.accounts.set_cookie(cookie);
    v.chat.set_free_base(CHAT);
    v.chat.receive(Incoming::Takes(Takes {
        thinking_off: true,
        agents: ["ask", "check", "edits", "start"].map(String::from).to_vec(),
    }));
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.wait(0.2);
    sim(&mut h).chat.receive(Incoming::Proxy(false));
    sim(&mut h).chat.receive(Incoming::Free(Free::Open));
    settle_with(&mut h, svc, how);
    h
}

// ---- tickets under skewed clocks and failures ---------------------------------

/// An `Accounts` signed in at `page_now`, wanting a ticket.
fn client(svc: &mut Svc, cookie: &str, page_now: u64) -> Accounts {
    let mut acc = Accounts::with_base(Some(BASE));
    acc.set_origin(ORIGIN);
    acc.set_cookie(Some(cookie));
    acc.tick(page_now);
    for r in acc.take_requests() {
        let reply = svc.answer(&r);
        let _ = acc.receive(r.call.clone(), reply, page_now);
    }
    assert!(acc.me().is_some(), "signed in");
    acc.want_ticket = true;
    acc
}

/// Twelve minutes at a second a step, the service `skew` ms ahead of the
/// page (negative: behind), tickets answered as `fault` says (`None`: by
/// the service): the page times at which a ticket was asked for.
fn ticket_asks(skew: i64, fault: Option<&Reply>) -> Vec<u64> {
    let mut svc = Svc::new();
    let (_a, cookie) = svc.person("alice@acme.com", "Alice");
    let page0 = u64::try_from(i64::try_from(svc.now_ms).unwrap() - skew).unwrap();
    let mut acc = client(&mut svc, &cookie, page0);
    let mut asks = Vec::new();
    for s in 0..720u64 {
        let now = page0 + s * 1000;
        svc.now_ms = u64::try_from(i64::try_from(now).unwrap() + skew).unwrap();
        acc.tick(now);
        for r in acc.take_requests() {
            if matches!(r.call, Call::Ticket) {
                asks.push(now);
            }
            let reply = match (matches!(r.call, Call::Ticket), fault) {
                (true, Some(f)) => f.clone(),
                _ => svc.answer(&r),
            };
            let _ = acc.receive(r.call.clone(), reply, now);
        }
        if fault.is_none() && s > 5 {
            assert!(
                acc.ticket(now).is_some(),
                "a good ticket held at {s} s (skew {skew})"
            );
        }
    }
    asks
}

/// A ticket's life is counted from its arrival on this computer's clock:
/// a clock far ahead of or behind the service's asks for tickets at a sane
/// pace (protocol, "Chat tickets": good for 10 minutes), always holds one,
/// and asks at least 30 s apart; a service that fails every ask is asked
/// at least 30 s apart too.
#[test]
fn tickets_are_asked_for_at_a_pace_whatever_the_clocks_say() {
    let hour = 3_600_000;
    for skew in [0, 11 * 60_000, -30 * 60_000, 5 * hour, -5 * hour] {
        let asks = ticket_asks(skew, None);
        assert!(
            (2..=5).contains(&asks.len()),
            "skew {skew}: {} asks in 12 minutes: {asks:?}",
            asks.len()
        );
        for w in asks.windows(2) {
            let gap = w[1] - w[0];
            assert!(gap >= 30_000, "skew {skew}: asks {gap} ms apart");
            assert!(
                (3 * 60_000..=8 * 60_000).contains(&gap),
                "skew {skew}: asks {gap} ms apart (a ticket held 5 to 10 minutes, renewed 2 minutes before its end)"
            );
        }
    }
    let gateway = Reply {
        status: 503,
        body: b"<html>Service Unavailable</html>".to_vec(),
        ..Reply::default()
    };
    for fault in [gateway, no_answer(), error(429, "rate_limited", "Wait a minute.")] {
        for skew in [0, 5 * hour, -5 * hour] {
            let asks = ticket_asks(skew, Some(&fault));
            assert!(!asks.is_empty(), "asked at all");
            assert!(asks.len() <= 25, "{} asks in 12 minutes", asks.len());
            for w in asks.windows(2) {
                assert!(
                    w[1] - w[0] >= 30_000,
                    "asks {} ms apart ({})",
                    w[1] - w[0],
                    fault.status
                );
            }
        }
    }
}

/// A ticket is held between 5 and 10 minutes from its arrival, whatever
/// expiry the service gives: one it says ends in a minute is held 5
/// minutes, none past 10.
#[test]
fn a_ticket_is_held_between_five_and_ten_minutes() {
    let mut svc = Svc::new();
    let (_a, cookie) = svc.person("alice@acme.com", "Alice");
    let now = svc.now_ms;
    let mut acc = client(&mut svc, &cookie, now);
    acc.tick(now);
    for r in acc.take_requests() {
        let reply = if matches!(r.call, Call::Ticket) {
            ok_json(
                200,
                &json!({"ticket": "ab".repeat(32), "expires_at_ms": now + 60_000,
                        "allowance": {"class": "company", "turns_per_day": 60, "turns_today": 0, "resets_at_ms": now + 86_400_000}}),
            )
        } else {
            svc.answer(&r)
        };
        let _ = acc.receive(r.call.clone(), reply, now);
    }
    assert!(acc.ticket(now + 1000).is_some(), "held");
    assert!(
        acc.ticket(now + 5 * 60_000 - 1000).is_some(),
        "held 5 minutes at least"
    );
    assert!(
        acc.ticket(now + 10 * 60_000 + 1000).is_none(),
        "never past 10 minutes"
    );
}

// ---- R1: sign-out empties the cache ------------------------------------------

/// Signing out: a program in step leaves this browser (project, link); one
/// that differs gets one save attempt and leaves when it lands; what still
/// differs, and an open edit not saved, stay kept for the person and the
/// note names them; sign-out waits 8 s at most; afterwards nothing goes to
/// the account.
#[test]
fn signing_out_empties_the_cache_and_keeps_what_differs() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    for n in ["in_step", "will_save", "stuck", "open_one"] {
        save_project(&mut h, n, LAMP);
    }
    settle(&mut h, &mut svc);
    assert_eq!(svc.live(&alice).len(), 4, "all four in the account");
    let edited = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, "will_save", &edited);
    save_project(&mut h, "stuck", &edited);
    // Uploads before the sign-out fail on the network.
    settle_with(&mut h, &mut svc, &mut |r| {
        if upload_of(r, "stuck") || upload_of(r, "will_save") {
            Answer::With(no_answer())
        } else {
            Answer::Svc
        }
    });
    sim(&mut h).open_project("open_one");
    let unsaved = LAMP.replace("TRUE", "NOT lamp");
    sim(&mut h).proj.files.insert("main.st".into(), unsaved.clone());
    let mut stuck_tries = 0;
    let out = sign_out(&mut h, &mut svc, &mut |r| {
        if upload_of(r, "stuck") {
            stuck_tries += 1;
            Answer::Drop
        } else {
            Answer::Svc
        }
    });
    let out = out.expect("signed out");
    assert!(out <= 90, "sign-out waited {} ms (8 s at most)", out * 100);
    assert_eq!(stuck_tries, 1, "one save attempt at sign-out");
    let v = sim(&mut h);
    assert!(
        !v.proj.saved.contains_key("in_step"),
        "in step: gone from this browser"
    );
    assert!(v.sync.link("in_step").is_none(), "and its link");
    assert!(
        !v.proj.saved.contains_key("will_save"),
        "saved at sign-out, then gone"
    );
    assert_eq!(
        local_text(&mut h, "stuck").as_deref(),
        Some(edited.as_str()),
        "still differs: kept"
    );
    assert_eq!(
        sim(&mut h).sync.kept_for("stuck").map(|k| k.person.clone()),
        Some(alice.clone()),
        "kept for Alice"
    );
    let open_edit = sim(&mut h).proj.files.get("main.st").cloned();
    let open_saved = local_text(&mut h, "open_one");
    assert!(
        open_edit.as_deref() == Some(unsaved.as_str()) || open_saved.as_deref() == Some(unsaved.as_str()),
        "the open edit is not lost: {open_edit:?} / {open_saved:?}"
    );
    assert!(
        sim(&mut h).sync.kept_for("open_one").is_some(),
        "and kept for its person"
    );
    let log = log_text(&mut h);
    assert!(
        log.contains("stuck") && log.contains("open_one"),
        "the note names them: {log}"
    );
    let g = svc.live(&alice);
    let will = g.iter().find(|g| g.name == "will_save").unwrap();
    assert_eq!((will.version, main_st(&will.bytes)), (2, Some(edited.clone())));
    // Signed out: nothing goes to the account.
    save_project(&mut h, "stuck", &LAMP.replace("TRUE", "TRUE OR FALSE"));
    save_project(&mut h, "after", LAMP);
    later(&mut h, &mut svc, 2 * 60_000);
    let sent = settle(&mut h, &mut svc);
    assert!(
        !sent.iter().any(|r| r.url.contains("/programs")),
        "{:?}",
        sent.iter().map(|r| r.url.clone()).collect::<Vec<_>>()
    );
}

/// A session that ran out while the page was shut ends the same way at the
/// next load: what was in step leaves, what differs is kept.
#[test]
fn a_session_that_ran_out_while_the_page_was_shut_empties_the_cache() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "in_step", LAMP);
    save_project(&mut h, "stuck", LAMP);
    settle(&mut h, &mut svc);
    save_project(&mut h, "stuck", &LAMP.replace("TRUE", "FALSE"));
    settle_with(&mut h, &mut svc, &mut |r| {
        if upload_of(r, "stuck") {
            Answer::With(no_answer())
        } else {
            Answer::Svc
        }
    });
    drop(h);
    svc.sessions.clear();
    let mut h = load(&mut svc, &b, Some(&cookie));
    later(&mut h, &mut svc, 10_000);
    settle(&mut h, &mut svc);
    assert!(h.has("account sign in"), "signed out");
    assert!(!sim(&mut h).proj.saved.contains_key("in_step"), "in step: gone");
    assert!(sim(&mut h).proj.saved.contains_key("stuck"), "differs: kept");
    assert_eq!(
        sim(&mut h).sync.kept_for("stuck").map(|k| k.person.clone()),
        Some(alice)
    );
}

/// Two people, one browser (the reviewer's scenario), in an organization's
/// space and in a person's own: A signs out with an edit the account does
/// not have; B signs in: nothing of A's reaches B's account or offer, and
/// A's row reads "kept for Alice: not in your account"; B's own settings
/// record, older than the browser's copy of A's, survives. A signs in
/// again: the edit is saved (or kept as a conflict copy), never duplicated.
#[test]
fn two_people_one_browser_keep_to_their_own() {
    for in_org in [true, false] {
        let mut svc = Svc::new();
        let (alice, ac) = svc.person("alice@acme.com", "Alice");
        let space = if in_org {
            svc.claim(&alice, "Acme")
        } else {
            alice.clone()
        };
        let (bob, _) = svc.person("bob@beta.example", "Bob");
        let b = Browser::default();
        let mut h = load(&mut svc, &b, Some(&ac));
        h.app.chrome.light = true;
        h.wait(0.2);
        later(&mut h, &mut svc, 5_000);
        settle(&mut h, &mut svc);
        let (theirs, at) = svc
            .settings
            .get(&alice)
            .cloned()
            .expect("Alice's settings in the account");
        assert!(at > 1000, "{at}");
        save_project(&mut h, "line_two", LAMP);
        settle(&mut h, &mut svc);
        assert_eq!(svc.live(&space).len(), 1, "in A's space");
        let edited = LAMP.replace("TRUE", "FALSE");
        save_project(&mut h, "line_two", &edited);
        let out = sign_out(&mut h, &mut svc, &mut |r| {
            if upload_of(r, "line_two") {
                Answer::With(no_answer())
            } else {
                Answer::Svc
            }
        });
        assert!(out.is_some(), "A signed out");
        assert_eq!(
            sim(&mut h).sync.kept_for("line_two").map(|k| k.person.clone()),
            Some(alice.clone()),
            "kept for A"
        );
        // B's record: older than the browser's copy of A's, light off.
        let mut bobs = theirs.clone();
        bobs["light"] = json!(false);
        svc.settings.insert(bob.clone(), (bobs, 1000));
        let bc = svc.session(&bob);
        sign_in_here(&mut h, &mut svc, &bc);
        later(&mut h, &mut svc, 2 * 60_000);
        let sent = settle(&mut h, &mut svc);
        assert!(signed_in(&h), "B signed in");
        assert!(
            !sim(&mut h).sync.offer.iter().any(|n| n == "line_two"),
            "A's project is not offered to B: {:?}",
            sim(&mut h).sync.offer
        );
        assert!(
            !sent.iter().any(|r| upload_of(r, "line_two")),
            "nor uploaded for B"
        );
        assert!(svc.live(&bob).is_empty(), "nothing of A's in B's account");
        assert_eq!(
            sim(&mut h).sync.row_note("line_two").as_deref(),
            Some("kept for Alice: not in your account")
        );
        h.press("pane files");
        h.wait(0.3);
        assert!(
            all_text(&mut h).contains("kept for Alice: not in your account"),
            "drawn"
        );
        assert_eq!(
            svc.settings[&bob].1, 1000,
            "B's record is not replaced by A's copy"
        );
        h.wait(0.3);
        assert!(!h.app.chrome.light, "B's record is on screen");
        // B leaves; A comes back.
        assert!(
            sign_out(&mut h, &mut svc, &mut |_| Answer::Svc).is_some(),
            "B signed out"
        );
        let ac2 = svc.session(&alice);
        sign_in_here(&mut h, &mut svc, &ac2);
        later(&mut h, &mut svc, 2 * 60_000);
        settle(&mut h, &mut svc);
        let live = svc.live(&space);
        let named: Vec<&&Prog> = live.iter().filter(|g| g.name == "line_two").collect();
        assert_eq!(named.len(), 1, "one line_two, never a duplicate ({in_org})");
        let conflicts = live.iter().filter(|g| g.name.contains("(conflict")).count();
        assert!(conflicts <= 1, "{conflicts} conflict copies");
        let holds = live
            .iter()
            .filter(|g| main_st(&g.bytes).as_deref() == Some(edited.as_str()))
            .count();
        assert_eq!(holds, 1, "A's edit reached the account once ({in_org})");
        assert!(
            sim(&mut h).sync.kept_for("line_two").is_none(),
            "matched again, no longer kept"
        );
    }
}

// ---- R2: what goes up by itself --------------------------------------------

/// Only a project made while the person is signed in goes up by itself.
/// What a sign-in finds in the browser is offered, once per project per
/// person; "Keep" is remembered for that person; a project found later is
/// offered though the person answered an earlier offer; another person is
/// offered them all.
#[test]
fn found_projects_are_offered_once_per_project_per_person() {
    let mut svc = Svc::new();
    let (alice, ac) = svc.person("alice@acme.com", "Alice");
    let (bob, bc) = svc.person("bob@beta.example", "Bob");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, None);
    save_project(&mut h, "old_one", LAMP);
    save_project(&mut h, "old_two", LAMP);
    settle(&mut h, &mut svc);
    drop(h);
    let mut h = load(&mut svc, &b, Some(&ac));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let mut offer = sim(&mut h).sync.offer.clone();
    offer.sort();
    assert_eq!(offer, ["old_one", "old_two"], "both offered");
    assert!(svc.live(&alice).is_empty(), "none uploaded unasked");
    save_project(&mut h, "made_in", LAMP);
    settle(&mut h, &mut svc);
    assert!(
        svc.live(&alice).iter().any(|g| g.name == "made_in"),
        "made signed in: up by itself"
    );
    h.press("pane files");
    h.wait(0.3);
    h.press("account offer keep");
    settle(&mut h, &mut svc);
    assert_eq!(sim(&mut h).sync.offer, Vec::<String>::new());
    assert!(sign_out(&mut h, &mut svc, &mut |_| Answer::Svc).is_some());
    save_project(&mut h, "new_three", LAMP);
    drop(h);
    let ac2 = svc.session(&alice);
    let mut h = load(&mut svc, &b, Some(&ac2));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    assert_eq!(
        sim(&mut h).sync.offer,
        ["new_three"],
        "only the one not answered yet, though Alice answered an earlier offer"
    );
    assert!(
        !svc.live(&alice)
            .iter()
            .any(|g| g.name.starts_with("old_") || g.name == "new_three"),
        "none uploaded unasked"
    );
    h.press("pane files");
    h.wait(0.3);
    h.press("account offer keep");
    settle(&mut h, &mut svc);
    assert!(sign_out(&mut h, &mut svc, &mut |_| Answer::Svc).is_some());
    drop(h);
    let mut h = load(&mut svc, &b, Some(&bc));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let mut offer = sim(&mut h).sync.offer.clone();
    offer.sort();
    assert_eq!(
        offer,
        ["new_three", "old_one", "old_two"],
        "Bob is asked for himself"
    );
    h.press("pane files");
    h.wait(0.3);
    h.press("account offer bring");
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let mut his: Vec<String> = svc.live(&bob).iter().map(|g| g.name.clone()).collect();
    his.sort();
    assert_eq!(his, ["new_three", "old_one", "old_two"], "brought in");
    assert!(
        sim(&mut h).proj.saved.contains_key("old_one"),
        "nothing removed here"
    );
}

// ---- programs ----------------------------------------------------------------

/// Changed on both sides by a person whose address is long, on a program
/// whose name is the service's 120 characters: both kept, the copy's name
/// within 120 characters (each cut marked "…"), nothing refused, and the
/// notice is information that raises no error.
#[test]
fn a_conflict_copy_is_named_within_the_services_limit() {
    let mut svc = Svc::new();
    let email = format!(
        "{}@controls-engineering.example-plant.org",
        "a.very.long.local.part".repeat(2)
    );
    let (alice, cookie) = svc.person(&email, "");
    let long: String = "Press line two station ".repeat(6).chars().take(120).collect();
    assert_eq!(long.chars().count(), 120);
    let id = svc.create(&alice, &alice, &long, zip_with(LAMP));
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let keys: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    let local = keys
        .into_iter()
        .find(|k| sim_link_name(&h, k).as_deref() == Some(long.as_str()))
        .expect("the program arrived");
    let here = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, &local, &here);
    svc.put(&id, zip_with(&LAMP.replace("TRUE", "NOT lamp")));
    let before = sim(&mut h).log.counts();
    let mut refused = Vec::new();
    settle_with(&mut h, &mut svc, &mut |_| Answer::Svc);
    later(&mut h, &mut svc, 2 * 60_000);
    let sent = settle(&mut h, &mut svc);
    for r in &sent {
        if matches!(r.call, Call::Create { .. }) && !r.url.contains("name=") {
            refused.push(r.url.clone());
        }
    }
    let live = svc.live(&alice);
    assert_eq!(
        live.len(),
        2,
        "both kept: {:?}",
        live.iter().map(|g| &g.name).collect::<Vec<_>>()
    );
    let copy = live.iter().find(|g| g.id != id).unwrap();
    assert!(copy.name.chars().count() <= 120, "{}", copy.name);
    assert!(
        copy.name.contains("(conflict, ") && copy.name.contains('…'),
        "{}",
        copy.name
    );
    assert_eq!(
        main_st(&copy.bytes).as_deref(),
        Some(here.as_str()),
        "the copy holds this browser's change"
    );
    let after = sim(&mut h).log.counts();
    assert_eq!(after[2], before[2], "no error raised");
    let infos = sim(&mut h)
        .log
        .iter()
        .filter(|m| m.level == Level::Info && m.full().contains("Both are kept"))
        .count();
    assert_eq!(infos, 1, "one notice, as information");
}

/// The account name local project `local` is linked to.
fn sim_link_name(h: &Harness, local: &str) -> Option<String> {
    h.app.sim.as_ref()?.sync.link(local).map(|l| l.name.clone())
}

/// Two account programs whose names make the same local name both arrive
/// (the second suffixed, a project name) and both survive a reload; the
/// store is never held as unreadable.
#[test]
fn two_programs_with_one_local_name_both_survive_a_reload() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let base = "Press line two station two station two station two station two station";
    let (a, z) = (format!("{base} A"), format!("{base} B"));
    assert_eq!(
        local_name(&a),
        local_name(&z),
        "the two names make one local name"
    );
    svc.create(&alice, &alice, &a, zip_with(LAMP));
    svc.create(&alice, &alice, &z, zip_with(&LAMP.replace("TRUE", "FALSE")));
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let linked = |h: &Harness| -> Vec<(String, String)> {
        let v = h.app.sim.as_ref().unwrap();
        let mut out: Vec<(String, String)> = v
            .proj
            .saved
            .keys()
            .filter_map(|k| v.sync.link(k).map(|l| (l.name.clone(), k.clone())))
            .collect();
        out.sort();
        out
    };
    let first = linked(&h);
    assert_eq!(first.len(), 2, "both arrived: {first:?}");
    assert_ne!(first[0].1, first[1].1);
    assert!(
        first.iter().all(|(_, l)| helmsman_project::project_name(l)),
        "{first:?}"
    );
    drop(h);
    let mut h = load(&mut svc, &b, Some(&cookie));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    assert_eq!(linked(&h), first, "both survive a reload");
    assert_eq!(
        sim(&mut h).log.counts()[2],
        0,
        "nothing logged as an error: {}",
        log_text(&mut h)
    );
    assert_eq!(svc.live(&alice).len(), 2, "and the account still holds two");
}

/// A linked program whose copy here is gone comes down again.
#[test]
fn a_linked_program_whose_copy_is_gone_comes_down_again() {
    let mut svc = Svc::new();
    let (_alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, &mut svc);
    sim(&mut h).proj.remove_quiet("line_two");
    assert!(!sim(&mut h).proj.saved.contains_key("line_two"));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    assert_eq!(
        local_text(&mut h, "line_two").as_deref(),
        Some(LAMP),
        "back from the account"
    );
}

/// A personal program moved into an organization by a domain claim is
/// followed: the next save lands there, nothing says it is no longer in the
/// account, no duplicate.
#[test]
fn a_program_moved_by_a_domain_claim_is_followed() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, &mut svc);
    assert_eq!(svc.live(&alice).len(), 1);
    let org = svc.claim(&alice, "Acme");
    for _ in 0..6 {
        later(&mut h, &mut svc, 60_000);
        settle(&mut h, &mut svc);
    }
    let edited = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, "line_two", &edited);
    later(&mut h, &mut svc, 60_000);
    let sent = settle(&mut h, &mut svc);
    let live = svc.live(&org);
    assert_eq!(
        live.len(),
        1,
        "one program: {:?}",
        live.iter().map(|g| &g.name).collect::<Vec<_>>()
    );
    assert_eq!(
        main_st(&live[0].bytes).as_deref(),
        Some(edited.as_str()),
        "the save landed"
    );
    assert!(
        !sent.iter().any(|r| matches!(r.call, Call::Create { .. })),
        "no duplicate made"
    );
    let text = said(&mut h);
    assert!(!text.contains("no longer in your account"), "{text}");
}

/// Renamed while its upload is under way: one program, under the new name,
/// the account's name what was typed (with its spaces), not the local name.
#[test]
fn a_rename_during_an_upload_leaves_one_program_named_as_typed() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "line_two", LAMP);
    let mut held = None;
    settle_with(&mut h, &mut svc, &mut |r| {
        if upload_of(r, "line_two") && held.is_none() {
            held = Some(r.clone());
            Answer::Drop
        } else {
            Answer::Svc
        }
    });
    let held = held.expect("the upload went");
    h.press("pane files");
    h.wait(0.3);
    let row = h.rect("project line_two");
    h.right_click(row.center());
    h.wait(0.2);
    h.press("menu rename project");
    h.wait(0.2);
    h.frame(vec![Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    h.frame(vec![Event::Text("Line Two North".into())]);
    h.press("name ok");
    h.wait(0.3);
    let reply = svc.answer(&held);
    sim(&mut h).acc_link.inbox.push((held.call.clone(), reply));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let names: Vec<String> = svc.live(&alice).iter().map(|g| g.name.clone()).collect();
    assert_eq!(names, ["Line Two North"], "one program, named as typed");
    assert!(!sim(&mut h).proj.saved.contains_key("line_two"), "renamed here");
}

/// A program shared with a guest: its row offers rename and delete
/// disabled, each saying why.
#[test]
fn shared_with_you_rows_cannot_be_renamed_or_deleted() {
    let mut svc = Svc::new();
    let (alice, _) = svc.person("alice@acme.com", "Alice");
    let org = svc.claim(&alice, "Acme");
    let (dave, dc) = svc.person("dave@delta.example", "Dave");
    svc.people.iter_mut().find(|p| p.id == dave).unwrap().orgs.push((
        org.clone(),
        "Acme".into(),
        "guest".into(),
    ));
    let id = svc.create(&alice, &org, "Shared line", zip_with(LAMP));
    svc.progs
        .iter_mut()
        .find(|g| g.id == id)
        .unwrap()
        .shared_with
        .push("dave@delta.example".into());
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&dc));
    later(&mut h, &mut svc, 2 * 60_000);
    settle(&mut h, &mut svc);
    let keys: Vec<String> = sim(&mut h).proj.saved.keys().cloned().collect();
    let local = keys.into_iter().find(|k| sim(&mut h).sync.shared(k));
    let local = local.expect("the shared program is here");
    h.press("pane files");
    h.wait(0.3);
    for item in ["menu rename project", "menu delete project"] {
        let row = h.rect(&format!("project {local}"));
        h.right_click(row.center());
        h.wait(0.2);
        assert!(h.has(item), "{item} is offered");
        let tip = {
            let at = h.rect(item).center();
            h.frame(vec![Event::PointerMoved(at)]);
            h.wait(1.2);
            h.frame(vec![Event::PointerMoved(at)]);
            all_text(&mut h)
        };
        h.press(item);
        h.wait(0.2);
        assert!(!h.has("name form"), "{item}: no rename form");
        assert!(sim(&mut h).files_ui.confirm.is_none(), "{item}: nothing asked");
        assert!(sim(&mut h).proj.saved.contains_key(&local), "{item}: still here");
        assert!(
            tip.to_lowercase().contains("shared"),
            "{item} says why it is off: {tip}"
        );
        h.frame(vec![Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        h.wait(0.2);
    }
}

/// Signed out, deleting a project says nothing of an organization.
#[test]
fn deleting_a_project_signed_out_says_nothing_of_an_organization() {
    let mut svc = Svc::new();
    let b = Browser::default();
    let mut h = load(&mut svc, &b, None);
    save_project(&mut h, "mine", LAMP);
    h.press("pane files");
    h.wait(0.3);
    let row = h.rect("project mine");
    h.right_click(row.center());
    h.wait(0.2);
    h.press("menu delete project");
    h.wait(0.2);
    let asked = said(&mut h);
    h.press("confirm yes");
    h.wait(0.3);
    assert!(!sim(&mut h).proj.saved.contains_key("mine"), "deleted");
    let after = said(&mut h);
    for text in [&asked, &after] {
        let lower = text.to_lowercase();
        assert!(
            !lower.contains("organization") && !lower.contains("organisation"),
            "{text}"
        );
    }
}

// ---- R3: settings carry their person -----------------------------------------

/// The browser's copy carries the person it was in step with: newest wins
/// for that person only; for anyone else the account's record wins when
/// there is one, and the copy seeds an account that has none.
#[test]
fn settings_carry_the_person_they_were_synced_for() {
    use crate::settings::{Out, SettingsSync};
    let chrome = crate::editor::Chrome::default();
    let now = 1_800_000_000_000;
    // Alice's copy, newer than her account's record: it goes to the account.
    let mut s = SettingsSync::load(None, &chrome);
    s.local.light = true;
    s.saved_at_ms = now;
    s.signed_in_as("p_alice");
    assert_eq!(s.due(now), Some(Out::Ask), "the record is asked for");
    s.receive(200, &json!({"settings": {}, "saved_at_ms": 0}), now);
    let put = (0..200).find_map(|k| s.due(now + k * 100));
    let Some(Out::Put(body)) = put else {
        panic!("an empty account is seeded: {put:?}");
    };
    assert_eq!(body["saved_at_ms"], now, "{body}");
    let record = body["settings"].clone();
    s.receive(200, &json!({"settings": record, "saved_at_ms": now}), now);
    assert_eq!(s.person.as_deref(), Some("p_alice"));
    // Bob signs in where the copy is Alice's: his record wins, older or not.
    let mut bobs = record.clone();
    bobs["light"] = json!(false);
    let mut c = crate::editor::Chrome::default();
    c.light = true;
    s.signed_in_as("p_bob");
    assert_eq!(s.due(now + 1000), Some(Out::Ask));
    s.receive(200, &json!({"settings": bobs, "saved_at_ms": 1000}), now + 1000);
    s.frame(&mut c, now + 1100);
    assert!(!c.light, "Bob's own record is on screen");
    let sent = (0..200).find_map(|k| s.due(now + 1200 + k * 100));
    assert!(
        !matches!(sent, Some(Out::Put(ref b)) if b["saved_at_ms"].as_u64() != Some(1000) && b["settings"]["light"] == json!(true)),
        "Alice's copy is not sent over Bob's record: {sent:?}"
    );
    // Carol has no record: the copy seeds hers.
    let mut s = SettingsSync::load(None, &chrome);
    s.local.light = true;
    s.saved_at_ms = now;
    s.person = Some("p_alice".into());
    s.signed_in_as("p_carol");
    assert_eq!(s.due(now), Some(Out::Ask));
    s.receive(200, &json!({"settings": {}, "saved_at_ms": 0}), now);
    let put = (0..200).find_map(|k| s.due(now + k * 100));
    assert!(
        matches!(put, Some(Out::Put(_))),
        "an empty account is seeded: {put:?}"
    );
}

// ---- R4 and builds without accounts -------------------------------------------

/// A browser's storage as eframe hands it to the app at start.
#[derive(Default)]
struct Kept(BTreeMap<String, String>);

impl eframe::Storage for Kept {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }

    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.into(), value);
    }

    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }

    fn flush(&mut self) {}
}

fn start(kept: &Kept) -> Harness {
    let ctx = eframe::egui::Context::default();
    let mut cc = eframe::CreationContext::_new_kittest(ctx);
    cc.storage = Some(kept as &dyn eframe::Storage);
    let mut h = Harness::new(App::new(&cc));
    h.wait(0.5);
    h
}

/// A build with no accounts URL behaves as dev: no settings copy is written
/// or applied, so light mode and word wrap set on the page stay over a
/// reload, whatever copy an older page left in the browser.
#[test]
fn a_build_without_accounts_writes_and_applies_no_settings_copy() {
    assert!(
        crate::accounts::ACCOUNTS_URL.is_none(),
        "this test build has no accounts"
    );
    let mut kept = Kept::default();
    let mut h = start(&kept);
    let wrap = !h.app.chrome.wrap;
    h.app.chrome.light = true;
    h.app.chrome.wrap = wrap;
    h.wait(0.5);
    eframe::App::save(&mut h.app, &mut kept);
    let copy = kept.get_string(crate::settings::SETTINGS_KEY).unwrap_or_default();
    assert!(copy.is_empty(), "no settings copy written: {copy}");
    // A copy an earlier page left, dark and the other wrap: not applied.
    let stale = crate::settings::SettingsSync::load(None, &crate::editor::Chrome::default());
    kept.set_string(crate::settings::SETTINGS_KEY, stale.browser_copy());
    let h = start(&kept);
    assert!(h.app.chrome.light, "light mode stays");
    assert_eq!(h.app.chrome.wrap, wrap, "word wrap stays");
}

/// A row cut short at the Files pane's default width names the whole
/// project in its tooltip, in a build without accounts too.
#[test]
fn a_cut_row_names_the_whole_project_without_accounts() {
    let mut h = Harness::new(App::sim());
    let name = "press_line_two_station_two_station_two_end";
    assert!(helmsman_project::project_name(name));
    save_project(&mut h, name, LAMP);
    h.press("pane files");
    h.wait(0.3);
    assert!(h.elided("press_line_two"), "the row is cut short");
    let key = format!("project {name}");
    let at = h.rect(&key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    h.wait(1.2);
    h.frame(vec![Event::PointerMoved(at)]);
    assert!(all_text(&mut h).contains(name), "the tooltip names it whole");
}

// ---- round 5: the sign-out wait, a shut page, same bytes, 404s -------------

/// Every request the page makes in `ms` of its clock, answered as `how`
/// says; `/me` answered before anything else sent with it (a `/me` answer
/// that still names someone, arriving first, must not be believed while a
/// sign-out is on its way). Returns what was sent and whether a person was
/// shown signed in on any frame.
fn run_watching(
    h: &mut Harness,
    svc: &mut Svc,
    ms: u64,
    how: &mut dyn FnMut(&Req) -> Answer,
) -> (Vec<Req>, bool) {
    let (mut all, mut shown) = (Vec::new(), false);
    for _ in 0..ms / 100 {
        step(h, svc, 100);
        let mut sent = std::mem::take(&mut sim(h).acc_link.sent);
        sent.sort_by_key(|r| !matches!(r.call, Call::Me));
        for r in sent {
            match how(&r) {
                Answer::Svc => {
                    let reply = svc.answer(&r);
                    sim(h).acc_link.inbox.push((r.call.clone(), reply));
                }
                Answer::With(reply) => sim(h).acc_link.inbox.push((r.call.clone(), reply)),
                Answer::Drop => {}
            }
            all.push(r);
        }
        shown |= signed_in(h);
    }
    (all, shown)
}

fn is_signout(r: &Req) -> bool {
    matches!(r.call, Call::SignOut)
}

/// From the press, the badge is a disabled "Signing out…" that says why it
/// waits; a second press does nothing; the sign-out a page going away
/// would send is armed for the whole wait and disarmed when it is done.
#[test]
fn the_sign_out_wait_is_shown_and_cannot_be_pressed_twice() {
    let mut svc = Svc::new();
    let (_alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, &mut svc);
    save_project(&mut h, "line_two", &LAMP.replace("TRUE", "FALSE"));
    h.press("account menu");
    h.wait(0.2);
    let tip = {
        let at = h.rect("account sign out").center();
        h.frame(vec![Event::PointerMoved(at)]);
        h.wait(1.2);
        h.frame(vec![Event::PointerMoved(at)]);
        all_text(&mut h)
    };
    assert!(
        tip.contains(
            "Signs you out here. Programs saved to your account leave this browser; one not saved \
             stays, kept for you."
        ),
        "the Sign out tooltip: {tip}"
    );
    h.press("account sign out");
    let mut hold = |r: &Req| {
        if upload_of(r, "line_two") {
            Answer::Drop
        } else {
            Answer::Svc
        }
    };
    let (sent, _) = run_watching(&mut h, &mut svc, 1000, &mut hold);
    assert!(h.has("account signing out"), "the badge shows the wait");
    assert!(!h.has("account menu"), "and no menu to open");
    assert!(all_text(&mut h).contains("Signing out…"));
    let armed = sim(&mut h)
        .acc_link
        .armed
        .clone()
        .expect("a sign-out armed for a page going away");
    assert_eq!(armed.method, "POST");
    assert!(armed.url.ends_with("/accounts/v1/signout"), "{}", armed.url);
    let tip = {
        let at = h.rect("account signing out").center();
        h.frame(vec![Event::PointerMoved(at)]);
        h.wait(1.2);
        h.frame(vec![Event::PointerMoved(at)]);
        all_text(&mut h)
    };
    assert!(
        tip.contains("Your last changes are being saved to your account first, then you are signed out."),
        "{tip}"
    );
    // Pressed again, by pointer and by keyboard: nothing.
    h.press("account signing out");
    h.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    let (more, _) = run_watching(&mut h, &mut svc, 12_000, &mut hold);
    let all: Vec<&Req> = sent.iter().chain(more.iter()).collect();
    assert_eq!(all.iter().filter(|r| is_signout(r)).count(), 1, "one sign-out");
    assert_eq!(
        all.iter().filter(|r| upload_of(r, "line_two")).count(),
        1,
        "one save attempt"
    );
    assert!(h.has("account sign in"), "signed out after the wait");
    assert!(sim(&mut h).acc_link.armed.is_none(), "disarmed once done");
}

/// The page shut (or reloaded) inside the sign-out wait: the sign-out is
/// remembered, and the next page sends `POST /signout` and empties the
/// cache by R1 before anyone is shown signed in, though `/me` still names
/// the person when it answers first.
#[test]
fn a_page_shut_in_the_sign_out_wait_finishes_it_at_the_next_load() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "in_step", LAMP);
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, &mut svc);
    let edited = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, "line_two", &edited);
    h.press("account menu");
    h.wait(0.2);
    h.press("account sign out");
    let (sent, _) = run_watching(&mut h, &mut svc, 2000, &mut |r| {
        if upload_of(r, "line_two") {
            Answer::Drop
        } else {
            Answer::Svc
        }
    });
    assert!(!sent.iter().any(is_signout), "still waiting on the save");
    drop(h);
    assert!(
        crate::account_sync::AccountSync::with_store(Box::new(b.sync.clone())).leaving_begun(),
        "the sign-out was remembered before the wait"
    );
    assert!(
        svc.sessions.contains_key(&cookie),
        "the service's session is still open"
    );
    // The next page, the same browser and cookie.
    let mut v = PlaygroundView::with_storage(Box::new(b.projects.clone()));
    v.sync = crate::account_sync::AccountSync::with_store(Box::new(b.sync.clone()));
    v.accounts = Accounts::with_base(Some(BASE));
    v.accounts.set_origin(ORIGIN);
    v.accounts.set_cookie(Some(&cookie));
    v.chat.set_free_base(CHAT);
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    let mut shown = signed_in(&h);
    let (sent, seen) = run_watching(&mut h, &mut svc, 15_000, &mut |_| Answer::Svc);
    shown |= seen;
    assert!(!shown, "nobody shown signed in on any frame");
    assert!(sent.iter().any(is_signout), "the sign-out was sent");
    assert!(
        !svc.sessions.contains_key(&cookie),
        "the service's session is ended"
    );
    assert!(h.has("account sign in"));
    assert!(!sim(&mut h).proj.saved.contains_key("in_step"), "in step: gone");
    let here = local_text(&mut h, "line_two");
    let there = svc
        .live(&alice)
        .iter()
        .find(|g| g.name == "line_two")
        .and_then(|g| main_st(&g.bytes));
    assert!(
        here.as_deref() == Some(edited.as_str()) || there.as_deref() == Some(edited.as_str()),
        "the edit is not lost: here {here:?}, account {there:?}"
    );
    if here.is_some() {
        assert_eq!(
            sim(&mut h).sync.kept_for("line_two").map(|k| k.person.clone()),
            Some(alice),
            "kept for Alice"
        );
    }
    assert!(!sim(&mut h).sync.leaving_begun(), "finished");
}

/// A save that reached the account after the sign-out wait gave up: at the
/// next sign-in the account's copy holds the same bytes, so the project is
/// relinked with no conflict copy and no notice. A true conflict (the
/// account holds something else) still makes the copy.
#[test]
fn a_save_that_landed_after_the_wait_relinks_with_no_conflict() {
    for same in [true, false] {
        let mut svc = Svc::new();
        let (alice, cookie) = svc.person("alice@acme.com", "Alice");
        let b = Browser::default();
        let mut h = load(&mut svc, &b, Some(&cookie));
        save_project(&mut h, "line_two", LAMP);
        settle(&mut h, &mut svc);
        let edited = LAMP.replace("TRUE", "FALSE");
        save_project(&mut h, "line_two", &edited);
        let mut held = Vec::new();
        let out = sign_out(&mut h, &mut svc, &mut |r| {
            if upload_of(r, "line_two") {
                held.push(r.clone());
                Answer::Drop
            } else {
                Answer::Svc
            }
        });
        assert!(out.is_some(), "signed out");
        assert_eq!(held.len(), 1);
        assert!(
            sim(&mut h).sync.kept_for("line_two").is_some(),
            "kept for Alice meanwhile"
        );
        // The save reaches the account late; or another change does.
        let id = svc.live(&alice)[0].id.clone();
        if same {
            let _ = svc.answer(&held[0]);
        } else {
            svc.put(&id, zip_with(&LAMP.replace("TRUE", "NOT lamp")));
        }
        let before = sim(&mut h).log.counts();
        let c2 = svc.session(&alice);
        sign_in_here(&mut h, &mut svc, &c2);
        later(&mut h, &mut svc, 2 * 60_000);
        settle(&mut h, &mut svc);
        let live = svc.live(&alice);
        let names: Vec<&str> = live.iter().map(|g| g.name.as_str()).collect();
        let notices = sim(&mut h)
            .log
            .iter()
            .filter(|m| m.full().contains("Both are kept"))
            .count();
        if same {
            assert_eq!(names, ["line_two"], "no conflict copy");
            assert_eq!(live[0].version, 2, "nothing saved again");
            assert_eq!(notices, 0, "no notice");
            assert_eq!(sim(&mut h).log.counts(), before, "nothing logged at all");
            assert_eq!(
                sim(&mut h).sync.link("line_two").map(|l| l.version),
                Some(2),
                "relinked"
            );
        } else {
            assert_eq!(names.len(), 2, "both kept: {names:?}");
            assert!(names.iter().any(|n| n.contains("(conflict")), "{names:?}");
            assert_eq!(notices, 1);
        }
        assert!(sim(&mut h).sync.kept_for("line_two").is_none(), "matched again");
        if same {
            assert_eq!(
                local_text(&mut h, "line_two").as_deref(),
                Some(edited.as_str()),
                "the edit here"
            );
        } else {
            assert!(local_text(&mut h, "line_two").is_some(), "still here");
        }
    }
}

/// A build with no accounts URL: renaming and deleting a project write
/// nothing to the account-sync store.
#[test]
fn without_accounts_rename_and_delete_write_nothing_for_accounts() {
    let b = Browser::default();
    let mut v = PlaygroundView::with_storage(Box::new(b.projects.clone()));
    v.sync = crate::account_sync::AccountSync::with_store(Box::new(b.sync.clone()));
    v.accounts = Accounts::with_base(None);
    let mut app = App::sim();
    app.sim = Some(v);
    let mut h = Harness::new(app);
    h.wait(0.3);
    save_project(&mut h, "mine", LAMP);
    h.press("pane files");
    h.wait(0.3);
    let row = h.rect("project mine");
    h.right_click(row.center());
    h.wait(0.2);
    h.press("menu rename project");
    h.wait(0.2);
    h.frame(vec![Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    }]);
    h.frame(vec![Event::Text("yours".into())]);
    h.press("name ok");
    h.wait(0.3);
    assert!(sim(&mut h).proj.saved.contains_key("yours"), "renamed");
    let row = h.rect("project yours");
    h.right_click(row.center());
    h.wait(0.2);
    h.press("menu delete project");
    h.wait(0.2);
    h.press("confirm yes");
    h.wait(0.3);
    assert!(!sim(&mut h).proj.saved.contains_key("yours"), "deleted");
    assert_eq!(
        *b.sync.0.borrow(),
        None,
        "nothing written to the account-sync store"
    );
}

/// A program deleted from the account (elsewhere): the next save is
/// answered 404, the page says the project stays in this browser only,
/// and it is not uploaded again on its own.
#[test]
fn a_program_gone_from_the_account_stays_here_only() {
    let mut svc = Svc::new();
    let (alice, cookie) = svc.person("alice@acme.com", "Alice");
    let b = Browser::default();
    let mut h = load(&mut svc, &b, Some(&cookie));
    save_project(&mut h, "line_two", LAMP);
    settle(&mut h, &mut svc);
    for g in svc.progs.iter_mut().filter(|g| g.space == alice) {
        g.deleted = true;
    }
    let edited = LAMP.replace("TRUE", "FALSE");
    save_project(&mut h, "line_two", &edited);
    let first = settle(&mut h, &mut svc);
    assert!(first.iter().any(|r| upload_of(r, "line_two")), "the save went");
    let log = log_text(&mut h);
    assert!(
        log.contains("line_two is no longer in your account. It stays in this browser only."),
        "{log}"
    );
    let mut again = Vec::new();
    for _ in 0..3 {
        later(&mut h, &mut svc, 2 * 60_000);
        again.extend(settle(&mut h, &mut svc));
    }
    assert!(
        !again.iter().any(|r| upload_of(r, "line_two")),
        "not uploaded again: {:?}",
        again
            .iter()
            .map(|r| format!("{} {}", r.method, r.url))
            .collect::<Vec<_>>()
    );
    assert!(svc.live(&alice).is_empty(), "nothing new in the account");
    assert_eq!(
        local_text(&mut h, "line_two").as_deref(),
        Some(edited.as_str()),
        "kept here"
    );
}
