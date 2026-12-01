//! What a boot makes of the stored I/O map, and when a bench build may
//! seed its program (rule S5).
//!
//! An empty map is the factory map, as it always was. A map that is there
//! and does not parse, or that this board cannot run, is a doubt: the
//! factory map's outputs are not the ones the program was written for, so
//! the program is loaded and does not start.

use helmsman_nodecore::iomap::{StoredMap, stored_map};
use helmsman_nodecore::program::{Found, SLOT_LEN, Stored, encode, select};
use helmsman_nodecore::restart::Cause;
use helmsman_nodecore::runstate::{Boot, at_boot};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;

const ONE: &str = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n";
const TWO: &str = "\
device rio modbus-tcp 192.168.3.60
device bench modbus-tcp 192.168.3.10:1502
in estop bool rio di:0
out lamp bool bench coil:0
";

#[test]
fn an_empty_map_is_the_factory_map_and_a_bad_one_is_not() {
    for one_block in [false, true] {
        for empty in ["", " ", "\n", " \t\r\n \n"] {
            let got = stored_map(empty, one_block);
            assert!(matches!(got, StoredMap::Factory), "{empty:?}");
        }
        let StoredMap::Runs(map) = stored_map(ONE, one_block) else {
            panic!("a one-block map runs on every board");
        };
        assert_eq!(map.text, ONE);
        for bad in ["\0", "device", "device rio nosuch 1.2.3.4", "in x bool rio di:0"] {
            let got = stored_map(bad, one_block);
            assert!(matches!(got, StoredMap::Unusable(_)), "{bad:?}");
        }
    }
}

/// A map of two devices runs on a P4. A one-block board cannot run it, and
/// must not run the factory map in its place.
#[test]
fn a_map_for_another_board_is_unusable_here() {
    assert!(matches!(stored_map(TWO, false), StoredMap::Runs(_)));
    assert!(matches!(stored_map(TWO, true), StoredMap::Unusable(_)));
}

fn running() -> Found {
    Found::Good(Stored {
        slot: Slot::A,
        seq: 1,
        name: "press".into(),
        source: "PROGRAM press\nEND_PROGRAM\n".into(),
        map: "device\n".into(),
        stopped: false,
    })
}

/// A map in doubt loads the program, as a good one does, and neither
/// starts it (A1: no boot does).
#[test]
fn a_map_in_doubt_loads_the_program_and_starts_nothing() {
    let at = |loads, map_ok| {
        let boot = Boot {
            loads,
            map_ok,
            cause: Cause::PowerOn,
            was_running: Some(true),
        };
        at_boot(&running(), boot)
    };
    assert!(at(true, true).stopped);
    let doubt = at(true, false);
    assert!(doubt.stopped);
    assert!(doubt.kept, "the stored program is the one loaded");
    assert_eq!(doubt.recorded, Some(false), "until the stop is written");
    for map_ok in [true, false] {
        let none = at(false, map_ok);
        assert!(none.stopped && !none.kept);
    }
}

/// A damaged node is not a new one: only two blank slots are seeded, and
/// what is seeded is recorded as stopped and does not start.
#[test]
fn only_a_blank_node_is_seeded_and_the_seed_does_not_start() {
    let blank = vec![0xFF; SLOT_LEN];
    let found = select(&blank, &blank);
    assert!(found.may_seed());
    let Found::Good(stored) = running() else {
        unreachable!()
    };
    for not in [Found::Bad, Found::Doubt(stored), running()] {
        assert!(!not.may_seed(), "{not:?}");
    }
    let mut half = blank.clone();
    half[SLOT_LEN - 1] = 0;
    assert!(!select(&half, &blank).may_seed(), "one byte is not blank");
    assert!(!select(&[], &[]).may_seed(), "nor is what cannot be read");

    // Seeded by two writes, as any first save is: one alone is a doubt.
    let seed = |seq| {
        let mut slot = blank.clone();
        encode("chase", "PROGRAM chase\nEND_PROGRAM\n", "", true, seq, &mut slot).unwrap();
        slot
    };
    let once = select(&seed(1), &blank);
    assert!(matches!(once, Found::Doubt(_)) && !once.may_seed());
    let found = select(&seed(1), &seed(2));
    assert!(!found.may_seed());
    for cause in [Cause::PowerOn, Cause::Other] {
        let boot = Boot {
            loads: true,
            map_ok: true,
            cause,
            was_running: Some(false),
        };
        let got = at_boot(&found, boot);
        assert_eq!((got.stopped, got.recorded, got.kept), (true, Some(true), true));
    }
}

proptest! {
    /// Whatever is stored, the factory map is taken only for an empty one.
    #[test]
    fn only_an_empty_map_is_the_factory_map(text in "\\PC{0,80}", one_block in any::<bool>()) {
        let factory = matches!(stored_map(&text, one_block), StoredMap::Factory);
        prop_assert_eq!(factory, text.trim().is_empty(), "{:?}", text);
    }
}
