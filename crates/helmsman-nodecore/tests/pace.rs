//! When the scan loop scans next (rule U12, `helmsman_nodecore::pace`),
//! the same on both boards.
//!
//! The loop must always give way. embassy-time 0.5.1's `Ticker::next` is
//! ready at once while it is behind, without yielding, so a loop that
//! falls behind (or whose every scan takes longer than its period) runs
//! scan after scan and no request, Stop or device I/O gets in. So after
//! every scan the loop waits until `next(...).at_us`, a deadline that is
//! always at least `MIN_GAP_US` ahead of the scan's end:
//!
//! - deadlines stay on the scan's grid (`due_us` plus whole periods), so
//!   a late scan SKIPS the ticks it missed and never runs them in a burst;
//!   a timer in the program reads real time, so a skip changes how many
//!   scans ran, not how much time went by;
//! - it is the earliest grid point that leaves the gap: nothing is skipped
//!   without need;
//! - `missed` is how many ticks were skipped; the node counts a scan with
//!   `missed > 0` as an overrun (`overruns`, `last_overrun_ms_ago`).
//!
//! `MIN_GAP_US` is 1 ms: a tenth of the default 10 ms period, so a loop
//! that cannot keep up still leaves the network, the device links and a
//! Stop a millisecond after every scan, which a Stop (a lock hold and a
//! zero) needs only a small part of. A Stop taken in it is carried out
//! before the next scan: the loop scans only while `Sequence::scans()`
//! (`sequence.rs`).
//!
//! What bounds one scan is the interpreter's instruction budget
//! (`helmsman_iec::DEFAULT_BUDGET`): a scan that does not end is a fault
//! at the budget, and until then nothing gives way.

use helmsman_nodecore::pace::{MIN_GAP_US, Next, next};
use proptest::prelude::*;

const P: u64 = 10_000;

#[test]
fn the_gap_is_a_millisecond() {
    const { assert!(MIN_GAP_US == 1_000) };
}

#[test]
fn on_time_it_is_the_next_tick() {
    assert_eq!(next(P, 0, 3_000), Next { at_us: P, missed: 0 });
    assert_eq!(
        next(P, 50_000, 50_001),
        Next {
            at_us: 60_000,
            missed: 0
        }
    );
    // Ending just in time for the gap.
    assert_eq!(next(P, 0, P - MIN_GAP_US), Next { at_us: P, missed: 0 });
}

#[test]
fn too_close_to_the_next_tick_skips_it() {
    assert_eq!(
        next(P, 0, P - MIN_GAP_US + 1),
        Next {
            at_us: 2 * P,
            missed: 1
        }
    );
    assert_eq!(
        next(P, 0, P),
        Next {
            at_us: 2 * P,
            missed: 1
        }
    );
}

/// A scan of 3.5 periods, and one blocked for ten seconds: the ticks in
/// between are skipped, not caught up.
#[test]
fn a_late_scan_skips_what_it_missed() {
    assert_eq!(
        next(P, 0, 35_000),
        Next {
            at_us: 40_000,
            missed: 3
        }
    );
    let ten_s = 10_000_000;
    assert_eq!(
        next(P, 0, ten_s + 1),
        Next {
            at_us: ten_s + P,
            missed: 1_000
        }
    );
    // Every scan over its period: the loop still waits a gap after each.
    let mut due = 0;
    for _ in 0..100 {
        let end = due + P + 2_000;
        let n = next(P, due, end);
        assert!(n.at_us >= end + MIN_GAP_US);
        assert_eq!(n.missed, 1);
        due = n.at_us;
    }
}

/// A period of 0 is no reason to spin or to panic.
#[test]
fn a_period_of_nothing_still_gives_way() {
    for now in [0, 1, 5_000, 1 << 40] {
        let n = next(0, now, now);
        assert!(n.at_us >= now + MIN_GAP_US, "{now}: {n:?}");
    }
}

/// A period of 0 after a long stall, or with its tick still ahead: still
/// no spin, no panic, and the gap. A loop over the missed ticks would not
/// come back from the last cases (2^60 ticks of 1 us); `next` is O(1).
#[test]
fn a_period_of_nothing_or_a_huge_gap_still_gives_way_at_once() {
    for (due, now) in [(0, 1 << 40), (5_000, 1), (1 << 50, 0), (0, 0)] {
        let n = next(0, due, now);
        assert!(n.at_us >= now + MIN_GAP_US, "{due}, {now}: {n:?}");
    }
    let n = next(1, 0, 1 << 60);
    assert_eq!(
        n,
        Next {
            at_us: (1 << 60) + MIN_GAP_US,
            missed: (1 << 60) + MIN_GAP_US - 1
        }
    );
    let n = next(P, 0, 1 << 60);
    assert!(
        n.at_us >= (1 << 60) + MIN_GAP_US && n.at_us.is_multiple_of(P),
        "{n:?}"
    );
}

proptest! {
    #[test]
    fn always_ahead_on_the_grid_and_no_later_than_needed(
        period in 1..2_000_000u64,
        due in 0..(1u64 << 40),
        late in 0..(1u64 << 32),
    ) {
        let now = due + late;
        let n = next(period, due, now);
        prop_assert!(n.at_us >= now + MIN_GAP_US, "{:?}", n);
        prop_assert!(n.at_us > due);
        prop_assert_eq!((n.at_us - due) % period, 0, "on the grid: {:?}", n);
        let ticks = (n.at_us - due) / period;
        prop_assert_eq!(n.missed, ticks - 1);
        // The tick before it was too close, or is the one just scanned.
        prop_assert!(ticks == 1 || n.at_us - period < now + MIN_GAP_US, "{:?}", n);
    }

    /// Whatever the clock says, up to 2^60 us (36 000 years of uptime),
    /// and any period from none to over an hour: no panic, and the gap.
    #[test]
    fn no_clock_and_no_period_makes_it_panic(
        period in prop_oneof![Just(0u64), 0..4_000_000_000u64],
        due in 0..(1u64 << 60),
        now in 0..(1u64 << 60),
    ) {
        let n = next(period, due, now);
        prop_assert!(n.at_us >= now + MIN_GAP_US, "{:?}", n);
    }

    /// The clock never goes back, but a scan's end before its own tick
    /// (a deadline taken early) is no reason to wait less.
    #[test]
    fn an_end_before_its_tick_still_waits_the_gap(
        period in 1..2_000_000u64, due in 1_000_000..(1u64 << 40), early in 0..1_000_000u64,
    ) {
        let now = due - early;
        let n = next(period, due, now);
        prop_assert!(n.at_us >= now + MIN_GAP_US && n.at_us > due, "{:?}", n);
        prop_assert_eq!((n.at_us - due) % period, 0);
    }
}
