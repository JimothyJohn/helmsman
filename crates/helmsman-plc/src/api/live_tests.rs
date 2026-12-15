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
