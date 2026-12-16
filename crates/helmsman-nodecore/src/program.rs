//! The deployed program as it sits on flash: its ST source and name, and
//! the node's I/O map text ([`crate::iomap`]) beside it, in one of two
//! [`SLOT_LEN`]-byte slots, a sector apart, with the same two-slot,
//! sequence-numbered, checksummed scheme as [`crate::settings`], so a
//! power loss during a deploy keeps the program that ran before. The
//! node compiles the source again at boot: what runs is always what the
//! engineer deployed, byte for byte.
//!
//! ```text
//!   0  magic "HMPG"   4  version (2)   6  map len (u16)   8  seq
//!  12  name len + 32  45  source len (u16)  47  flag  48  checksum
//!  52  source bytes, then the map bytes
//! ```
//!
//! The flag says whether the program was stopped when the record was
//! written: 0 running, 1 stopped, and any other value reads as stopped.
//! No boot starts the program whatever it says
//! ([`crate::runstate`]); it says what the node was doing. The bytes after
//! the body are left erased and every reader ignores them.
//!
//! Version 1 frames (no map; the bytes at 6 are zero) read as a program
//! with an empty map, so a node flashed before the map keeps its program.
//!
//! The nvs partition espflash lays out by default is 24 KiB: settings in
//! its first two sectors ([`crate::settings::SPAN`]), the program in the
//! next four ([`BASE`] on), 8 KiB a slot. A chase-sized program is under
//! 1 KiB; the WROOM's heap, not the slot, bounds a real one.

use alloc::string::String;

use crate::settings::{NAME_MAX, Slot, checksum};

/// Bytes in a slot: two flash sectors.
pub const SLOT_LEN: usize = 8192;
/// Where the program slots start inside the partition: past the settings.
pub const BASE: u32 = crate::settings::SPAN;
/// Distance between the two program slots.
pub const SLOT_STRIDE: u32 = 8192;
const _: () = assert!(SLOT_STRIDE as usize == SLOT_LEN);
/// Flash the settings and the program need together.
pub const SPAN: u32 = BASE + 2 * SLOT_STRIDE;
/// `"HMPG"` little-endian.
pub const MAGIC: u32 = u32::from_le_bytes(*b"HMPG");
pub const VERSION: u16 = 2;
const HEADER: usize = 52;
/// Most source and map bytes a slot holds, together.
pub const MAX_SOURCE: usize = SLOT_LEN - HEADER;

const OFF_VERSION: usize = 4;
const OFF_MAP_LEN: usize = 6;
const OFF_SEQ: usize = 8;
const OFF_NAME: usize = 12;
const OFF_LEN: usize = OFF_NAME + 1 + NAME_MAX;
const OFF_FLAG: usize = OFF_LEN + 2;
const OFF_CHECKSUM: usize = 48;
const _: () = assert!(OFF_FLAG < OFF_CHECKSUM);
const _: () = assert!(OFF_CHECKSUM + 4 == HEADER);

/// Byte offset of a program slot inside the partition.
#[must_use]
pub const fn offset(slot: Slot) -> u32 {
    match slot {
        Slot::A => BASE,
        Slot::B => BASE + SLOT_STRIDE,
    }
}

/// A program read from flash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub slot: Slot,
    pub seq: u32,
    pub name: String,
    pub source: String,
    /// The node's I/O map text ([`crate::iomap`]); empty on a node that
    /// was never given one (the factory map applies).
    pub map: String,
    /// The record says the program was stopped (the flag byte is not 0).
    pub stopped: bool,
}

/// Why a program cannot be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TooBig {
    /// The source and the map together.
    Source(usize),
    Name(usize),
    Map(usize),
}

impl core::fmt::Display for TooBig {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Source(n) => write!(f, "program and map are {n} bytes; a slot holds {MAX_SOURCE}"),
            Self::Name(n) => write!(f, "name is {n} bytes; at most {NAME_MAX}"),
            Self::Map(n) => write!(f, "map is {n} bytes; a node keeps {}", crate::iomap::MAX_TEXT),
        }
    }
}

/// Whether `name`, `source` and `map` fit one record ([`encode`] says the
/// same, without a frame to write into).
///
/// # Errors
/// A source, map or name longer than the slot holds.
pub const fn fits(name: &str, source: &str, map: &str) -> Result<(), TooBig> {
    if map.len() > crate::iomap::MAX_TEXT {
        return Err(TooBig::Map(map.len()));
    }
    if source.len() + map.len() > MAX_SOURCE {
        return Err(TooBig::Source(source.len() + map.len()));
    }
    if name.len() > NAME_MAX {
        return Err(TooBig::Name(name.len()));
    }
    Ok(())
}

/// Writes `name`, `source` and `map` as record `seq` into `frame`, with
/// the flag saying whether the program is `stopped`; the bytes past the
/// record are left as they are (a slot is erased to 0xFF).
///
/// # Errors
/// A source, map or name longer than the slot holds.
///
/// # Panics
/// If `frame` is shorter than [`SLOT_LEN`].
pub fn encode(
    name: &str,
    source: &str,
    map: &str,
    stopped: bool,
    seq: u32,
    frame: &mut [u8],
) -> Result<usize, TooBig> {
    assert!(frame.len() >= SLOT_LEN, "a program slot is {SLOT_LEN} bytes");
    fits(name, source, map)?;
    let total = HEADER + source.len() + map.len();
    let frame = &mut frame[..total];
    frame[..HEADER].fill(0);
    frame[..4].copy_from_slice(&MAGIC.to_le_bytes());
    frame[OFF_VERSION..OFF_VERSION + 2].copy_from_slice(&VERSION.to_le_bytes());
    let map_len = u16::try_from(map.len()).unwrap_or(u16::MAX);
    frame[OFF_MAP_LEN..OFF_MAP_LEN + 2].copy_from_slice(&map_len.to_le_bytes());
    frame[OFF_SEQ..OFF_SEQ + 4].copy_from_slice(&seq.to_le_bytes());
    frame[OFF_NAME] = u8::try_from(name.len()).unwrap_or(u8::MAX);
    frame[OFF_NAME + 1..OFF_NAME + 1 + name.len()].copy_from_slice(name.as_bytes());
    let len = u16::try_from(source.len()).unwrap_or(u16::MAX);
    frame[OFF_LEN..OFF_LEN + 2].copy_from_slice(&len.to_le_bytes());
    frame[OFF_FLAG] = u8::from(stopped);
    frame[HEADER..HEADER + source.len()].copy_from_slice(source.as_bytes());
    frame[HEADER + source.len()..].copy_from_slice(map.as_bytes());
    // The checksum covers the header (less itself) and the body.
    let sum = checksum(&frame[..OFF_CHECKSUM]) ^ checksum(&frame[HEADER..]);
    frame[OFF_CHECKSUM..HEADER].copy_from_slice(&sum.to_le_bytes());
    Ok(total)
}

/// Reads a slot: `None` for anything but a frame this firmware wrote
/// (version 1 or 2), whole, with its checksum: the sequence number, the
/// name, the source, the map (empty for a version 1 frame) and whether
/// the program was stopped (any flag but 0).
#[must_use]
pub fn decode(frame: &[u8]) -> Option<(u32, String, String, String, bool)> {
    if frame.len() < HEADER {
        return None;
    }
    let u32_at = |o: usize| u32::from_le_bytes([frame[o], frame[o + 1], frame[o + 2], frame[o + 3]]);
    let u16_at = |o: usize| u16::from_le_bytes([frame[o], frame[o + 1]]);
    if u32_at(0) != MAGIC || !matches!(u16_at(OFF_VERSION), 1 | 2) {
        return None;
    }
    let len = usize::from(u16_at(OFF_LEN));
    let map_len = usize::from(u16_at(OFF_MAP_LEN));
    if len + map_len > MAX_SOURCE || map_len > crate::iomap::MAX_TEXT || frame.len() < HEADER + len + map_len
    {
        return None;
    }
    let body = HEADER + len + map_len;
    let sum = checksum(&frame[..OFF_CHECKSUM]) ^ checksum(&frame[HEADER..body]);
    if sum != u32_at(OFF_CHECKSUM) {
        return None;
    }
    let name_len = usize::from(frame[OFF_NAME]);
    if name_len > NAME_MAX {
        return None;
    }
    let name = core::str::from_utf8(&frame[OFF_NAME + 1..OFF_NAME + 1 + name_len]).ok()?;
    let source = core::str::from_utf8(&frame[HEADER..HEADER + len]).ok()?;
    let map = core::str::from_utf8(&frame[HEADER + len..body]).ok()?;
    Some((
        u32_at(OFF_SEQ),
        String::from(name),
        String::from(source),
        String::from(map),
        frame[OFF_FLAG] != 0,
    ))
}

fn read(slot: Slot, bytes: &[u8]) -> Option<Stored> {
    decode(bytes).map(|(seq, name, source, map, stopped)| Stored {
        slot,
        seq,
        name,
        source,
        map,
        stopped,
    })
}

/// The newer of the two slots' valid programs, if either holds one.
#[must_use]
pub fn choose(a: &[u8], b: &[u8]) -> Option<Stored> {
    match (read(Slot::A, a), read(Slot::B, b)) {
        (Some(a), Some(b)) => Some(if b.seq > a.seq { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// What boot may trust of the two slots ([`select`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Both slots erased: no program was ever stored.
    Blank,
    /// Two valid records in a row: the newer one, which is known.
    Good(Stored),
    /// One valid record beside a slot that is damaged or blank, or two
    /// that are not in a row: the newest, which may not be the last one
    /// written (a power cut during a save leaves this).
    Doubt(Stored),
    /// Neither slot reads and they are not both erased.
    Bad,
}

/// Whether a list save may go ahead: flash holds the program that is
/// loaded, on the list this boot runs on (`loaded` is its name and
/// source, `None` when nothing is loaded). A record with no program in it
/// only has to hold the list. No state is kept for this: it is read from
/// flash and from what runs, so no path to a differing pair can miss it.
#[must_use]
pub fn list_save_allowed(stored: Option<&Stored>, loaded: Option<(&str, &str)>, boot_list: &str) -> bool {
    match stored {
        None => loaded.is_none() && boot_list.is_empty(),
        Some(s) if s.map != boot_list => false,
        Some(s) if s.source.trim().is_empty() => true,
        Some(s) => loaded.is_some_and(|(name, source)| s.name == name && s.source == source),
    }
}

/// [`list_save_allowed`], and the repairs it does not refuse: nothing is
/// loaded because this boot could not load the stored pair (`list_unreadable`:
/// the stored list does not read, or the stored program no longer compiles).
/// Nothing runs then, and what is stored is what the engineer last saved,
/// so a list that works is how the node comes back.
#[must_use]
pub fn list_save_ok(
    stored: Option<&Stored>,
    loaded: Option<(&str, &str)>,
    boot_list: &str,
    list_unreadable: bool,
) -> bool {
    (list_unreadable && loaded.is_none() && stored.is_none_or(|s| s.map == boot_list))
        || list_save_allowed(stored, loaded, boot_list)
}

impl Found {
    /// The program boot loads, if any.
    #[must_use]
    pub const fn stored(&self) -> Option<&Stored> {
        match self {
            Self::Good(s) | Self::Doubt(s) => Some(s),
            Self::Blank | Self::Bad => None,
        }
    }

    /// What flash says about the program: `Some(true)` stopped (or nothing
    /// stored, so nothing to start), `Some(false)` running, `None` not
    /// known (a record in doubt, or two unreadable slots).
    #[must_use]
    pub fn recorded(&self) -> Option<bool> {
        match self {
            Self::Blank => Some(true),
            // An empty program has nothing to start: stopped, whatever
            // the flag says.
            Self::Good(s) => Some(s.stopped || s.source.trim().is_empty()),
            Self::Doubt(_) | Self::Bad => None,
        }
    }

    /// A built-in program may be seeded: only on a node that never had a
    /// record.
    #[must_use]
    pub const fn may_seed(&self) -> bool {
        matches!(self, Self::Blank)
    }
}

/// The sequence number written after `seq`.
const fn after(seq: u32) -> u32 {
    let n = seq.wrapping_add(1);
    if n == 0 { 1 } else { n }
}

/// Reads both slots as boot must trust them: [`Found::Good`] only for two
/// valid records in a row, the newer one; anything after a record in its
/// slot is ignored.
#[must_use]
pub fn select(a: &[u8], b: &[u8]) -> Found {
    // Erased flash, a whole slot of it: anything shorter was not read.
    let blank = |bytes: &[u8]| bytes.len() == SLOT_LEN && bytes.iter().all(|x| *x == 0xFF);
    match (read(Slot::A, a), read(Slot::B, b)) {
        (Some(ra), Some(rb)) => {
            if rb.seq == after(ra.seq) {
                Found::Good(rb)
            } else if ra.seq == after(rb.seq) {
                Found::Good(ra)
            } else if rb.seq > ra.seq {
                Found::Doubt(rb)
            } else {
                Found::Doubt(ra)
            }
        }
        (Some(r), None) | (None, Some(r)) => Found::Doubt(r),
        (None, None) => {
            if blank(a) && blank(b) {
                Found::Blank
            } else {
                Found::Bad
            }
        }
    }
}

/// Where the next program goes and with which sequence number.
#[must_use]
pub fn next(current: Option<&Stored>) -> (Slot, u32) {
    match current {
        Some(s) => (s.slot.other(), s.seq.wrapping_add(1).max(1)),
        None => (Slot::A, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use proptest::prelude::*;

    const SRC: &str = "PROGRAM chase\nVAR x : BOOL; END_VAR\nx := NOT x;\nEND_PROGRAM\n";

    const MAP: &str = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n";

    #[test]
    fn round_trips_in_an_erased_slot() {
        let mut slot = vec![0xFFu8; SLOT_LEN];
        let n = encode("chase", SRC, MAP, false, 3, &mut slot).unwrap();
        assert_eq!(n, HEADER + SRC.len() + MAP.len());
        assert_eq!(
            decode(&slot),
            Some((3, "chase".into(), SRC.into(), MAP.into(), false))
        );
        assert!(
            slot[n..].iter().all(|b| *b == 0xFF),
            "bytes past the record are untouched"
        );
        let n = encode("chase", SRC, "", false, 4, &mut slot).unwrap();
        assert_eq!(n, HEADER + SRC.len());
        assert_eq!(
            decode(&slot),
            Some((4, "chase".into(), SRC.into(), String::new(), false))
        );
    }

    /// A node flashed before the map wrote version 1 frames: no map
    /// length, the bytes at 6 zero. They read as a program with no map.
    #[test]
    fn a_version_one_frame_reads_as_a_program_with_no_map() {
        let mut slot = vec![0xFFu8; SLOT_LEN];
        let n = encode("chase", SRC, "", false, 9, &mut slot).unwrap();
        slot[OFF_VERSION] = 1;
        // The version is under the checksum: fix it up as the old firmware
        // would have written it.
        let sum = checksum(&slot[..OFF_CHECKSUM]) ^ checksum(&slot[HEADER..n]);
        slot[OFF_CHECKSUM..HEADER].copy_from_slice(&sum.to_le_bytes());
        assert_eq!(
            decode(&slot),
            Some((9, "chase".into(), SRC.into(), String::new(), false))
        );
        slot[OFF_VERSION] = 3;
        assert!(decode(&slot).is_none(), "a version from the future is not read");
    }

    #[test]
    fn corruption_anywhere_in_the_record_is_refused() {
        let mut slot = vec![0xFFu8; SLOT_LEN];
        let n = encode("chase", SRC, MAP, false, 1, &mut slot).unwrap();
        for i in 0..n {
            let mut c = slot.clone();
            c[i] ^= 0x01;
            assert!(
                decode(&c).is_none(),
                "byte {i} flipped and the program still read"
            );
        }
        // A flip past the record does not matter.
        let mut c = slot.clone();
        c[n + 10] ^= 0x01;
        assert!(decode(&c).is_some());
    }

    #[test]
    fn bounds() {
        let mut slot = vec![0xFFu8; SLOT_LEN];
        let big = "x".repeat(MAX_SOURCE + 1);
        assert_eq!(
            encode("p", &big, "", false, 1, &mut slot),
            Err(TooBig::Source(MAX_SOURCE + 1))
        );
        let exact = "y".repeat(MAX_SOURCE);
        assert_eq!(encode("p", &exact, "", false, 1, &mut slot), Ok(SLOT_LEN));
        assert_eq!(decode(&slot).map(|(_, _, s, _, _)| s.len()), Some(MAX_SOURCE));
        // The map counts against the same slot, and has its own bound.
        assert_eq!(
            encode("p", &exact, "m", false, 1, &mut slot),
            Err(TooBig::Source(MAX_SOURCE + 1))
        );
        let long_map = "#".repeat(crate::iomap::MAX_TEXT + 1);
        assert_eq!(
            encode("p", SRC, &long_map, false, 1, &mut slot),
            Err(TooBig::Map(crate::iomap::MAX_TEXT + 1))
        );
        assert_eq!(
            encode(&"n".repeat(NAME_MAX + 1), SRC, "", false, 1, &mut slot),
            Err(TooBig::Name(NAME_MAX + 1))
        );
        assert!(decode(&[0xFF; SLOT_LEN]).is_none());
        assert!(decode(&[0; 10]).is_none());
    }

    #[test]
    fn the_newer_slot_wins() {
        let mut a = vec![0xFFu8; SLOT_LEN];
        let mut b = vec![0xFFu8; SLOT_LEN];
        encode("one", SRC, "", false, 4, &mut a).unwrap();
        encode("two", SRC, MAP, false, 5, &mut b).unwrap();
        let s = choose(&a, &b).unwrap();
        assert_eq!((s.slot, s.name.as_str(), s.map.as_str()), (Slot::B, "two", MAP));
        assert_eq!(next(Some(&s)), (Slot::A, 6));
        assert_eq!(next(None), (Slot::A, 1));
        assert_eq!(offset(Slot::A), 8192);
        assert_eq!(offset(Slot::B), 16384);
        assert_eq!(SPAN, 24576, "the default nvs partition is exactly this");
    }

    proptest! {
        #[test]
        fn any_slot_decodes_without_panicking(frame in proptest::collection::vec(any::<u8>(), 0..HEADER + 64)) {
            let _ = decode(&frame);
        }

        #[test]
        fn sources_round_trip(name in "[A-Za-z0-9_-]{1,32}", src in "[ -~\\n]{0,400}", map in "[ -~\\n]{0,200}", seq in any::<u32>()) {
            let mut slot = vec![0xFFu8; SLOT_LEN];
            encode(&name, &src, &map, false, seq, &mut slot).unwrap();
            prop_assert_eq!(decode(&slot), Some((seq, name, src, map, false)));
        }
    }
}
