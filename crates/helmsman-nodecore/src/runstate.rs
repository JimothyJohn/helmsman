//! Whether the program runs, and what flash says about it: the one rule
//! both firmwares follow for Stop, a fault, Run, a deploy and every boot.
//!
//! No boot starts the program (Nick, 2026-11-30): after a power-on, a
//! planned restart, a crash or anything else, the stored program is loaded
//! and shown stopped until someone presses Run or deploys. The record's
//! flag ([`crate::program`]) says what the node was doing when it was
//! written: [`before_compile`] writes it down as stopped before a program
//! that was running is compiled again, so the node can say it restarted
//! unexpectedly and a later boot does not read "running" twice.
//!
//! `recorded` is what flash says: `Some(true)` stopped (or nothing stored),
//! `Some(false)` running, `None` not known (a record in doubt, a write
//! whose read-back failed). A planned restart goes ahead only on
//! `Some(true)` ([`may_restart`]).

use crate::program::Found;
use crate::restart::Cause;

/// The program's state now and what flash says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunState {
    /// The program does not run now.
    pub stopped: bool,
    /// What flash says: `Some(true)` stopped, `Some(false)` running,
    /// `None` not known.
    pub recorded: Option<bool>,
    /// The loaded program is the stored one.
    pub kept: bool,
}

/// What flash holds after a write, read back from both slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnFlash {
    /// The write returned without an error.
    pub ok: bool,
    /// What the slots say now ([`Found::recorded`]).
    pub recorded: Option<bool>,
    /// The loaded program is the stored one.
    pub kept: bool,
}

/// What happened to the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Stop,
    Fault,
    Run,
    Restart,
    /// A deploy that compiled and whose frame is on flash.
    DeployKept,
    /// A deploy that compiled and runs, but could not be stored.
    DeployNotKept,
    /// A deploy that did not compile: nothing changes.
    DeployRefused,
    /// The node restarts itself (a list save, a settings save, an update).
    SelfRestart,
}

/// What boot knows when it decides the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Boot {
    /// The stored program compiled and is loaded.
    pub loads: bool,
    /// The stored list parses and this board runs it.
    pub map_ok: bool,
    pub cause: Cause,
    /// What the record said before the boot wrote anything
    /// ([`Early::was_running`]).
    pub was_running: Option<bool>,
}

/// What boot does before it compiles the stored program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Early {
    /// Write the record as stopped now, before the compile.
    pub write: bool,
    /// What the record said: `Some(true)` running, `Some(false)` stopped
    /// or nothing stored, `None` not known.
    pub was_running: Option<bool>,
}

/// Why the program is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Someone pressed Stop.
    Asked,
    /// The program faulted.
    Fault,
    /// The node restarted while the program was running.
    UnexpectedRestart,
    /// The record says it was stopped.
    Recorded,
    /// The record was in doubt (one copy, or not the last two in a row).
    Doubt,
    /// The stored I/O list does not read, or this board cannot run it.
    Map,
    /// The stored program does not compile.
    NotLoaded,
    /// A start could not be written down, so it did not start.
    SaveFailed,
    /// There is no program.
    NoProgram,
}

impl Why {
    /// The word `GET /api/node` says.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Asked => "asked",
            Self::Fault => "fault",
            Self::UnexpectedRestart => "unexpected_restart",
            Self::Recorded => "recorded",
            Self::Doubt => "doubt",
            Self::Map => "map",
            Self::NotLoaded => "not_loaded",
            Self::SaveFailed => "save_failed",
            Self::NoProgram => "no_program",
        }
    }
}

/// Why the program is stopped, and whether flash says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    pub why: Why,
    /// Flash says stopped: a restart keeps it so.
    pub saved: bool,
}

/// What boot does before it compiles: a stored record that does not say
/// stopped is written as stopped first, so a crash in the compile, or any
/// later boot, finds it stopped. `cause` and `map_ok` change nothing
/// today (no boot starts the program); they are where an autostart rule
/// would look.
#[must_use]
pub fn before_compile(found: &Found, cause: Cause, map_ok: bool) -> Early {
    let _ = (cause, map_ok);
    Early {
        write: found.stored().is_some() && found.recorded() != Some(true),
        was_running: found.recorded().map(|stopped| !stopped),
    }
}

/// The state boot comes up in: always stopped. `found` is what the slots
/// say after [`before_compile`]'s write.
#[must_use]
pub fn at_boot(found: &Found, boot: Boot) -> RunState {
    RunState {
        stopped: true,
        recorded: found.recorded(),
        kept: boot.loads && found.stored().is_some_and(|s| !s.source.trim().is_empty()),
    }
}

/// Why a node that just booted is stopped.
#[must_use]
pub fn why_at_boot(found: &Found, boot: Boot) -> Why {
    let program = found.stored().is_some_and(|s| !s.source.trim().is_empty());
    if !boot.map_ok {
        Why::Map
    } else if !program {
        Why::NoProgram
    } else if !boot.loads {
        Why::NotLoaded
    } else {
        match boot.was_running {
            Some(true) => Why::UnexpectedRestart,
            Some(false) => Why::Recorded,
            None => Why::Doubt,
        }
    }
}

/// A planned restart may go ahead: flash says stopped, so it comes back
/// stopped.
#[must_use]
pub const fn may_restart(s: RunState) -> bool {
    matches!(s.recorded, Some(true))
}

/// The state after `event`, and the flag to write first (`Some(true)`
/// stopped, `Some(false)` running), if flash does not say it yet.
#[must_use]
pub fn next(s: RunState, event: Event) -> (RunState, Option<bool>) {
    // The state planned carries what flash will say once the write is
    // done; [`settle`] puts what it really says.
    let with = |s2: RunState, want: bool| {
        let write = (s.recorded != Some(want)).then_some(want);
        (
            RunState {
                recorded: Some(want),
                ..s2
            },
            write,
        )
    };
    match event {
        Event::Stop | Event::Fault => with(RunState { stopped: true, ..s }, true),
        // The program is held by the step machine's zeros, not here: a
        // restart only needs flash to say stopped first.
        Event::SelfRestart => with(s, true),
        Event::Run | Event::Restart => {
            // Not the stored program: the stored one stays recorded as
            // stopped, so nothing else is ever said to have run.
            with(RunState { stopped: false, ..s }, !s.kept)
        }
        Event::DeployKept => (
            RunState {
                stopped: false,
                kept: true,
                recorded: Some(false),
            },
            Some(false),
        ),
        Event::DeployNotKept => with(
            RunState {
                stopped: false,
                kept: false,
                ..s
            },
            true,
        ),
        Event::DeployRefused => (s, None),
    }
}

/// The state once a write made for `planned` (the state [`next`] gave)
/// is done and flash says `on_flash`. Only what flash says changes; a
/// Stop seen meanwhile wins (the state is `now`, stopped), and a start
/// goes ahead only when the write went and flash says what was planned,
/// of the program that was planned.
#[must_use]
pub fn settle(now: RunState, planned: RunState, stop_seen: bool, on_flash: OnFlash) -> RunState {
    let base = if stop_seen { now } else { planned };
    let known =
        on_flash.recorded.is_some() && on_flash.recorded == planned.recorded && on_flash.kept == planned.kept;
    let stopped = stop_seen || base.stopped || !on_flash.ok || !known;
    RunState {
        stopped,
        recorded: on_flash.recorded,
        kept: on_flash.kept,
    }
}
