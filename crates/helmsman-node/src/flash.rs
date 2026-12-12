//! The settings record and the program slots in the `nvs` partition
//! (helmsman-nodecore's `settings` and `program` lay them out: 24 KiB,
//! exactly the partition espflash writes by default). The flash driver is
//! esp-storage's, borrowed per call; the partition table is read once.
//! supervictor's `settings/device.rs` is the shape this follows.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use embedded_storage::{ReadStorage, Storage};
use esp_bootloader_esp_idf::partitions::{
    self, DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionType,
};
use esp_println::println;
use esp_storage::FlashStorage;
use helmsman_nodecore::program::{self, Found as ProgramFound, Stored};
use helmsman_nodecore::settings::{self, Found, Settings};

/// Why the partition could not be read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// No `nvs` partition, or an unreadable table.
    NoPartition,
    /// The partition is smaller than the four slots need.
    TooSmall,
    /// The flash driver failed, or a write did not read back.
    Flash,
    /// The program does not fit a slot.
    TooBig,
    /// Neither program slot reads, so there is no stored program or list
    /// to write again beside a new flag or list.
    Unreadable,
}

impl core::fmt::Display for StoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoPartition => write!(f, "no nvs partition"),
            Self::TooSmall => write!(f, "the nvs partition is smaller than 24 KiB"),
            Self::Flash => write!(f, "the flash driver failed"),
            Self::TooBig => write!(f, "the program does not fit its flash slot"),
            Self::Unreadable => write!(f, "the stored program cannot be read"),
        }
    }
}

/// The partition, its contents as last read, and the flash driver.
pub struct Store {
    flash: FlashStorage<'static>,
    table: Vec<u8>,
    settings: Option<Found>,
    /// Both program slots as last read: every frame is composed from
    /// this, and it is read again after every write (U14).
    program: ProgramFound,
    /// The last read of the slots failed: `program` says nothing about
    /// them, and nothing is written until they read again.
    read_failed: bool,
}

impl Store {
    /// Reads the partition. Both `None`s mean nothing valid is there.
    ///
    /// # Errors
    /// No usable partition or a flash read failing.
    pub fn open(mut flash: FlashStorage<'static>) -> Result<Self, StoreError> {
        let mut table = vec![0u8; PARTITION_TABLE_MAX_LEN];
        let (settings, program) = {
            let mut region = region(&mut flash, &mut table)?;
            let mut a = [0u8; settings::LEN];
            let mut b = [0u8; settings::LEN];
            region
                .read(settings::Slot::A.offset(), &mut a)
                .map_err(|_| StoreError::Flash)?;
            region
                .read(settings::Slot::B.offset(), &mut b)
                .map_err(|_| StoreError::Flash)?;
            (settings::choose(&a, &b), read_program(&mut region)?)
        };
        Ok(Self {
            flash,
            table,
            settings,
            program,
            read_failed: false,
        })
    }

    #[must_use]
    pub fn settings(&self) -> Option<&Settings> {
        self.settings.as_ref().map(|f| &f.settings)
    }

    /// The stored program, if the slots hold one ([`ProgramFound::stored`]).
    #[must_use]
    pub fn program(&self) -> Option<&Stored> {
        self.program.stored()
    }

    /// Both program slots as last read.
    #[must_use]
    pub fn found(&self) -> &ProgramFound {
        &self.program
    }

    /// Reads both program slots again; a read that fails leaves them
    /// unknown ([`ProgramFound::Bad`]).
    pub fn reread(&mut self) -> &ProgramFound {
        let read = match region(&mut self.flash, &mut self.table) {
            Ok(mut r) => read_program(&mut r).ok(),
            Err(_) => None,
        };
        self.read_failed = read.is_none();
        self.program = read.unwrap_or(ProgramFound::Bad);
        &self.program
    }

    /// Reads the slots again if the last read failed.
    ///
    /// # Errors
    /// [`StoreError::Flash`] while they still do not read: no frame is
    /// composed from, or written over, slots that could not be read.
    fn fresh(&mut self) -> Result<(), StoreError> {
        if self.read_failed {
            self.reread();
        }
        if self.read_failed {
            return Err(StoreError::Flash);
        }
        Ok(())
    }

    /// Writes `settings` as the next record into the other slot, read back.
    ///
    /// # Errors
    /// The flash failing or the read-back differing.
    pub fn write_settings(&mut self, settings: &Settings) -> Result<(), StoreError> {
        let (slot, seq) = settings::next(self.settings.as_ref());
        let mut frame = [0u8; settings::LEN];
        settings::encode(settings, seq, &mut frame);
        {
            let mut region = region(&mut self.flash, &mut self.table)?;
            region
                .write(slot.offset(), &frame)
                .map_err(|_| StoreError::Flash)?;
            let mut check = [0u8; settings::LEN];
            region
                .read(slot.offset(), &mut check)
                .map_err(|_| StoreError::Flash)?;
            if check != frame {
                return Err(StoreError::Flash);
            }
        }
        self.settings = Some(Found {
            slot,
            seq,
            settings: settings.clone(),
        });
        Ok(())
    }

    /// The stored program with its list again, flagged `stopped`.
    ///
    /// # Errors
    /// As [`Store::write_record`].
    pub fn write_flag(&mut self, stopped: bool) -> Result<(), StoreError> {
        self.fresh()?;
        let (name, source, map) = self.parts()?;
        self.write_record(&name, &source, &map, stopped)
    }

    /// A program beside the stored list.
    ///
    /// # Errors
    /// As [`Store::write_record`].
    pub fn write_program(&mut self, name: &str, source: &str, stopped: bool) -> Result<(), StoreError> {
        self.fresh()?;
        // A program brings what is written; over slots that do not read
        // it goes beside an empty list.
        let map = self.parts().map(|(_, _, m)| m).unwrap_or_default();
        self.write_record(name, source, &map, stopped)
    }

    /// A list beside the stored program.
    ///
    /// # Errors
    /// As [`Store::write_record`].
    pub fn write_map(&mut self, map: &str, stopped: bool) -> Result<(), StoreError> {
        self.fresh()?;
        let (name, source, _) = self.parts()?;
        self.write_record(&name, &source, map, stopped)
    }

    /// The stored record's name, source and list, as last read; empty on
    /// blank slots.
    ///
    /// # Errors
    /// [`StoreError::Unreadable`] when the slots are not blank and neither
    /// reads: a frame composed from nothing would write over them.
    fn parts(&self) -> Result<(String, String, String), StoreError> {
        match &self.program {
            ProgramFound::Blank => Ok(Default::default()),
            found => found
                .stored()
                .map(|p| (p.name.clone(), p.source.clone(), p.map.clone()))
                .ok_or(StoreError::Unreadable),
        }
    }

    /// Writes one frame as the next record into the other slot, then reads
    /// both slots back whatever happened: what flash says afterwards is
    /// [`Store::found`], never what was meant to be written.
    ///
    /// # Errors
    /// A frame too big for a slot, the flash failing or the read-back
    /// differing.
    pub fn write_record(
        &mut self,
        name: &str,
        source: &str,
        map: &str,
        stopped: bool,
    ) -> Result<(), StoreError> {
        self.fresh()?;
        let written = self.write_slot(name, source, map, stopped);
        // Judged by what flash holds: a write whose call failed but whose
        // frame is there, read back from both slots as the newest of two
        // records in a row, is written (S8: the record is known). A re-read
        // that fails is `Bad` here, so it never matches.
        let landed = matches!(
            self.reread(),
            ProgramFound::Good(p)
                if p.name == name && p.source == source && p.map == map && p.stopped == stopped
        );
        if written.is_err() && landed {
            println!("flash: the write reported an error, but both slots read back the record it meant");
            return Ok(());
        }
        written
    }

    fn write_slot(&mut self, name: &str, source: &str, map: &str, stopped: bool) -> Result<(), StoreError> {
        let (slot, seq) = program::next(self.program.stored());
        let mut frame = vec![0xFFu8; program::SLOT_LEN];
        let used =
            program::encode(name, source, map, stopped, seq, &mut frame).map_err(|_| StoreError::TooBig)?;
        let mut region = region(&mut self.flash, &mut self.table)?;
        region
            .write(program::offset(slot), &frame[..used])
            .map_err(|_| StoreError::Flash)?;
        let mut check = vec![0u8; used];
        region
            .read(program::offset(slot), &mut check)
            .map_err(|_| StoreError::Flash)?;
        if check != frame[..used] {
            return Err(StoreError::Flash);
        }
        Ok(())
    }
}

/// Both program slots, as boot must trust them.
fn read_program(
    region: &mut partitions::FlashRegion<'_, FlashStorage<'static>>,
) -> Result<ProgramFound, StoreError> {
    let mut pa = vec![0u8; program::SLOT_LEN];
    let mut pb = vec![0u8; program::SLOT_LEN];
    region
        .read(program::offset(settings::Slot::A), &mut pa)
        .map_err(|_| StoreError::Flash)?;
    region
        .read(program::offset(settings::Slot::B), &mut pb)
        .map_err(|_| StoreError::Flash)?;
    Ok(program::select(&pa, &pb))
}

fn region<'a>(
    flash: &'a mut FlashStorage<'static>,
    table: &'a mut [u8],
) -> Result<partitions::FlashRegion<'a, FlashStorage<'static>>, StoreError> {
    let buf: &mut [u8; PARTITION_TABLE_MAX_LEN] = table.try_into().map_err(|_| StoreError::NoPartition)?;
    let table = partitions::read_partition_table(flash, buf).map_err(|_| StoreError::NoPartition)?;
    let entry = table
        .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
        .map_err(|_| StoreError::NoPartition)?
        .ok_or(StoreError::NoPartition)?;
    if entry.len() < program::SPAN {
        return Err(StoreError::TooSmall);
    }
    Ok(entry.as_embedded_storage(flash))
}

/// What boot runs on: the record on flash, else the factory settings,
/// written there so the next boot does not depend on the image.
pub fn boot_settings(store: &mut Store) -> Settings {
    if let Some(found) = store.settings.as_ref() {
        println!(
            "settings: record {} from slot {:?} (name {:?}, site {:?}, {} net, token {})",
            found.seq,
            found.slot,
            found.settings.name,
            found.settings.site,
            match found.settings.net {
                settings::Net::Dhcp => "dhcp",
                settings::Net::Static { .. } => "static",
            },
            if found.settings.token.is_empty() {
                "unset"
            } else {
                "set"
            }
        );
        return found.settings.clone();
    }
    let factory = Settings::factory();
    match store.write_settings(&factory) {
        Ok(()) => println!(
            "settings: nothing on flash; factory record written (static {}.{}.{}.{}/{})",
            settings::FACTORY_IP[0],
            settings::FACTORY_IP[1],
            settings::FACTORY_IP[2],
            settings::FACTORY_IP[3],
            settings::FACTORY_PREFIX
        ),
        Err(e) => println!(
            "settings: nothing on flash and the factory record did not write ({e}); running on it anyway"
        ),
    }
    factory
}
