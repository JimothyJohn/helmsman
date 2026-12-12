//! The stored program's `stopped` byte (offset 47), on raw frames (card
//! `map-save-restart`: a machine an engineer stopped started again after
//! a restart). 0 is running, 1 is stopped, and any other
//! value is read as stopped, because an unknown state must not start a
//! machine. Frames on flash today hold 0 there and read as running.
//!
//! Everything here goes through `choose`, whose signature the change keeps,
//! so this file says what a node of any build makes of the bytes.
//! `choose` only finds the newest valid frame; whether a boot may trust it
//! is `select` (`program_select.rs`).
//!
//! The fixtures are records written by the real encoders, up to the end of
//! the record (a slot is erased to 0xFF past it): `program_v1.bin` by
//! commit bd4d02fb's (the only version 1 encoder), `program_v2*.bin` by
//! 3dad3ebc's, the last one before the flag. `program_v2_no_program.bin`
//! is a map saved on a node that never had a program.

use helmsman_nodecore::program::{SLOT_LEN, Stored, choose};
use helmsman_nodecore::settings::Slot;

const V1: &[u8] = include_bytes!("fixtures/program_v1.bin");
const V2: &[u8] = include_bytes!("fixtures/program_v2.bin");
const V2_NO_MAP: &[u8] = include_bytes!("fixtures/program_v2_no_map.bin");
const V2_NO_PROGRAM: &[u8] = include_bytes!("fixtures/program_v2_no_program.bin");
const ALL: [&[u8]; 4] = [V1, V2, V2_NO_MAP, V2_NO_PROGRAM];

const SRC: &str = "PROGRAM chase\nVAR x : BOOL; END_VAR\nx := NOT x;\nEND_PROGRAM\n";
const MAP: &str = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n";

const FLAG: usize = 47;
const CHECKSUM: usize = 48;
const HEADER: usize = 52;

/// FNV-1a, 32 bit, written out here so a changed checksum in the crate
/// cannot change what these tests expect.
fn fnv(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0x811c_9dc5, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

fn sum(record: &[u8]) -> [u8; 4] {
    (fnv(&record[..CHECKSUM]) ^ fnv(&record[HEADER..])).to_le_bytes()
}

/// `record` with `flag` at 47 and the checksum that goes with it.
fn flagged(record: &[u8], flag: u8) -> Vec<u8> {
    let mut r = record.to_vec();
    r[FLAG] = flag;
    let s = sum(&r);
    r[CHECKSUM..HEADER].copy_from_slice(&s);
    r
}

/// An erased slot with `record` written at its start.
fn slot(record: &[u8]) -> Vec<u8> {
    let mut s = vec![0xFF; SLOT_LEN];
    s[..record.len()].copy_from_slice(record);
    s
}

/// What a node reads with `record` in slot A and B erased.
fn read(record: &[u8]) -> Option<Stored> {
    choose(&slot(record), &slot(&[]))
}

#[test]
fn the_checksum_these_tests_write_is_the_one_on_flash() {
    for r in ALL {
        assert_eq!(r[FLAG], 0, "today's firmware writes 0: {r:?}");
        assert_eq!(r[CHECKSUM..HEADER], sum(r), "{r:?}");
        assert_eq!(flagged(r, 0), r);
    }
    assert_eq!((V1[4], V2[4]), (1, 2), "the versions");
}

#[test]
fn every_frame_on_flash_today_still_reads_as_it_did() {
    for (record, seq, name, source, map) in [
        (V1, 9, "chase", SRC, ""),
        (V2, 0x0102_0304, "chase", SRC, MAP),
        (V2_NO_MAP, 7, "chase", SRC, ""),
        (V2_NO_PROGRAM, 1, "", "", MAP),
    ] {
        let s = read(record).unwrap_or_else(|| panic!("not read: {record:?}"));
        assert_eq!(s.slot, Slot::A);
        assert_eq!(
            (s.seq, s.name.as_str(), s.source.as_str(), s.map.as_str()),
            (seq, name, source, map)
        );
    }
}

/// The bug, on the bytes: to a node that cannot tell these two records
/// apart, a machine an engineer stopped is one to start.
#[test]
fn a_stopped_record_is_not_read_as_a_running_one() {
    for r in [V2, V2_NO_MAP, V2_NO_PROGRAM] {
        let running = read(&flagged(r, 0)).expect("a running record is read");
        let stopped = read(&flagged(r, 1)).expect("a stopped record is read");
        assert_ne!(
            running, stopped,
            "byte 47 is 0 in one and 1 in the other, and the node reads the same"
        );
        // The flag is all that differs.
        assert_eq!(
            (running.seq, running.name, running.source, running.map),
            (stopped.seq, stopped.name, stopped.source, stopped.map)
        );
    }
}

#[test]
fn an_unknown_flag_is_read_as_stopped_never_as_running() {
    let running = read(&flagged(V2, 0)).unwrap();
    let stopped = read(&flagged(V2, 1)).unwrap();
    for flag in 2..=u8::MAX {
        let got = read(&flagged(V2, flag)).unwrap_or_else(|| panic!("flag {flag}: not read"));
        assert_ne!(got, running, "flag {flag} starts the machine");
        assert_eq!(got, stopped, "flag {flag}");
    }
}

/// The checksum covers the flag: no value but the one written passes, so a
/// decayed or half-written flag is a bad record and not a changed one.
#[test]
fn a_flag_changed_without_its_checksum_is_refused() {
    for r in ALL {
        for written in [0, 1] {
            let good = flagged(r, written);
            assert!(read(&good).is_some(), "flag {written}: {good:?}");
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[FLAG] ^= 1 << bit;
                assert_eq!(read(&bad), None, "flag {written}, bit {bit}");
            }
            for flag in (0..=u8::MAX).filter(|f| *f != written) {
                let mut bad = good.clone();
                bad[FLAG] = flag;
                assert_eq!(read(&bad), None, "written {written}, reads {flag}");
            }
        }
    }
}

#[test]
fn a_bad_flag_in_the_newer_slot_leaves_the_older_record() {
    let older = flagged(V2_NO_MAP, 1); // seq 7
    let newer = flagged(V2, 0);
    assert_eq!(
        choose(&slot(&older), &slot(&newer)).map(|s| s.slot),
        Some(Slot::B)
    );
    for bit in 0..8 {
        let mut bad = newer.clone();
        bad[FLAG] ^= 1 << bit;
        assert_eq!(
            choose(&slot(&older), &slot(&bad)),
            read(&older),
            "bit {bit}: the older record as it is, its own flag with it"
        );
    }
}
