//! Who tried to change a shared value, over Modbus TCP or the node's own
//! API, and what came of
//! it: the latest attempts, written or refused, with the value asked for
//! and the address they came from. Modbus has no sign-in, so the address
//! is all a node knows of a writer; the log is how an engineer finds the
//! panel or the person behind a value that moved (docs/EDGE.md, "The
//! write log").
//!
//! The log lives in RAM and starts empty at every boot. Two things keep a
//! busy or a hostile network from emptying it of what matters. The same
//! request from the same address with the same result counts up on the
//! entry it already has, wherever that is in the list, so panels that
//! write the same values every cycle take one entry each. And refusals
//! are kept apart from what was written ([`KEPT`], [`KEPT_REFUSED`]): no
//! number of refused requests pushes out a write that went through. And
//! when a kind is full, the entry that goes is the oldest of the address
//! that holds the most of them: a controller that writes a changing value
//! every cycle uses up its own rows, and the one write from a panel stays.
//!
//! An entry holds no text: the shared values it reaches are indices into
//! the map's shares, named when the list is read. The map cannot change
//! under the log, since a new map restarts the node.

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;

use helmsman_modbus::{
    COIL_OFF, COIL_ON, ILLEGAL_DATA_ADDRESS, ILLEGAL_DATA_VALUE, ILLEGAL_FUNCTION, MBAP_LEN,
    WRITE_MULTIPLE_COILS, WRITE_MULTIPLE_REGISTERS, WRITE_SINGLE_COIL, WRITE_SINGLE_REGISTER,
};
use serde_json::{Value as Json, json};

use crate::iomap::{Fmt, Share, Table};

/// Written attempts kept ([`WriteLog::push`] says which goes when full).
pub const KEPT: usize = 64;
/// Refused attempts kept, apart from the written ones.
pub const KEPT_REFUSED: usize = 32;
/// Shared values named of those one request reaches; the rest are counted.
pub const NAMES: usize = 4;
/// Coils or registers of one request whose values are kept, from its
/// first.
pub const DATA: usize = 8;

/// FC 22, mask write register, and FC 23, read/write multiple registers:
/// writes this node does not take, logged so that a panel set up to use
/// one shows in the list with its refusal.
const MASK_WRITE_REGISTER: u8 = 0x16;
const READ_WRITE_MULTIPLE_REGISTERS: u8 = 0x17;

/// The `function` of a write that came over the node's own API (`PUT
/// /api/registers/{name}`) and not over Modbus: 0 is no function this
/// node's Modbus server lists a request under.
pub const JSON_WRITE: u8 = 0;
/// Why such a write was refused, in [`Attempt::refused`]: the two Modbus
/// exceptions that mean the same, and one Modbus has no word for.
pub const NOT_WRITABLE: u8 = ILLEGAL_DATA_ADDRESS;
pub const OUTSIDE_LIMITS: u8 = ILLEGAL_DATA_VALUE;
/// A `locked` value, asked for without the node's token.
pub const LOCKED: u8 = 0x81;

/// What a refusal of a write over the node's own API means: one value,
/// named, so it says more than the Modbus exception of the same code can.
#[must_use]
pub fn why_api(code: u8) -> &'static str {
    match code {
        NOT_WRITABLE => {
            "the value is read-only: it is not an input of the running program, or its table is only read"
        }
        OUTSIDE_LIMITS => "the value asked for is outside its limits",
        LOCKED => "the value is locked, and the request carried no token that unlocks it",
        _ => "this Skipper refused it",
    }
}

/// One write request as the log keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attempt {
    /// The Modbus function code: 5, 6, 15, 16, 22 or 23; [`JSON_WRITE`]
    /// for a write over the node's own API.
    pub function: u8,
    pub table: Table,
    /// The first address, from 0, as the request carried it.
    pub address: u16,
    /// How many coils or registers it named; 0 when the request named
    /// none or was cut before its count.
    pub count: u16,
    /// The shares it reaches, as indices into the map's shares, in map
    /// order; the first `reached` hold.
    pub shares: [u8; NAMES],
    pub reached: u8,
    /// How many more it reaches than `shares` holds.
    pub more: u16,
    /// What it asked to write, from its first coil or register: a
    /// register's word, a coil as 1 or 0 (FC 5 keeps the word it sent),
    /// the two masks of an FC 22. The first `data_len` hold.
    pub data: [u16; DATA],
    pub data_len: u8,
    /// FNV-1a over the whole request after its header, so two requests
    /// that differ past the values kept are not taken for one.
    pub digest: u32,
    /// The exception it was answered with; `None` when it was written.
    pub refused: Option<u8>,
}

impl Attempt {
    /// The indices of the shares it reaches that are kept.
    #[must_use]
    pub fn reached(&self) -> &[u8] {
        &self.shares[..usize::from(self.reached).min(NAMES)]
    }

    /// The values it carried that are kept.
    #[must_use]
    pub fn data(&self) -> &[u16] {
        &self.data[..usize::from(self.data_len).min(DATA)]
    }
}

/// What a share was asked to become.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Asked {
    Bool(bool),
    Int(i64),
    Real(f32),
}

/// What a request and the reply [`crate::modbus_server::serve`] gave it
/// amount to, if the request is a write. A read, another function or a
/// frame too short to name its address is nothing to log. The address,
/// count and values of an FC 23 are those of its write half.
#[must_use]
pub fn attempt(shares: &[Share], request: &[u8], reply: &[u8]) -> Option<Attempt> {
    let pdu = request.get(MBAP_LEN..)?;
    let function = *pdu.first()?;
    let table = match function {
        WRITE_SINGLE_COIL | WRITE_MULTIPLE_COILS => Table::Coil,
        WRITE_SINGLE_REGISTER
        | WRITE_MULTIPLE_REGISTERS
        | MASK_WRITE_REGISTER
        | READ_WRITE_MULTIPLE_REGISTERS => Table::Holding,
        _ => return None,
    };
    let word = |at: usize| Some(u16::from_be_bytes([*pdu.get(at)?, *pdu.get(at + 1)?]));
    let (address, count) = match function {
        WRITE_SINGLE_COIL | WRITE_SINGLE_REGISTER | MASK_WRITE_REGISTER => (word(1)?, 1),
        READ_WRITE_MULTIPLE_REGISTERS => (word(5)?, word(7).unwrap_or(0)),
        _ => (word(1)?, word(3).unwrap_or(0)),
    };
    let mut data = [0u16; DATA];
    let mut data_len = 0u8;
    let mut keep = |v: u16| {
        if let Some(slot) = data.get_mut(usize::from(data_len)) {
            *slot = v;
            data_len += 1;
        }
    };
    match function {
        WRITE_SINGLE_COIL | WRITE_SINGLE_REGISTER => word(3).into_iter().for_each(&mut keep),
        MASK_WRITE_REGISTER => word(3).into_iter().chain(word(5)).for_each(&mut keep),
        WRITE_MULTIPLE_COILS => (0..usize::from(count).min(DATA))
            .map_while(|k| pdu.get(6 + k / 8).map(|b| u16::from(b >> (k % 8) & 1)))
            .for_each(&mut keep),
        _ => {
            let from = if function == READ_WRITE_MULTIPLE_REGISTERS {
                10
            } else {
                6
            };
            (0..usize::from(count).min(DATA))
                .map_while(|k| word(from + 2 * k))
                .for_each(&mut keep);
        }
    }
    // A request for no coils or registers reaches no value.
    let (from, to) = (u32::from(address), u32::from(address) + u32::from(count));
    let mut reached = [0u8; NAMES];
    let mut n = 0u8;
    let mut more = 0u16;
    for (k, s) in shares.iter().enumerate().filter(|(_, s)| s.table == table) {
        let (first, end) = (u32::from(s.addr), u32::from(s.addr) + u32::from(s.words()));
        if first < to && from < end {
            match (reached.get_mut(usize::from(n)), u8::try_from(k)) {
                (Some(slot), Ok(k)) => {
                    *slot = k;
                    n += 1;
                }
                _ => more = more.saturating_add(1),
            }
        }
    }
    let refused = match reply.get(MBAP_LEN..)? {
        [fc, code, ..] if *fc == function | 0x80 => Some(*code),
        _ => None,
    };
    Some(Attempt {
        function,
        table,
        address,
        count,
        shares: reached,
        reached: n,
        more,
        data,
        data_len,
        digest: pdu.iter().fold(0x811c_9dc5_u32, |h, b| {
            (h ^ u32::from(*b)).wrapping_mul(0x0100_0193)
        }),
        refused,
    })
}

/// What `attempt` asked share `s` to become, where the request carried
/// the whole of it among the values kept. `None` for a share it reaches
/// in part or past the values kept, a coil word that is neither on nor
/// off, and an FC 22, which carries masks.
#[must_use]
pub fn asked(attempt: &Attempt, s: &Share) -> Option<Asked> {
    if attempt.function == MASK_WRITE_REGISTER || s.table != attempt.table {
        return None;
    }
    let at = usize::from(s.addr.checked_sub(attempt.address)?);
    let data = attempt.data();
    let w0 = *data.get(at)?;
    let Some(fmt) = s.fmt else {
        return match (attempt.function, w0) {
            (WRITE_SINGLE_COIL, COIL_ON) | (WRITE_MULTIPLE_COILS | JSON_WRITE, 1) => Some(Asked::Bool(true)),
            (WRITE_SINGLE_COIL, COIL_OFF) | (WRITE_MULTIPLE_COILS | JSON_WRITE, 0) => {
                Some(Asked::Bool(false))
            }
            _ => None,
        };
    };
    if s.words() == 2 {
        let w1 = *data.get(at + 1)?;
        let (hi, lo) = if s.swapped { (w1, w0) } else { (w0, w1) };
        let bits = (u32::from(hi) << 16) | u32::from(lo);
        return Some(match fmt {
            Fmt::F32 => Asked::Real(f32::from_bits(bits)),
            Fmt::I32 => Asked::Int(i64::from(i32::from_ne_bytes(bits.to_ne_bytes()))),
            _ => Asked::Int(i64::from(bits)),
        });
    }
    Some(Asked::Int(match fmt {
        Fmt::I16 => i64::from(i16::from_ne_bytes(w0.to_ne_bytes())),
        _ => i64::from(w0),
    }))
}

/// An attempt with when and from where.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Counts every entry begun since boot, from 1.
    pub seq: u64,
    /// The node's uptime at the latest such attempt, in ms.
    pub uptime_ms: u64,
    /// The IPv4 address the connection came from; `None` where the
    /// connection no longer said.
    pub peer: Option<[u8; 4]>,
    pub attempt: Attempt,
    /// How many times this peer made this attempt with this result.
    pub times: u32,
}

/// The node's write log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteLog {
    written: VecDeque<Kept>,
    refused: VecDeque<Kept>,
    made: u64,
    /// Counts every attempt taken in, so two in one millisecond still
    /// have an order.
    seen: u64,
}

/// An entry with the count of the attempt that last touched it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kept {
    seen: u64,
    entry: Entry,
}

impl WriteLog {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            written: VecDeque::new(),
            refused: VecDeque::new(),
            made: 0,
            seen: 0,
        }
    }

    /// Takes an attempt in. One this peer already made, with the same
    /// values and the same result, counts up on its entry, which becomes
    /// the newest. A new one in a full list takes the place of the oldest
    /// entry of the address that holds the most.
    pub fn push(&mut self, uptime_ms: u64, peer: Option<[u8; 4]>, attempt: Attempt) {
        self.seen += 1;
        let seen = self.seen;
        let (ring, kept) = if attempt.refused.is_some() {
            (&mut self.refused, KEPT_REFUSED)
        } else {
            (&mut self.written, KEPT)
        };
        if let Some(at) = ring
            .iter()
            .position(|k| k.entry.peer == peer && k.entry.attempt == attempt)
            && let Some(mut k) = ring.remove(at)
        {
            k.entry.times = k.entry.times.saturating_add(1);
            k.entry.uptime_ms = uptime_ms;
            k.seen = seen;
            ring.push_back(k);
            return;
        }
        if ring.len() == kept {
            // The oldest entry of the address that holds the most; among
            // addresses that hold as many, of the one whose oldest entry
            // is the oldest.
            let most = ring
                .iter()
                .enumerate()
                .map(|(at, k)| (ring.iter().filter(|o| o.entry.peer == k.entry.peer).count(), at))
                .max_by_key(|(held, at)| (*held, core::cmp::Reverse(*at)))
                .map_or(0, |(_, at)| at);
            ring.remove(most);
        }
        self.made += 1;
        ring.push_back(Kept {
            seen,
            entry: Entry {
                seq: self.made,
                uptime_ms,
                peer,
                attempt,
                times: 1,
            },
        });
    }

    /// The entries, newest first: by the latest attempt each saw, in the
    /// order the attempts came, so two in one millisecond keep theirs.
    #[must_use]
    pub fn newest_first(&self) -> Vec<&Entry> {
        let mut all: Vec<&Kept> = self.written.iter().chain(&self.refused).collect();
        all.sort_by_key(|k| core::cmp::Reverse(k.seen));
        all.into_iter().map(|k| &k.entry).collect()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.written.is_empty() && self.refused.is_empty()
    }

    /// Entries that were pushed out since boot.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.made - (self.written.len() + self.refused.len()) as u64
    }
}

/// Why a write was refused, for the engineer: what the exception means on
/// a Skipper.
#[must_use]
pub fn why(code: u8) -> &'static str {
    match code {
        ILLEGAL_FUNCTION => "this Skipper does not take that function",
        ILLEGAL_DATA_ADDRESS => {
            "an address in it is not shared, is locked, or is not an input of the running program"
        }
        ILLEGAL_DATA_VALUE => "a value in it is outside its limits, or the request is not whole",
        _ => "refused",
    }
}

/// `a.b.c.d`.
#[must_use]
pub fn peer_text(peer: [u8; 4]) -> String {
    let [a, b, c, d] = peer;
    alloc::format!("{a}.{b}.{c}.{d}")
}

/// `2026-12-13 14:05:09 UTC` for a time in ms since 1970 (the civil date
/// from the day count, Gregorian, no leap seconds, as Unix time has none).
#[must_use]
pub fn utc(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 0000-03-01, in 400-year eras of 146 097 days.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    alloc::format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// `40 s ago`, `12 min ago`, `3 h 5 min ago`, `2 d 4 h ago`.
#[must_use]
pub fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => alloc::format!("{s} s ago"),
        60..3600 => alloc::format!("{} min ago", s / 60),
        3600..86_400 => alloc::format!("{} h {} min ago", s / 3600, s % 3600 / 60),
        _ => alloc::format!("{} d {} h ago", s / 86_400, s % 86_400 / 3600),
    }
}

/// The shares an attempt reaches that the log kept, with what each was
/// asked to become. An index the map does not have is passed over.
fn reached<'a>(
    attempt: &'a Attempt,
    shares: &'a [Share],
) -> impl Iterator<Item = (&'a Share, Option<Asked>)> {
    attempt
        .reached()
        .iter()
        .filter_map(|k| shares.get(usize::from(*k)))
        .map(|s| (s, asked(attempt, s)))
}

fn asked_json(v: Option<Asked>) -> Json {
    match v {
        Some(Asked::Bool(b)) => json!(b),
        Some(Asked::Int(i)) => json!(i),
        // Through its shortest text, so 0.1 reads 0.1 and not the f32's
        // digits as an f64; a value that is no number is null.
        Some(Asked::Real(r)) if r.is_finite() => {
            r.to_string().parse::<f64>().map_or(Json::Null, |f| json!(f))
        }
        _ => Json::Null,
    }
}

/// `GET /api/writes`: the log, newest first. `shares` are the map's, in
/// its order. `clock_offset_ms` is the wall clock minus the uptime where
/// the node's clock was set; without it `unix_ms` is null and only the
/// uptime tells when.
#[must_use]
pub fn json(log: &WriteLog, shares: &[Share], uptime_ms: u64, clock_offset_ms: Option<u64>) -> Json {
    let writes: Vec<Json> = log
        .newest_first()
        .into_iter()
        .map(|e| {
            let a = &e.attempt;
            let (names, values): (Vec<Json>, Vec<Json>) = reached(a, shares)
                .map(|(s, v)| (json!(s.name), asked_json(v)))
                .unzip();
            json!({
                "seq": e.seq,
                "uptime_ms": e.uptime_ms,
                "unix_ms": clock_offset_ms.map(|o| o.saturating_add(e.uptime_ms)),
                "peer": e.peer.map(peer_text),
                "function": a.function,
                "by": if a.function == JSON_WRITE { "api" } else { "modbus" },
                "table": a.table.word(),
                "address": a.address,
                "count": a.count,
                "names": names,
                "values": values,
                "more": a.more,
                "data": a.data(),
                "result": if a.refused.is_some() { "refused" } else { "written" },
                // A Modbus exception code; a write over the API has none.
                "exception": a.refused.filter(|_| a.function != JSON_WRITE),
                "why": a.refused.map(if a.function == JSON_WRITE { why_api } else { why }),
                "times": e.times,
            })
        })
        .collect();
    json!({
        "uptime_ms": uptime_ms,
        "kept": KEPT,
        "kept_refused": KEPT_REFUSED,
        "dropped": log.dropped(),
        "writes": writes,
    })
}

/// `fill_weight = 120.5 g, run_cmd = on`: the values column of a row.
fn values_text(a: &Attempt, shares: &[Share]) -> String {
    use crate::http::html_escape as esc;
    let mut out = String::new();
    for (s, v) in reached(a, shares) {
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&esc(&s.name));
        let unit = s.unit.as_deref().map(esc).unwrap_or_default();
        let _ = match v {
            Some(Asked::Bool(b)) => write!(out, " = {}", if b { "on" } else { "off" }),
            Some(Asked::Int(i)) => write!(out, " = {i} {unit}"),
            Some(Asked::Real(r)) => write!(out, " = {r} {unit}"),
            None => Ok(()),
        };
        let kept = out.trim_end().len();
        out.truncate(kept);
    }
    if a.more > 0 {
        let _ = write!(out, " and {} more", a.more);
    }
    if out.is_empty() {
        out.push_str("none shared there");
    }
    out
}

const PAGE_HEAD: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
     <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
     <title>Writes to shared values</title><style>body{font:16px system-ui,sans-serif;margin:1.5rem}\
     table{border-collapse:collapse}th,td{border:1px solid #999;padding:.3rem .6rem;text-align:left}\
     </style></head><body><h1>Writes to shared values</h1>";
const PAGE_FOOT: &str =
    "<p><a href=\"/registers\">The shared values and their addresses</a></p></body></html>";

/// `GET /writes`: the log as a page to read, newest first. The arguments
/// are [`json`]'s.
#[must_use]
pub fn page(log: &WriteLog, shares: &[Share], uptime_ms: u64, clock_offset_ms: Option<u64>) -> String {
    let mut body = String::from(PAGE_HEAD);
    if log.is_empty() {
        body.push_str(
            "<p>Nothing has tried to change a shared value since this Skipper started. The list \
             begins again at every start.</p>",
        );
        body.push_str(PAGE_FOOT);
        return body;
    }
    let _ = write!(
        body,
        "<p>The latest attempts to change a shared value, newest first: what was asked for, and the \
         address it came from. Under Function, a number is the Modbus function of a write over Modbus \
         TCP, and web is a write from a screen over this Skipper's own API. A write needs no sign-in unless \
         the value is locked, so the address is all this Skipper knows of a writer. A request repeated from one address is one row, counted under Times. The \
         list keeps up to {KEPT} rows of what was written and {KEPT_REFUSED} of what was refused, in \
         memory, and begins again at every start{}.</p>\
         <table><tr><th>When</th><th>From</th><th>Asked for</th><th>Table</th><th>Address</th>\
         <th>Count</th><th>Function</th><th>Result</th><th>Times</th></tr>",
        if log.dropped() > 0 {
            "; older rows have gone from it"
        } else {
            ""
        }
    );
    for e in log.newest_first() {
        let a = &e.attempt;
        let when = match clock_offset_ms {
            Some(o) => utc(o.saturating_add(e.uptime_ms)),
            None => ago(uptime_ms.saturating_sub(e.uptime_ms)),
        };
        let result = match a.refused {
            None => "written".to_string(),
            Some(code) if a.function == JSON_WRITE => alloc::format!("refused: {}", why_api(code)),
            Some(code) => alloc::format!("refused (exception {code:02}): {}", why(code)),
        };
        let function = if a.function == JSON_WRITE {
            "web".to_string()
        } else {
            a.function.to_string()
        };
        let _ = write!(
            body,
            "<tr><td>{when}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{result}</td><td>{}</td></tr>",
            e.peer.map_or_else(|| "unknown".to_string(), peer_text),
            values_text(a, shares),
            a.table.word(),
            a.address,
            a.count,
            function,
            e.times,
        );
    }
    body.push_str("</table>");
    body.push_str(PAGE_FOOT);
    body
}
