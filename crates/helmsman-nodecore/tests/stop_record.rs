//! The stored program's `stopped` flag through `encode`, `decode` and
//! `choose` (card `map-save-restart`). The raw bytes are held in
//! `program_flag_frames.rs`; this is the round trip, the old frames byte
//! for byte, and what is left after a write that was cut off.
//!
//! The version stays 2. Firmware older than the flag reads a stopped
//! record after a rollback and IGNORES the flag: it starts the program.
//! [`old_reader`] holds that such firmware can still read the record, not
//! that the machine stays stopped on it. A new version number would be
//! worse: old firmware refuses the frame and runs the other slot's older
//! program and map.

use helmsman_nodecore::iomap::MAX_TEXT;
use helmsman_nodecore::program::{
    Found, MAX_SOURCE, SLOT_LEN, Stored, TooBig, VERSION, choose, decode, encode, next, select,
};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;
use proptest::sample::Index;

const V1: &[u8] = include_bytes!("fixtures/program_v1.bin");
const V2: &[u8] = include_bytes!("fixtures/program_v2.bin");
const V2_NO_MAP: &[u8] = include_bytes!("fixtures/program_v2_no_map.bin");
const V2_NO_PROGRAM: &[u8] = include_bytes!("fixtures/program_v2_no_program.bin");

const SRC: &str = "PROGRAM chase\nVAR x : BOOL; END_VAR\nx := NOT x;\nEND_PROGRAM\n";
const MAP: &str = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n";

const FLAG: usize = 47;
const CHECKSUM: usize = 48;
const HEADER: usize = 52;
const SECTOR: usize = 4096;

fn fnv(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0x811c_9dc5, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

/// A version 2 record as the format in `program.rs` lays it out, with 0 at
/// 47: what every node on a machine today has on flash.
fn old_record(name: &str, source: &str, map: &str, seq: u32) -> Vec<u8> {
    let mut r = vec![0u8; HEADER];
    r[..4].copy_from_slice(b"HMPG");
    r[4..6].copy_from_slice(&2u16.to_le_bytes());
    r[6..8].copy_from_slice(&u16::try_from(map.len()).unwrap().to_le_bytes());
    r[8..12].copy_from_slice(&seq.to_le_bytes());
    r[12] = u8::try_from(name.len()).unwrap();
    r[13..13 + name.len()].copy_from_slice(name.as_bytes());
    r[45..47].copy_from_slice(&u16::try_from(source.len()).unwrap().to_le_bytes());
    r.extend_from_slice(source.as_bytes());
    r.extend_from_slice(map.as_bytes());
    let sum = fnv(&r[..CHECKSUM]) ^ fnv(&r[HEADER..]);
    r[CHECKSUM..HEADER].copy_from_slice(&sum.to_le_bytes());
    r
}

/// Whether a reader that has never heard of the flag takes the record, and
/// its source: the format's checks, and byte 47 only under the checksum.
fn old_reader(slot: &[u8]) -> Option<String> {
    let u16_at = |k: usize| u16::from_le_bytes([slot[k], slot[k + 1]]);
    if slot[..4] != *b"HMPG" || !(1..=2).contains(&u16_at(4)) {
        return None;
    }
    let source_end = HEADER + usize::from(u16_at(45));
    let body = slot.get(HEADER..source_end + usize::from(u16_at(6)))?;
    let sum = (fnv(&slot[..CHECKSUM]) ^ fnv(body)).to_le_bytes();
    (slot[CHECKSUM..HEADER] == sum).then(|| String::from_utf8(slot[HEADER..source_end].to_vec()).unwrap())
}

fn erased() -> Vec<u8> {
    vec![0xFF; SLOT_LEN]
}

/// An erased slot with the record in it, and the record's length.
fn written(name: &str, source: &str, map: &str, stopped: bool, seq: u32) -> (Vec<u8>, usize) {
    let mut slot = erased();
    let n = encode(name, source, map, stopped, seq, &mut slot).unwrap();
    (slot, n)
}

/// Any text of at most `chars` characters: every kind of character, line
/// ends and NUL with them.
fn text(chars: usize) -> impl Strategy<Value = String> {
    proptest::collection::vec(any::<char>(), 0..=chars).prop_map(String::from_iter)
}

#[test]
fn old_frames_read_as_running() {
    for (record, want) in [
        (V1, (9, "chase", SRC, "")),
        (V2, (0x0102_0304, "chase", SRC, MAP)),
        (V2_NO_MAP, (7, "chase", SRC, "")),
        (V2_NO_PROGRAM, (1, "", "", MAP)),
    ] {
        let mut slot = erased();
        slot[..record.len()].copy_from_slice(record);
        let (seq, name, source, map, stopped) = decode(&slot).unwrap();
        assert_eq!((seq, name.as_str(), source.as_str(), map.as_str()), want);
        assert!(!stopped, "{want:?}");
        assert!(!choose(&slot, &erased()).unwrap().stopped, "{want:?}");
    }
}

/// Any flag but 0, with a good checksum, is stopped: `decode` and `choose`
/// say the same of every value.
#[test]
fn every_flag_but_zero_decodes_as_stopped() {
    for flag in 0..=u8::MAX {
        let mut r = V2.to_vec();
        r[FLAG] = flag;
        let sum = fnv(&r[..CHECKSUM]) ^ fnv(&r[HEADER..]);
        r[CHECKSUM..HEADER].copy_from_slice(&sum.to_le_bytes());
        let mut slot = erased();
        slot[..r.len()].copy_from_slice(&r);
        let want = Some(flag != 0);
        assert_eq!(decode(&slot).map(|d| d.4), want, "decode, flag {flag}");
        assert_eq!(
            choose(&erased(), &slot).map(|s| s.stopped),
            want,
            "choose, flag {flag}"
        );
    }
}

#[test]
fn a_running_record_is_todays_byte_for_byte() {
    for (record, name, source, map, seq) in [
        (V2, "chase", SRC, MAP, 0x0102_0304),
        (V2_NO_MAP, "chase", SRC, "", 7),
        (V2_NO_PROGRAM, "", "", MAP, 1),
    ] {
        assert_eq!(old_record(name, source, map, seq), record, "the layout above");
        let (slot, n) = written(name, source, map, false, seq);
        assert_eq!(slot[..n], *record);
        assert!(slot[n..].iter().all(|b| *b == 0xFF));
    }
    assert_eq!(VERSION, 2);
}

#[test]
fn the_flag_takes_no_room_and_lifts_no_limit() {
    let exact = "y".repeat(MAX_SOURCE);
    let over = "y".repeat(MAX_SOURCE + 1);
    let long_map = "#".repeat(MAX_TEXT + 1);
    let long_name = "n".repeat(33);
    for stopped in [false, true] {
        let mut slot = erased();
        assert_eq!(encode("p", &exact, "", stopped, 1, &mut slot), Ok(SLOT_LEN));
        assert_eq!(
            decode(&slot),
            Some((1, "p".into(), exact.clone(), String::new(), stopped))
        );
        assert_eq!(
            encode("p", &over, "", stopped, 1, &mut slot),
            Err(TooBig::Source(MAX_SOURCE + 1))
        );
        assert_eq!(
            encode("p", SRC, &long_map, stopped, 1, &mut slot),
            Err(TooBig::Map(MAX_TEXT + 1))
        );
        assert_eq!(
            encode(&long_name, SRC, "", stopped, 1, &mut slot),
            Err(TooBig::Name(33))
        );
    }
}

/// Where the next record goes does not depend on the flag: never onto the
/// record that is current, which a cut write must leave.
#[test]
fn the_next_write_spares_the_current_record_whatever_its_flag() {
    for (slot, other) in [(Slot::A, Slot::B), (Slot::B, Slot::A)] {
        for stopped in [false, true] {
            let current = Stored {
                slot,
                seq: 41,
                name: "chase".into(),
                source: SRC.into(),
                map: MAP.into(),
                stopped,
            };
            assert_eq!(next(Some(&current)), (other, 42));
        }
    }
}

/// An erase cut off between its two sectors, in either order, over a
/// record long enough to use both: the other slot's record stands.
#[test]
fn a_half_erased_slot_leaves_the_other_record_and_its_flag() {
    let long = "y".repeat(6000);
    for current in [false, true] {
        let (a, _) = written("chase", SRC, MAP, current, 8);
        let (b, _) = written("older", &long, "", !current, 7);
        let want = choose(&a, &erased());
        assert_eq!(want.as_ref().map(|s| s.stopped), Some(current));
        for gone in [0..SECTOR, SECTOR..SLOT_LEN, 0..SLOT_LEN] {
            let mut half = b.clone();
            half[gone].fill(0xFF);
            assert_eq!(decode(&half), None);
            assert_eq!(choose(&a, &half), want);
        }
    }
}

proptest! {
    #[test]
    fn every_record_round_trips(
        name in text(8), source in text(400), map in text(400),
        stopped in any::<bool>(), seq in any::<u32>(),
    ) {
        let (slot, n) = written(&name, &source, &map, stopped, seq);
        prop_assert_eq!(slot[FLAG], u8::from(stopped));
        prop_assert!(slot[n..].iter().all(|b| *b == 0xFF), "past the record");
        let got = choose(&erased(), &slot);
        let want = Stored {
            slot: Slot::B, seq, name: name.clone(), source: source.clone(), map: map.clone(), stopped,
        };
        prop_assert_eq!(got, Some(want));
        prop_assert_eq!(old_reader(&slot), Some(source.clone()), "older firmware, after a rollback");
        prop_assert_eq!(decode(&slot), Some((seq, name, source, map, stopped)));
    }

    /// What follows a record in its slot is not part of it. Room left there
    /// for later records (two autostart copies, card `skipper-autostart`)
    /// changes nothing this firmware reads, after a rollback too, and a
    /// pair of such records is still two in a row.
    #[test]
    fn bytes_after_the_record_change_nothing(
        source in text(200), stopped in any::<[bool; 2]>(), seq in 1..u32::MAX,
        after in proptest::collection::vec(any::<u8>(), 1..64),
    ) {
        let (older, _) = written("p", &source, MAP, stopped[0], seq - 1);
        let (plain, n) = written("p", &source, MAP, stopped[1], seq);
        let mut tailed = plain.clone();
        tailed[n..n + after.len()].copy_from_slice(&after);
        prop_assert_eq!(decode(&tailed), decode(&plain));
        prop_assert_eq!(choose(&erased(), &tailed), choose(&erased(), &plain));
        prop_assert_eq!(old_reader(&tailed), old_reader(&plain));
        prop_assert_eq!(select(&older, &tailed), select(&older, &plain));
        prop_assert!(matches!(select(&older, &tailed), Found::Good(_)));
    }

    /// Running: the bytes are what they always were. Stopped: they differ
    /// in the flag and the checksum and nowhere else.
    #[test]
    fn the_flag_changes_its_byte_and_the_checksum_only(
        name in text(8), source in text(400), map in text(400), seq in any::<u32>(),
    ) {
        let (running, n) = written(&name, &source, &map, false, seq);
        prop_assert_eq!(&running[..n], &old_record(&name, &source, &map, seq)[..]);
        let (stopped, m) = written(&name, &source, &map, true, seq);
        prop_assert_eq!(n, m);
        prop_assert_eq!(&running[..FLAG], &stopped[..FLAG]);
        prop_assert_ne!(&running[CHECKSUM..HEADER], &stopped[CHECKSUM..HEADER]);
        prop_assert_eq!(&running[HEADER..], &stopped[HEADER..]);
    }

    /// The newer record wins with its own flag, in either slot. (Two
    /// records on one node are always one sequence number apart.)
    #[test]
    fn the_newer_record_brings_its_own_flag(
        seq in 0..u32::MAX, old in any::<bool>(), new in any::<bool>(), newer_in_a in any::<bool>(),
    ) {
        let (o, _) = written("old", SRC, "", old, seq);
        let (n, _) = written("new", SRC, MAP, new, seq + 1);
        let got = if newer_in_a { choose(&n, &o) } else { choose(&o, &n) }.unwrap();
        prop_assert_eq!(got.slot, if newer_in_a { Slot::A } else { Slot::B });
        prop_assert_eq!((got.name.as_str(), got.map.as_str(), got.seq, got.stopped), ("new", MAP, seq + 1, new));
    }

    /// A write cut off at any byte leaves the old record: its map and its
    /// flag, never one of each.
    #[test]
    fn a_torn_write_leaves_the_old_pair(
        seq in 0..u32::MAX, old in any::<bool>(), new in any::<bool>(),
        source in text(200), at in any::<Index>(), newer_in_a in any::<bool>(),
    ) {
        let (o, _) = written("p", &source, "# old map\n", old, seq);
        let (n, len) = written("p", &source, "# new map\n", new, seq + 1);
        let mut torn = erased();
        let kept = at.index(len);
        torn[..kept].copy_from_slice(&n[..kept]);
        prop_assert_eq!(decode(&torn), None, "{} of {} bytes", kept, len);
        let pair = |other: &[u8]| {
            let s = if newer_in_a { choose(other, &o) } else { choose(&o, other) }.unwrap();
            (s.map, s.stopped)
        };
        prop_assert_eq!(pair(&torn), ("# old map\n".to_string(), old));
        prop_assert_eq!(pair(&n), ("# new map\n".to_string(), new), "the whole write");
    }

    /// One flipped bit anywhere in the newer record refuses it, and the
    /// older one is read with its own flag.
    #[test]
    fn a_flipped_bit_falls_back_to_the_other_record_and_its_flag(
        old in any::<bool>(), new in any::<bool>(), source in text(200),
        at in any::<Index>(), bit in 0..8u32, newer_in_a in any::<bool>(),
    ) {
        let (o, _) = written("old", SRC, MAP, old, 5);
        let (mut n, len) = written("new", &source, MAP, new, 6);
        n[at.index(len)] ^= 1 << bit;
        prop_assert_eq!(decode(&n), None);
        let got = if newer_in_a { choose(&n, &o) } else { choose(&o, &n) }.unwrap();
        prop_assert_eq!((got.name.as_str(), got.seq, got.stopped), ("old", 5, old));
        prop_assert_eq!(choose(&n, &erased()), None, "and with no other record there is none");
    }

    /// Bytes that are no record never read as one, and never panic.
    #[test]
    fn any_bytes_decode_without_panicking(frame in proptest::collection::vec(any::<u8>(), 0..300)) {
        prop_assert_eq!(decode(&frame), None);
        let mut magic = frame;
        if magic.len() >= 6 {
            magic[..6].copy_from_slice(&V2[..6]);
        }
        let _ = decode(&magic);
    }
}
