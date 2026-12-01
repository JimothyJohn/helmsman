//! Why a node restarted, as far as the boot rule needs it
//! (`helmsman_nodecore::restart`): `PowerOn`, or `Other`, which is a crash
//! until shown otherwise.
//!
//! Decided 2026-11-30 (T0): a restart the Skipper plans itself (an I/O list
//! save, a settings save, a firmware update) never starts the program, so
//! nothing has to tell it from a crash. There is no marker in memory that
//! outlives a reset: a planned restart is a software reset like a panic,
//! and both are `Other`. It writes "stopped" before it resets instead
//! (`sequence.rs`).
//!
//! The same day the owner went further (A1): no boot starts the program, a
//! power-on included. So no start depends on the cause in this fix, and
//! the node says `unexpected_restart` after a power cut and a crash alike.
//! It is still read and passed to the boot, because autostart (A2, card
//! `skipper-autostart`) will start a program at a power-on only.

use helmsman_nodecore::restart::{Cause, Reason, cause};
use proptest::prelude::*;

/// The codes of both boards (esp-hal 1.2.2's ESP32-P4 list and 1.0.0's
/// ESP32 list, which do not disagree on any), but power-on.
const OTHERS: [(u32, Reason); 18] = [
    (0x03, Reason::CoreSw), // a panic, and every planned restart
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
    for (code, reason) in OTHERS {
        assert_eq!(Reason::from_code(Some(code)), reason, "{code:#x}");
    }
    assert_eq!(Reason::from_code(None), Reason::Unknown);
    assert_eq!(Reason::from_code(Some(0)), Reason::Unknown);
}

/// A software reset is `Other` however it came about: there is nothing to
/// tell a planned one from a panic, and nothing needs to.
#[test]
fn only_a_power_on_is_a_power_on() {
    assert_eq!(cause(Reason::PowerOn), Cause::PowerOn);
    for (_, reason) in OTHERS {
        assert_eq!(cause(reason), Cause::Other, "{reason:?}");
    }
    assert_eq!(
        cause(Reason::CoreSw),
        Cause::Other,
        "a planned restart, or a panic"
    );
    assert_eq!(cause(Reason::Unknown), Cause::Other);
}

proptest! {
    #[test]
    fn no_other_code_is_a_power_on(code in any::<u32>()) {
        let reason = Reason::from_code(Some(code));
        prop_assert_eq!(reason == Reason::PowerOn, code == 1);
        let want = if code == 1 { Cause::PowerOn } else { Cause::Other };
        prop_assert_eq!(cause(reason), want);
    }
}
