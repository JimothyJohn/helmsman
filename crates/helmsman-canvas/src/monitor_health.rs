//! The Monitor's first answer: is everything OK, and if not, why (Nick,
//! 2026-12-05: "just fix it so that it looks professional,
//! well-organized/thought-out, and something that's designed to be
//! helpful for the layman that just wants to know if everything is ok and
//! if not why").
//!
//! [`health`] is pure: it reads a [`Feed`] and what the page knows about a
//! stop it sent, and returns one verdict, a list of issues (what happened
//! in plain words, and what to check) and the summary cards. Nothing
//! here draws or writes. The andon rule stands: data that is not current
//! is never "all good".

use crate::monitor::{Feed, Fresh, OVERRUN_RECENT, Program, Run, age_text, load_lines};
use crate::remote::SignalRow;
use std::fmt::Write;

/// How well things stand, worst last in [`Level::rank`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Good,
    Attention,
    Problem,
    /// Nothing current to judge by: grey, never green.
    NoData,
}

impl Level {
    /// The word on the verdict.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Good => "All good",
            Self::Attention => "Needs attention",
            Self::Problem => "Problem",
            Self::NoData => "No data",
        }
    }

    /// The short word on a summary card.
    #[must_use]
    pub const fn short(self) -> &'static str {
        match self {
            Self::Good => "OK",
            Self::Attention => "Check",
            Self::Problem => "Problem",
            Self::NoData => "No data",
        }
    }

    /// Sort key for the issues: problems first.
    const fn rank(self) -> u8 {
        match self {
            Self::Problem => 0,
            Self::NoData => 1,
            Self::Attention => 2,
            Self::Good => 3,
        }
    }
}

/// One thing that is not right.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub level: Level,
    /// What happened, in plain words.
    pub what: String,
    /// What to check, in plain words.
    pub check: String,
}

/// A device as the box's link to it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    Connected,
    Slow,
    NotAnswering,
    /// The controller is restarting it for its configuration, on purpose.
    Restarting,
    /// Not known yet.
    Checking,
}

impl DeviceState {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Connected => "Connected",
            Self::Slow => "Slow",
            Self::NotAnswering => "Not answering",
            Self::Restarting => "Restarting",
            Self::Checking => "Checking",
        }
    }
}

/// One device in the Monitor's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    pub state: DeviceState,
    pub error: Option<String>,
    pub address: Option<String>,
}

/// Which summary card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    Programs,
    Devices,
    Signals,
    Scan,
}

impl CardKind {
    /// The hit key's tail: `monitor card programs`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Programs => "programs",
            Self::Devices => "devices",
            Self::Signals => "signals",
            Self::Scan => "scan",
        }
    }

    /// About the longest thing the card says with values: its height is
    /// kept before they come, so the page does not grow under a finger.
    #[must_use]
    pub const fn value_room(self) -> &'static str {
        match self {
            Self::Programs => "2 of 3 running",
            Self::Devices => "2 of 3 connected",
            Self::Signals => "none set by hand",
            Self::Scan => "ran late 59 s ago",
        }
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Programs => "Programs",
            Self::Devices => "Devices",
            Self::Signals => "Signals",
            Self::Scan => "Scan",
        }
    }
}

/// One summary card: a lamp and a word, one line of fact, and a tooltip
/// with the detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub kind: CardKind,
    /// `None`: neutral (a simulation has no machine to judge).
    pub level: Option<Level>,
    /// The lamp's word.
    pub word: String,
    /// "2 of 2 running".
    pub value: String,
    /// A muted line under it (the scan numbers, with "Scan detail" on).
    pub detail: String,
    pub tip: String,
}

/// The verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub level: Level,
    pub headline: String,
    /// "2 programs running · 3 devices connected · updated just now".
    pub sub: String,
    /// The longest the sub line will read with its counts and the age,
    /// for the room it is kept (the first values add them).
    pub sub_room: String,
    /// Worst first.
    pub issues: Vec<Issue>,
    /// What the controller reported for an issue, keyed by the issue's `what`: shown on hover only.
    pub causes: Vec<(String, String)>,
    pub cards: Vec<Card>,
    /// The page runs a simulation: no machine is connected.
    pub simulated: bool,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "a, b, c and 2 more".
fn list(names: &[String]) -> String {
    const SHOWN: usize = 4;
    if names.len() <= SHOWN {
        names.join(", ")
    } else {
        format!("{} and {} more", names[..SHOWN].join(", "), names.len() - SHOWN)
    }
}

/// `trouble` (the box link's own words) as an issue.
fn link_issue(t: &str) -> Issue {
    let network = "Make sure the controller has power and its network cable, and that this computer is on the same network.";
    let (what, check) = if t == "controller unreachable" {
        (
            "The page cannot reach the controller.".to_string(),
            network.to_string(),
        )
    } else if t.starts_with("lost the controller") {
        (
            "The connection to the controller was lost. The page keeps trying.".to_string(),
            network.to_string(),
        )
    } else if t == "connecting to the controller" {
        (
            "The page is connecting to the controller.".to_string(),
            "This takes a few seconds. If it stays, make sure the controller has power and its network cable."
                .to_string(),
        )
    } else if t == "waiting for the controller" {
        (
            "The controller has not sent its first data yet.".to_string(),
            "This takes a few seconds. If it stays, make sure the controller has power and its network cable."
                .to_string(),
        )
    } else if t.starts_with("sign in") {
        (
            "Sign in to watch this controller.".to_string(),
            "Use the sign-in at the top right of the page.".to_string(),
        )
    } else if let Some(age) = t.strip_prefix("no data from the controller for ") {
        (
            format!("No new data from the controller for {age}."),
            network.to_string(),
        )
    } else {
        let mut c = t.chars();
        let first = c
            .next()
            .map(|f| f.to_uppercase().collect::<String>())
            .unwrap_or_default();
        (format!("{first}{}.", c.as_str()), network.to_string())
    };
    Issue {
        level: Level::NoData,
        what,
        check,
    }
}

fn program_issues(
    p: &Program<'_>,
    unconfirmed: &[String],
    sim: bool,
    out: &mut Vec<Issue>,
    causes: &mut Vec<(String, String)>,
) {
    let name = &p.name;
    match &p.run {
        Run::Faulted(f) => {
            let what = format!("{name} stopped on a fault. Its outputs are not being updated.");
            if !f.is_empty() {
                causes.push((what.clone(), f.clone()));
            }
            out.push(Issue {
                level: Level::Problem,
                what,
                check: "Fix the cause, then restart the program. The Log below has the details.".into(),
            });
        }
        Run::Stopped(_) if unconfirmed.contains(name) => {}
        Run::Stopped(by) => out.push(Issue {
            level: Level::Attention,
            what: match by {
                Some(by) => format!("{name} is stopped, by {by}. Its outputs are not being updated."),
                None => format!("{name} is stopped. Its outputs are not being updated."),
            },
            check: if sim {
                "Press Run to start it again.".into()
            } else {
                "If this was not meant, run it again from the Editor.".into()
            },
        }),
        Run::Held => out.push(Issue {
            level: Level::Attention,
            what: format!("{name} is held and is not running its scans right now."),
            check: "Run it again when you are ready.".into(),
        }),
        Run::Starting => out.push(Issue {
            level: Level::Attention,
            what: format!("{name} is starting."),
            check: "This takes a few seconds. If it stays, look at the Log below.".into(),
        }),
        Run::Running => {
            if let Fresh::Stale { age, .. } = &p.fresh {
                out.push(Issue {
                    level: Level::NoData,
                    what: match age {
                        Some(a) => format!("No new data from {name} for {}.", age_text(*a)),
                        None => format!("{name} has not sent any data yet."),
                    },
                    check: STALE_CHECK.into(),
                });
            }
        }
    }
    if let Some(ago) = p
        .load
        .and_then(|l| l.overrun_ago)
        .filter(|&a| a <= OVERRUN_RECENT)
    {
        out.push(late_issue(name, ago));
    }
}

const STALE_CHECK: &str = "Make sure the controller is running the program and that its network is up.";

/// The issues whose rows the verdict keeps room for, the tallest ones
/// that come and go with the data: a program with nothing sent yet, and
/// a late scan. The Controls under the verdict then stay put as these
/// come and go.
#[must_use]
pub fn kept_room() -> Vec<Issue> {
    vec![
        Issue {
            level: Level::NoData,
            what: "The program has not sent any data yet.".into(),
            check: STALE_CHECK.into(),
        },
        late_issue("The program", 59.0),
    ]
}

/// The late-scan line for a scan that ran late `ago` s back.
#[must_use]
pub fn late_issue(name: &str, ago: f64) -> Issue {
    Issue {
        level: Level::Attention,
        what: format!(
            "{name} ran late {}: a scan started after its deadline.",
            if ago < 1.0 {
                "just now".to_string()
            } else {
                format!("{} ago", age_text(ago))
            }
        ),
        check: "Once is harmless. If it keeps happening, the controller has too much to do.".into(),
    }
}

fn device_issues(devices: &[Device], out: &mut Vec<Issue>, causes: &mut Vec<(String, String)>) {
    for d in devices {
        match d.state {
            DeviceState::NotAnswering => {
                let why = d.error.as_deref().filter(|e| !e.is_empty());
                let at = d
                    .address
                    .as_ref()
                    .map_or_else(String::new, |a| format!(", and that it can be reached at {a}"));
                if let Some(e) = why {
                    causes.push((format!("{} is not answering.", d.name), e.to_string()));
                }
                out.push(Issue {
                    level: Level::Problem,
                    what: format!("{} is not answering.", d.name),
                    check: format!("Make sure the device has power and its network cable{at}."),
                });
            }
            DeviceState::Slow => out.push(Issue {
                level: Level::Attention,
                what: format!("{} is answering slowly.", d.name),
                check: "If it stays slow, look at its network cable and at what else is on that network."
                    .into(),
            }),
            DeviceState::Restarting => out.push(Issue {
                level: Level::Attention,
                what: format!("{} is restarting to take its new configuration.", d.name),
                check: "This can take up to two minutes, and the controller connects to it again by itself."
                    .into(),
            }),
            DeviceState::Checking => out.push(Issue {
                level: Level::Attention,
                what: format!("{} has not reported yet.", d.name),
                check: "The controller is still connecting to it. If this stays, make sure the device \
                        has power and its network cable."
                    .into(),
            }),
            DeviceState::Connected => {}
        }
    }
}

/// The signals set by hand and the ones with no reading.
fn signal_lists(rows: &[SignalRow]) -> (Vec<String>, Vec<String>) {
    let forced = rows.iter().filter(|r| r.forced).map(|r| r.name.clone()).collect();
    let missing = rows
        .iter()
        .filter(|r| r.quality == "missing")
        .map(|r| r.name.clone())
        .collect();
    (forced, missing)
}

/// The verdict for what `feed` shows now (page time `now`, s).
/// `unconfirmed`: programs a Stop was sent to that the machine has not
/// said it stopped; `alarm`: the lines of the red alarm, which can name
/// a program the list no longer has. `detail`: the engineer's "Scan
/// detail" is on, so the Scan card carries its numbers.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn health(feed: &dyn Feed, now: f64, unconfirmed: &[String], alarm: &[String], detail: bool) -> Health {
    let programs = feed.programs(now);
    let trouble = feed.trouble(now);
    let sim = feed.simulated();
    let devices = feed.devices();
    let signals = feed.signals();
    let mut issues = Vec::new();
    let mut causes: Vec<(String, String)> = Vec::new();
    let link_down = trouble.is_some();

    if let Some(t) = &trouble {
        issues.push(link_issue(t));
    } else {
        for p in &programs {
            program_issues(p, unconfirmed, sim, &mut issues, &mut causes);
        }
        device_issues(&devices, &mut issues, &mut causes);
        if let Some(rows) = signals {
            let (forced, missing) = signal_lists(rows);
            if !forced.is_empty() {
                issues.push(Issue {
                    level: Level::Attention,
                    what: format!(
                        "{} set by hand: {}. The program does not drive {} until {} released.",
                        plural(forced.len(), "signal is", "signals are"),
                        list(&forced),
                        if forced.len() == 1 { "it" } else { "them" },
                        if forced.len() == 1 { "it is" } else { "they are" },
                    ),
                    check: "Release them in the I/O tab if that was not meant.".into(),
                });
            }
            if !missing.is_empty() {
                issues.push(Issue {
                    level: Level::Attention,
                    what: format!(
                        "No reading from {}: {}.",
                        plural(missing.len(), "signal", "signals"),
                        list(&missing)
                    ),
                    check: "Look at the device that provides them: its power, its cable and its address."
                        .into(),
                });
            }
        }
    }
    // A stop that went unanswered is known to the page whatever the link says.
    if !unconfirmed.is_empty() {
        issues.push(Issue {
            level: Level::Problem,
            what: format!(
                "The stop sent to {} is not confirmed: the machine has not answered it.",
                list(unconfirmed)
            ),
            check: "Use the machine's own stop and look at how it stands.".into(),
        });
    } else if !alarm.is_empty() {
        issues.push(Issue {
            level: Level::Problem,
            what: "A stop that was sent is not confirmed: the machine has not answered it.".into(),
            check: "Use the machine's own stop and look at how it stands.".into(),
        });
    }
    issues.sort_by_key(|i| i.level.rank());

    let problems = issues.iter().filter(|i| i.level == Level::Problem).count();
    let attention = issues.iter().filter(|i| i.level == Level::Attention).count();
    let level = if problems > 0 {
        Level::Problem
    } else if link_down || issues.iter().any(|i| i.level == Level::NoData) || programs.is_empty() {
        Level::NoData
    } else if attention > 0 {
        Level::Attention
    } else {
        Level::Good
    };
    let headline = match level {
        Level::Good => "Everything is running normally".to_string(),
        Level::Attention => format!("{} a look", plural(attention, "thing needs", "things need")),
        Level::Problem => format!("{} fixing", plural(problems, "problem needs", "problems need")),
        Level::NoData if programs.is_empty() && !link_down => "No program is running".to_string(),
        Level::NoData => "The page has no current data".to_string(),
    };

    // The cards.
    let running = programs
        .iter()
        .filter(|p| p.run == Run::Running && matches!(p.fresh, Fresh::Live))
        .count();
    // Running, as far as the page last heard, with no current data.
    let unknown = programs
        .iter()
        .filter(|p| p.run == Run::Running && !matches!(p.fresh, Fresh::Live))
        .count();
    let connected = devices
        .iter()
        .filter(|d| d.state == DeviceState::Connected)
        .count();
    let mut cards = Vec::new();

    // Programs.
    {
        let worst = if link_down {
            Level::NoData
        } else if programs.iter().any(|p| matches!(p.run, Run::Faulted(_))) || !unconfirmed.is_empty() {
            Level::Problem
        } else if programs
            .iter()
            .any(|p| p.run == Run::Running && !matches!(p.fresh, Fresh::Live))
        {
            Level::NoData
        } else if running < programs.len() {
            Level::Attention
        } else if programs.is_empty() {
            Level::NoData
        } else {
            Level::Good
        };
        let tip = if programs.is_empty() {
            "No program is running.".to_string()
        } else {
            programs
                .iter()
                .map(|p| {
                    let s = match &p.run {
                        Run::Running if link_down || !matches!(p.fresh, Fresh::Live) => {
                            "no current data".to_string()
                        }
                        Run::Running => "running".into(),
                        Run::Faulted(f) if f.is_empty() => "faulted".into(),
                        Run::Faulted(f) => format!("faulted: {f}"),
                        Run::Held => "held".into(),
                        Run::Stopped(Some(by)) => format!("stopped, by {by}"),
                        Run::Stopped(None) => "stopped".into(),
                        Run::Starting => "starting".into(),
                    };
                    format!("{}: {s}", p.name)
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        cards.push(Card {
            kind: CardKind::Programs,
            level: Some(worst),
            word: worst.short().into(),
            value: if link_down || (unknown > 0 && unknown == programs.len()) {
                "No current data".into()
            } else if programs.is_empty() {
                "none running".into()
            } else {
                // A program with no current data is not counted as not
                // running: the page does not know.
                let known = programs.len() - unknown;
                let base = if running == known {
                    format!("{running} running")
                } else {
                    format!("{running} of {known} running")
                };
                if unknown > 0 {
                    format!("{base} · {unknown} no current data")
                } else {
                    base
                }
            },
            detail: String::new(),
            tip,
        });
    }

    // Devices.
    if sim {
        cards.push(Card {
            kind: CardKind::Devices,
            level: None,
            word: "Simulated".into(),
            value: "None connected".into(),
            detail: String::new(),
            tip: "This is a simulation in your browser. No device is connected.".into(),
        });
    } else {
        let worst = if link_down {
            Level::NoData
        } else if devices.iter().any(|d| d.state == DeviceState::NotAnswering) {
            Level::Problem
        } else if devices.iter().any(|d| d.state != DeviceState::Connected) {
            Level::Attention
        } else {
            Level::Good
        };
        let tip = if devices.is_empty() {
            "The controller has no devices set up.".to_string()
        } else {
            devices
                .iter()
                .map(|d| format!("{}: {}", d.name, d.state.word().to_lowercase()))
                .collect::<Vec<_>>()
                .join("\n")
        };
        cards.push(Card {
            kind: CardKind::Devices,
            level: if devices.is_empty() && !link_down {
                None
            } else {
                Some(worst)
            },
            word: if devices.is_empty() && !link_down {
                "None".into()
            } else {
                worst.short().into()
            },
            value: if link_down {
                "No current data".into()
            } else if devices.is_empty() {
                "no devices".into()
            } else {
                format!("{connected} of {} connected", devices.len())
            },
            detail: String::new(),
            tip,
        });
    }

    // Signals (a box only).
    if let Some(rows) = signals {
        let (forced, missing) = signal_lists(rows);
        let worst = if link_down {
            Level::NoData
        } else if forced.is_empty() && missing.is_empty() {
            Level::Good
        } else {
            Level::Attention
        };
        let mut tip = String::new();
        if !forced.is_empty() {
            let _ = write!(
                tip,
                "Set by hand: {}. The program does not drive them until they are released.",
                list(&forced)
            );
        }
        if !missing.is_empty() {
            if !tip.is_empty() {
                tip.push('\n');
            }
            let _ = write!(tip, "No reading: {}.", list(&missing));
        }
        if tip.is_empty() {
            tip = format!(
                "{} on the controller; none set by hand.",
                plural(rows.len(), "signal", "signals")
            );
        }
        cards.push(Card {
            kind: CardKind::Signals,
            level: Some(worst),
            word: worst.short().into(),
            value: if link_down {
                "No current data".into()
            } else if forced.is_empty() {
                "none set by hand".into()
            } else {
                format!("{} set by hand", forced.len())
            },
            detail: if missing.is_empty() || link_down {
                String::new()
            } else {
                format!("No reading from {}", plural(missing.len(), "signal", "signals"))
            },
            tip,
        });
    }

    // Scan.
    if sim {
        let period = programs.first().and_then(|p| p.period_ms);
        cards.push(Card {
            kind: CardKind::Scan,
            level: None,
            word: "Simulated".into(),
            value: period.map_or_else(|| "Simulated".into(), |ms| format!("every {ms} ms")),
            detail: String::new(),
            tip: "The simulation runs in the page on no real clock, so it has no scan times to show.".into(),
        });
    } else {
        let late: Option<f64> = programs
            .iter()
            .filter_map(|p| p.load.and_then(|l| l.overrun_ago))
            .filter(|&a| a <= OVERRUN_RECENT)
            .fold(None, |m: Option<f64>, a| Some(m.map_or(a, |m| m.min(a))));
        let worst = if link_down {
            Level::NoData
        } else if late.is_some() {
            Level::Attention
        } else {
            Level::Good
        };
        let mut lines = Vec::new();
        let mut shown = Vec::new();
        for p in &programs {
            for l in load_lines(p, detail) {
                lines.push(format!("{}: {}", p.name, l.text));
                shown.push(format!("{}: {}", p.name, l.text));
            }
        }
        let tip = if lines.is_empty() {
            "The controller has not measured the scans yet. A scan that starts after its deadline is an overrun; \
             once is harmless, and a repeat means the controller is too busy."
                .to_string()
        } else {
            format!(
                "{}\nAn overrun is a scan that started after its deadline. Once is harmless; if it repeats, the controller is too busy.",
                lines.join("\n")
            )
        };
        cards.push(Card {
            kind: CardKind::Scan,
            level: Some(worst),
            word: worst.short().into(),
            value: if link_down {
                "No current data".into()
            } else if let Some(a) = late {
                format!("ran late {} ago", age_text(a))
            } else {
                "on time".into()
            },
            detail: if detail && !link_down {
                shown.join(" · ")
            } else {
                String::new()
            },
            tip,
        });
    }

    // The line under the headline: only counts the page knows. Under No
    // data it knows none; a program with no current data is counted apart,
    // never as not running.
    let mut parts = Vec::new();
    let known = programs.len() - unknown;
    let counts = level != Level::NoData && !link_down;
    if counts && known > 0 {
        parts.push(if running == known {
            format!("{} running", plural(running, "program", "programs"))
        } else {
            format!("{running} of {} running", plural(known, "program", "programs"))
        });
    }
    if counts && unknown > 0 {
        parts.push(format!(
            "{} with no current data",
            plural(unknown, "program", "programs")
        ));
    }
    if counts && !sim && !devices.is_empty() {
        parts.push(if connected == devices.len() {
            format!("{} connected", plural(connected, "device", "devices"))
        } else {
            format!(
                "{connected} of {} connected",
                plural(devices.len(), "device", "devices")
            )
        });
    }
    if let Some(ago) = feed.updated_ago(now) {
        parts.push(if ago < 3.0 {
            "updated just now".to_string()
        } else {
            format!("updated {} ago", age_text(ago))
        });
    }

    let mut room = vec![plural(programs.len(), "program", "programs") + " running"];
    if !sim && !devices.is_empty() {
        room.push(format!(
            "{} connected",
            plural(devices.len(), "device", "devices")
        ));
    }
    room.push("updated just now".to_string());
    Health {
        level,
        headline,
        sub: parts.join(" · "),
        sub_room: room.join(" · "),
        issues,
        causes,
        cards,
        simulated: sim,
    }
}
