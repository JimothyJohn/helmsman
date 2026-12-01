//! What the page knows about the Stops it sent to a box or a Skipper.
//!
//! A Stop is never taken for done on the page's say-so: a module is
//! stopped when the machine's own reply says its state is `stopped`, or a
//! list read after the press shows it. Until then the Run control stays a
//! Stop, and a Stop that failed, or got no such word in [`CONFIRM_WITHIN`]
//! seconds, is an alarm until a list read shows the module stopped. The
//! page never sends a Stop again by itself.

use std::collections::BTreeMap;
use std::fmt::Write;

use crate::box_projects::Answer;

/// Seconds after the last Stop press during which Run/Stop still shows
/// Stop and a press on it is a Stop, so a second press is never a Run.
pub const RUN_BACK_AFTER: f64 = 2.0;

/// Seconds a Stop may go without the machine saying it stopped before the
/// page says it is not confirmed.
pub const CONFIRM_WITHIN: f64 = 3.0;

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
}

#[derive(Debug, Default, Clone)]
pub struct StopWatch {
    tracks: BTreeMap<String, Track>,
    last_press: Option<f64>,
    read_wanted: bool,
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
/// browser's own error text.
#[must_use]
pub fn why_of(a: &Answer) -> String {
    let clip = |s: &str| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect::<String>()
    };
    match a.status {
        0 => "the box did not answer".to_string(),
        401 => "sign in again (Sign in, top right)".to_string(),
        200..=299 => "its reply did not confirm it".to_string(),
        s => serde_json::from_str::<serde_json::Value>(&a.body)
            .ok()
            .and_then(|j| j["error"].as_str().map(clip))
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| format!("HTTP {s}")),
    }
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
        let t = self.tracks.entry(module.to_string()).or_insert(Track {
            pressed: now,
            confirmed: false,
            alarmed: false,
            why: None,
            seen: None,
        });
        t.pressed = now;
        t.confirmed = false;
        t.seen = None;
    }

    /// The reply to a Stop of `module`. True: the machine says it stopped.
    pub fn replied(&mut self, module: &str, a: &Answer, now: f64) -> bool {
        let stopped = state_of(a).as_deref() == Some("stopped");
        let t = self.tracks.entry(module.to_string()).or_insert(Track {
            pressed: now,
            confirmed: false,
            alarmed: false,
            why: None,
            seen: None,
        });
        if stopped {
            t.confirmed = true;
            t.alarmed = false;
            t.why = None;
        } else if !t.confirmed {
            t.alarmed = true;
            t.why = Some(why_of(a));
            self.read_wanted = true;
        }
        stopped
    }

    /// The box's list, read after the presses: what each module says.
    pub fn fresh(&mut self, rows: &[(String, String)], now: f64) {
        for (name, state) in rows {
            let Some(t) = self.tracks.get_mut(name).filter(|t| now > t.pressed) else {
                continue;
            };
            if state == "stopped" {
                t.confirmed = true;
                t.alarmed = false;
                t.why = None;
            } else {
                t.seen = Some(state.chars().filter(|c| !c.is_control()).take(24).collect());
            }
        }
    }

    /// Calls a Stop with no word from the machine in [`CONFIRM_WITHIN`]
    /// seconds not confirmed. Returns the seconds until the next one is due.
    pub fn tick(&mut self, now: f64) -> Option<f64> {
        let mut due: Option<f64> = None;
        for t in self.tracks.values_mut().filter(|t| !t.confirmed && !t.alarmed) {
            let left = t.pressed + CONFIRM_WITHIN - now;
            if left <= 0.0 {
                t.alarmed = true;
                self.read_wanted = true;
            } else {
                due = Some(due.map_or(left, |d| d.min(left)));
            }
        }
        due
    }

    /// The page should read the modules' state now (once).
    pub fn take_read(&mut self) -> bool {
        std::mem::take(&mut self.read_wanted)
    }

    /// Whether Run/Stop shows Stop for a reason of its own: a Stop was
    /// pressed less than [`RUN_BACK_AFTER`] seconds ago, or one has not
    /// been confirmed yet.
    #[must_use]
    pub fn holds_run(&self, now: f64) -> bool {
        self.last_press.is_some_and(|t| now < t + RUN_BACK_AFTER)
            || self.tracks.values().any(|t| !t.confirmed)
    }

    /// The user ran the machine: no Stop is waited for any more.
    pub fn ran(&mut self) {
        self.tracks.clear();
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

    /// The alarm's words, one line each, none when every Stop is confirmed
    /// or still within its time.
    #[must_use]
    pub fn alarm(&self) -> Vec<String> {
        let names: Vec<String> = self
            .tracks
            .iter()
            .filter(|(_, t)| t.alarmed && !t.confirmed)
            .map(|(n, t)| {
                let mut s = format!(
                    "{n}: {}",
                    t.why.as_deref().unwrap_or("no answer from the machine in time")
                );
                if let Some(seen) = &t.seen {
                    let _ = write!(s, ". The last read says {seen}");
                }
                s
            })
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        let mut out = vec!["Stop is NOT confirmed. Use the machine's own stop.".to_string()];
        out.extend(names);
        out
    }
}
