//! Why the chip started: the reset reason the ROM reports, read once at
//! boot, and what the node makes of it ([`Cause`]).
//!
//! No boot starts the program (Nick, 2026-11-30): whatever the reason, the
//! stored program is loaded and shown stopped until someone presses Run.
//! The reason is still read, so a program recorded as running is written
//! down as stopped before it is compiled ([`crate::runstate::before_compile`]),
//! and the node can say it restarted unexpectedly.

/// The reset reason, as esp-hal reports it (`SocResetReason`), on the
/// ESP32 and the ESP32-P4 alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Power was applied (code 1).
    PowerOn,
    /// A software reset of the whole chip (code 3): a planned restart, and
    /// a panic, which uses the same reset.
    CoreSw,
    /// Woken from deep sleep (code 5).
    DeepSleep,
    /// Any of the watchdogs (codes 7, 8, 9, 0xB, 0xD, 0x10, 0x11, 0x12).
    Watchdog,
    /// A software reset of one CPU (codes 0xC, 0xE).
    CpuSw,
    /// The supply dipped (code 0xF).
    BrownOut,
    /// The USB serial or JTAG unit reset the chip (codes 0x15, 0x16, 0x18).
    UsbOrJtag,
    /// No code, or one not listed here.
    Unknown,
}

impl Reason {
    /// The reason for a raw reset code; `None` (the HAL could not read one)
    /// is [`Reason::Unknown`].
    #[must_use]
    pub const fn from_code(code: Option<u32>) -> Self {
        match code {
            Some(1) => Self::PowerOn,
            Some(3) => Self::CoreSw,
            Some(5) => Self::DeepSleep,
            Some(7 | 8 | 9 | 0xB | 0xD | 0x10 | 0x11 | 0x12) => Self::Watchdog,
            Some(0xC | 0xE) => Self::CpuSw,
            Some(0xF) => Self::BrownOut,
            Some(0x15 | 0x16 | 0x18) => Self::UsbOrJtag,
            _ => Self::Unknown,
        }
    }
}

/// What a boot means to the node: power came on, or anything else (a
/// planned restart, a crash, a watchdog, a brown-out, the USB unit, an
/// unknown reason). Neither starts the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    PowerOn,
    Other,
}

/// The [`Cause`] of a [`Reason`]: only a power-on is [`Cause::PowerOn`].
#[must_use]
pub const fn cause(reason: Reason) -> Cause {
    match reason {
        Reason::PowerOn => Cause::PowerOn,
        _ => Cause::Other,
    }
}
