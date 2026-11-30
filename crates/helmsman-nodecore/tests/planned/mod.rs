//! Whether a planned restart may start the program again (rule T0, open:
//! card `skipper-planned-restart`). With `restart_cause.rs`, the one place
//! that depends on the answer. If it is "never":
//!
//! - here: `RESUMES` is false, `CAUSES` loses `Planned`, and `Memory`
//!   holds nothing, so that `cause` is `restart::cause(reason)`;
//! - `restart_cause.rs` loses the marker, and `CoreSw` is `Other`.
//!
//! The other tests follow `RESUMES`. They then ask that a planned restart
//! of a running program writes "stopped" first, in a map save's own frame.
//! Without it a power cut after the reset, before the boot has written it,
//! would start the program, after a map save on the new map.
#![allow(dead_code)]

use helmsman_nodecore::restart::{CLEARED, Cause, MARKER, Reason, cause};

pub const RESUMES: bool = true;
pub const CAUSES: &[Cause] = &[Cause::PowerOn, Cause::Planned, Cause::Other];

/// What outlives a reset and tells a planned one from a crash.
pub struct Memory([u32; 2]);

impl Memory {
    pub const fn new() -> Self {
        Self(CLEARED)
    }

    /// Just before a planned reset.
    pub fn plan(&mut self) {
        self.0 = MARKER;
    }

    /// First thing in a panic.
    pub fn panic(&mut self) {
        self.0 = CLEARED;
    }

    /// First thing in a boot.
    pub fn cause(&mut self, reason: Reason) -> Cause {
        cause(reason, std::mem::replace(&mut self.0, CLEARED))
    }

    pub fn is_clear(&self) -> bool {
        self.0 == CLEARED
    }
}
