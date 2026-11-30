//! Why a node restarted, as far as that decides whether a program may
//! start (rule S6, `helmsman_nodecore::restart`): `PowerOn`, `Planned`, or
//! `Other`, which is a crash until shown otherwise and starts nothing.
//!
//! A panic and a planned restart end in the same software reset. What
//! tells them apart is two words in memory that outlives a reset:
//!
//! - they are set to `MARKER` in the hold of the lock that resets, and
//!   nowhere else;
//! - a boot reads them and sets them to `CLEARED` before anything that can
//!   panic, so a marker counts once;
//! - the panic handler clears them before it does anything else.
//!
//! Random words pass as the marker once in 2^64 software resets. That says
//! nothing about a marker that was really set and not cleared.

use helmsman_nodecore::restart::{CLEARED, Cause, MARKER, Reason, cause};
use proptest::prelude::*;

/// The codes of both boards (esp-hal 1.2.2's ESP32-P4 list and 1.0.0's
/// ESP32 list, which do not disagree on any), but power-on and `CoreSw`.
const OTHERS: [(u32, Reason); 17] = [
    (0x05, Reason::DeepSleep),
    (0x06, Reason::Unknown), // SDIO
    (0x07, Reason::Watchdog),
    (0x08, Reason::Watchdog),
    (0x09, Reason::Watchdog),
    (0x0B, Reason::Watchdog),
    (0x0C, Reason::CpuSw),
    (0x0D, Reason::Watchdog),
    (0x0E, Reason::CpuSw), // one ESP32 core by the other
    (0x0F, Reason::BrownOut),
    (0x10, Reason::Watchdog),
    (0x11, Reason::Watchdog),
    (0x12, Reason::Watchdog),
    (0x14, Reason::Unknown), // eFuse CRC
    (0x15, Reason::UsbOrJtag),
    (0x16, Reason::UsbOrJtag),
    (0x18, Reason::UsbOrJtag),
];

#[test]
fn each_code_of_both_boards_has_its_reason() {
    assert_eq!(Reason::from_code(Some(1)), Reason::PowerOn);
    assert_eq!(Reason::from_code(Some(3)), Reason::CoreSw);
    for (code, reason) in OTHERS {
        assert_eq!(Reason::from_code(Some(code)), reason, "{code:#x}");
    }
    assert_eq!(Reason::from_code(None), Reason::Unknown);
    assert_eq!(Reason::from_code(Some(0)), Reason::Unknown);
}

#[test]
fn only_power_on_and_a_marked_software_reset_are_not_a_crash() {
    for words in [MARKER, CLEARED, [u32::MAX; 2]] {
        assert_eq!(cause(Reason::PowerOn, words), Cause::PowerOn, "{words:x?}");
        for (_, reason) in OTHERS {
            assert_eq!(cause(reason, words), Cause::Other, "{reason:?}, {words:x?}");
        }
        assert_eq!(cause(Reason::Unknown, words), Cause::Other);
    }
    assert_eq!(cause(Reason::CoreSw, MARKER), Cause::Planned);
}

/// A panic, or a marker that was used or cleared.
#[test]
fn a_software_reset_with_any_other_words_is_a_crash() {
    assert_eq!(CLEARED, [0, 0]);
    let [a, b] = MARKER;
    for words in [
        CLEARED,
        [u32::MAX; 2],
        // Half written over cleared, erased or random words; half cleared.
        [a, 0],
        [0, b],
        [a, u32::MAX],
        [u32::MAX, b],
        [a, 0x1234_5678],
        // The wrong way round, and one word twice.
        [b, a],
        [a, a],
        [b, b],
        [!a, !b],
    ] {
        assert_eq!(cause(Reason::CoreSw, words), Cause::Other, "{words:x?}");
    }
}

#[test]
fn one_or_two_flipped_bits_are_not_the_marker() {
    let whole = u64::from(MARKER[0]) << 32 | u64::from(MARKER[1]);
    let split = |x: u64| [(x >> 32) as u32, (x & 0xFFFF_FFFF) as u32];
    assert_eq!(cause(Reason::CoreSw, split(whole)), Cause::Planned);
    for i in 0..64 {
        for j in i..64 {
            let flips = (1u64 << i) | (1u64 << j);
            let words = split(whole ^ flips);
            assert_eq!(cause(Reason::CoreSw, words), Cause::Other, "bits {i}, {j}");
        }
    }
    // Memory that is mostly one value is nowhere near either word.
    for word in MARKER {
        assert!((8..=24).contains(&word.count_ones()), "{word:#x}");
    }
}

proptest! {
    #[test]
    fn no_other_code_starts_anything(code in any::<u32>(), words in any::<[u32; 2]>()) {
        let reason = Reason::from_code(Some(code));
        prop_assert_eq!(reason == Reason::PowerOn, code == 1);
        prop_assert_eq!(reason == Reason::CoreSw, code == 3);
        for words in [words, MARKER] {
            let want = match code {
                1 => Cause::PowerOn,
                3 if words == MARKER => Cause::Planned,
                _ => Cause::Other,
            };
            prop_assert_eq!(cause(reason, words), want);
        }
    }

    /// One good word and anything in the other.
    #[test]
    fn half_a_marker_is_none(x in any::<u32>(), first in any::<bool>()) {
        let words = if first { [MARKER[0], x] } else { [x, MARKER[1]] };
        prop_assume!(words != MARKER);
        prop_assert_eq!(cause(Reason::CoreSw, words), Cause::Other);
    }
}
