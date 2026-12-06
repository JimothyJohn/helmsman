//! The person signed in to the accounts service, in the simulation only
//! (docs/decisions/accounts-and-orgs.md; the service's contract is the
//! relay's docs/accounts-protocol.md). Signing in, the account and an
//! organization's admin are the site's `/account/` pages; the page here
//! only asks who is signed in (`GET /accounts/v1/me`), shows it in the
//! header, signs out, and fetches the chat ticket the free chat needs
//! once accounts are on (`POST /accounts/v1/chat-ticket`).
//!
//! Plain data, as `claude.rs` is: [`Accounts`] decides and queues [`Req`]s;
//! a transport (`web::AccountsHttp` in the browser, with the session
//! cookie; natively a list the tests carry out themselves) hands the
//! [`Reply`]s back. Natively the session cookie is kept here
//! ([`Accounts::set_cookie`], captured from `Set-Cookie`) and every write
//! names an `Origin` ([`Accounts::set_origin`]), so a test can drive a
//! real accounts server; the browser sends both itself and is never
//! given them.
//!
//! A build without [`ACCOUNTS_URL`] has no accounts: nothing is asked and
//! the page is as it was.

use std::fmt::Write as _;

use serde_json::{Value as Json, json};

/// The accounts service's address when this page was built with one
/// (`HELMSMAN_ACCOUNTS_URL`, an origin with no trailing slash).
pub const ACCOUNTS_URL: Option<&str> = option_env!("HELMSMAN_ACCOUNTS_URL");
/// The site's account pages, relative to the playground's page.
pub const ACCOUNT_PAGE: &str = "../account/";
/// Every route's prefix.
const PREFIX: &str = "/accounts/v1";
/// Between two asks of who is signed in while signed out, ms: a sign-in in
/// another tab shows up here by then.
const SIGNED_OUT_RECHECK_MS: u64 = 60_000;
/// Between two asks while signed in, ms: a sign-out elsewhere shows up.
const SIGNED_IN_RECHECK_MS: u64 = 5 * 60_000;
/// After no answer, ms.
/// How soon `/me` is asked again while a sign-out is on its way, ms.
const SIGNING_OUT_RECHECK_MS: u64 = 1_000;

pub const RETRY_MS: u64 = 30_000;
/// A ticket is renewed this long before it runs out, ms.
const TICKET_MARGIN_MS: u64 = 2 * 60_000;
/// The longest a ticket is used, from when it arrived, ms: the service
/// gives ten minutes. `expires_at_ms` is the service's clock, so this
/// computer's clock only shortens a ticket's life here, never lengthens it.
const TICKET_LIFE_MS: u64 = 10 * 60_000;
/// The shortest life a ticket just received is given, ms, whatever the
/// two clocks say (a clock ahead of the service's would make every ticket
/// look spent on arrival).
const TICKET_FLOOR_MS: u64 = 5 * 60_000;
/// Never two ticket asks closer than this, ms (a refused turn's one new
/// ticket aside).
const TICKET_GAP_MS: u64 = 30_000;

/// What a reply's body names as its error (`error.type`).
#[must_use]
pub fn error_type(body: &[u8]) -> Option<String> {
    let v: Json = serde_json::from_slice(body).ok()?;
    v["error"]["type"].as_str().map(str::to_string)
}

/// The service's own words for an error (`error.message`).
#[must_use]
pub fn error_message(body: &[u8]) -> Option<String> {
    let v: Json = serde_json::from_slice(body).ok()?;
    v["error"]["message"]
        .as_str()
        .map(str::to_string)
        .filter(|m| !m.trim().is_empty())
}

/// What a request is for, handed back with its reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// `GET /me`.
    Me,
    /// `POST /signout`.
    SignOut,
    /// `POST /chat-ticket`.
    Ticket,
    /// `GET /me/settings`.
    Settings,
    /// `PUT /me/settings`.
    SaveSettings,
    /// `GET /me/habits`.
    Habits,
    /// `PUT /me/habits/{id}`.
    SaveHabit(String),
    /// `GET /spaces/{space}/programs`.
    Programs(String),
    /// `GET /shared`.
    Shared,
    /// `GET` one program's bytes, for the local project `local`.
    Download {
        local: String,
        space: String,
        id: String,
    },
    /// `POST` a new program from the local project `local`.
    Create { local: String, space: String },
    /// `PUT` the local project `local` over program `id`.
    Save {
        local: String,
        space: String,
        id: String,
    },
    /// `PATCH` a program's name or visibility.
    Patch {
        local: String,
        space: String,
        id: String,
    },
    /// `DELETE` a program.
    Delete { space: String, id: String },
}

/// One HTTP request to the accounts service, ready for a transport.
#[derive(Clone, PartialEq, Eq)]
pub struct Req {
    pub call: Call,
    pub method: &'static str,
    pub url: String,
    /// `content-type`, `if-match`; natively also `origin` and `cookie`
    /// (the browser sends those itself and refuses them from a script).
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<Vec<u8>>,
}

impl Req {
    /// The value of header `name`, if the request has it.
    #[must_use]
    #[allow(dead_code)] // a test drives a real server with it
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// The session cookie and the chat ticket never reach a log: what Debug
/// shows of a secret.
const REDACTED: &str = "<redacted>";

impl std::fmt::Debug for Req {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(n, v)| (*n, if *n == "cookie" { REDACTED } else { v.as_str() }))
            .collect();
        f.debug_struct("Req")
            .field("call", &self.call)
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("body", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// A reply. `status` 0: no answer at all, and `body` says why.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// `etag` (a program's version, quoted).
    pub etag: Option<String>,
    /// `x-program-name`, decoded.
    pub name: Option<String>,
    /// `Set-Cookie` (natively; a browser never shows it to a script).
    pub set_cookie: Option<String>,
    pub body: Vec<u8>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The body may hold a ticket: its size only.
        f.debug_struct("Reply")
            .field("status", &self.status)
            .field("etag", &self.etag)
            .field("name", &self.name)
            .field("set_cookie", &self.set_cookie.as_ref().map(|_| REDACTED))
            .field("body", &format_args!("{} bytes", self.body.len()))
            .finish()
    }
}

impl Reply {
    #[must_use]
    pub const fn ok(&self) -> bool {
        self.status >= 200 && self.status < 300
    }

    /// The body as JSON (`Null` when it is not).
    #[must_use]
    pub fn json(&self) -> Json {
        serde_json::from_slice(&self.body).unwrap_or(Json::Null)
    }

    /// The version an `etag` names (`"7"` → 7).
    #[must_use]
    pub fn version(&self) -> Option<u64> {
        self.etag
            .as_deref()
            .map(|e| e.trim().trim_start_matches("W/").trim_matches('"'))
            .and_then(|e| e.parse().ok())
    }
}

/// `%XX` escapes decoded (`x-program-name`); bad escapes are kept as typed.
#[must_use]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn percent_decode(s: &str) -> String {
    let hex = |c: u8| char::from(c).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Text percent-encoded for a query string (`?name=`).
#[must_use]
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// One organization the person belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Membership {
    pub id: String,
    pub name: String,
    /// `owner`, `admin`, `member` or `guest`.
    pub role: String,
}

/// The person signed in (`GET /accounts/v1/me`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Me {
    pub id: String,
    pub email: String,
    pub name: String,
    /// The space new programs go to: an organization's id or the person's.
    pub home: String,
    pub orgs: Vec<Membership>,
}

impl Me {
    /// `me`'s body; `None` when it is not one.
    #[must_use]
    pub fn parse(v: &Json) -> Option<Self> {
        let p = &v["person"];
        let id = p["id"].as_str()?.to_string();
        let email = p["email"].as_str().unwrap_or("").to_string();
        let name = p["name"].as_str().unwrap_or("").trim().to_string();
        let home = v["home"].as_str().map_or_else(|| id.clone(), str::to_string);
        let orgs = v["memberships"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|m| {
                        Some(Membership {
                            id: m["org"]["id"].as_str()?.to_string(),
                            name: m["org"]["name"].as_str().unwrap_or("").to_string(),
                            role: m["role"].as_str().unwrap_or("member").to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            id,
            email,
            name,
            home,
            orgs,
        })
    }

    /// What the page calls the person: their name, else their address.
    #[must_use]
    pub fn shown(&self) -> &str {
        if self.name.is_empty() {
            &self.email
        } else {
            &self.name
        }
    }

    /// The organization that is home, when home is one.
    #[must_use]
    pub fn home_org(&self) -> Option<&Membership> {
        self.orgs.iter().find(|m| m.id == self.home)
    }

    /// The person's role in organization `org`.
    #[must_use]
    pub fn role_in(&self, org: &str) -> Option<&str> {
        self.orgs.iter().find(|m| m.id == org).map(|m| m.role.as_str())
    }

    /// The person is a guest somewhere (`GET /shared` has something).
    #[must_use]
    pub fn guest_anywhere(&self) -> bool {
        self.orgs.iter().any(|m| m.role == "guest")
    }

    /// The organization's name for a space (`None`: a person's space).
    #[must_use]
    pub fn org_name(&self, space: &str) -> Option<&str> {
        self.orgs.iter().find(|m| m.id == space).map(|m| m.name.as_str())
    }
}

/// Who is signed in, as the page knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    /// This build has no accounts ([`ACCOUNTS_URL`] unset).
    Off,
    /// Asked, no answer yet.
    Unknown,
    SignedOut,
    SignedIn(Me),
    /// The service did not answer; why.
    Unreachable(String),
}

/// A chat ticket and what it allows.
#[derive(Clone, PartialEq, Eq)]
pub struct Ticket {
    pub text: String,
    pub expires_at_ms: u64,
    pub turns_per_day: Option<u64>,
    pub turns_today: Option<u64>,
    pub resets_at_ms: Option<u64>,
}

impl std::fmt::Debug for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ticket")
            .field("text", &REDACTED)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("turns_per_day", &self.turns_per_day)
            .field("turns_today", &self.turns_today)
            .field("resets_at_ms", &self.resets_at_ms)
            .finish()
    }
}

/// What changed, for whoever keeps things per person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Someone is signed in now (at load, or after being signed out).
    SignedIn(Me),
    /// The session ended (sign-out here or elsewhere, or it ran out).
    SignedOut,
}

/// The accounts client: who is signed in, the session (natively), the
/// chat ticket, and the requests waiting to go.
// Four flags of separate requests (one each in flight, a ticket wanted, a
// sign-out on its way), not one state spread over booleans.
#[allow(clippy::struct_excessive_bools)]
pub struct Accounts {
    base: Option<String>,
    origin: Option<String>,
    cookie: Option<String>,
    pub who: Who,
    ticket: Option<Ticket>,
    /// Until when the ticket is used, on this computer's clock, ms.
    ticket_until_ms: u64,
    /// The free chat is in use, so a ticket is kept fresh.
    pub want_ticket: bool,
    /// Why the last ticket could not be had (shown on the Describe tab).
    pub ticket_trouble: Option<String>,
    /// The status of the last request that failed (0: it got no answer),
    /// for what the Describe tab says.
    pub trouble_status: u16,
    me_out: bool,
    ticket_out: bool,
    /// `POST /signout` is on its way: an answer to `/me` that still names
    /// someone is not believed until it is back.
    signing_out: bool,
    next_me_ms: u64,
    next_ticket_ms: u64,
    outbox: Vec<Req>,
    events: Vec<Event>,
}

impl std::fmt::Debug for Accounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Accounts")
            .field("base", &self.base)
            .field("who", &self.who)
            .field("cookie", &self.cookie.as_ref().map(|_| REDACTED))
            .field("ticket", &self.ticket)
            .field("ticket_trouble", &self.ticket_trouble)
            .finish_non_exhaustive()
    }
}

impl Default for Accounts {
    fn default() -> Self {
        Self::new()
    }
}

impl Accounts {
    /// The client for [`ACCOUNTS_URL`]: off when this build has none.
    #[must_use]
    pub fn new() -> Self {
        Self::with_base(ACCOUNTS_URL)
    }

    /// The client for the service at `base` (tests: a local server); off
    /// for `None` or an empty one.
    #[must_use]
    pub fn with_base(base: Option<&str>) -> Self {
        let base = base
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        Self {
            who: if base.is_some() { Who::Unknown } else { Who::Off },
            base,
            origin: None,
            cookie: None,
            ticket: None,
            ticket_until_ms: 0,
            want_ticket: false,
            ticket_trouble: None,
            trouble_status: 0,
            me_out: false,
            ticket_out: false,
            signing_out: false,
            next_me_ms: 0,
            next_ticket_ms: 0,
            outbox: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Whether this page has accounts at all.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.base.is_some()
    }

    /// The service's address.
    #[must_use]
    #[allow(dead_code)] // a test drives a real server with it
    pub fn base(&self) -> Option<&str> {
        self.base.as_deref()
    }

    /// The `Origin` every request names (natively: the page origin the
    /// server lists; a browser sends its own).
    #[allow(dead_code)] // a test drives a real server with it
    pub fn set_origin(&mut self, origin: &str) {
        self.origin = Some(origin.trim_end_matches('/').to_string());
    }

    /// The session cookie (`name=value`) sent with every request natively.
    #[allow(dead_code)] // a test drives a real server with it
    pub fn set_cookie(&mut self, cookie: Option<&str>) {
        self.cookie = cookie.map(str::to_string);
    }

    /// The session cookie held natively.
    #[must_use]
    #[allow(dead_code)] // a test drives a real server with it
    pub fn cookie(&self) -> Option<&str> {
        self.cookie.as_deref()
    }

    /// The person signed in.
    #[must_use]
    pub const fn me(&self) -> Option<&Me> {
        match &self.who {
            Who::SignedIn(me) => Some(me),
            _ => None,
        }
    }

    /// A request for `path` under `/accounts/v1`, with what this client
    /// adds to every one. `None` with no service.
    #[must_use]
    pub fn req(
        &self,
        call: Call,
        method: &'static str,
        path: &str,
        body: Option<(&'static str, Vec<u8>)>,
    ) -> Option<Req> {
        let base = self.base.as_deref()?;
        let mut headers = Vec::new();
        let body = body.map(|(ctype, b)| {
            headers.push(("content-type", ctype.to_string()));
            b
        });
        if let Some(o) = &self.origin {
            headers.push(("origin", o.clone()));
        }
        if let Some(c) = &self.cookie {
            headers.push(("cookie", c.clone()));
        }
        Some(Req {
            call,
            method,
            url: format!("{base}{PREFIX}{path}"),
            headers,
            body,
        })
    }

    /// A JSON request (see [`Self::req`]).
    #[must_use]
    pub fn json_req(&self, call: Call, method: &'static str, path: &str, body: &Json) -> Option<Req> {
        self.req(
            call,
            method,
            path,
            Some(("application/json", body.to_string().into_bytes())),
        )
    }

    /// Queues `req` to go with the next [`Self::take_requests`].
    pub fn queue(&mut self, req: Option<Req>) {
        if let Some(r) = req {
            self.outbox.push(r);
        }
    }

    /// The requests to send now.
    pub fn take_requests(&mut self) -> Vec<Req> {
        std::mem::take(&mut self.outbox)
    }

    /// What changed since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Asks again who is signed in, at the next [`Self::tick`] (after a
    /// sign-in on the account page, a reload does it too).
    #[allow(dead_code)] // a test drives a real server with it
    pub fn recheck(&mut self) {
        self.next_me_ms = 0;
    }

    /// Queues what is due at `now_ms`: who is signed in, and a fresh
    /// ticket when one is wanted.
    pub fn tick(&mut self, now_ms: u64) {
        if !self.enabled() {
            return;
        }
        if !self.me_out && now_ms >= self.next_me_ms {
            self.me_out = true;
            let r = self.req(Call::Me, "GET", "/me", None);
            self.queue(r);
        }
        let signed_in = matches!(self.who, Who::SignedIn(_));
        let stale = self.ticket.is_none() || self.ticket_until_ms <= now_ms + TICKET_MARGIN_MS;
        if signed_in && self.want_ticket && stale && !self.ticket_out && now_ms >= self.next_ticket_ms {
            self.ticket_out = true;
            self.next_ticket_ms = now_ms + TICKET_GAP_MS;
            let r = self.json_req(Call::Ticket, "POST", "/chat-ticket", &json!({}));
            self.queue(r);
        }
    }

    /// Ends the session (`POST /signout`); the page treats the person as
    /// signed out at once.
    pub fn sign_out(&mut self) {
        let r = self.sign_out_req();
        self.queue(r);
        self.signing_out = true;
        self.end();
    }

    /// The `POST /signout` request itself, for a page that is going away
    /// to send on its own ([`Self::sign_out`] queues it).
    #[must_use]
    pub fn sign_out_req(&self) -> Option<Req> {
        self.json_req(Call::SignOut, "POST", "/signout", &json!({}))
    }

    fn end(&mut self) {
        let was_in = matches!(self.who, Who::SignedIn(_));
        self.who = Who::SignedOut;
        self.ticket = None;
        self.ticket_out = false;
        if was_in {
            self.events.push(Event::SignedOut);
        }
    }

    /// The ticket to send with a free-chat turn at `now_ms`, if a good one
    /// is held.
    #[must_use]
    pub fn ticket(&self, now_ms: u64) -> Option<&Ticket> {
        self.ticket.as_ref().filter(|_| self.ticket_until_ms > now_ms)
    }

    /// The ticket asked for got no answer in time: another may be asked
    /// for, at the usual pace (a late answer is still taken).
    pub fn ticket_lost(&mut self, now_ms: u64) {
        if self.ticket_out {
            self.ticket_out = false;
            self.next_ticket_ms = self.next_ticket_ms.max(now_ms + RETRY_MS);
        }
    }

    /// The chat said the ticket is no good: a new one is asked for.
    pub fn drop_ticket(&mut self) {
        self.ticket = None;
        self.next_ticket_ms = 0;
    }

    /// Takes `reply` to `call`, received at `now_ms`. Who is signed in and
    /// the ticket are kept here; a reply for anything else is handed back
    /// for its owner (programs, settings, habits).
    pub fn receive(&mut self, call: Call, reply: Reply, now_ms: u64) -> Option<(Call, Reply)> {
        if let Some(c) = &reply.set_cookie {
            self.take_cookie(c);
        }
        if matches!(call, Call::SignOut) {
            self.signing_out = false;
            // Who is signed in is asked again, now the session is ended.
            self.next_me_ms = 0;
        }
        if reply.status == 401 && error_type(&reply.body).as_deref() == Some("signed_out") {
            match call {
                Call::Me => {
                    self.me_out = false;
                    self.next_me_ms = now_ms + SIGNED_OUT_RECHECK_MS;
                }
                Call::Ticket => self.ticket_out = false,
                _ => {}
            }
            self.cookie = None;
            self.end();
            return None;
        }
        match call {
            Call::Me if self.signing_out => {
                // Asked before the sign-out reached the service.
                self.me_out = false;
                self.next_me_ms = now_ms + SIGNING_OUT_RECHECK_MS;
                None
            }
            Call::Me => {
                self.me_out = false;
                if reply.ok()
                    && let Some(me) = Me::parse(&reply.json())
                {
                    self.next_me_ms = now_ms + SIGNED_IN_RECHECK_MS;
                    let fresh = self.me().is_none_or(|m| m.id != me.id);
                    if fresh && self.me().is_some() {
                        // Someone else signed in in another tab.
                        self.end();
                    }
                    if fresh {
                        self.events.push(Event::SignedIn(me.clone()));
                    }
                    self.who = Who::SignedIn(me);
                } else {
                    self.next_me_ms = now_ms + RETRY_MS;
                    if !matches!(self.who, Who::SignedIn(_)) {
                        self.trouble_status = reply.status;
                        self.who = Who::Unreachable(unreachable_line(&reply, false));
                    }
                }
                None
            }
            Call::SignOut => None,
            Call::Ticket => {
                self.ticket_out = false;
                let v = reply.json();
                if let (true, Some(t), Some(exp)) =
                    (reply.ok(), v["ticket"].as_str(), v["expires_at_ms"].as_u64())
                {
                    let a = &v["allowance"];
                    let life = exp.saturating_sub(now_ms).clamp(TICKET_FLOOR_MS, TICKET_LIFE_MS);
                    self.ticket_until_ms = now_ms + life;
                    self.next_ticket_ms = self.next_ticket_ms.max(now_ms + TICKET_GAP_MS);
                    self.ticket = Some(Ticket {
                        text: t.to_string(),
                        expires_at_ms: exp,
                        turns_per_day: a["turns_per_day"].as_u64(),
                        turns_today: a["turns_today"].as_u64(),
                        resets_at_ms: a["resets_at_ms"].as_u64(),
                    });
                    self.ticket_trouble = None;
                } else {
                    self.next_ticket_ms = now_ms + RETRY_MS;
                    self.trouble_status = reply.status;
                    self.ticket_trouble = Some(unreachable_line(&reply, true));
                }
                None
            }
            other => Some((other, reply)),
        }
    }

    /// Keeps the session cookie a `Set-Cookie` gives (natively), or drops
    /// it when the header clears it.
    fn take_cookie(&mut self, header: &str) {
        let pair = header.split(';').next().unwrap_or("").trim();
        let Some((name, value)) = pair.split_once('=') else {
            return;
        };
        if !name.ends_with("hm_session") {
            return;
        }
        let cleared = value.is_empty()
            || header
                .split(';')
                .any(|a| a.trim().eq_ignore_ascii_case("max-age=0"));
        self.cookie = (!cleared).then(|| pair.to_string());
    }
}

/// Why the service could not be used, in a line: the network only when
/// the request got no answer; the service's own words for a refusal it
/// explained to someone signed in (`signed_in`); a refusal with nobody
/// signed in is the page's, which the reader cannot put right; else what
/// its status means.
fn unreachable_line(reply: &Reply, signed_in: bool) -> String {
    if reply.status == 0 {
        return "The account service did not answer. Check this computer's network connection, then try again in a moment.".into();
    }
    if !signed_in && !matches!(reply.status, 429 | 200..=299 | 500..) {
        return "The account service refused this page, so signing in does not work here now. Nothing was changed, and it is not something you can fix from here.".into();
    }
    if let Some(m) = error_message(&reply.body) {
        return m;
    }
    match reply.status {
        429 => "Too many requests went to the account service just now. Nothing was changed; wait a minute, then try again.",
        200..=299 | 500.. => "The account service has a problem on its side. Nothing was changed; try again in a moment.",
        _ => "The account service refused the request. Nothing was changed; sign out, then sign in again.",
    }
    .into()
}

/// Minutes to add to UTC for the person's local time, and whether that is
/// known (the browser's clock); natively it is not, and times are UTC.
#[must_use]
pub fn local_offset_min() -> Option<i64> {
    #[cfg(target_arch = "wasm32")]
    {
        // `getTimezoneOffset` is UTC minus local, in minutes.
        let off = web_sys::js_sys::Date::new_0().get_timezone_offset();
        if off.is_finite() {
            #[allow(clippy::cast_possible_truncation)]
            return Some(-(off as i64));
        }
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// When a spent allowance comes back, as a person reads it: `at 01:00 your
/// time`, `tomorrow at 01:00 your time`, or in UTC when the local offset
/// is not known.
#[must_use]
pub fn reset_text(resets_at_ms: u64, now_ms: u64, offset_min: Option<i64>) -> String {
    let off_ms = offset_min.unwrap_or(0) * 60_000;
    let local = |ms: u64| i64::try_from(ms).unwrap_or(i64::MAX / 2) + off_ms;
    let (r, n) = (local(resets_at_ms), local(now_ms));
    let day = |t: i64| t.div_euclid(86_400_000);
    let mins = r.rem_euclid(86_400_000) / 60_000;
    let clock = format!("{:02}:{:02}", mins / 60, mins % 60);
    let zone = if offset_min.is_some() { "your time" } else { "UTC" };
    match day(r) - day(n) {
        d if d <= 0 => format!("at {clock} {zone}"),
        1 => format!("tomorrow at {clock} {zone}"),
        _ => format!("in {} days, at {clock} {zone}", day(r) - day(n)),
    }
}

/// What the Describe tab says when the day's turns are used up.
#[must_use]
pub fn allowance_spent_text(resets_at_ms: Option<u64>, now_ms: u64) -> String {
    resets_at_ms.map_or_else(
        || "today's turns for Describe are used up; they come back tomorrow. Nothing was changed".to_string(),
        |r| {
            format!(
                "today's turns for Describe are used up; they come back {}. Nothing was changed",
                reset_text(r, now_ms, local_offset_min())
            )
        },
    )
}

/// The day `ms` falls on in the person's time (UTC when the offset is not
/// known), `yyyy-mm-dd`.
#[must_use]
pub fn date_text(ms: u64, offset_min: Option<i64>) -> String {
    let t = i64::try_from(ms).unwrap_or(0) + offset_min.unwrap_or(0) * 60_000;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = t.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The account's id for the habit of kind `kind`: `h_` and 32 hex digits,
/// the same for the same kind on every page.
#[must_use]
pub fn habit_id(kind: &str) -> String {
    let fnv = |seed: u64| {
        kind.bytes()
            .fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    };
    format!(
        "h_{:016x}{:016x}",
        fnv(0xcbf2_9ce4_8422_2325),
        fnv(0x8422_2325_cbf2_9ce4)
    )
}
