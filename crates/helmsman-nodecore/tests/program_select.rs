//! Which record a boot trusts (design v2). One valid frame is not enough:
//! the other slot must be what the sequence number says it is, the record
//! before it, or never written. Anything else is a doubt, and a doubt
//! starts nothing.

use helmsman_nodecore::program::{Found, SLOT_LEN, Stored, choose, encode, next, select};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;
use proptest::sample::Index;

const SRC: &str = "PROGRAM p\nEND_PROGRAM\n";
const SECTOR: usize = 4096;

fn blank() -> Vec<u8> {
    vec![0xFF; SLOT_LEN]
}

fn frame(source: &str, stopped: bool, seq: u32) -> Vec<u8> {
    let mut slot = blank();
    encode("p", source, "# map\n", stopped, seq, &mut slot).unwrap();
    slot
}

/// `select` with `newer` in slot A or in slot B.
fn both_ways(newer: &[u8], older: &[u8]) -> [Found; 2] {
    [select(newer, older), select(older, newer)]
}

fn is_doubt_of(found: &Found, seq: u32) -> bool {
    matches!(found, Found::Doubt(s) if s.seq == seq)
}

#[test]
fn nothing_written_is_blank_and_nothing_readable_is_bad() {
    assert_eq!(select(&blank(), &blank()), Found::Blank);
    let mut torn = frame(SRC, false, 1);
    torn[60] ^= 1;
    for [a, b] in [
        [torn.clone(), blank()],
        [blank(), torn.clone()],
        [torn.clone(), torn],
        [vec![0; SLOT_LEN], blank()],
    ] {
        assert_eq!(select(&a, &b), Found::Bad);
    }
    // What could not be read in full is not blank.
    assert_eq!(select(&[], &[]), Found::Bad);
    assert_eq!(select(&blank()[..100], &blank()), Found::Bad);
}

#[test]
fn the_first_record_beside_a_blank_slot_is_good() {
    for stopped in [false, true] {
        let Found::Good(s) = select(&frame(SRC, stopped, 1), &blank()) else {
            panic!("the first record is doubted");
        };
        assert_eq!((s.slot, s.seq, s.stopped), (Slot::A, 1, stopped));
    }
}

/// The newest record is gone and the one before it says running: the case
/// that started a stopped machine in design v1.
#[test]
fn an_older_running_record_beside_a_lost_newest_one_is_a_doubt() {
    let older = frame(SRC, false, 6);
    let newest = frame(SRC, true, 7);
    for found in both_ways(&newest, &older) {
        assert!(matches!(found, Found::Good(ref s) if s.seq == 7 && s.stopped));
    }
    let mut lost = vec![blank(), vec![0; SLOT_LEN]];
    for at in [0, 4, 8, 47, 48, 60] {
        let mut bad = newest.clone();
        bad[at] ^= 0x10;
        lost.push(bad);
    }
    for bad in lost {
        for found in both_ways(&bad, &older) {
            assert!(is_doubt_of(&found, 6), "{found:?}");
            assert_eq!(found.recorded(), None);
        }
    }
}

/// An erase cut between the sectors leaves the old record's tail behind:
/// that slot is not blank, even beside a first record.
#[test]
fn a_half_erased_slot_is_not_a_blank_one() {
    let long = "y".repeat(6000);
    let mut half = frame(&long, true, 2);
    half[..SECTOR].fill(0xFF);
    assert!(is_doubt_of(&select(&frame(SRC, false, 1), &half), 1));
}

#[test]
fn what_each_find_says_a_restart_would_do() {
    for stopped in [false, true] {
        let good = select(&frame(SRC, stopped, 1), &blank());
        assert_eq!(good.recorded(), Some(stopped));
        let empty = select(&frame("", stopped, 1), &blank());
        assert_eq!(empty.recorded(), Some(true), "no program to start");
    }
    assert_eq!(Found::Blank.recorded(), Some(true));
    assert_eq!(Found::Bad.recorded(), None);
    assert_eq!((Found::Blank.stored(), Found::Bad.stored()), (None, None));
}

proptest! {
    #[test]
    fn two_records_in_a_row_are_good_and_any_other_pair_is_a_doubt(
        n in 2..u32::MAX, other in any::<u32>(), a in any::<bool>(), b in any::<bool>(),
    ) {
        let newer = frame("PROGRAM n\nEND_PROGRAM\n", a, n);
        for found in both_ways(&newer, &frame(SRC, b, n - 1)) {
            let Found::Good(s) = &found else { panic!("{found:?}") };
            prop_assert_eq!((s.seq, s.stopped), (n, a));
            prop_assert_eq!(found.stored(), Some(s));
        }
        prop_assume!(other.abs_diff(n) > 1);
        for found in both_ways(&newer, &frame(SRC, b, other)) {
            prop_assert!(matches!(found, Found::Doubt(_)), "{:?}", found);
        }
        for found in both_ways(&newer, &newer) {
            prop_assert!(matches!(found, Found::Doubt(_)), "twice the same: {:?}", found);
        }
        for found in both_ways(&newer, &blank()) {
            prop_assert!(is_doubt_of(&found, n));
        }
    }

    /// Any one flipped bit of either record is a doubt, never a start.
    #[test]
    fn one_flipped_bit_in_either_record_is_a_doubt(
        at in any::<Index>(), bit in 0..8u32, in_newer in any::<bool>(), flags in any::<[bool; 2]>(),
    ) {
        let mut slots = [frame(SRC, flags[0], 8), frame(SRC, flags[1], 7)];
        let record = 52 + SRC.len() + "# map\n".len();
        slots[usize::from(!in_newer)][at.index(record)] ^= 1 << bit;
        for found in both_ways(&slots[0], &slots[1]) {
            prop_assert!(is_doubt_of(&found, if in_newer { 7 } else { 8 }), "{:?}", found);
            prop_assert_eq!(found.recorded(), None);
        }
    }

    /// Writing on from any find ends the doubt, on the record just written.
    #[test]
    fn the_next_write_ends_a_doubt(seq in 2..1000u32, stopped in any::<bool>(), was in any::<bool>()) {
        let mut slots = [frame(SRC, was, seq), vec![0; SLOT_LEN]];
        let newest = choose(&slots[0], &slots[1]);
        prop_assert!(is_doubt_of(&select(&slots[0], &slots[1]), seq));
        let (slot, n) = next(newest.as_ref());
        prop_assert_eq!(slot, Slot::B);
        slots[1] = frame(SRC, stopped, n);
        let found = select(&slots[0], &slots[1]);
        let Found::Good(Stored { stopped: got, .. }) = found else { panic!("{found:?}") };
        prop_assert_eq!(got, stopped);
    }
}
