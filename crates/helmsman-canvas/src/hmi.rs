//! The Monitor's controls (card `hmi-monitor-controls`): the values a
//! Skipper shares that someone at a screen may change, each drawn as the
//! control its kind needs. A BOOL is a Turn on / Turn off button, a number
//! a field with its limits and a Set button. The list is the Skipper's
//! own (`GET /api/registers`, read every [`ASK_EVERY`] s while the
//! Monitor shows), and a change goes to it as `PUT
//! /api/registers/{name}`, where the limits and the lock are judged
//! (docs/EDGE.md, "A write over the Skipper's own API"). The page checks
//! the limits first only to answer sooner.
//!
//! Nothing is written on one tap. A button or Set opens a question that
//! names the value and what it becomes ("Set `fill_weight` to 120.5 g?"),
//! and only its Yes sends, once the question has been up [`YES_AFTER`] s
//! (a double tap is not an answer). What Yes sends is the number the
//! question shows. The question closes by itself after
//! [`ASK_OPEN`] s, when the value is no longer offered, and when the
//! values on show are old: the Monitor says so, or the list itself was
//! last answered more than [`OLD_AFTER`] s ago.
//!
//! A `locked` value is shown with its control only on a page that holds
//! the Skipper's token; elsewhere it says who changes it.

use std::collections::HashMap;

use eframe::egui::{self, RichText};
use serde_json::{Value as Json, json};

use crate::box_projects::{PCall, PReq, error_of};
use crate::editor::Chrome;
use crate::review::Answer;
use crate::st_view::TAP;
use crate::theme::{MIN_TEXT, theme};
use crate::tips::Tip;

/// How often the list is read while the Monitor shows, page seconds.
const ASK_EVERY: f64 = 1.0;
/// A read with no answer for this long is asked again, page seconds.
const ASK_LOST: f64 = 15.0;
/// A list read longer ago than this is old: its values are shown as such
/// and nothing is sent on them, page seconds.
const OLD_AFTER: f64 = 5.0;
/// How long a question stays open with no answer, page seconds.
pub const ASK_OPEN: f64 = 30.0;
/// How long after a question opens its Yes takes a press, page seconds:
/// the press that opened it, by tap or key, repeated at once is no answer.
pub const YES_AFTER: f64 = 0.6;
/// A change with no answer for this long is given up on, page seconds.
const SEND_LOST: f64 = 10.0;
/// Seconds a value whose change was given up on takes no other change,
/// unless that change's answer comes first. The page ends a request
/// 15 s after it was sent, so by then the answer has come.
const LOST_HELD: f64 = 10.0;
/// Seconds a given-up change's answer is still told from a later one's.
const LOST_KEPT: f64 = 120.0;
/// How long the line about the last change stays, page seconds.
const RESULT_SHOWN: f64 = 20.0;

/// What a shared value holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Val {
    Bool(bool),
    Int(i64),
    Real(f64),
}

/// Who may change a shared value from a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// Nobody: it is only read.
    No,
    /// Anyone who reaches the Skipper, inside its limits.
    Open,
    /// Whoever holds the Skipper's token.
    Token,
}

/// One shared value, as `GET /api/registers` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    /// `bool`, `int` or `real`.
    pub ty: String,
    pub unit: Option<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub decimals: Option<usize>,
    pub value: Option<Val>,
    pub write: Write,
}

impl Row {
    fn parse(j: &Json) -> Option<Self> {
        // A kind this page does not know gets no control made for another.
        let ty = j["type"]
            .as_str()
            .filter(|t| matches!(*t, "bool" | "int" | "real"))?
            .to_string();
        let value = match (&j["value"], ty.as_str()) {
            (Json::Bool(b), _) => Some(Val::Bool(*b)),
            (Json::Number(n), "real") => n.as_f64().map(Val::Real),
            (Json::Number(n), _) => n.as_i64().map(Val::Int),
            _ => None,
        };
        Some(Self {
            name: j["name"].as_str()?.to_string(),
            ty,
            unit: j["unit"].as_str().map(str::to_string),
            min: j["min"].as_f64(),
            max: j["max"].as_f64(),
            decimals: j["decimals"].as_u64().and_then(|d| usize::try_from(d).ok()),
            value,
            write: match j["write"].as_str() {
                Some("open") => Write::Open,
                Some("token") => Write::Token,
                _ => Write::No,
            },
        })
    }

    /// ` g`, or nothing.
    fn unit(&self) -> String {
        self.unit.as_deref().map(|u| format!(" {u}")).unwrap_or_default()
    }

    /// A number as this value shows it: its `decimals=` when it has them,
    /// else the shortest text that is the 32-bit real the Skipper holds.
    fn number(&self, x: f64) -> String {
        match self.decimals {
            Some(d) => format!("{x:.d$}"),
            // The Skipper's reals are 32-bit: 0.1 read back as a 64-bit
            // number is 0.10000000149.
            #[allow(clippy::cast_possible_truncation)]
            None => format!("{}", x as f32),
        }
    }

    /// What it holds now, as text: `on`, `12`, `120.5 g`, or a dash while
    /// that is not known.
    #[must_use]
    pub fn shown(&self) -> String {
        match self.value {
            Some(Val::Bool(true)) => "on".into(),
            Some(Val::Bool(false)) => "off".into(),
            Some(Val::Int(n)) => format!("{n}{}", self.unit()),
            Some(Val::Real(x)) => format!("{}{}", self.number(x), self.unit()),
            None => "\u{2013}".into(),
        }
    }

    /// `50 to 500 g`, `at least 50 g`, `at most 500 g`, or nothing.
    #[must_use]
    pub fn limits(&self) -> Option<String> {
        let u = self.unit();
        match (self.min, self.max) {
            (Some(a), Some(b)) => Some(format!("{} to {}{u}", self.number(a), self.number(b))),
            (Some(a), None) => Some(format!("at least {}{u}", self.number(a))),
            (None, Some(b)) => Some(format!("at most {}{u}", self.number(b))),
            (None, None) => None,
        }
    }

    /// What was typed, as the value to send and the text to ask with; or
    /// what to type.
    fn typed(&self, text: &str) -> Result<(Json, String), String> {
        let text = text.trim();
        let text = self
            .unit
            .as_deref()
            .and_then(|u| text.strip_suffix(u))
            .map_or(text, str::trim_end);
        let (value, x, shown) = if self.ty == "real" {
            // What is sent is the number the question shows: typed with
            // more places than the value shows, it is rounded to them
            // first, and it must fit the 32 bits the Skipper holds.
            #[allow(clippy::cast_possible_truncation)]
            let x = text
                .parse::<f64>()
                .ok()
                .filter(|x| (*x as f32).is_finite())
                .map(|x| self.number(x))
                .and_then(|shown| shown.parse::<f64>().ok().map(|x| (x, shown)));
            let Some((x, shown)) = x else {
                return Err(self.want("a number"));
            };
            (json!(x), x, shown)
        } else {
            let Ok(n) = text.parse::<i64>() else {
                return Err(self.want("a whole number"));
            };
            #[allow(clippy::cast_precision_loss)] // limits are small numbers
            (json!(n), n as f64, n.to_string())
        };
        if self.min.is_some_and(|m| x < m) || self.max.is_some_and(|m| x > m) {
            return Err(self.want(if self.ty == "real" {
                "a number"
            } else {
                "a whole number"
            }));
        }
        Ok((value, format!("{shown}{}", self.unit())))
    }

    /// `Enter a number from 50 to 500 g.`
    fn want(&self, kind: &str) -> String {
        match (self.min, self.max) {
            (Some(a), Some(b)) => format!(
                "Enter {kind} from {} to {}{}.",
                self.number(a),
                self.number(b),
                self.unit()
            ),
            _ => match self.limits() {
                Some(l) => format!("Enter {kind}, {l}."),
                None => format!("Enter {kind}."),
            },
        }
    }
}

/// The question open before a change is sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub name: String,
    /// The value to send.
    pub value: Json,
    /// `Set fill_weight to 120.5 g?`
    pub text: String,
    /// The word on its Yes button: `Yes, set it`.
    pub yes: &'static str,
    /// What the value held when it opened; a question about turning it
    /// on or off closes when that changes.
    from: Option<Val>,
    /// Page time it opened.
    at: f64,
    /// How many times it has been drawn; it is brought into view over
    /// the first of them.
    seen: u8,
    /// How tall the control it took the place of was drawn.
    tall: f32,
    /// Where across the screen the button that opened it was.
    across: egui::Rangef,
}

/// Where Yes and Cancel start on a line `row` wide, clear of `was`, the
/// span of the button that opened the question, and whether Cancel goes
/// on a second line under Yes: both right of the button, else one each
/// side, else both left, else one over the other on the side that holds
/// them. A line too narrow for any of those keeps them at the right.
fn places(row: egui::Rangef, was: egui::Rangef, yes: f32, no: f32, gap: f32) -> (f32, f32, bool) {
    let right = row.max - (was.max + gap).max(row.min);
    let left = (was.min - gap).min(row.max) - row.min;
    let both = yes + gap + no;
    if both <= right {
        (row.max - yes, row.max - both, false)
    } else if yes <= right && no <= left {
        (row.max - yes, row.min, false)
    } else if no <= right && yes <= left {
        (row.min, row.max - no, false)
    } else if both <= left {
        (row.min + no + gap, row.min, false)
    } else if yes.max(no) <= right {
        (row.max - yes, row.max - no, true)
    } else if yes.max(no) <= left {
        (row.min, row.min, true)
    } else {
        (row.max - yes, row.max - both, false)
    }
}

/// What the last change came to, for the line in its row.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The value it is about: the line is drawn in that value's row.
    pub name: String,
    pub text: String,
    /// It was refused or lost.
    pub bad: bool,
    at: f64,
}

/// The Monitor's controls and their traffic with the Skipper.
#[derive(Debug, Default)]
pub struct Hmi {
    /// The shared values, as last read.
    pub rows: Vec<Row>,
    /// Page time the list was last asked for, and whether that read is
    /// still on its way.
    asked: Option<f64>,
    waiting: bool,
    /// Page time of the last list the Skipper answered with.
    read: Option<f64>,
    pub ask: Option<Ask>,
    /// The value a change was sent for, until the Skipper answers.
    pub sending: Option<String>,
    /// Page time that change was sent.
    sent: Option<f64>,
    /// The values of changes given up on whose answers may still come:
    /// such an answer is not the answer to a change sent since. Each has
    /// the page time it was given up at, and until its answer comes or
    /// [`LOST_HELD`] s pass its value takes no other change, so the answer
    /// to a second try is never mistaken for it.
    lost: Vec<(String, f64)>,
    pub outcome: Option<Outcome>,
    /// What is typed in each number field, by name.
    drafts: HashMap<String, String>,
    /// What to type instead, by name, after a Set the page did not take.
    wants: HashMap<String, String>,
    out: Vec<PReq>,
}

impl Hmi {
    /// Asks for the list when due. `on`: the page watches a Skipper and
    /// the Monitor shows. Returns the requests to send.
    pub fn step(&mut self, now: f64, on: bool) -> Vec<PReq> {
        self.give_up(now);
        if !on {
            // Nothing asked for stays open on a screen nobody looks at,
            // and what was read is not shown again as if it were now.
            self.ask = None;
            self.asked = None;
            self.waiting = false;
            self.read = None;
            self.rows.clear();
            return std::mem::take(&mut self.out);
        }
        if self.ask.as_ref().is_some_and(|a| now - a.at >= ASK_OPEN) {
            self.ask = None;
        }
        if self.outcome.as_ref().is_some_and(|o| now - o.at >= RESULT_SHOWN) {
            self.outcome = None;
        }
        let due = match (self.asked, self.waiting) {
            (None, _) => true,
            (Some(a), true) => now - a >= ASK_LOST,
            (Some(a), false) => now - a >= ASK_EVERY,
        };
        if due {
            self.asked = Some(now);
            self.waiting = true;
            self.out
                .push(PReq::get(PCall::Registers, "/api/registers".into()));
        }
        std::mem::take(&mut self.out)
    }

    /// A change sent [`SEND_LOST`] s ago with no answer: the wait ends and
    /// says so.
    fn give_up(&mut self, now: f64) {
        self.lost.retain(|(_, at)| now - at < LOST_KEPT);
        if !self.sent.is_some_and(|at| now - at >= SEND_LOST) {
            return;
        }
        self.sent = None;
        if let Some(name) = self.sending.take() {
            self.lost.push((name.clone(), now));
            self.outcome = Some(Outcome {
                text: format!(
                    "The Skipper did not answer in {SEND_LOST:.0} seconds, so it is not known whether {name} \
                     was changed. Check its value here before you try again."
                ),
                name,
                bad: true,
                at: now,
            });
            self.asked = None;
        }
    }

    /// The Skipper's answer to one of this module's calls, at page time `now`.
    pub fn answer(&mut self, call: &PCall, a: &Answer, now: f64) {
        match call {
            PCall::Registers => {
                self.waiting = false;
                if a.status != 200 {
                    // An older Skipper has no such list (404), and one
                    // out of reach says nothing: the Monitor's own notice
                    // covers that, and the last list stays, marked old
                    // by the caller.
                    if a.status == 404 {
                        self.rows.clear();
                    }
                    return;
                }
                let Ok(j) = serde_json::from_str::<Json>(&a.body) else {
                    return;
                };
                if let Some(list) = j["registers"].as_array() {
                    self.rows = list.iter().filter_map(Row::parse).collect();
                    self.read = Some(now);
                }
                // A question about a value no longer offered closes, and
                // so does one about turning on or off a value that has
                // changed since: it would ask for what already is.
                if let Some(q) = &self.ask
                    && !self.rows.iter().any(|r| {
                        r.name == q.name && r.write != Write::No && (r.ty != "bool" || r.value == q.from)
                    })
                {
                    self.ask = None;
                }
            }
            PCall::Register(name) => {
                let (text, bad) = match a.status {
                    200..=299 => (format!("{name} was changed."), false),
                    0 => (
                        format!(
                            "The Skipper did not answer, so it is not known whether {name} was changed. \
                             Check its value here before you try again."
                        ),
                        true,
                    ),
                    401 => (
                        format!(
                            "{name} is locked. Changing it takes the Skipper's token: enter it under \
                             Sign in (top right). Nothing was changed."
                        ),
                        true,
                    ),
                    403 => (
                        format!(
                            "{name} is locked, and this Skipper has no token set to unlock it with: \
                             set one on the Skipper's own page. Nothing was changed."
                        ),
                        true,
                    ),
                    // The Skipper's own words: its refusals say what was
                    // refused and that nothing was changed.
                    400..=499 => (error_of(a), true),
                    s => (
                        format!(
                            "The Skipper answered with an error (HTTP {s}), so it is not known whether \
                             {name} was changed. Check its value here before you try again."
                        ),
                        true,
                    ),
                };
                // The answer to a change already given up on: the oldest
                // such for this value. It says nothing of a change sent
                // since, which keeps its own wait; when nothing else is on
                // its way for this value, what the Skipper said takes the
                // place of "not known".
                //
                // Past [`LOST_HELD`] the value takes a second try with the
                // first still unanswered. The first answer after that is
                // read as the second try's, and the given-up change stays
                // on the list for the other one.
                let mine = self.sending.as_deref() == Some(name.as_str());
                let late = self
                    .lost
                    .iter()
                    .position(|(n, at)| n == name && !(mine && now - at >= LOST_HELD));
                if let Some(at) = late {
                    self.lost.remove(at);
                    if a.status != 0 && !mine {
                        self.outcome = Some(Outcome {
                            name: name.clone(),
                            text,
                            bad,
                            at: now,
                        });
                    }
                    self.asked = None;
                    return;
                }
                self.sending = None;
                self.sent = None;
                self.outcome = Some(Outcome {
                    name: name.clone(),
                    text,
                    bad,
                    at: now,
                });
                // The value on show is the one from before: read again now.
                self.asked = None;
            }
            _ => {}
        }
    }

    /// Whether there is anything to draw: a value someone may change.
    #[must_use]
    pub fn any(&self) -> bool {
        self.rows.iter().any(|r| r.write != Write::No)
    }

    fn open(&mut self, row: &Row, value: Json, text: String, yes: &'static str, now: f64, was: egui::Rect) {
        self.wants.remove(&row.name);
        self.ask = Some(Ask {
            name: row.name.clone(),
            value,
            text,
            yes,
            from: row.value,
            at: now,
            seen: 0,
            tall: was.height(),
            across: was.x_range(),
        });
    }

    /// Sends the open question's change, at page time `now`.
    fn send(&mut self, now: f64) {
        let Some(q) = self.ask.take() else { return };
        self.drafts.remove(&q.name);
        self.outcome = None;
        self.out.push(PReq::json(
            PCall::Register(q.name.clone()),
            "PUT",
            format!("/api/registers/{}", crate::remote::segment(&q.name)),
            &json!({ "value": q.value }),
        ));
        self.sending = Some(q.name);
        self.sent = Some(now);
    }

    /// The controls, one row a value. `k`: the Monitor's scale; `token`:
    /// the page holds the Skipper's token; `old`: why the values on show
    /// cannot be trusted now, when they cannot. Hits: `hmi {name}` (the
    /// row), `hmi act {name}` (its button), `hmi field {name}`, `hmi yes`,
    /// `hmi no`, `hmi outcome`.
    pub fn ui(&mut self, ui: &mut egui::Ui, k: f32, chrome: &mut Chrome, token: bool, old: Option<&str>) {
        let t = theme(ui);
        let now = ui.input(|i| i.time);
        let size = (18.0 * k).max(MIN_TEXT);
        let small = (16.0 * k).max(MIN_TEXT);
        // The list has its own age: the Skipper's other reads can go on
        // while this one gets no answer.
        let late = self.read.is_none_or(|at| now - at > OLD_AFTER);
        let old = old.or(late.then_some("the Skipper has not answered for a while"));
        if old.is_some() {
            self.ask = None;
        }
        let old_text = |why: &str| {
            format!(
                "These values are old ({why}), so nothing can be changed from here until they are current."
            )
        };
        // The line comes with the first read and goes with it: its room
        // stays, laid out at this width, so a tap on a control is not
        // moved by it.
        let height = |ui: &egui::Ui, why: &str| {
            let mut job = egui::text::LayoutJob::simple(
                old_text(why),
                egui::FontId::proportional(small),
                t.muted,
                ui.available_width(),
            );
            job.wrap.break_anywhere = false;
            ui.fonts_mut(|f| f.layout_job(job)).size().y
        };
        let room = height(ui, "the Skipper has not answered for a while");
        if let Some(why) = old {
            // A reason that would take more lines than the room is left
            // to the verdict above, which states it.
            let why = if height(ui, why) > room {
                "the Skipper has not answered for a while"
            } else {
                why
            };
            ui.label(RichText::new(old_text(why)).size(small).color(t.muted));
            let own = height(ui, why);
            if room > own {
                ui.add_space(room - own);
            }
        } else {
            // A label's row also takes the gap under it.
            ui.add_space(room + ui.spacing().item_spacing.y);
        }
        let busy = self.sending.is_some();
        let rows: Vec<Row> = self
            .rows
            .iter()
            .filter(|r| r.write != Write::No)
            .cloned()
            .collect();
        for row in &rows {
            let frame = egui::Frame::new()
                .fill(t.panel)
                .stroke(egui::Stroke::new(1.0, t.rule))
                .corner_radius(6.0 * k)
                .inner_margin(10.0 * k);
            let r = frame
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0 * k;
                        ui.label(RichText::new(&row.name).size(size).color(t.fg).strong());
                        ui.label(RichText::new(row.shown()).size(size).color(t.fg).monospace());
                        if row.write == Write::Token {
                            ui.label(RichText::new("locked").size(small).color(t.muted))
                                .tip("Only someone with the Skipper's token changes this value.");
                        }
                    });
                    if self.ask.as_ref().is_some_and(|q| q.name == row.name) {
                        self.question(ui, k, chrome, now);
                    } else if row.write == Write::Token && !token {
                        ui.label(
                            RichText::new(
                                "The engineer changes this, signed in with the Skipper's token (Sign in, top right).",
                            )
                            .size(small)
                            .color(t.muted),
                        );
                    } else {
                        let held = self.lost.iter().any(|(n, at)| *n == row.name && now - at < LOST_HELD);
                        ui.add_enabled_ui(old.is_none() && !busy && !held, |ui| {
                            self.control(ui, row, k, chrome, now);
                        });
                        // What the last change to this value came to, in
                        // its own row: a line over the list would move
                        // every control under the next tap.
                        if let Some(o) = self.outcome.as_ref().filter(|o| o.name == row.name) {
                            let ink = if o.bad { t.ink(crate::monitor::RED) } else { t.muted };
                            let r = ui.label(RichText::new(&o.text).size(small).color(ink));
                            chrome.hit("hmi outcome", r.rect);
                        }
                        if self.sending.as_deref() == Some(row.name.as_str()) {
                            ui.label(RichText::new("Sending\u{2026}").size(small).color(t.muted));
                        }
                        if held {
                            ui.label(
                                RichText::new("Waiting for the Skipper's answer to the last change.")
                                    .size(small)
                                    .color(t.muted),
                            );
                        }
                    }
                })
                .response;
            chrome.hit(format!("hmi {}", row.name), r.rect);
            ui.add_space(6.0 * k);
        }
    }

    /// The open question and its two answers.
    fn question(&mut self, ui: &mut egui::Ui, k: f32, chrome: &mut Chrome, now: f64) {
        let t = theme(ui);
        let size = (18.0 * k).max(MIN_TEXT);
        let Some(q) = self.ask.clone() else { return };
        // The question takes the place of the control, as tall as it
        // was drawn, and its answers go on the line below: Yes is not
        // where Set or Turn on was.
        let was = q.tall.max(TAP * k);
        let top = ui.cursor().top();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&q.text).size(size).color(t.fg));
        });
        // Measured, not assumed: the answers start no higher than the
        // control's lower edge was.
        let short = top + was - ui.cursor().top();
        if short > 0.0 {
            ui.add_space(short);
        }
        // Neither answer is drawn across from the button that opened the
        // question either: a tap repeated there lands on nothing, however
        // the page has scrolled under it.
        let pad = ui.spacing().button_padding.x * 2.0;
        let wide = |ui: &egui::Ui, text: &str| {
            egui::WidgetText::from(RichText::new(text).size(size))
                .into_galley(
                    ui,
                    Some(egui::TextWrapMode::Extend),
                    f32::INFINITY,
                    egui::TextStyle::Button,
                )
                .size()
                .x
                + pad
        };
        let (yes_w, no_w) = (wide(ui, q.yes), wide(ui, "Cancel"));
        let gap = 10.0 * k;
        let full = ui.cursor().x_range();
        let full = egui::Rangef::new(full.min, full.min + ui.available_width());
        let (yes_x, no_x, two) = places(full, q.across, yes_w, no_w, gap);
        let tall = TAP * k;
        let lines = if two { tall * 2.0 + gap } else { tall };
        let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), lines), egui::Sense::hover());
        let yes_at = egui::Rect::from_min_size(egui::pos2(yes_x, row.top()), egui::vec2(yes_w, tall));
        let no_at = egui::Rect::from_min_size(egui::pos2(no_x, row.bottom() - tall), egui::vec2(no_w, tall));
        // Yes takes no press until the question has been up a moment: by
        // tap or by key, the press that opened it and the one after a
        // double tap are not an answer.
        let left = YES_AFTER - (now - q.at);
        if left > 0.0 {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        let yes = ui
            .scope_builder(egui::UiBuilder::new().max_rect(yes_at), |ui| {
                ui.add_enabled(
                    left <= 0.0,
                    egui::Button::new(RichText::new(q.yes).size(size)).min_size(yes_at.size()),
                )
                .tip("Sends the change to the Skipper. It is listed there with this screen's address.")
            })
            .inner;
        chrome.hit("hmi yes", yes.rect);
        let no = ui
            .scope_builder(egui::UiBuilder::new().max_rect(no_at), |ui| {
                ui.add(egui::Button::new(RichText::new("Cancel").size(size)).min_size(no_at.size()))
                    .tip("Leaves the value as it is.")
            })
            .inner;
        chrome.hit("hmi no", no.rect);
        if yes.clicked() {
            self.send(now);
        } else if no.clicked() {
            self.ask = None;
        }
        // The answers are below where the control was: on a screen where
        // that is past the edge, they come into view by themselves. The
        // list grew by their height when the question opened and the page
        // only scrolls as far as it knew the list to be, so one request
        // can stop short: it is made again while they are still cut off,
        // for the first frames and until Yes takes a press.
        if let Some(q) = self.ask.as_mut() {
            let early = q.seen < 4 || now - q.at < YES_AFTER;
            if q.seen == 0 || (early && !ui.clip_rect().contains_rect(row)) {
                ui.scroll_to_rect(row.expand(12.0 * k), None);
                ui.ctx().request_repaint();
            }
            q.seen = q.seen.saturating_add(1);
        }
    }

    /// One value's control: a button for a BOOL, a field and Set for a number.
    fn control(&mut self, ui: &mut egui::Ui, row: &Row, k: f32, chrome: &mut Chrome, now: f64) {
        let t = theme(ui);
        let size = (18.0 * k).max(MIN_TEXT);
        let small = (16.0 * k).max(MIN_TEXT);
        let tall = egui::vec2(0.0, TAP * k);
        let name = &row.name;
        if row.ty == "bool" {
            // What it becomes is the opposite of what it holds; unknown
            // reads as off, and the question says which way it goes.
            let on = row.value == Some(Val::Bool(true));
            let (word, to, yes) = if on {
                ("Turn off", "off", "Yes, turn it off")
            } else {
                ("Turn on", "on", "Yes, turn it on")
            };
            let b = ui
                .add(egui::Button::new(RichText::new(word).size(size)).min_size(tall))
                .tip("Asks first; nothing changes until you answer.");
            chrome.hit(format!("hmi act {name}"), b.rect);
            if b.clicked() {
                self.open(row, json!(!on), format!("Turn {name} {to}?"), yes, now, b.rect);
            }
            return;
        }
        let mut set = false;
        let mut was = egui::Rect::NOTHING;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0 * k;
            let draft = self.drafts.entry(name.clone()).or_default();
            let hint = row.limits().unwrap_or_else(|| "new value".into());
            let field = ui
                .add_sized(
                    egui::vec2((170.0 * k).min(ui.available_width()), TAP * k),
                    egui::TextEdit::singleline(draft)
                        .id_salt(("hmi field", name))
                        .font(egui::FontId::proportional(size))
                        .align(egui::Align2::LEFT_CENTER)
                        .hint_text(RichText::new(hint).size(small)),
                )
                .tip("Type the new value, then Set. Nothing changes until you answer the question.");
            chrome.hit(format!("hmi field {name}"), field.rect);
            if field.changed() {
                // What to type instead was about the text before.
                self.wants.remove(name);
            }
            set |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let b = ui
                .add(egui::Button::new(RichText::new("Set").size(size)).min_size(tall))
                .tip("Asks first; nothing changes until you answer.");
            chrome.hit(format!("hmi act {name}"), b.rect);
            set |= b.clicked();
            was = b.rect;
        });
        if set {
            let text = self.drafts.get(name).cloned().unwrap_or_default();
            match row.typed(&text) {
                Ok((value, shown)) => {
                    self.open(
                        row,
                        value,
                        format!("Set {name} to {shown}?"),
                        "Yes, set it",
                        now,
                        was,
                    );
                }
                Err(want) => {
                    self.wants.insert(name.clone(), want);
                }
            }
        }
        if let Some(w) = self.wants.get(name) {
            ui.label(RichText::new(w).size(small).color(t.ink(crate::monitor::RED)));
        }
    }
}
