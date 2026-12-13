//! Who tried to change a shared value over Modbus TCP, and what came of
//! it: the last [`KEPT`] attempts, written or refused, with the address
//! they came from. Modbus has no sign-in, so the address is all a node
//! knows of a writer; the log is how an engineer finds the panel or the
//! person behind a value that moved (docs/EDGE.md, "The write log").
//!
//! The log lives in RAM and starts empty at every boot. A peer that
//! repeats one request does not push the others out: the same attempt
//! from the same address, with the same result, counts up on its entry.

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use helmsman_modbus::{
    ILLEGAL_DATA_ADDRESS, ILLEGAL_DATA_VALUE, ILLEGAL_FUNCTION, MBAP_LEN, WRITE_MULTIPLE_COILS,
    WRITE_MULTIPLE_REGISTERS, WRITE_SINGLE_COIL, WRITE_SINGLE_REGISTER,
};
use serde_json::{Value as Json, json};

use crate::iomap::{Share, Table};

/// Attempts kept; the oldest goes first.
pub const KEPT: usize = 64;
/// Names kept of the values one request reaches; the rest are counted.
pub const NAMES: usize = 4;

/// FC 22, mask write register, and FC 23, read/write multiple registers:
/// writes this node does not take, logged so that a panel set up to use
/// one shows in the list with its refusal.
const MASK_WRITE_REGISTER: u8 = 0x16;
const READ_WRITE_MULTIPLE_REGISTERS: u8 = 0x17;

/// One write request as the log keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// The Modbus function code: 5, 6, 15, 16, 22 or 23.
    pub function: u8,
    pub table: Table,
    /// The first address, from 0, as the request carried it.
    pub address: u16,
    /// How many coils or registers it named; 0 when the request named
    /// none or was cut before its count.
    pub count: u16,
    /// The shared values it reaches, in map order, [`NAMES`] at most.
    pub names: Vec<String>,
    /// How many more it reaches than `names` holds.
    pub more: u16,
    /// The exception it was answered with; `None` when it was written.
    pub refused: Option<u8>,
}

/// What a request and the reply [`crate::modbus_server::serve`] gave it
/// amount to, if the request is a write. A read, another function or a
/// frame too short to name its address is nothing to log. The address
/// and count of an FC 23 are those of its write half.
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
    // A request for no coils or registers reaches no value.
    let (from, to) = (u32::from(address), u32::from(address) + u32::from(count));
    let mut names = Vec::new();
    let mut more = 0u16;
    for s in shares.iter().filter(|s| s.table == table) {
        let (first, end) = (u32::from(s.addr), u32::from(s.addr) + u32::from(s.words()));
        if first < to && from < end {
            if names.len() < NAMES {
                names.push(s.name.clone());
            } else {
                more = more.saturating_add(1);
            }
        }
    }
    let answer = reply.get(MBAP_LEN..)?;
    let refused = match answer {
        [fc, code, ..] if *fc == function | 0x80 => Some(*code),
        _ => None,
    };
    Some(Attempt {
        function,
        table,
        address,
        count,
        names,
        more,
        refused,
    })
}

/// An attempt with when and from where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Counts every distinct entry since boot, from 1.
    pub seq: u64,
    /// The node's uptime at the latest such attempt, in ms.
    pub uptime_ms: u64,
    /// The IPv4 address the connection came from.
    pub peer: [u8; 4],
    pub attempt: Attempt,
    /// How many times in a row this peer made this attempt with this
    /// result.
    pub times: u32,
}

/// The node's write log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteLog {
    entries: VecDeque<Entry>,
    made: u64,
}

impl WriteLog {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            made: 0,
        }
    }

    /// Takes an attempt in. The same attempt as the newest entry, from
    /// the same address, counts up there.
    pub fn push(&mut self, uptime_ms: u64, peer: [u8; 4], attempt: Attempt) {
        if let Some(last) = self.entries.back_mut()
            && last.peer == peer
            && last.attempt == attempt
        {
            last.times = last.times.saturating_add(1);
            last.uptime_ms = uptime_ms;
            return;
        }
        if self.entries.len() == KEPT {
            self.entries.pop_front();
        }
        self.made += 1;
        self.entries.push_back(Entry {
            seq: self.made,
            uptime_ms,
            peer,
            attempt,
            times: 1,
        });
    }

    /// The entries, oldest first.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.entries.iter()
    }

    /// Entries that were pushed out since boot.
    #[must_use]
    pub fn dropped(&self) -> u64 {
        self.made - self.entries.len() as u64
    }
}

/// Why a write was refused, for the engineer: what the exception means on
/// this node.
#[must_use]
pub fn why(code: u8) -> &'static str {
    match code {
        ILLEGAL_FUNCTION => "this node does not take that function",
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

/// `GET /api/writes`: the log, newest first. `clock_offset_ms` is the wall
/// clock minus the uptime where the node's clock was set; without it
/// `unix_ms` is null and only the uptime tells when.
#[must_use]
pub fn json(log: &WriteLog, uptime_ms: u64, clock_offset_ms: Option<u64>) -> Json {
    let writes: Vec<Json> = log
        .entries()
        .rev()
        .map(|e| {
            let a = &e.attempt;
            json!({
                "seq": e.seq,
                "uptime_ms": e.uptime_ms,
                "unix_ms": clock_offset_ms.map(|o| o.saturating_add(e.uptime_ms)),
                "peer": peer_text(e.peer),
                "function": a.function,
                "table": a.table.word(),
                "address": a.address,
                "count": a.count,
                "names": a.names,
                "more": a.more,
                "result": if a.refused.is_some() { "refused" } else { "written" },
                "exception": a.refused,
                "why": a.refused.map(why),
                "times": e.times,
            })
        })
        .collect();
    json!({
        "uptime_ms": uptime_ms,
        "kept": KEPT,
        "dropped": log.dropped(),
        "writes": writes,
    })
}

/// `GET /writes`: the log as a page to read, newest first.
#[must_use]
pub fn page(log: &WriteLog, uptime_ms: u64, clock_offset_ms: Option<u64>) -> String {
    use crate::http::html_escape as esc;
    let mut body = String::from(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Writes to shared values</title><style>body{font:16px system-ui,sans-serif;margin:1.5rem}\
         table{border-collapse:collapse}th,td{border:1px solid #999;padding:.3rem .6rem;text-align:left}\
         </style></head><body><h1>Writes to shared values</h1>",
    );
    if log.entries().next().is_none() {
        body.push_str(
            "<p>Nothing has tried to change a shared value over Modbus since this Skipper started. The list \
             begins again at every start.</p></body></html>",
        );
        return body;
    }
    let _ = core::fmt::Write::write_fmt(
        &mut body,
        format_args!(
            "<p>The last {KEPT} attempts to change a shared value over Modbus TCP, newest first, with the \
             address each came from. Modbus has no sign-in, so the address is all this Skipper knows of a \
             writer. The list is kept in memory and begins again at every start{}.</p>\
             <table><tr><th>When</th><th>From</th><th>Values</th><th>Table</th><th>Address</th>\
             <th>Count</th><th>Function</th><th>Result</th><th>Times</th></tr>",
            if log.dropped() > 0 {
                "; older attempts have gone from it"
            } else {
                ""
            }
        ),
    );
    for e in log.entries().rev() {
        let a = &e.attempt;
        let when = match clock_offset_ms {
            Some(o) => utc(o.saturating_add(e.uptime_ms)),
            None => alloc::format!("{} s ago", uptime_ms.saturating_sub(e.uptime_ms) / 1000),
        };
        let mut names = a.names.iter().map(|n| esc(n)).collect::<Vec<_>>().join(", ");
        if a.more > 0 {
            let _ = core::fmt::Write::write_fmt(&mut names, format_args!(" and {} more", a.more));
        }
        if names.is_empty() {
            names.push_str("none shared there");
        }
        let result = match a.refused {
            None => "written".to_string(),
            Some(code) => alloc::format!("refused (exception {code:02}): {}", why(code)),
        };
        let _ = core::fmt::Write::write_fmt(
            &mut body,
            format_args!(
                "<tr><td>{when}</td><td>{}</td><td>{names}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
                 <td>{result}</td><td>{}</td></tr>",
                peer_text(e.peer),
                a.table.word(),
                a.address,
                a.count,
                a.function,
                e.times,
            ),
        );
    }
    body.push_str("</table></body></html>");
    body
}
