//! The contract of [`View::seq`]: it counts publications, so the views a
//! reader sees go 1, 2, 3, ... with no number standing for a view that was
//! never published. A refused offer (a reader holding the slot at that
//! instant) publishes nothing, so it must not use up a number: the values
//! stream showed "seq 4 then 6" on CI when it did (`keep_alive.rs`).
//!
//! In the crate because the only way to make an offer be refused on demand
//! is to hold the private slot, which is what a reader does for an instant.

use std::sync::{Arc, PoisonError};
use std::time::Duration;

use super::{Live, Publisher};
use crate::{Runtime, SignalTable};

const EVERY: Duration = Duration::from_millis(100);

fn empty_runtime() -> Runtime {
    Runtime::new(0, 0, Vec::new()).unwrap_or_else(|e| panic!("an empty runtime: {e:?}"))
}

/// Calls `publish` at successive due times from `*now` until a view newer
/// than `seen` is in the slot, and returns its seq. Bounded: a publisher
/// that never publishes again fails the test instead of hanging.
fn publish_next(pubr: &mut Publisher, live: &Live, now: &mut Duration, seen: u64) -> u64 {
    let rt = empty_runtime();
    let table = SignalTable::default();
    for _ in 0..20 {
        pubr.publish(*now, &rt, &table);
        *now += EVERY;
        let seq = live.view().seq;
        if seq != seen {
            return seq;
        }
    }
    panic!("no view newer than seq {seen} was published in 20 periods");
}

/// Calls `publish` at `n` successive due times while the slot is held, as
/// a reader cloning the view would hold it. Every one of those offers is
/// refused (the scan thread never waits on the slot).
fn publish_while_held(pubr: &mut Publisher, live: &Live, now: &mut Duration, n: usize) {
    let rt = empty_runtime();
    let table = SignalTable::default();
    let held = live.slot.lock().unwrap_or_else(PoisonError::into_inner);
    let before = held.seq;
    for _ in 0..n {
        pubr.publish(*now, &rt, &table);
        *now += EVERY;
    }
    assert_eq!(held.seq, before, "a held slot was replaced");
    drop(held);
    assert_eq!(live.view().seq, before, "a refused offer still changed the view");
}

#[test]
fn seq_starts_at_one_and_counts_each_publication() {
    let live = Arc::new(Live::default());
    let mut pubr = Publisher::new(Arc::clone(&live), EVERY);
    let mut now = Duration::ZERO;
    assert_eq!(live.view().seq, 0, "0 is the empty view before the first");
    let mut seen = 0;
    for want in 1..=5 {
        seen = publish_next(&mut pubr, &live, &mut now, seen);
        assert_eq!(seen, want, "publication {want}");
    }
}

#[test]
fn a_refused_offer_does_not_use_up_a_seq() {
    let live = Arc::new(Live::default());
    let mut pubr = Publisher::new(Arc::clone(&live), EVERY);
    let mut now = Duration::ZERO;
    let first = publish_next(&mut pubr, &live, &mut now, 0);
    assert_eq!(first, 1);

    publish_while_held(&mut pubr, &live, &mut now, 1);
    let next = publish_next(&mut pubr, &live, &mut now, first);
    assert_eq!(
        next,
        first + 1,
        "the view published after one refused offer skipped a seq"
    );
}

#[test]
fn many_refused_offers_in_a_row_do_not_use_up_seqs() {
    let live = Arc::new(Live::default());
    let mut pubr = Publisher::new(Arc::clone(&live), EVERY);
    let mut now = Duration::ZERO;
    let mut seen = publish_next(&mut pubr, &live, &mut now, 0);
    // Refusals of every run length between publications, including none.
    for refused in [0, 1, 2, 7, 0, 3] {
        publish_while_held(&mut pubr, &live, &mut now, refused);
        let next = publish_next(&mut pubr, &live, &mut now, seen);
        assert_eq!(
            next,
            seen + 1,
            "after {refused} refused offer(s), seq went {seen} -> {next}"
        );
        seen = next;
    }
}

// The cadence of publication. The scan thread calls `publish` once per scan,
// and on a loaded machine scans wake late and irregularly (the macOS runner:
// scan_ms 10, a median of 152 ms between values events). Views are due on a
// grid `every` apart, so the lateness of one scan does not push back every
// later view: N views span about N x `every`. A publisher that has fallen a
// whole period behind (a stall) starts again from the scan that ends it,
// instead of catching up with a burst of views on back-to-back scans.

/// Calls `publish` once at each of `scans` (ascending) and returns the
/// times of the scans at which a new view was published, checking on the
/// way that each publication is the next seq.
fn sent_at(scans: impl IntoIterator<Item = Duration>) -> Vec<Duration> {
    let live = Arc::new(Live::default());
    let mut pubr = Publisher::new(Arc::clone(&live), EVERY);
    let rt = empty_runtime();
    let table = SignalTable::default();
    let mut seen = live.view().seq;
    let mut sent = Vec::new();
    for now in scans {
        pubr.publish(now, &rt, &table);
        let seq = live.view().seq;
        if seq != seen {
            assert_eq!(seq, seen + 1, "seq went {seen} -> {seq} at {now:?}");
            seen = seq;
            sent.push(now);
        }
    }
    sent
}

/// Scan times `step` apart from 0 up to (not including) `end`.
fn steady(step: Duration, end: Duration) -> Vec<Duration> {
    let mut scans = Vec::new();
    let mut now = Duration::ZERO;
    while now < end {
        scans.push(now);
        now += step;
    }
    scans
}

/// Scan times from 0 up to `end`, each 10 to 70 ms after the one before,
/// drawn from a fixed-seed xorshift so every run sees the same scans.
fn jittered(seed: u64, end: Duration) -> Vec<Duration> {
    let mut x = seed | 1;
    let mut scans = Vec::new();
    let mut now = Duration::ZERO;
    while now < end {
        scans.push(now);
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        now += Duration::from_millis(10 + x % 61);
    }
    scans
}

/// Asserts that the views in `sent` came out every `EVERY` on average: as
/// many as the span they cover holds periods, within 1 %.
fn assert_no_drift(sent: &[Duration], what: &str) {
    assert!(sent.len() > 2, "{what}: only {} views", sent.len());
    let span = sent[sent.len() - 1].saturating_sub(sent[0]);
    let gaps = u128::try_from(sent.len() - 1).unwrap();
    let mean_ms = span.as_millis() / gaps;
    let periods = span.as_millis() / EVERY.as_millis();
    assert!(
        gaps * 100 >= periods * 99 && gaps * 100 <= periods * 101 + 100,
        "{what}: {gaps} gaps between views over {span:?} ({periods} periods \
         of {EVERY:?}), a mean gap of {mean_ms} ms; first views at {:?}",
        &sent[..sent.len().min(12)]
    );
}

#[test]
fn scans_that_arrive_late_every_time_do_not_stretch_the_period() {
    // Each step lands a scan after the due time by a different amount; a
    // view timed from the last one sent would come every 105, 120, 140,
    // 180 or 198 ms here.
    for step_ms in [35, 60, 70, 90, 99] {
        let sent = sent_at(steady(Duration::from_millis(step_ms), Duration::from_secs(60)));
        assert_no_drift(&sent, &format!("scans every {step_ms} ms"));
    }
}

#[test]
fn irregular_scans_still_give_a_view_every_period_on_average() {
    for seed in [1, 0x5eed, 0xdead_beef, 0x0123_4567_89ab_cdef] {
        let sent = sent_at(jittered(seed, Duration::from_secs(60)));
        assert_no_drift(&sent, &format!("scans 10 to 70 ms apart, seed {seed:#x}"));
    }
}

#[test]
fn a_stall_is_not_followed_by_a_burst_of_views() {
    let step = Duration::from_millis(10);
    for stall_ms in [250, 1_000, 5_000] {
        let stall = Duration::from_millis(stall_ms);
        let before = Duration::from_secs(2);
        let resume = before.saturating_sub(step) + stall;
        let after = Duration::from_secs(2);
        let mut scans = steady(step, before);
        scans.extend(steady(step, after).into_iter().map(|t| resume + t));
        let sent = sent_at(scans);

        // The view overdue when the stall ends goes out at once.
        assert!(
            sent.contains(&resume),
            "stall of {stall:?}: no view at the first scan after it ({resume:?}); \
             views {sent:?}"
        );
        // Then views every period again: with scans `step` apart, a view
        // goes out at the first scan at or after its due time, so no two
        // are closer than `EVERY - step`. A burst puts them `step` apart.
        for w in sent.windows(2) {
            assert!(
                w[1].saturating_sub(w[0]) > EVERY.saturating_sub(step),
                "stall of {stall:?}: views at {:?} then {:?}; views after the \
                 stall {:?}",
                w[0],
                w[1],
                sent.iter().filter(|&&t| t >= resume).take(12).collect::<Vec<_>>()
            );
        }
        let resumed = sent.iter().filter(|&&t| t >= resume).count();
        let most = usize::try_from(after.as_millis() / EVERY.as_millis()).unwrap() + 1;
        assert!(
            resumed <= most,
            "stall of {stall:?}: {resumed} views in the {after:?} after it, \
             more than {most}"
        );
    }
}
