//! The way to the agent a box runs, free of I/O like [`crate::remote`]:
//! the `POST /api/chat` request the Agent tab sends and what it makes of
//! the event stream the box answers with (`helmsman-plc`'s `api::chat`).
//! The browser's `fetch` (`web.rs`) carries the request out and hands back
//! [`Incoming`] pieces; tests carry it out natively against the real box
//! API and a scripted relay.
//!
//! The tab itself is [`crate::instruct`], the same as in the page: an
//! instruction goes out as one message carrying the whole file, a new
//! conversation on the box each time ([`BoxAgent::send`] with
//! `fresh`), and a retry of an answer that failed its checks continues
//! that conversation. This module keeps the turn as it streams: the
//! text, each tool the agent ran, each proposal it stored. Nothing here
//! changes the box: a proposal is a draft that goes through the review
//! and the approval policy like any other (the Proposals screen opens it).
//!
//! - `POST /api/chat` `{message, session}`: same-origin with the session
//!   cookie and `X-Helmsman-Request: 1`, like every mutation the page
//!   makes; an event stream back (`session`, `text`, `tool_call`,
//!   `tool_result`, `proposal`, `retrying`, `status`, `fallback`, `done`,
//!   `error`).
//! - `GET /api/chat/status`: online, offline since a time and why,
//!   unknown, or no relay configured; shown at the top of the Agent tab.
//!
//! Bounded: a turn keeps at most [`MAX_TEXT`] bytes of text and
//! [`MAX_ITEMS`] tool, proposal and notice rows; the conversation at most
//! [`MAX_TURNS`] turns, the oldest dropped first (the box keeps the
//! model's side of it).

// Natively nothing carries the answers back but the tests.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::claude::{Event, Sse};

/// The box's longest message, in characters (`api::chat::MAX_MESSAGE`).
pub const MAX_MESSAGE: usize = 200_000;
/// Most text kept per turn; a runaway stream is cut here.
pub const MAX_TEXT: usize = 256 * 1024;
/// Most tool, proposal and notice rows per turn.
pub const MAX_ITEMS: usize = 200;
/// Most turns kept on the page.
pub const MAX_TURNS: usize = 50;
/// Longest summary or error shown, in characters.
const MAX_LINE: usize = 600;

pub const CHAT_URL: &str = "/api/chat";
/// Seconds before a status read that failed is asked again.
pub const STATUS_RETRY_S: f64 = 5.0;
pub const STATUS_URL: &str = "/api/chat/status";

/// The agent as the box reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Not asked yet.
    Unread,
    /// No relay on this box (`--relay`): there is no agent to ask.
    Unconfigured(String),
    /// Configured, not reached yet.
    Unknown,
    Online,
    /// Offline: chat reads param edits by rule; the box's words why.
    Offline(String),
}

impl Status {
    /// From `GET /api/chat/status` or a `status` event.
    #[must_use]
    pub fn parse(j: &Json) -> Self {
        let message = clip(j["message"].as_str().unwrap_or(""), MAX_LINE);
        match j["state"].as_str() {
            Some("unconfigured") => Self::Unconfigured(message),
            Some("online") => Self::Online,
            Some("offline") => Self::Offline(if message.is_empty() {
                "the answer service is offline".into()
            } else {
                message
            }),
            _ => Self::Unknown,
        }
    }

    /// One line for the top of the tab.
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            Self::Unread | Self::Unknown => "Answers come to this box through its relay.".into(),
            Self::Unconfigured(m) => {
                if m.is_empty() {
                    "This box has no relay configured, so there is nothing to ask.".into()
                } else {
                    format!("No answers on this box: {m}.")
                }
            }
            Self::Online => "The answer service is online.".into(),
            Self::Offline(m) => format!(
                "The answer service is offline ({m}). A message is read by rule: a param edit becomes a proposal, nothing else runs."
            ),
        }
    }

    /// The dot beside the Agent tab's heading (Nick, 2026-11-08): green
    /// online, red offline or without a relay, grey while unknown. Its
    /// tooltip is [`Self::line`].
    #[must_use]
    // 2026-11-26: the tab shows no dot now (Nick); its tests keep it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn dot(&self) -> Color32 {
        use crate::st_view::brand::{GREEN, RED, STEEL};
        match self {
            Self::Unread | Self::Unknown => STEEL,
            Self::Online => GREEN,
            Self::Unconfigured(_) | Self::Offline(_) => RED,
        }
    }

    /// Whether a message can be sent at all.
    #[must_use]
    pub const fn can_send(&self) -> bool {
        !matches!(self, Self::Unconfigured(_))
    }
}

/// A row of a turn other than its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    /// A tool the agent ran; `result` once it answered.
    Tool {
        id: String,
        name: String,
        result: Option<(bool, String)>,
    },
    /// Drafts stored for approval; nothing applied.
    Proposal { ids: Vec<u64>, summary: String },
    /// The relay was retried.
    Retrying(String),
    /// Offline: what the rules made of the message.
    Fallback {
        proposed: Option<u64>,
        kind: Option<String>,
    },
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// `done`: its stop (`end_turn`, `budget`, `refusal`, `offline`) and
    /// the box's words for anything but a plain end.
    Done { stop: String, why: Option<String> },
    /// `error`, a refused request, or a broken stream.
    Failed(String),
    /// Stopped from the page.
    Stopped,
}

/// One message and what came back (kept in the desk, `crate::desk`,
/// so a reload shows it again).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Turn {
    pub user: String,
    pub text: String,
    pub items: Vec<Item>,
    /// `None` while it streams.
    pub end: Option<End>,
    #[serde(skip)]
    cut: bool,
    /// The box answered the message at all (a status, an event or the
    /// stream's end); one that broke on the way there has not.
    #[serde(skip)]
    pub(crate) heard: bool,
}

impl Turn {
    pub(crate) fn new(user: String) -> Self {
        Self {
            user,
            text: String::new(),
            items: Vec::new(),
            end: None,
            cut: false,
            heard: false,
        }
    }

    fn push_text(&mut self, delta: &str) {
        if self.cut {
            return;
        }
        let room = MAX_TEXT.saturating_sub(self.text.len());
        if delta.len() <= room {
            self.text.push_str(delta);
        } else {
            let mut k = room;
            while !delta.is_char_boundary(k) {
                k -= 1;
            }
            self.text.push_str(&delta[..k]);
            self.text.push_str("\n[the rest of this answer was cut]");
            self.cut = true;
        }
    }

    fn push(&mut self, item: Item) {
        if self.items.len() < MAX_ITEMS {
            self.items.push(item);
        }
    }

    /// Every proposal id this turn stored, in order.
    #[must_use]
    pub fn proposals(&self) -> Vec<u64> {
        let mut ids = Vec::new();
        for i in &self.items {
            match i {
                Item::Proposal { ids: p, .. } => ids.extend(p),
                Item::Fallback {
                    proposed: Some(id), ..
                } => ids.push(*id),
                _ => {}
            }
        }
        ids.dedup();
        ids
    }
}

/// The request the page sends; carried out by `web.rs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Ties the answer's pieces to this turn.
    pub seq: u64,
    pub url: String,
    pub body: String,
}

/// What the transport hands back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// A status other than 200, and its body.
    Status { seq: u64, status: u16, body: String },
    /// Part of the event stream, as text.
    Chunk { seq: u64, text: String },
    /// The stream ended.
    End { seq: u64 },
    /// The request could not be made or the stream broke.
    Failed { seq: u64, why: String },
}

impl Incoming {
    const fn seq(&self) -> u64 {
        match self {
            Self::Status { seq, .. }
            | Self::Chunk { seq, .. }
            | Self::End { seq }
            | Self::Failed { seq, .. } => *seq,
        }
    }
}

/// The tab's state.
#[derive(Debug)]
pub struct BoxAgent {
    pub status: Status,
    /// The conversation the box holds for the instruction under way;
    /// `None` until its first `session` event.
    pub session: Option<String>,
    pub turns: Vec<Turn>,
    seq: u64,
    sse: Option<Sse>,
    /// Asked for `GET /api/chat/status` and not answered yet.
    pub status_asked: bool,
    /// Page time before which a status read that failed is not asked again.
    status_after: f64,
}

impl Default for BoxAgent {
    fn default() -> Self {
        Self::new()
    }
}

impl BoxAgent {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            status: Status::Unread,
            session: None,
            turns: Vec::new(),
            seq: 0,
            sse: None,
            status_asked: false,
            status_after: 0.0,
        }
    }

    /// Whether to ask for the status now (and, if so, marks it asked): it
    /// is not known yet, no read is on its way, and the last one that
    /// failed is [`STATUS_RETRY_S`] old.
    pub fn status_due(&mut self, now: f64) -> bool {
        if self.status == Status::Unread && !self.status_asked && now >= self.status_after {
            self.status_asked = true;
            return true;
        }
        false
    }

    /// A turn is streaming: its stream is open and it has not ended. After
    /// `done` or `error` the stream is still read to its close, for a
    /// `status` that follows them.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.sse.is_some() && self.turns.last().is_some_and(|t| t.end.is_none())
    }

    /// The request number of the latest turn.
    #[must_use]
    pub const fn seq(&self) -> u64 {
        self.seq
    }

    /// Why `message` cannot be sent now, if it cannot.
    #[must_use]
    pub fn refusal(&self, message: &str) -> Option<String> {
        let n = message.trim().chars().count();
        if self.busy() {
            Some("Still answering.".into())
        } else if !self.status.can_send() {
            Some(self.status.line())
        } else if n == 0 {
            Some("Type a message first.".into())
        } else if n > MAX_MESSAGE {
            Some(format!(
                "The message would be {n} characters; the box takes at most {MAX_MESSAGE}."
            ))
        } else {
            None
        }
    }

    /// Sends `message`: a new turn and the request to carry out. `fresh`
    /// starts a new conversation on the box; else the turn continues the
    /// one the last turn opened.
    ///
    /// # Errors
    /// [`Self::refusal`].
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub fn send(&mut self, message: &str, fresh: bool) -> Result<Request, String> {
        self.send_with(message, &[], fresh)
    }

    /// [`Self::send`] with the box's drop-ins `dropins` attached
    /// (`POST /api/chat` `dropins`): the key is in the body only when
    /// there are some.
    ///
    /// # Errors
    /// [`Self::refusal`].
    pub fn send_with(&mut self, message: &str, dropins: &[u64], fresh: bool) -> Result<Request, String> {
        if let Some(why) = self.refusal(message) {
            return Err(why);
        }
        let message = message.trim().to_string();
        if fresh {
            self.session = None;
        }
        self.seq += 1;
        self.sse = Some(Sse::default());
        if self.turns.len() >= MAX_TURNS {
            self.turns.remove(0);
        }
        self.turns.push(Turn::new(message.clone()));
        let mut body = json!({ "message": message, "session": self.session });
        if !dropins.is_empty() {
            body["dropins"] = json!(dropins);
        }
        Ok(Request {
            seq: self.seq,
            url: CHAT_URL.to_string(),
            body: body.to_string(),
        })
    }

    /// Stops the streaming turn on the page (the transport aborts the
    /// fetch); what arrives for it afterwards is ignored.
    pub fn stop(&mut self) {
        if self.sse.take().is_some() {
            self.seq += 1;
            if let Some(t) = self.turns.last_mut()
                && t.end.is_none()
            {
                t.end = Some(End::Stopped);
            }
        }
    }

    /// `GET /api/chat/status` answered, at page time `now`.
    pub fn status_answer(&mut self, status: u16, body: &str, now: f64) {
        self.status_asked = false;
        if status == 200
            && let Ok(j) = serde_json::from_str::<Json>(body)
        {
            self.status = Status::parse(&j);
        } else {
            self.status_after = now + STATUS_RETRY_S;
        }
    }

    /// What the transport handed back for a request.
    pub fn apply(&mut self, inc: Incoming) {
        if inc.seq() != self.seq || self.sse.is_none() {
            return;
        }
        if !matches!(inc, Incoming::Failed { .. })
            && let Some(t) = self.turns.last_mut()
        {
            t.heard = true;
        }
        match inc {
            Incoming::Status { status, body, .. } => {
                let why = error_text(status, &body);
                if status == 503 && body.contains("no relay configured") {
                    self.status = Status::Unconfigured(String::new());
                }
                self.fail(why);
            }
            Incoming::Chunk { text, .. } => {
                let events = match self.sse.as_mut().map(|s| s.push(&text)) {
                    Some(Ok(e)) => e,
                    Some(Err(why)) => {
                        self.fail(why);
                        return;
                    }
                    None => return,
                };
                for e in events {
                    self.event(&e);
                }
            }
            Incoming::End { .. } => {
                // A last event without its blank line still counts.
                if let Some(mut sse) = self.sse.take()
                    && let Ok(events) = sse.push("\n\n")
                {
                    for e in events {
                        self.event(&e);
                    }
                }
                if let Some(t) = self.turns.last_mut()
                    && t.end.is_none()
                {
                    t.end = Some(End::Failed(
                        "the box closed the stream before the turn ended".into(),
                    ));
                }
            }
            Incoming::Failed { why, .. } => self.fail(clip(&why, MAX_LINE)),
        }
    }

    fn fail(&mut self, why: String) {
        self.sse = None;
        if let Some(t) = self.turns.last_mut()
            && t.end.is_none()
        {
            t.end = Some(End::Failed(why));
        }
    }

    fn event(&mut self, e: &Event) {
        let Ok(d) = serde_json::from_str::<Json>(&e.data) else {
            return;
        };
        if e.name == "session" {
            if let Some(id) = d["id"].as_str().filter(|s| s.len() <= 64) {
                self.session = Some(id.to_string());
            }
            return;
        }
        if e.name == "status" {
            self.status = Status::parse(&d);
            return;
        }
        let Some(t) = self.turns.last_mut() else { return };
        if t.end.is_some() {
            return;
        }
        let s = |k: &str| clip(d[k].as_str().unwrap_or(""), MAX_LINE);
        match e.name.as_str() {
            "text" => t.push_text(d["delta"].as_str().unwrap_or("")),
            "tool_call" => t.push(Item::Tool {
                id: s("id"),
                name: s("name"),
                result: None,
            }),
            "tool_result" => {
                let (id, ok, summary) = (s("id"), d["ok"].as_bool().unwrap_or(false), s("summary"));
                let open = t.items.iter_mut().rev().find_map(|i| match i {
                    Item::Tool { id: i_id, result, .. } if *i_id == id && result.is_none() => Some(result),
                    _ => None,
                });
                match open {
                    Some(r) => *r = Some((ok, summary)),
                    None => t.push(Item::Tool {
                        id,
                        name: s("name"),
                        result: Some((ok, summary)),
                    }),
                }
            }
            "proposal" => {
                let ids: Vec<u64> = d["ids"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Json::as_u64).take(MAX_ITEMS).collect())
                    .unwrap_or_default();
                if !ids.is_empty() {
                    t.push(Item::Proposal {
                        ids,
                        summary: s("summary"),
                    });
                }
            }
            "retrying" => t.push(Item::Retrying(s("error"))),
            "fallback" => t.push(Item::Fallback {
                proposed: d["proposal"].as_u64(),
                kind: d["kind"].as_str().map(|k| clip(k, 64)),
            }),
            "done" => {
                let stop = clip(d["stop"].as_str().unwrap_or("end_turn"), 32);
                let why = d["why"].as_str().map(|w| clip(w, MAX_LINE));
                t.end = Some(End::Done { stop, why });
            }
            "error" => {
                let m = s("message");
                t.end = Some(End::Failed(if m.is_empty() {
                    "the turn failed".into()
                } else {
                    m
                }));
            }
            _ => {}
        }
    }
}

/// A refused request in words: the box's `{"error": ...}` when it sent
/// one, else the status.
fn error_text(status: u16, body: &str) -> String {
    let said = serde_json::from_str::<Json>(body)
        .ok()
        .and_then(|j| j["error"].as_str().map(|s| clip(s, MAX_LINE)));
    match (status, said) {
        (401, _) => "Sign in (top right) to send a message: the session ended or was never opened.".into(),
        (403, Some(s)) => format!("The box refused: {s}"),
        (_, Some(s)) => s,
        (0, None) => "the box did not answer".into(),
        (s, None) => format!("the box answered {s}"),
    }
}

/// `s` cut to at most `max` bytes, at a character boundary (`String::truncate`
/// panics inside a multi-byte character, and a reply from the box may hold
/// any).
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
pub fn cut(s: &mut String, max: usize) {
    let mut at = max.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    s.truncate(at);
}

/// At most `n` characters of `s`, control characters but newlines and
/// tabs removed (the box's words reach the screen as they are).
fn clip(s: &str, n: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(n)
        .collect()
}
