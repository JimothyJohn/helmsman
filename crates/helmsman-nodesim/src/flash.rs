//! The `nvs` partition: the settings record and the two program slots, as
//! `crates/helmsman-node-p4/src/flash.rs` keeps them, without the flash
//! driver. The program slots are real bytes, written with
//! `helmsman_nodecore::program::{next, encode}` and read with
//! `program::select`, so what boot and a write's read-back find is what the
//! P4 would find. The settings record is one value (flash.rs keeps two
//! slots of it; nothing here reads them back).
//!
//! It outlives a boot. The test tool's save faults ([`SaveFault`]) stand
//! in for the driver failing; reads never fail here (the P4's
//! `read_failed` stays false).

use helmsman_nodecore::program::{self, Found, SLOT_LEN, Stored};
use helmsman_nodecore::settings::Settings;

/// Why a write failed (flash.rs:22-46; the texts are the firmware's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    NoPartition,
    Flash,
    TooBig,
    Unreadable,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPartition => write!(f, "no nvs partition"),
            Self::Flash => write!(f, "the flash driver failed"),
            Self::TooBig => write!(f, "the program does not fit its flash slot"),
            Self::Unreadable => write!(f, "the stored program cannot be read"),
        }
    }
}

/// How the test tool makes the next save's own write go wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveFault {
    /// The driver fails before anything is written.
    Refuse,
    /// The frame (or the settings record) is written whole, and the driver
    /// still reports an error.
    Written,
    /// The frame lands in its slot, the other slot no longer reads, and
    /// the driver reports an error.
    Half,
}

/// The partition.
pub struct Flash {
    slots: [Vec<u8>; 2],
    /// Both program slots as last read (flash.rs `Store::program`).
    found: Found,
    /// The settings record.
    pub settings: Settings,
}

const fn index(slot: helmsman_nodecore::settings::Slot) -> usize {
    match slot {
        helmsman_nodecore::settings::Slot::A => 0,
        helmsman_nodecore::settings::Slot::B => 1,
    }
}

impl Flash {
    /// Erased program slots and this settings record.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            slots: [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]],
            found: Found::Blank,
            settings,
        }
    }

    /// The stored program, if the slots hold one, as last read.
    #[must_use]
    pub fn program(&self) -> Option<&Stored> {
        self.found.stored()
    }

    /// Both program slots as last read.
    #[must_use]
    pub const fn found(&self) -> &Found {
        &self.found
    }

    /// Reads both program slots again (flash.rs `reread`).
    pub fn reread(&mut self) -> &Found {
        self.found = program::select(&self.slots[0], &self.slots[1]);
        &self.found
    }

    /// Both program slots fail their check (the test tool's `/flash`):
    /// the first byte of each, its magic, is no longer the magic, and
    /// neither slot is erased. What the node read before stays its view
    /// until it reads them again, as on the board.
    pub fn spoil_program_slots(&mut self) {
        for s in &mut self.slots {
            s[0] = !program::MAGIC.to_le_bytes()[0];
        }
    }

    /// flash.rs `write_settings` (no read-back judgment there either:
    /// an error is an error, even when the record landed).
    ///
    /// # Errors
    /// The driver failing (the test tool's fault).
    pub fn write_settings(
        &mut self,
        settings: &Settings,
        fault: Option<SaveFault>,
    ) -> Result<(), StoreError> {
        match fault {
            Some(SaveFault::Refuse) => Err(StoreError::Flash),
            Some(SaveFault::Written) => {
                self.settings = settings.clone();
                Err(StoreError::Flash)
            }
            Some(SaveFault::Half) | None => {
                self.settings = settings.clone();
                Ok(())
            }
        }
    }

    /// flash.rs `write_flag`. A flag write takes no save fault.
    ///
    /// # Errors
    /// As [`Flash::write_record`].
    pub fn write_flag(&mut self, stopped: bool) -> Result<(), StoreError> {
        let (name, source, map) = self.parts()?;
        self.write_record(&name, &source, &map, stopped, || None)
    }

    /// flash.rs `write_map`.
    ///
    /// # Errors
    /// As [`Flash::write_record`].
    pub fn write_map(
        &mut self,
        map: &str,
        stopped: bool,
        fault: impl FnOnce() -> Option<SaveFault>,
    ) -> Result<(), StoreError> {
        let (name, source, _) = self.parts()?;
        self.write_record(&name, &source, map, stopped, fault)
    }

    /// flash.rs `parts`.
    fn parts(&self) -> Result<(String, String, String), StoreError> {
        match &self.found {
            Found::Blank => Ok(Default::default()),
            found => found
                .stored()
                .map(|p| (p.name.clone(), p.source.clone(), p.map.clone()))
                .ok_or(StoreError::Unreadable),
        }
    }

    /// flash.rs `write_record`: one frame as the next record, then both
    /// slots read back; a write whose call failed but whose frame reads
    /// back as the newer of two records in a row counts as written
    /// (flash.rs:304-327). `fault` is asked once the frame is encoded.
    ///
    /// # Errors
    /// Too big for a slot, or the driver failing and the frame not read back.
    pub fn write_record(
        &mut self,
        name: &str,
        source: &str,
        map: &str,
        stopped: bool,
        fault: impl FnOnce() -> Option<SaveFault>,
    ) -> Result<(), StoreError> {
        let written = self.write_slot(name, source, map, stopped, fault);
        let landed = matches!(
            self.reread(),
            Found::Good(p)
                if p.name == name && p.source == source && p.map == map && p.stopped == stopped
        );
        if written.is_err() && landed {
            eprintln!("flash: the write reported an error, but both slots read back the record it meant");
            return Ok(());
        }
        written
    }

    /// flash.rs `write_slot`, with the driver's write and read-back being
    /// a copy into the slot's bytes (what the frame does not cover keeps
    /// what it had, as esp-storage's sector rewrite leaves it).
    fn write_slot(
        &mut self,
        name: &str,
        source: &str,
        map: &str,
        stopped: bool,
        fault: impl FnOnce() -> Option<SaveFault>,
    ) -> Result<(), StoreError> {
        let (slot, seq) = program::next(self.found.stored());
        let mut frame = vec![0xFFu8; SLOT_LEN];
        let used =
            program::encode(name, source, map, stopped, seq, &mut frame).map_err(|_| StoreError::TooBig)?;
        let k = index(slot);
        match fault() {
            Some(SaveFault::Refuse) => Err(StoreError::Flash),
            Some(SaveFault::Written) => {
                self.slots[k][..used].copy_from_slice(&frame[..used]);
                Err(StoreError::Flash)
            }
            Some(SaveFault::Half) => {
                self.slots[k][..used].copy_from_slice(&frame[..used]);
                let other = &mut self.slots[1 - k];
                other[0] = !program::MAGIC.to_le_bytes()[0];
                Err(StoreError::Flash)
            }
            None => {
                self.slots[k][..used].copy_from_slice(&frame[..used]);
                Ok(())
            }
        }
    }
}
