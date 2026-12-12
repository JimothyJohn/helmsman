//! When the next scan starts (U12). The scan loop waits for a deadline
//! that is still ahead after every scan, so the requests, a Stop and the
//! device links always get a turn: a scan that ran late skips the scans
//! it missed instead of running them back to back.
//!
//! [`MIN_GAP_US`] is the least time the loop gives way: one millisecond
//! is about a tenth of the default 10 ms scan, enough for the network
//! stack to take a request and for a Stop to zero the outputs before the
//! next scan, and the timers in a program measure real time, so a skipped
//! scan changes how many scans ran, not how much time went by.

/// The least time between the end of one scan and the start of the next.
pub const MIN_GAP_US: u64 = 1_000;

/// The next scan's start and how many were skipped to reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Next {
    /// When the next scan starts, µs on the same clock as the arguments.
    pub at_us: u64,
    /// Scans that were due and are skipped; more than 0 is an overrun.
    pub missed: u64,
}

/// The earliest `due_us + k * period_us` (`k >= 1`) that is at least
/// [`MIN_GAP_US`] after `now_us`, where `due_us` is when the scan that
/// just ran was due. A period of 0 never spins: the next scan starts
/// [`MIN_GAP_US`] from now (or at `due_us` if that is later).
#[must_use]
pub const fn next(period_us: u64, due_us: u64, now_us: u64) -> Next {
    let earliest = now_us.saturating_add(MIN_GAP_US);
    if period_us == 0 {
        let at_us = if due_us > earliest { due_us } else { earliest };
        return Next { at_us, missed: 0 };
    }
    let first = due_us.saturating_add(period_us);
    if first >= earliest {
        return Next {
            at_us: first,
            missed: 0,
        };
    }
    // k periods after `due_us` reach `earliest`: k = ceil((earliest - due) / period).
    let gap = earliest - due_us;
    let k = gap.div_ceil(period_us);
    Next {
        at_us: due_us.saturating_add(k.saturating_mul(period_us)),
        missed: k - 1,
    }
}
