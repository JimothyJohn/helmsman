//! The Monitor (docs/UI.md): phone to wall TV, watch only. Status tiles
//! per program (running or faulted; the scan period and counts only for
//! an engineer who turned "Scan detail" on, kept per browser in
//! [`Chrome::scan`]: card `monitor-scan-time`), then a tile per top-level
//! instance with its outputs (a BOOL a green or red lamp, a number its
//! value) and one for the program's own outputs; a tap goes one level
//! down into that instance and the breadcrumbs go up. The status tiles
//! are the header's now ([`Monitor::banner`]).
//!
//! A box's status tiles also carry its scan load (card `scan-stats`): for
//! an engineer with "Scan detail" on, how long the scan takes, how late it
//! starts and the overruns, a tooltip on each; for everyone, an overrun in
//! the last [`OVERRUN_RECENT`] seconds in the attention colour. The
//! simulation runs in the page on no real clock, so it shows none.
//!
//! Where the values come from is a [`Feed`]: the box (`BoxState`, its
//! values stream and every module's traces on one stream) or the
//! simulation in the page (`PlaygroundView`). The tiles do not care which.
//!
//! **Stale data never shows as a colour** (the andon rule): a program
//! whose scans stopped coming for [`STALE_AFTER`] seconds, or any program
//! while the box cannot be reached, is drawn grey with "stale" and the
//! age; no lamp is lit.
//!
//! The tiles write nothing: a [`Feed`] is read through `&self`, and the
//! only things a tap on one changes are which level is shown and the
//! Editor's scope. What a screen may change on a Skipper is the Controls
//! section's (`hmi.rs`), which asks before it sends.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Galley, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};
use helmsman_diagram::Scan;
use helmsman_iec::Value;
use helmsman_iec::ast::{self, PouKind, Section, TypeRef};

use crate::editor::Chrome;
use crate::glyphs;
use crate::hotkeys::Action;
use crate::monitor_health::{Device, DeviceState, Level, health};
use crate::monitor_view;
use crate::playground_view::PlaygroundView;
use crate::remote::{BoxState, Link, ScanTiming};
use crate::st_view::TAP;
use crate::st_view::brand::{WHITE, YELLOW};
use crate::theme::theme;
use crate::tips::Tip;

/// Seconds without a new scan after which a program's tiles go grey.
pub const STALE_AFTER: f64 = 3.0;

/// An overrun this recent (seconds) shows on the status tile for
/// everyone, in the attention colour.
pub const OVERRUN_RECENT: f64 = 60.0;

/// Narrower than this (points) and the app opens on the Monitor: a phone.
pub const NARROW: f32 = 600.0;

/// A lamp that is on, and one that is off (IEC 60073 green and red).
pub const GREEN: Color32 = Color32::from_rgb(0x2E, 0xC4, 0x4A);
pub const RED: Color32 = Color32::from_rgb(0xE5, 0x39, 0x35);

/// What the box's `stop` control says on hover (the Editor's and the
/// Monitor's): it always stops, so a list that is out of date cannot turn
/// it into a Run.
pub const STOP_TIP: &str = "Stop on the controller: always sends Stop to every program shown, also one the list does not show running, and again on every press. Use it when the page may be out of date. It is no emergency stop: if the machine must stop now, use its own stop (an engineer's; audited).";

/// The same on a Skipper's page: it names the Skipper and claims no audit.
pub const STOP_TIP_NODE: &str = "Stop on the Skipper: always sends Stop to every program shown, also one the list does not show running, and again on every press. Use it when the page may be out of date. It is no emergency stop: if the machine must stop now, use its own stop.";

/// The Stop and Run faces' hover text (`node`: a Skipper's page): the
/// Stop's own and the Run/Stop button's when it shows Stop or Run.
#[must_use]
pub const fn face_tips(node: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    if node {
        (
            STOP_TIP_NODE,
            "Stop on the Skipper: the program stops scanning until you run it again. The page says it worked only on the machine's own word, in its reply or a fresh read.",
            "Run on the Skipper: the program scans again from where it was.",
            "Reset the simulated inputs, each back to off or 0. The program keeps running and the real I/O is not touched.",
        )
    } else {
        (
            STOP_TIP,
            "Stop on the controller: the program stops scanning until you run it again. The page says it worked only on the machine's own word, in its reply or a fresh read (an engineer's; audited).",
            "Run on the controller: the program scans again from where it was (an engineer's; audited).",
            "Restart on the controller: every variable back to its initial value, then run (an engineer's; audited).",
        )
    }
}

/// Whether a program runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    Starting,
    Running,
    /// Not scanning: the simulation stopped, or a box module an engineer
    /// stopped (who, when the box says): not scanning.
    Stopped(Option<String>),
    Held,
    Faulted(String),
}

/// Whether what a program shows is current.
#[derive(Clone, Debug, PartialEq)]
pub enum Fresh {
    Live,
    /// Not current: how long since the last scan came (`None`: none
    /// ever did, or it is not running), and why.
    Stale {
        age: Option<f64>,
        why: String,
    },
}

/// One program as a source hands it to the Monitor.
pub struct Program<'a> {
    pub name: String,
    pub run: Run,
    /// The scan period, ms.
    pub period_ms: Option<f64>,
    pub scans: u64,
    /// Its source, matching `values` (the instances and outputs are read
    /// from it).
    pub src: Option<&'a str>,
    /// Its newest scan.
    pub values: Option<&'a dyn Scan>,
    pub fresh: Fresh,
    /// Why it cannot be shown in full.
    pub note: Option<String>,
    /// Its scan load as a box measured it; `None` in the simulation.
    pub load: Option<Load>,
}

/// A program's place in the header on the Monitor ([`Monitor::banner`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
    pub name: String,
    /// `RUNNING`, `FAULTED`, `HELD`, `STOPPED` or `STARTING`.
    pub word: &'static str,
    pub run: Run,
    /// The source cannot be trusted now: the lamp is grey, whatever the
    /// state last was.
    pub stale: bool,
    /// Everything the status tile said, one line each.
    pub tip: String,
}

/// A box module's scan load.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    /// `None` before the first scan, or from a box too old to measure.
    pub timing: Option<ScanTiming>,
    pub overruns: u64,
    /// Seconds since it last overran; `None`: never (or not said).
    pub overrun_ago: Option<f64>,
}

/// Where the Monitor's values come from. Read-only by construction.
pub trait Feed {
    /// The programs running, in order, as of page time `now` (s).
    fn programs(&self, now: f64) -> Vec<Program<'_>>;
    /// Why the source as a whole cannot be trusted now (the box out of
    /// reach, or silent); `None` when it can.
    fn trouble(&self, now: f64) -> Option<String>;
    /// The I/O points and their values, when the source has a map to pick
    /// from (a box); the Monitor then offers the signal picker.
    fn signals(&self) -> Option<&[crate::remote::SignalRow]> {
        None
    }
    /// The devices the source talks to, with how each link stands.
    fn devices(&self) -> Vec<Device> {
        Vec::new()
    }
    /// The source is a simulation in the page: no machine is connected.
    fn simulated(&self) -> bool {
        false
    }
    /// Seconds since the newest values came, when the source knows.
    fn updated_ago(&self, _now: f64) -> Option<f64> {
        None
    }
}

impl Feed for BoxState {
    fn signals(&self) -> Option<&[crate::remote::SignalRow]> {
        Some(&self.signals)
    }

    fn devices(&self) -> Vec<Device> {
        self.devices
            .iter()
            .map(|d| Device {
                name: d.name.clone(),
                state: match (d.state.as_str(), d.health.as_deref()) {
                    (_, Some("restarting")) => DeviceState::Restarting,
                    ("down", _) | (_, Some("lost")) => DeviceState::NotAnswering,
                    (_, Some("slow")) => DeviceState::Slow,
                    ("up", _) => DeviceState::Connected,
                    _ => DeviceState::Checking,
                },
                error: d.error.clone(),
                address: d.address.clone(),
            })
            .collect()
    }

    fn updated_ago(&self, now: f64) -> Option<f64> {
        self.values_at.map(|t| (now - t).max(0.0))
    }

    fn programs(&self, now: f64) -> Vec<Program<'_>> {
        self.modules
            .iter()
            .map(|m| {
                let w = self.programs.get(&m.name);
                let at = w.and_then(|w| w.at);
                // A module that scans slower than the limit sends a scan
                // that seldom: three of its periods is as long as it may
                // be quiet.
                let limit = STALE_AFTER.max(m.scan_ms.map_or(0.0, |ms| 3.0 * ms / 1000.0));
                Program {
                    name: m.name.clone(),
                    run: match m.state.as_str() {
                        "running" => Run::Running,
                        "held" => Run::Held,
                        "stopped" => Run::Stopped(m.stopped_by.clone()),
                        "faulted" => Run::Faulted(m.fault.clone().unwrap_or_default()),
                        _ => Run::Starting,
                    },
                    period_ms: m.scan_ms,
                    scans: m.scans,
                    src: w.and_then(|w| w.lowered.as_ref()).map(|l| l.src.as_str()),
                    values: w.and_then(|w| w.scan.as_ref()).map(|s| s as &dyn Scan),
                    fresh: match at {
                        Some(t) if now - t <= limit => Fresh::Live,
                        Some(t) => Fresh::Stale {
                            age: Some(now - t),
                            why: "no new scan".into(),
                        },
                        None => Fresh::Stale {
                            age: None,
                            why: "no scan yet".into(),
                        },
                    },
                    note: w.and_then(|w| w.problem.clone()),
                    load: Some(Load {
                        timing: m.timing,
                        overruns: m.overruns,
                        overrun_ago: m.overrun_ago,
                    }),
                }
            })
            .collect()
    }

    fn trouble(&self, now: f64) -> Option<String> {
        match self.link() {
            Link::Connected => match self.values_at {
                Some(t) if now - t > STALE_AFTER => {
                    Some(format!("no data from the controller for {}", age_text(now - t)))
                }
                None => Some("waiting for the controller".into()),
                Some(_) => None,
            },
            Link::Connecting => Some("connecting to the controller".into()),
            Link::SignIn => Some("sign in to watch this controller".into()),
            Link::Reconnecting { .. } => Some("lost the controller; reconnecting".into()),
            Link::Unreachable { .. } => Some("controller unreachable".into()),
        }
    }
}

impl Feed for PlaygroundView {
    fn programs(&self, _now: f64) -> Vec<Program<'_>> {
        let s = &self.session;
        let Some(b) = &s.build else {
            return Vec::new();
        };
        let (run, fresh) = match (&s.fault, s.running) {
            (Some(f), _) => (
                Run::Faulted(f.clone()),
                Fresh::Stale {
                    age: None,
                    why: "stopped by a fault".into(),
                },
            ),
            (None, true) => (Run::Running, Fresh::Live),
            (None, false) => (
                Run::Stopped(None),
                Fresh::Stale {
                    age: None,
                    why: "stopped".into(),
                },
            ),
        };
        vec![Program {
            name: self.program_name(),
            run,
            period_ms: Some(s.period_ms as f64),
            scans: s.scans,
            src: Some(&b.src),
            values: s.trace.as_ref().map(|t| t as &dyn Scan),
            fresh,
            note: None,
            load: None,
        }]
    }

    fn trouble(&self, _now: f64) -> Option<String> {
        None
    }

    fn simulated(&self) -> bool {
        true
    }
}

/// A program's instances and outputs, read from its source in
/// declaration order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// `[0]` is the program; the rest its user function block instances,
    /// depth first.
    pub scopes: Vec<ScopeShape>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeShape {
    /// `""` for the program, `S1.` for instance `s1` (upper-cased, as the
    /// diagram's scopes and a scan's paths are).
    pub prefix: String,
    /// As written: `s1`, or the program's name.
    pub name: String,
    /// Its function block type as written (empty for the program).
    pub fb: String,
    /// Its own instances, as indices into [`Shape::scopes`].
    pub kids: Vec<usize>,
    /// Its outputs: (as written, path to read).
    pub outs: Vec<(String, String)>,
}

impl Shape {
    /// The shape of the first PROGRAM in `src`; empty if it does not
    /// parse or has none.
    #[must_use]
    pub fn of(src: &str) -> Self {
        let Ok(unit) = ast::parse(src) else {
            return Self::default();
        };
        let fbs: HashMap<String, &ast::Pou> = unit
            .pous
            .iter()
            .filter(|p| p.kind == PouKind::FunctionBlock)
            .map(|p| (p.name.to_ascii_uppercase(), p))
            .collect();
        let Some(program) = unit.pous.iter().find(|p| p.kind == PouKind::Program) else {
            return Self::default();
        };
        let mut shape = Self::default();
        let name = written(src, program.pos, &program.name);
        shape.add(src, program, &fbs, "", name, String::new(), 0);
        shape
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        src: &str,
        pou: &ast::Pou,
        fbs: &HashMap<String, &ast::Pou>,
        prefix: &str,
        name: String,
        fb: String,
        depth: usize,
    ) -> usize {
        let me = self.scopes.len();
        let program = pou.kind == PouKind::Program;
        let outs = pou
            .vars
            .iter()
            .filter(|v| {
                let TypeRef::Named(ty, _) = &v.ty else {
                    return false;
                };
                let located_out = program
                    && v.at.as_ref().is_some_and(|(a, _)| {
                        a.trim_start_matches('%').to_ascii_uppercase().starts_with('Q')
                    });
                (v.section == Section::Output || located_out) && !fbs.contains_key(&ty.to_ascii_uppercase())
            })
            .map(|v| {
                (
                    written(src, v.pos, &v.name),
                    format!("{prefix}{}", v.name.to_ascii_uppercase()),
                )
            })
            .collect();
        self.scopes.push(ScopeShape {
            prefix: prefix.to_string(),
            name,
            fb,
            kids: Vec::new(),
            outs,
        });
        if depth >= 8 {
            return me;
        }
        for v in &pou.vars {
            let TypeRef::Named(ty, at) = &v.ty else {
                continue;
            };
            if let Some(inner) = fbs.get(&ty.to_ascii_uppercase()) {
                let p = format!("{prefix}{}.", v.name.to_ascii_uppercase());
                let (name, fb) = (written(src, v.pos, &v.name), written(src, *at, ty));
                let k = self.add(src, inner, fbs, &p, name, fb, depth + 1);
                self.scopes[me].kids.push(k);
            }
        }
        me
    }

    /// The scope with `prefix`.
    #[must_use]
    pub fn find(&self, prefix: &str) -> Option<usize> {
        self.scopes.iter().position(|s| s.prefix == prefix)
    }
}

/// `name` as the source spells it at `pos` (the parser upper-cases
/// names); lower-cased if `pos` is not on it.
fn written(src: &str, pos: ast::Pos, name: &str) -> String {
    let at: String = src
        .lines()
        .nth(pos.line.saturating_sub(1) as usize)
        .map(|l| {
            l.chars()
                .skip(pos.col.saturating_sub(1) as usize)
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect()
        })
        .unwrap_or_default();
    if at.eq_ignore_ascii_case(name) {
        at
    } else {
        name.to_ascii_lowercase()
    }
}

/// One output on a tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Lamp {
    pub name: String,
    pub path: String,
    /// `None`: no value (the scan does not have it).
    pub value: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TileKind {
    /// Running or faulted, and the scan.
    Status(Run),
    /// A scope's own outputs.
    Outputs,
    /// An instance: a tap goes into it.
    Instance,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// The name tests and hits know it by: `status line`, `outputs
    /// line/S1.`, `tile line/S1.`.
    pub key: String,
    pub title: String,
    pub sub: String,
    pub kind: TileKind,
    pub lamps: Vec<Lamp>,
    /// Drawn grey: no colour for data that is not current.
    pub stale: Option<String>,
    /// Where a tap goes: (program, instance prefix).
    pub into: Option<(String, String)>,
    /// A status tile's scan load lines, each with its tooltip.
    pub lines: Vec<Line>,
}

/// One line of numbers on a status tile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// The name tests and hits know it by: `load line/exec`.
    pub key: String,
    pub text: String,
    /// What the number means and what is normal.
    pub tip: String,
    /// Drawn in the attention colour.
    pub warn: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub program: String,
    pub tiles: Vec<Tile>,
    pub note: Option<String>,
}

/// What a tap on the Monitor asked the app for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// A transport button: run or stop, step, restart.
    Act(Action),
}

/// The transport as the Monitor shows it: whether there is something to
/// run, and whether it runs. In the simulation: run or stop, step and
/// restart. On a box (`on_box`; card monitor-box-run-stop, an engineer
/// signed in only): stop or run and restart of the program shown, or of
/// every program at the top level, each through the box's audited route.
/// Anyone else's box Monitor has none and stays watch-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transport {
    pub built: bool,
    /// Running, paused or stopped. A box's is running or paused (its
    /// stop holds the program where it was).
    pub state: crate::playground::RunState,
    pub on_box: bool,
}

/// The Monitor's own state: which level is shown. Values are the feed's.
#[allow(clippy::struct_excessive_bools)] // independent flags, as `Chrome`'s are
#[derive(Default)]
pub struct Monitor {
    /// The level shown: (program, instance prefix); `None`: every
    /// program's top level.
    pub at: Option<(String, String)>,
    /// Shapes read, by program, with the source they were read from.
    shapes: HashMap<String, (String, Shape)>,
    /// What the last frame asked the app for.
    pub wish: Option<Wish>,
    /// The box controls pressed this frame (`run`, `stop`), as they went
    /// down: a Stop does not wait for the release.
    pub pressed: Vec<&'static str>,
    /// While a Stop is not confirmed: the words, one line each, drawn in
    /// red under the transport, where they cover no tile.
    pub alarm: Vec<String>,
    /// The programs of `alarm` a fresh list no longer has: their lines
    /// carry a "Checked at the machine" button (an engineer's), and the
    /// one pressed is in `alarm_checked` for the app to take.
    pub alarm_gone: Vec<String>,
    pub alarm_checked: Option<String>,
    /// The page watches a Skipper: its tooltips name it, not the box.
    pub node: bool,
    /// Programs a Stop was sent to that the machine has not said it
    /// stopped: the header does not call them stopped, whatever the list says.
    pub unconfirmed: Vec<String>,
    /// The I/O picker (its own, apart from the Trend's pins).
    pub picker: crate::signal_picker::Picker,
    /// The I/O points picked to watch, in the order picked.
    pub watched: Vec<String>,
    /// The verdict's list of issues is open past the first three.
    pub issues_open: bool,
    /// The last frame scrolled the verdict out of view.
    verdict_gone: bool,
    /// The reconnect notice the app wants drawn in this page's layout
    /// (and the address it names), set each frame by the app.
    pub notice: Option<(crate::box_popup::Popup, String)>,
    /// What was pressed in it, for the app to take.
    pub notice_act: Option<crate::box_popup::Act>,
    /// This frame drew `notice`, for the app to take: a frame that
    /// switched screens before or after the Monitor drew gets the window.
    pub notice_drawn: bool,
    /// The watched Skipper's controls (`hmi.rs`), lent by the app for
    /// the frame, and whether the page holds the Skipper's token.
    pub controls: Option<crate::hmi::Hmi>,
    pub token: bool,
}

/// "12 s", "3 min", "2 h".
#[must_use]
pub fn age_text(secs: f64) -> String {
    let s = secs.max(0.0);
    if s < 120.0 {
        format!("{} s", s.floor())
    } else if s < 7200.0 {
        format!("{} min", (s / 60.0).floor())
    } else {
        format!("{} h", (s / 3600.0).floor())
    }
}

fn stale_text(fresh: &Fresh) -> Option<String> {
    match fresh {
        Fresh::Live => None,
        Fresh::Stale { age: Some(a), why } => Some(format!("stale · {} · {why}", age_text(*a))),
        Fresh::Stale { age: None, why } => Some(format!("stale · {why}")),
    }
}

/// The status tile's second line: the scan period and count when
/// `detail` (an engineer's choice), else nothing; the numbers are too low
/// level for everyone's wall.
fn status_sub(p: &Program<'_>, detail: bool) -> String {
    if !detail {
        return String::new();
    }
    let period = p
        .period_ms
        .map_or_else(String::new, |ms| format!("scan {ms} ms · "));
    format!("{period}{} scans", p.scans)
}

/// A time given in µs, in the unit that reads best: "8.5 µs", "120 µs",
/// "1.25 ms", "35 ms".
#[must_use]
pub fn micros_text(us: f64) -> String {
    let us = us.max(0.0);
    if us < 10.0 {
        format!("{us:.1} µs")
    } else if us < 1000.0 {
        format!("{us:.0} µs")
    } else if us < 10_000.0 {
        format!("{:.2} ms", us / 1000.0)
    } else {
        format!("{:.0} ms", us / 1000.0)
    }
}

/// The status tile's scan load lines. With `detail` (an engineer's
/// choice): scan time, start lateness and overruns, when the box measured
/// them. Without: only an overrun in the last [`OVERRUN_RECENT`] seconds.
/// None for the simulation, which has no real clock to measure.
pub(crate) fn load_lines(p: &Program<'_>, detail: bool) -> Vec<Line> {
    let Some(load) = p.load else {
        return Vec::new();
    };
    let key = |what: &str| format!("load {}/{what}", p.name);
    let period = p
        .period_ms
        .map_or_else(String::new, |ms| format!(" (the scan period is {ms} ms)"));
    let mut out = Vec::new();
    if detail && let Some(t) = load.timing {
        out.push(Line {
            key: key("exec"),
            text: format!(
                "scan {} · peak {}",
                micros_text(t.exec.mean),
                micros_text(t.exec.max)
            ),
            tip: format!(
                "Scan time: how long the program takes to run once, over its last {n} scans. \
                 Average {avg}, 99 in 100 under {p99}, longest {max}, shortest {min}. \
                 Normal is well under the scan period{period}; a scan that takes longer \
                 makes the next one start late.",
                n = t.window,
                avg = micros_text(t.exec.mean),
                p99 = micros_text(t.exec.p99),
                max = micros_text(t.exec.max),
                min = micros_text(t.exec.min),
            ),
            warn: false,
        });
        out.push(Line {
            key: key("late"),
            text: format!(
                "jitter {} · peak {}",
                micros_text(t.late.mean),
                micros_text(t.late.max)
            ),
            tip: format!(
                "Jitter: how late each scan started after the moment it was due, over its last {n} scans. \
                 Average {avg}, 99 in 100 under {p99}, latest {max}. \
                 Normal is a fraction of a millisecond on a quiet box; a busy computer \
                 or a long scan of another program adds to it.",
                n = t.window,
                avg = micros_text(t.late.mean),
                p99 = micros_text(t.late.p99),
                max = micros_text(t.late.max),
            ),
            warn: false,
        });
    }
    let recent = load.overrun_ago.filter(|&a| a <= OVERRUN_RECENT);
    if detail || recent.is_some() {
        let when = load
            .overrun_ago
            .map_or_else(String::new, |a| format!(" · {} ago", age_text(a)));
        out.push(Line {
            key: key("overruns"),
            text: if load.overruns == 0 {
                "no overruns".into()
            } else {
                format!("overruns {}{when}", load.overruns)
            },
            tip: "Overruns: scan deadlines missed since the box started, because a scan \
                  started too late. The program skips the scans it missed and carries on \
                  at its scan period. Normal is none, or a rare one when the computer is \
                  busy. The line is yellow for a minute after each overrun."
                .into(),
            warn: recent.is_some(),
        });
    }
    out
}

impl Monitor {
    fn shape(&mut self, name: &str, src: Option<&str>) -> Option<&Shape> {
        let src = src?;
        let fresh = self.shapes.get(name).is_none_or(|(s, _)| s != src);
        if fresh {
            self.shapes
                .insert(name.to_string(), (src.to_string(), Shape::of(src)));
        }
        self.shapes.get(name).map(|(_, s)| s)
    }

    /// The tiles for the level shown, as of page time `now`; `detail`
    /// puts the scan period and count on the status tiles. A level that
    /// no longer exists (redeployed, renamed) falls back to the top.
    pub fn groups(&mut self, feed: &dyn Feed, now: f64, detail: bool) -> Vec<Group> {
        let programs = feed.programs(now);
        let trouble = feed.trouble(now);
        if let Some((prog, prefix)) = self.at.clone() {
            let found = programs.iter().find(|p| p.name == prog).and_then(|p| {
                let src = p.src;
                self.shape(&prog, src).and_then(|s| s.find(&prefix))
            });
            if found.is_none() {
                self.at = None;
            }
        }
        let several = self.at.is_none() && programs.len() > 1;
        let mut out = Vec::new();
        for p in &programs {
            let prefix = match &self.at {
                Some((prog, prefix)) if *prog == p.name => prefix.clone(),
                Some(_) => continue,
                None => String::new(),
            };
            // Fresh data and a reachable source, or grey.
            let stale = trouble
                .clone()
                .map(|t| format!("stale · {t}"))
                .or_else(|| stale_text(&p.fresh));
            let status = Tile {
                key: format!("status {}", p.name),
                title: p.name.clone(),
                sub: status_sub(p, detail),
                kind: TileKind::Status(p.run.clone()),
                lamps: Vec::new(),
                stale: trouble.clone().map(|t| format!("stale · {t}")),
                into: None,
                lines: load_lines(p, detail),
            };
            let mut tiles = vec![status];
            let name = p.name.clone();
            let values = p.values;
            if let Some(shape) = self.shape(&name, p.src) {
                let read = |path: &str| values.and_then(|v| v.get(path));
                let lamps = |outs: &[(String, String)]| -> Vec<Lamp> {
                    outs.iter()
                        .map(|(n, path)| Lamp {
                            name: n.clone(),
                            path: path.clone(),
                            value: read(path),
                        })
                        .collect()
                };
                if let Some(k) = shape.find(&prefix) {
                    let scope = &shape.scopes[k];
                    if !scope.outs.is_empty() || k > 0 {
                        let title = if k == 0 {
                            scope.name.clone()
                        } else {
                            format!("{} outputs", scope.name)
                        };
                        tiles.push(Tile {
                            key: format!("outputs {name}/{}", scope.prefix),
                            title,
                            sub: if k == 0 { String::new() } else { scope.fb.clone() },
                            kind: TileKind::Outputs,
                            lamps: lamps(&scope.outs),
                            stale: stale.clone(),
                            into: None,
                            lines: Vec::new(),
                        });
                    }
                    for &kid in &scope.kids {
                        let s = &shape.scopes[kid];
                        tiles.push(Tile {
                            key: format!("tile {name}/{}", s.prefix),
                            title: s.name.clone(),
                            // Beside other programs, the tile says whose it is:
                            // two can have an instance of the same name.
                            sub: if several {
                                format!("{} in {name}", s.fb)
                            } else {
                                s.fb.clone()
                            },
                            kind: TileKind::Instance,
                            lamps: lamps(&s.outs),
                            stale: stale.clone(),
                            into: Some((name.clone(), s.prefix.clone())),
                            lines: Vec::new(),
                        });
                    }
                }
            }
            out.push(Group {
                program: name,
                tiles,
                note: p.note.clone(),
            });
        }
        out
    }

    /// What the header says of each program shown: its name and state as
    /// a lamp and a word, and in the tooltip all the status tile held (the
    /// fault, who stopped it, the scan detail and load, why it is stale).
    pub fn banner(&mut self, feed: &dyn Feed, now: f64, detail: bool) -> Vec<Banner> {
        let mut out = Vec::new();
        for g in self.groups(feed, now, detail) {
            let Some(t) = g
                .tiles
                .into_iter()
                .find(|t| matches!(t.kind, TileKind::Status(_)))
            else {
                continue;
            };
            let TileKind::Status(run) = &t.kind else { continue };
            let (word, extra) = match run {
                Run::Running => ("RUNNING", None),
                Run::Faulted(f) => ("FAULTED", Some(f.clone())),
                Run::Held => ("HELD", None),
                Run::Stopped(by) => ("STOPPED", by.as_ref().map(|by| format!("not scanning · by {by}"))),
                Run::Starting => ("STARTING", None),
            };
            let word = if matches!(run, Run::Stopped(_)) && self.unconfirmed.contains(&t.title) {
                "STOP NOT CONFIRMED"
            } else {
                word
            };
            let mut tip = format!("{}: {word}", t.title);
            let lines = std::iter::once(extra.unwrap_or_default())
                .chain(std::iter::once(t.sub.clone()))
                .chain(t.lines.iter().map(|l| l.text.clone()))
                .chain(t.stale.clone())
                .filter(|l| !l.is_empty());
            for l in lines {
                tip.push('\n');
                tip.push_str(&l);
            }
            out.push(Banner {
                name: t.title,
                word,
                run: run.clone(),
                stale: t.stale.is_some(),
                tip,
            });
        }
        out
    }

    /// The breadcrumbs of the level shown: (text, where a tap goes).
    #[must_use]
    pub fn crumbs(&self) -> Vec<(String, Option<(String, String)>)> {
        let mut out = vec![("All programs".to_string(), None)];
        let Some((prog, prefix)) = &self.at else {
            return out;
        };
        out.push((prog.clone(), Some((prog.clone(), String::new()))));
        let Some((_, shape)) = self.shapes.get(prog) else {
            return out;
        };
        let mut p = String::new();
        for seg in prefix.split('.').filter(|s| !s.is_empty()) {
            p = format!("{p}{seg}.");
            let name = shape
                .find(&p)
                .map_or_else(|| seg.to_string(), |k| shape.scopes[k].name.clone());
            out.push((name, Some((prog.clone(), p.clone()))));
        }
        out
    }

    /// One frame: the crumbs and the tiles, filling `ui`. Draws what was
    /// where into `chrome`'s hits. `engineer`: the page is signed in as
    /// one, so the "Scan detail" toggle is offered and honoured.
    /// `transport`: the simulation's run or stop, step and restart, drawn
    /// in the header (Nick, 2026-11-01: play, start, stop on the Monitor).
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        feed: &dyn Feed,
        chrome: &mut Chrome,
        engineer: bool,
        transport: Option<Transport>,
        map: &str,
    ) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        // Ages tick and data goes stale with no event to wake the page.
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let trouble = feed.trouble(now);
        let area = ctx.content_rect();
        let k = (area.width() / 1100.0).min(area.height() / 650.0).clamp(1.0, 3.5);
        let t = theme(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(t.bg).inner_margin(12.0 * k))
            .show(ui, |ui| {
                self.top(ui, k, chrome, engineer, transport);
                let detail = engineer && chrome.scan;
                // After the toggle, so a tap shows on the same frame.
                let mut groups = self.groups(feed, now, detail);
                // The program's state is the header's (`Self::banner`).
                for g in &mut groups {
                    g.tiles.retain(|t| !matches!(t.kind, TileKind::Status(_)));
                }
                let watched = feed
                    .signals()
                    .and_then(|rows| self.watched_group(rows, trouble.as_deref()));
                let top_level = self.at.is_none();
                let health = health(feed, now, &self.unconfirmed, &self.alarm, detail);
                let devices = feed.devices();
                ui.add_space(10.0 * k);
                // No data stays in view: where the verdict is not on the
                // screen (a level down, or scrolled past), one line over
                // the scroll says it, since nothing below it is current.
                let no_data = health.level == Level::NoData || trouble.is_some();
                let mut held_line: Option<String> = None;
                if no_data && (!top_level || self.verdict_gone) {
                    let why = health
                        .issues
                        .iter()
                        .find(|i| i.level == Level::NoData)
                        .map_or_else(|| health.headline.clone(), |i| i.what.clone());
                    if top_level {
                        // Over the scroll, not above it: its words change
                        // length and nothing under it may move.
                        held_line = Some(why);
                    } else {
                        monitor_view::no_data_line(ui, &why, k, chrome);
                        ui.add_space(8.0 * k);
                    }
                }
                // Where the verdict starts in the scroll.
                let mut verdict_at = 0.0;
                // The content's top on the screen: above the view by the
                // scroll offset.
                let mut start = 0.0;
                let scrolled = egui::ScrollArea::vertical()
                    .id_salt("monitor-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        start = ui.cursor().top();
                        // Is everything OK, and if not why: the first
                        // question (Nick, 2026-12-05).
                        if top_level {
                            verdict_at = ui.cursor().top() - start;
                            // Under Controls, the rows that come and go
                            // keep their room, so they do not slide.
                            let room = if health.simulated
                                || !self.controls.as_ref().is_some_and(crate::hmi::Hmi::any)
                            {
                                Vec::new()
                            } else {
                                crate::monitor_health::kept_room()
                            };
                            monitor_view::verdict(
                                ui,
                                &health,
                                &room,
                                trouble.is_some(),
                                &mut self.issues_open,
                                k,
                                chrome,
                            );
                            ui.add_space(12.0 * k);
                            monitor_view::cards(ui, &health.cards, !room.is_empty(), k, chrome);
                        }
                        // What someone here may change, over what is
                        // only watched.
                        if top_level && let Some(c) = self.controls.as_mut().filter(|c| c.any()) {
                            monitor_view::heading(ui, "Controls", k);
                            c.ui(ui, k, chrome, self.token, trouble.as_deref());
                            ui.add_space(8.0 * k);
                        }
                        // The choice of what to watch leads the outputs (Nick,
                        // 2026-11-26), under the verdict and the cards.
                        if let Some(rows) = feed.signals() {
                            monitor_view::heading(ui, "Watch more signals", k);
                            self.signals_ui(ui, chrome, rows, map);
                            ui.add_space(8.0 * k);
                            if let Some(g) = &watched {
                                self.grid(ui, &g.tiles, k, chrome);
                            }
                        }
                        if groups.iter().any(|g| !g.tiles.is_empty()) {
                            monitor_view::heading(ui, "Outputs", k);
                        }
                        for g in &groups {
                            if let Some(n) = &g.note {
                                ui.label(
                                    egui::RichText::new(n)
                                        .size((14.0 * k).max(crate::theme::MIN_TEXT))
                                        .color(t.muted),
                                );
                            }
                            self.grid(ui, &g.tiles, k, chrome);
                            ui.add_space(6.0 * k);
                        }
                        if top_level && !devices.is_empty() {
                            monitor_view::heading(ui, "Devices", k);
                            monitor_view::devices(ui, &devices, trouble.is_some(), k, chrome);
                            ui.add_space(8.0 * k);
                        }
                    });
                // The reconnect notice and the held no-data line, over the
                // top of the scroll and not in its flow: a link dropping or
                // returning, or the line's words changing, moves nothing
                // under them.
                let at = scrolled.inner_rect;
                let ctx = ui.ctx().clone();
                let mut y = at.min.y;
                if let Some((p, here)) = self.notice.clone() {
                    let id = ui.scope_id().with("monitor-notice");
                    let shown = egui::Area::new(id)
                        .order(egui::Order::Foreground)
                        .fixed_pos(egui::pos2(at.min.x, y))
                        .show(&ctx, |ui| {
                            ui.set_width(at.width());
                            crate::box_popup::inline(ui, chrome, p, &here, k)
                        });
                    self.notice_act = shown.inner;
                    self.notice_drawn = true;
                    y = shown.response.rect.max.y + 8.0 * k;
                }
                if let Some(why) = held_line {
                    let id = ui.scope_id().with("monitor-no-data");
                    egui::Area::new(id)
                        .order(egui::Order::Foreground)
                        .fixed_pos(egui::pos2(at.min.x, y))
                        .show(&ctx, |ui| {
                            ui.set_width(at.width());
                            monitor_view::no_data_line(ui, &why, k, chrome);
                        });
                }
                // Gone once its first line (the level word) has scrolled away.
                self.verdict_gone = top_level && scrolled.inner_rect.top() - start > verdict_at + 24.0 * k;
            });
    }

    /// The picker over the tiles: devices first, a click opens one, a
    /// click on a point watches it.
    fn signals_ui(
        &mut self,
        ui: &mut egui::Ui,
        chrome: &mut Chrome,
        rows: &[crate::remote::SignalRow],
        map: &str,
    ) {
        let groups = crate::signal_picker::signal_groups(rows, map);
        let watched = self.watched.clone();
        // Nothing watched yet: say what to do, and open the first device
        // that has points so they are on screen without a click. Once, so
        // a fold afterwards stays folded.
        if watched.is_empty() && !groups.is_empty() {
            let t = theme(ui);
            let r = ui.add(
                egui::Label::new(
                    egui::RichText::new("Pick a device to choose what to watch.")
                        .size(crate::theme::BODY)
                        .color(t.muted),
                )
                .wrap(),
            );
            chrome.hit("monitor pick hint", r.rect);
        }
        if !self.picker.seeded
            && let Some((g, _)) = groups.iter().find(|(_, names)| !names.is_empty())
        {
            self.picker.seeded = true;
            if watched.is_empty() {
                self.picker.open.insert(g.clone());
            }
        }
        let flip = self.picker.ui(
            ui,
            chrome,
            "monitor",
            &groups,
            &|n| watched.iter().any(|w| w == n),
            "Open a device, then click the points to show below. Others stay hidden. Kept until you leave the page.",
        );
        if let Some(n) = flip {
            match self.watched.iter().position(|w| *w == n) {
                Some(k) => {
                    self.watched.remove(k);
                }
                None => self.watched.push(n),
            }
        }
    }

    /// One tile of the points picked, with their values.
    fn watched_group(&self, rows: &[crate::remote::SignalRow], trouble: Option<&str>) -> Option<Group> {
        let lamps: Vec<Lamp> = self
            .watched
            .iter()
            .filter_map(|n| rows.iter().find(|r| r.name == *n))
            .map(|r| Lamp {
                name: r.name.clone(),
                path: r.name.clone(),
                value: r.value,
            })
            .collect();
        if lamps.is_empty() {
            return None;
        }
        Some(Group {
            program: "Watched".into(),
            tiles: vec![Tile {
                key: "watched signals".into(),
                title: "Watched signals".into(),
                sub: format!("{} picked", lamps.len()),
                kind: TileKind::Outputs,
                lamps,
                stale: trouble.map(|t| format!("stale · {t}")),
                into: None,
                lines: Vec::new(),
            }],
            note: None,
        })
    }

    /// The toolbar: the crumbs (the way up from an instance) on the left,
    /// the transport in one framed group and an engineer's "Scan detail"
    /// toggle on the right (stacked under the crumbs on a phone), then the
    /// red alarm of a Stop that is not confirmed. The page cannot be
    /// trusted banner is the verdict's now (`monitor_view::verdict`).
    fn top(
        &mut self,
        ui: &mut egui::Ui,
        k: f32,
        chrome: &mut Chrome,
        engineer: bool,
        transport: Option<Transport>,
    ) {
        let mut go: Option<Option<(String, String)>> = None;
        let crumbs = self.crumbs();
        let t = theme(ui);
        let narrow = ui.available_width() < NARROW;
        let size = 16.0 * k;
        let mut crumb_row = |ui: &mut egui::Ui, chrome: &mut Chrome| {
            for (i, (text, to)) in crumbs.iter().enumerate() {
                if i > 0 {
                    ui.label(egui::RichText::new("›").size(size).color(t.muted));
                }
                let last = i + 1 == crumbs.len();
                let rt = egui::RichText::new(text).size(size * 1.15);
                // The crumb you are on is the accent; at the top, where it
                // is the only one, it is a plain title and no link.
                let rt = if last && crumbs.len() > 1 {
                    rt.strong().color(t.accent)
                } else {
                    rt.color(t.fg)
                };
                let r = ui
                    .add(
                        egui::Button::new(rt)
                            .frame(false)
                            .min_size(Vec2::new(0.0, TAP * k)),
                    )
                    .tip(if last {
                        "The level shown now."
                    } else {
                        "Goes back to this level."
                    });
                chrome.hit(format!("monitor crumb {i}"), r.rect);
                if r.clicked() && !last {
                    go = Some(to.clone());
                }
            }
        };
        let controls = |this: &mut Self, ui: &mut egui::Ui, chrome: &mut Chrome| {
            if let Some(tr) = transport {
                egui::Frame::new()
                    .fill(t.panel)
                    .stroke(Stroke::new(1.0, t.rule))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| this.transport(ui, tr, chrome));
                    });
            }
            if engineer {
                let scan = ui
                    .add(
                        egui::Button::selectable(chrome.scan, egui::RichText::new("Scan detail").size(size))
                            .min_size(Vec2::new(TAP * 2.5 * k, TAP * k)),
                    )
                    .on_hover_text(
                        "the scan period and count, scan time, jitter and overruns on the Scan card (kept in this browser)",
                    );
                chrome.hit("monitor scan", scan.rect);
                if scan.clicked() {
                    chrome.scan = !chrome.scan;
                }
            }
        };
        if narrow {
            ui.horizontal_wrapped(|ui| crumb_row(ui, chrome));
            ui.horizontal_wrapped(|ui| controls(self, ui, chrome));
        } else {
            ui.horizontal(|ui| {
                crumb_row(ui, chrome);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Right to left: the toggle is the rightmost, so it is
                    // laid first; the group sits left of it.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        controls(self, ui, chrome);
                    });
                });
            });
        }
        if let Some(to) = go {
            self.at = to;
        }
        if !self.alarm.is_empty() {
            let size = (16.0 * k).max(crate::theme::MIN_TEXT);
            let mut checked = Vec::new();
            let r = egui::Frame::new()
                .fill(RED)
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width());
                    for (i, l) in self.alarm.iter().enumerate() {
                        let t = egui::RichText::new(l).size(size).color(WHITE);
                        ui.add(egui::Label::new(if i == 0 { t.strong() } else { t }).wrap());
                        if let Some(n) = self.alarm_gone.iter().find(|n| crate::stop_watch::gone_line(n) == *l)
                            && engineer
                        {
                            let b = ui.button("Checked at the machine").tip(
                                "You looked at the machine and know how it stands. This line goes away; nothing is sent.",
                            );
                            checked.push((format!("stop alarm checked {n}"), b.rect));
                            if b.clicked() {
                                self.alarm_checked = Some(n.clone());
                            }
                        }
                    }
                });
            for (id, rect) in checked {
                chrome.hit(&id, rect);
            }
            chrome.hit("stop alarm", r.response.rect);
        }
    }

    /// The box modules the transport acts on: the program shown, or every
    /// module at the top level.
    #[must_use]
    pub fn targets(&self, modules: &[crate::remote::ModuleRow]) -> Vec<String> {
        match &self.at {
            Some((program, _)) => modules
                .iter()
                .filter(|m| m.name == *program)
                .map(|m| m.name.clone())
                .collect(),
            None => modules.iter().map(|m| m.name.clone()).collect(),
        }
    }

    /// The transport, the Editor's glyphs under the same keys (`run`,
    /// `step`, `restart`), so the hotkeys' tests and the page's behave
    /// alike on either screen. A box has no step.
    fn transport(&mut self, ui: &mut egui::Ui, t: Transport, chrome: &mut Chrome) {
        if t.on_box {
            let (stop_tip, stop_face, run_face, restart_tip) = face_tips(self.node);
            let (icon, tip) = if t.state == crate::playground::RunState::Running {
                (glyphs::Icon::Stop, stop_face)
            } else {
                (glyphs::Icon::Run, run_face)
            };
            let items = [
                ("run", icon, t.built, tip, Action::RunStop),
                ("stop", glyphs::Icon::Stop, t.built, stop_tip, Action::Stop),
                (
                    "restart",
                    glyphs::Icon::Restart,
                    t.built,
                    restart_tip,
                    Action::Restart,
                ),
            ];
            for (key, icon, enabled, tip, act) in items {
                let r = if key == "stop" {
                    glyphs::button_keyed(ui, icon, enabled, false, tip, None)
                } else {
                    glyphs::button(ui, icon, enabled, false, tip)
                };
                chrome.hit(key, r.rect);
                if key != "restart" && enabled && glyphs::pressed(ui, &r) {
                    self.pressed.push(key);
                }
                if r.clicked() && key != "stop" {
                    self.wish = Some(Wish::Act(act));
                }
            }
            return;
        }
        let (icon, tip) = if !t.built {
            (
                glyphs::Icon::Run,
                "Run (Ctrl+Enter): the program does not compile yet.",
            )
        } else if t.state == crate::playground::RunState::Running {
            (
                glyphs::Icon::Pause,
                "Pause (Ctrl+Enter): the program holds where it is, every value kept.",
            )
        } else {
            (glyphs::Icon::Run, "Run (Ctrl+Enter)")
        };
        let items = [
            ("run", icon, t.built, tip, Action::RunStop),
            (
                "stop",
                glyphs::Icon::Stop,
                t.built && t.state != crate::playground::RunState::Stopped,
                "Stop (Shift+F8): ends the run. Every value goes back to its initial one, the outputs go off and the clock to zero.",
                Action::Stop,
            ),
            (
                "step",
                glyphs::Icon::Step,
                t.built && t.state != crate::playground::RunState::Running,
                "Step to the next change (F8): scans until a value changes or the program takes another path.",
                Action::Step,
            ),
            (
                "restart",
                glyphs::Icon::Restart,
                t.built,
                "Restart: initial values, clock to zero",
                Action::Restart,
            ),
        ];
        for (key, icon, enabled, tip, act) in items {
            let r = glyphs::button(ui, icon, enabled, false, tip);
            chrome.hit(key, r.rect);
            if r.clicked() {
                self.wish = Some(Wish::Act(act));
            }
        }
    }

    /// Tiles in as many columns as fit, each a finger's width or more.
    fn grid(&mut self, ui: &mut egui::Ui, tiles: &[Tile], k: f32, chrome: &mut Chrome) {
        let gap = 12.0 * k;
        let width = ui.available_width();
        let min = (260.0 * k).min(width);
        // No more columns than tiles: two tiles on a wide screen take the
        // width between them, each up to twice the least width, where a
        // four-column grid left half the screen empty.
        let cols = (((width + gap) / (min + gap)).floor() as usize).clamp(1, tiles.len().max(1));
        let w = (width - gap * (cols - 1) as f32) / cols as f32;
        let w = if tiles.len() > cols { w.min(min * 2.0) } else { w };
        for row in tiles.chunks(cols) {
            let laid: Vec<Laid> = row.iter().map(|t| layout_tile(ui, t, k, w)).collect();
            let h = laid.iter().map(|l| l.height).fold(TAP * 2.0 * k, f32::max);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
            for (i, t) in row.iter().enumerate() {
                let x = rect.min.x + i as f32 * (w + gap);
                let r = Rect::from_min_size(Pos2::new(x, rect.min.y), Vec2::new(w, h));
                let resp = ui.interact(r, ui.scope_id().with(&t.key), Sense::click());
                chrome.hit(t.key.clone(), r);
                let lines = draw_tile(ui, r, t, k, resp.hovered() && t.into.is_some(), &laid[i]);
                for (line, lr) in t.lines.iter().zip(lines) {
                    chrome.hit(line.key.clone(), lr);
                    let _ = ui
                        .interact(lr, ui.scope_id().with(&line.key), Sense::hover())
                        .on_hover_text(&line.tip);
                }
                if resp.clicked()
                    && let Some(to) = &t.into
                {
                    self.at = Some(to.clone());
                }
            }
            ui.add_space(gap);
        }
    }
}

/// A load line's height, before scaling.
const LINE_H: f32 = 24.0;

/// One thing a tile draws, placed from the tile's top-left corner.
enum Piece {
    Text(Pos2, Arc<Galley>),
    /// A lamp's dot: centre, radius; filled, or (stale) a ring.
    Dot(Pos2, f32, Option<Color32>),
    /// The soft disc a lit lamp sits on: centre, radius, colour.
    Halo(Pos2, f32, Color32),
}

/// A tile laid out for a width: what it draws, where its load lines went,
/// and how tall it came out. The height follows the text (a fault message
/// wraps to the tile, a long name is elided), so no text is cut off by the
/// tile's edge.
pub struct Laid {
    pieces: Vec<Piece>,
    spots: Vec<Rect>,
    pub height: f32,
    y: f32,
    pad: f32,
    inner: f32,
}

impl Laid {
    /// `text` wrapped to the tile's inner width at the cursor, which moves
    /// down by the text's height, or by `step` where that is more.
    fn wrapped(&mut self, ui: &egui::Ui, text: &str, style: (FontId, Color32), step: f32) -> Rect {
        let mut job = LayoutJob::simple(text.to_string(), style.0, style.1, self.inner);
        job.wrap.break_anywhere = true;
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        let at = Pos2::new(self.pad, self.y);
        let high = galley.size().y.max(step);
        self.y += high;
        self.pieces.push(Piece::Text(at, galley));
        Rect::from_min_size(at, Vec2::new(self.inner, high))
    }

    /// The boxes of the text pieces (tests: none may overlap or leave the
    /// tile).
    #[cfg(test)]
    pub fn text_boxes(&self) -> Vec<Rect> {
        self.pieces
            .iter()
            .filter_map(|p| match p {
                Piece::Text(at, g) => Some(Rect::from_min_size(*at, g.size())),
                Piece::Dot(..) | Piece::Halo(..) => None,
            })
            .collect()
    }
}

/// `text` on one row at most `wrap` wide, ending in an ellipsis where it
/// does not fit.
fn elided(ui: &egui::Ui, text: &str, font: FontId, color: Color32, wrap: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_string(), font, color, wrap.max(1.0));
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Lays `t` out in a tile `w` wide at scale `k`.
pub fn layout_tile(ui: &egui::Ui, t: &Tile, k: f32, w: f32) -> Laid {
    let th = theme(ui);
    let stale = t.stale.is_some();
    let ink = if stale { th.muted } else { th.fg };
    let pad = 14.0 * k;
    let mut l = Laid {
        pieces: Vec::new(),
        spots: Vec::new(),
        height: 0.0,
        y: pad,
        pad,
        inner: (w - 2.0 * pad).max(1.0),
    };
    let title = if t.into.is_some() {
        format!("{} ›", t.title)
    } else {
        t.title.clone()
    };
    l.wrapped(ui, &title, (FontId::proportional(24.0 * k), ink), 30.0 * k);
    let small = (14.0 * k).max(crate::theme::MIN_TEXT);
    l.wrapped(ui, &t.sub, (FontId::proportional(small), th.muted), 26.0 * k);
    match &t.kind {
        TileKind::Status(run) => {
            let (word, color) = match run {
                Run::Running => ("RUNNING", crate::theme::theme(ui).ink(GREEN)),
                Run::Faulted(_) => ("FAULTED", crate::theme::theme(ui).ink(RED)),
                Run::Held => ("HELD", th.accent),
                Run::Stopped(_) => ("STOPPED", th.muted),
                Run::Starting => ("STARTING", th.muted),
            };
            let color = if stale { th.muted } else { color };
            l.wrapped(ui, word, (FontId::proportional(30.0 * k), color), 40.0 * k);
            if let Run::Stopped(Some(by)) = run {
                let text = format!("not scanning · by {by}");
                l.wrapped(ui, &text, (FontId::proportional(small), ink), 22.0 * k);
            }
            if let Run::Faulted(f) = run {
                l.wrapped(ui, f, (FontId::proportional(small), ink), 22.0 * k);
            }
            for line in &t.lines {
                let color = if stale {
                    th.muted
                } else if line.warn {
                    th.accent
                } else {
                    ink
                };
                let font = FontId::proportional((15.0 * k).max(crate::theme::MIN_TEXT));
                let spot = l.wrapped(ui, &line.text, (font, color), LINE_H * k);
                l.spots.push(spot);
            }
        }
        TileKind::Outputs | TileKind::Instance => {
            if t.lamps.is_empty() {
                let font = FontId::proportional((16.0 * k).max(crate::theme::MIN_TEXT));
                l.wrapped(ui, "no outputs", (font, th.muted), 30.0 * k);
            }
            for lamp in &t.lamps {
                let mid = l.y + 12.0 * k;
                let rad = 9.0 * k;
                let (dot, value) = match lamp.value {
                    Some(Value::Bool(on)) => (Some(on), None),
                    v => (None, Some(crate::st_view::show(v))),
                };
                match dot {
                    // Lit on a soft disc when on, dimmed when off, as a lamp
                    // in the I/O tab is (Nick, 2026-11-27).
                    Some(on) if !stale => {
                        let at = Pos2::new(pad + rad, mid);
                        if on {
                            l.pieces
                                .push(Piece::Halo(at, rad * 1.6, GREEN.gamma_multiply(0.18)));
                        }
                        l.pieces.push(Piece::Dot(
                            at,
                            rad,
                            Some(if on { GREEN } else { RED.gamma_multiply(0.35) }),
                        ));
                    }
                    Some(_) => l.pieces.push(Piece::Dot(Pos2::new(pad + rad, mid), rad, None)),
                    None => {}
                }
                let x = if dot.is_some() || value.is_none() {
                    pad + rad * 2.0 + 10.0 * k
                } else {
                    pad
                };
                let size = (18.0 * k).max(crate::theme::MIN_TEXT);
                // A lamp says ON or OFF in words too, never by colour alone.
                let value = match (lamp.value, value) {
                    (Some(Value::Bool(on)), _) => Some(
                        if stale {
                            "no data"
                        } else if on {
                            "ON"
                        } else {
                            "OFF"
                        }
                        .to_string(),
                    ),
                    (_, v) => v,
                };
                let word = matches!(lamp.value, Some(Value::Bool(_)));
                // The value keeps its room (at most half the row); the
                // name gets what is left and is elided to it.
                let value = value.map(|v| {
                    let color = if stale || word { th.muted } else { th.accent };
                    let font = if word {
                        FontId::proportional((15.0 * k).max(crate::theme::MIN_TEXT))
                    } else {
                        FontId::monospace(size)
                    };
                    elided(ui, &v, font, color, l.inner * 0.5)
                });
                let gap = if value.is_some() { 10.0 * k } else { 0.0 };
                let room = w - pad - x - value.as_ref().map_or(0.0, |g| g.size().x) - gap;
                let name = elided(ui, &lamp.name, FontId::proportional(size), ink, room);
                l.pieces
                    .push(Piece::Text(Pos2::new(x, mid - name.size().y / 2.0), name));
                if let Some(g) = value {
                    let at = Pos2::new(w - pad - g.size().x, mid - g.size().y / 2.0);
                    l.pieces.push(Piece::Text(at, g));
                }
                l.y += 30.0 * k;
            }
        }
    }
    if let Some(s) = &t.stale {
        l.y += 4.0 * k;
        let font = FontId::proportional((15.0 * k).max(crate::theme::MIN_TEXT));
        l.wrapped(ui, s, (font, th.muted), 22.0 * k);
    }
    l.height = (l.y + pad).max(TAP * 2.0 * k);
    l
}

/// Draws `t`, laid out as `laid`, in `r`; returns where each of its
/// [`Line`]s went.
fn draw_tile(ui: &egui::Ui, r: Rect, t: &Tile, k: f32, hot: bool, laid: &Laid) -> Vec<Rect> {
    let p = ui.painter_at(r);
    let th = theme(ui);
    // A stale tile sinks halfway back into the page.
    let fill = if t.stale.is_some() {
        th.panel.gamma_multiply(0.5)
    } else {
        th.panel
    };
    let edge = if hot { YELLOW } else { th.rule };
    p.rect(
        r,
        CornerRadius::same(8),
        fill,
        Stroke::new(1.5 * k, edge),
        StrokeKind::Inside,
    );
    for piece in &laid.pieces {
        match piece {
            Piece::Text(at, g) => {
                p.galley(r.min + at.to_vec2(), g.clone(), th.fg);
            }
            Piece::Dot(c, rad, Some(fill)) | Piece::Halo(c, rad, fill) => {
                p.circle_filled(r.min + c.to_vec2(), *rad, *fill);
            }
            Piece::Dot(c, rad, None) => {
                p.circle_stroke(r.min + c.to_vec2(), *rad, Stroke::new(1.5 * k, th.muted));
            }
        }
    }
    laid.spots.iter().map(|s| s.translate(r.min.to_vec2())).collect()
}
