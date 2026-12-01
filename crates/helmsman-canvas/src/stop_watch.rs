//! What the page knows about the Stops it sent to a box or a Skipper.
//!
//! A Stop is never taken for done on the page's say-so: a module is
//! stopped when the machine's own reply says its state is `stopped`, or the
//! answer to a list read the page sent after that reply (or failure) shows
//! it. A frame of the values stream never counts: the page cannot tie it
//! to after the Stop. Until then the Run control stays a Stop, and a Stop
//! that failed, or got no such word in [`CONFIRM_WITHIN`] seconds, is an
//! alarm, and the page reads the list again about every [`READ_EVERY`]
//! seconds until it clears. The page never sends a Stop again by itself.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::box_projects::Answer;

/// Seconds after the last Stop press during which Run/Stop still shows
/// Stop and a press on it is a Stop, so a second press is never a Run.
pub const RUN_BACK_AFTER: f64 = 2.0;

/// Seconds a Stop may go without the machine saying it stopped before the
/// page says it is not confirmed.
pub const CONFIRM_WITHIN: f64 = 3.0;

/// Seconds between the list reads while an alarm is up.
pub const READ_EVERY: f64 = 1.0;

#[derive(Debug, Clone, PartialEq)]
struct Track {
    /// Page time of the last Stop press for this module.
    pressed: f64,
    /// The machine said it stopped (its reply, or a list read after the press).
    confirmed: bool,
    /// Not confirmed: the alarm is up.
    alarmed: bool,
    /// Why, when the reply says.
    why: Option<String>,
    /// The state the last list read after the press gave.
    seen: Option<String>,
    /// Stops sent that have no reply yet.
    inflight: u32,
    /// How many list reads the page had sent when the last Stop's reply
    /// (or failure) came: only the answer to a later read confirms.
    after: Option<u64>,
    /// A fresh full list no longer has this module.
    gone: bool,
}

impl Track {
    fn new(now: f64) -> Self {
        Self {
            pressed: now,
            confirmed: false,
            alarmed: false,
            why: None,
            seen: None,
            inflight: 0,
            after: None,
            gone: false,
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct StopWatch {
    tracks: BTreeMap<String, Track>,
    last_press: Option<f64>,
    read_wanted: bool,
    next_read: Option<f64>,
    /// The page is a Skipper's: the words name it, not the box.
    pub node: bool,
}

/// `status.state` of a control's reply, when it answered 2xx.
fn state_of(a: &Answer) -> Option<String> {
    if !(200..300).contains(&a.status) {
        return None;
    }
    let j: serde_json::Value = serde_json::from_str(&a.body).ok()?;
    j["status"]["state"].as_str().map(str::to_string)
}

/// Why a reply did not do what was asked, in words for a person: never the
/// browser's own error text. `node`: the page is a Skipper's. `said`: the
/// state the reply should have given (`stopped`, `running`).
#[must_use]
pub fn why_of(a: &Answer, node: bool, said: &str) -> String {
    let clip = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect::<String>()
    };
    let who = if node { "the Skipper" } else { "the box" };
    match a.status {
        0 => format!("{who} did not answer"),
        401 if node => "enter its token under Sign in (top right)".to_string(),
        401 => "the session ended: sign in again (Sign in, top right)".to_string(),
        200..=299 => format!("its reply did not say {said}"),
        s => serde_json::from_str::<serde_json::Value>(&a.body)
            .ok()
            .and_then(|j| j["error"].as_str().map(clip))
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| format!("HTTP {s}")),
    }
}

/// The state a control's 2xx reply gave, when it gave one.
#[must_use]
pub fn state_said(a: &Answer) -> Option<String> {
    state_of(a)
}

/// The alarm line of a program a fresh full list no longer has.
#[must_use]
pub fn gone_line(name: &str) -> String {
    format!("{name} is no longer on the list. Its Stop was not confirmed: look at the machine.")
}

/// Whether a Run or a Restart reply says the machine runs.
#[must_use]
pub fn says_running(a: &Answer) -> bool {
    state_of(a).as_deref() == Some("running")
}

impl StopWatch {
    /// A Stop for `module` was sent at `now`.
    pub fn pressed(&mut self, module: &str, now: f64) {
        self.last_press = Some(now);
        let t = self
            .tracks
            .entry(module.to_string())
            .or_insert_with(|| Track::new(now));
        t.pressed = now;
        t.confirmed = false;
        t.seen = None;
        t.inflight += 1;
        t.after = None;
        t.gone = false;
    }

    /// The reply to a Stop of `module`, when the page had sent `sent` list
    /// reads. True: the machine says it stopped.
    pub fn replied(&mut self, module: &str, a: &Answer, now: f64, sent: u64) -> bool {
        let stopped = state_of(a).as_deref() == Some("stopped");
        let node = self.node;
        let t = self
            .tracks
            .entry(module.to_string())
            .or_insert_with(|| Track::new(now));
        t.inflight = t.inflight.saturating_sub(1);
        if t.inflight > 0 {
            // A later Stop is still out: this one settles nothing.
            return stopped;
        }
        t.after = Some(sent);
        if stopped {
            t.confirmed = true;
            t.alarmed = false;
            t.why = None;
        } else if !t.confirmed {
            t.alarmed = true;
            t.why = Some(why_of(a, node, "stopped"));
            self.read_wanted = true;
        }
        stopped
    }

    /// The box's list, the answer to the read the page sent as number
    /// `idx`: what each module says. Counts only for a Stop whose reply (or
    /// failure) came before that read was sent.
    pub fn fresh(&mut self, rows: &[(String, String)], idx: u64) {
        for (name, t) in &mut self.tracks {
            if t.confirmed || t.after.is_none_or(|after| idx <= after) {
                continue;
            }
            match rows.iter().find(|(n, _)| n == name) {
                Some((_, state)) if state == "stopped" => {
                    t.confirmed = true;
                    t.alarmed = false;
                    t.why = None;
                    t.gone = false;
                }
                Some((_, state)) => {
                    t.gone = false;
                    t.seen = Some(state.chars().filter(|c| !c.is_control()).take(24).collect());
                }
                None => {
                    t.gone = true;
                    t.alarmed = true;
                }
            }
        }
    }

    /// The engineer looked at the machine: a program the list no longer
    /// has stops being tracked. Any other line stays.
    pub fn checked(&mut self, name: &str) {
        if self.tracks.get(name).is_some_and(|t| t.gone && !t.confirmed) {
            self.tracks.remove(name);
        }
    }

    /// Calls a Stop with no word from the machine in [`CONFIRM_WITHIN`]
    /// seconds not confirmed (`sent`: the list reads sent so far), and asks for a list read every [`READ_EVERY`]
    /// seconds while an alarm is up. Returns the seconds until the next
    /// thing is due.
    pub fn tick(&mut self, now: f64, sent: u64) -> Option<f64> {
        let mut due: Option<f64> = None;
        for t in self.tracks.values_mut().filter(|t| !t.confirmed && !t.alarmed) {
            let left = t.pressed + CONFIRM_WITHIN - now;
            if left <= 0.0 {
                t.alarmed = true;
                // No reply in time counts as the failure: a read sent from
                // here on may confirm.
                t.after.get_or_insert(sent);
                self.read_wanted = true;
            } else {
                due = Some(due.map_or(left, |d| d.min(left)));
            }
        }
        if self.tracks.values().any(|t| t.alarmed && !t.confirmed) {
            let at = *self.next_read.get_or_insert(now);
            if now >= at {
                self.read_wanted = true;
                self.next_read = Some(now + READ_EVERY);
            }
            let left = self.next_read.map_or(READ_EVERY, |t| t - now);
            due = Some(due.map_or(left, |d| d.min(left)));
        } else {
            self.next_read = None;
        }
        due
    }

    /// The page should read the list now (once).
    pub fn take_read(&mut self) -> bool {
        std::mem::take(&mut self.read_wanted)
    }

    /// Whether Run/Stop shows Stop for a reason of its own: a Stop was
    /// pressed less than [`RUN_BACK_AFTER`] seconds ago, or one sent to a
    /// program the list still has has not been confirmed yet.
    #[must_use]
    pub fn holds_run(&self, now: f64) -> bool {
        self.last_press.is_some_and(|t| now < t + RUN_BACK_AFTER)
            || self.tracks.values().any(|t| !t.confirmed && !t.gone)
    }

    /// The user ran the machine: no Stop is waited for any more, except a
    /// program the list no longer has: its line stays until it is checked.
    pub fn ran(&mut self) {
        self.tracks.retain(|_, t| t.gone && !t.confirmed);
        self.last_press = None;
    }

    /// The modules a Stop went to that the machine has not said it stopped.
    #[must_use]
    pub fn unconfirmed(&self) -> Vec<String> {
        self.tracks
            .iter()
            .filter(|(_, t)| !t.confirmed)
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// The programs a fresh full list no longer has, whose Stop was never
    /// confirmed: each has a line with a "Checked at the machine" button.
    #[must_use]
    pub fn gone(&self) -> Vec<String> {
        self.tracks
            .iter()
            .filter(|(_, t)| t.gone && !t.confirmed)
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// The alarm's words, one line each, none when every Stop is confirmed
    /// or still within its time.
    #[must_use]
    pub fn alarm(&self) -> Vec<String> {
        let up = || self.tracks.iter().filter(|(_, t)| t.alarmed && !t.confirmed);
        if up().next().is_none() {
            return Vec::new();
        }
        let who = if self.node { "the Skipper" } else { "the box" };
        let mut out = vec![format!(
            "Stop is NOT confirmed on {who}. Use the machine's own stop."
        )];
        if up().any(|(_, t)| !t.gone) {
            out.push("Run stays off for a program until a read shows it stopped.".to_string());
        }
        for (n, t) in up() {
            if t.gone {
                out.push(gone_line(n));
                continue;
            }
            let mut s = format!(
                "{n}: {}",
                t.why.as_deref().unwrap_or("no answer from the machine in time")
            );
            if let Some(seen) = &t.seen {
                let _ = write!(s, ". The last read says {seen}");
            }
            out.push(s);
        }
        out
    }
}
