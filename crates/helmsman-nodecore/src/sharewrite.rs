//! A write to a shared value over the node's own API (`PUT
//! /api/registers/{name}`), for a screen that is not a Modbus master: the
//! Monitor on a phone, a web panel. It passes the guards a Modbus write
//! passes (docs/EDGE.md, "Guarding what an HMI may change"): only a
//! `coil` or `hr` share the loaded program takes as an input, only
//! inside its `min=` and `max=`. One thing differs: a `locked` share,
//! which no Modbus write may change, takes this write when the request
//! carries the node's token.
//!
//! Every such write that names a shared value goes into the write log,
//! written or refused, as the Modbus ones do.

use alloc::string::String;

use serde_json::Value as Json;

use crate::api::ShareView;
use crate::http::Response;
use crate::iomap::{Fmt, Share, Ty};
use crate::modbus_server::{ShareWrite, within};
use crate::writelog::{self, Attempt, DATA, NAMES};

/// What the node does about one such request that names a shared value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    /// The entry for the write log.
    pub attempt: Attempt,
    /// The write to commit; `None` when it was refused.
    pub write: Option<ShareWrite>,
    pub reply: Response,
}

/// The value of a body `{"value": ...}` as the slot of `share` holds it
/// (little-endian, as the bank keeps it), or why it is not one.
fn slot(share: &Share, body: &[u8]) -> Result<[u8; 4], String> {
    let name = &share.name;
    let Ok(Json::Object(mut obj)) = serde_json::from_slice::<Json>(body) else {
        return Err(String::from(
            "the request's body must be {\"value\": ...}, with true, false or a number as the value",
        ));
    };
    let (1, Some(v)) = (obj.len(), obj.remove("value")) else {
        return Err(String::from(
            "the request's body must be {\"value\": ...} and nothing else, with true, false or a number as the value",
        ));
    };
    let mut raw = [0u8; 4];
    match (share.ty, share.fmt, v) {
        (Ty::Bool, _, Json::Bool(b)) => raw[0] = u8::from(b),
        (Ty::Bool, ..) => return Err(alloc::format!("{name} is on or off: value is true or false")),
        (Ty::Real, _, Json::Number(n)) => {
            #[allow(clippy::cast_possible_truncation)] // held as f32, as every real on a node is
            let held = n.as_f64().map(|x| x as f32).filter(|x| x.is_finite());
            let Some(held) = held else {
                return Err(alloc::format!(
                    "{name} is a real: value is a finite number that fits 32 bits"
                ));
            };
            raw = held.to_le_bytes();
        }
        (Ty::Real, ..) => return Err(alloc::format!("{name} is a real: value is a number")),
        (Ty::Int, fmt, Json::Number(n)) => {
            let fits = whole(&n).and_then(|i| match fmt {
                Some(Fmt::I16) => i16::try_from(i).ok().map(|x| i32::from(x).to_le_bytes()),
                Some(Fmt::I32) => i32::try_from(i).ok().map(i32::to_le_bytes),
                Some(Fmt::U32) => u32::try_from(i).ok().map(u32::to_le_bytes),
                _ => u16::try_from(i).ok().map(|x| u32::from(x).to_le_bytes()),
            });
            let Some(bytes) = fits else {
                let (least, most) = match fmt {
                    Some(Fmt::I16) => (i64::from(i16::MIN), i64::from(i16::MAX)),
                    Some(Fmt::I32) => (i64::from(i32::MIN), i64::from(i32::MAX)),
                    Some(Fmt::U32) => (0, i64::from(u32::MAX)),
                    _ => (0, i64::from(u16::MAX)),
                };
                return Err(alloc::format!(
                    "{name} takes a whole number from {least} to {most}, and the value sent is not one"
                ));
            };
            raw = bytes;
            // A 16-bit slot holds two bytes; the rest stays 0 as the
            // bank keeps it.
            if share.words() == 1 {
                raw[2] = 0;
                raw[3] = 0;
            }
        }
        (Ty::Int, ..) => return Err(alloc::format!("{name} is a whole number: value is an integer")),
    }
    Ok(raw)
}

/// The whole number `n` is: `12`, and `12.0` or `1.2e1` too, because a
/// screen that keeps every number as a float sends those. Not `12.5`.
fn whole(n: &serde_json::Number) -> Option<i64> {
    if let Some(i) = n.as_i64() {
        return Some(i);
    }
    // Every format here fits 32 bits, which an f64 holds exactly.
    let x = n.as_f64().filter(|x| x.abs() <= 4_294_967_295.0)?;
    #[allow(clippy::cast_possible_truncation)] // in range, checked above
    let i = x as i64;
    #[allow(clippy::cast_precision_loss, clippy::float_cmp)] // exact below 2^53
    (i as f64 == x).then_some(i)
}

/// `50 to 500 g`, `at least 50 g`, `at most 500 g`.
fn limits(share: &Share) -> String {
    let unit = share
        .unit
        .as_deref()
        .map(|u| alloc::format!(" {u}"))
        .unwrap_or_default();
    match (share.show.min, share.show.max) {
        (Some(a), Some(b)) => alloc::format!("{a} to {b}{unit}"),
        (Some(a), None) => alloc::format!("at least {a}{unit}"),
        (None, Some(b)) => alloc::format!("at most {b}{unit}"),
        (None, None) => String::from("any value"),
    }
}

/// The words a Modbus master would send for the slot `raw`, as the log
/// keeps a request's values.
fn wire(share: &Share, raw: [u8; 4]) -> ([u16; DATA], u8) {
    let mut data = [0u16; DATA];
    if share.fmt.is_none() {
        data[0] = u16::from(raw[0] != 0);
        return (data, 1);
    }
    let bits = u32::from_le_bytes(raw);
    let (hi, lo) = (
        u16::try_from(bits >> 16).unwrap_or(0),
        u16::try_from(bits & 0xFFFF).unwrap_or(0),
    );
    if share.words() == 2 {
        (data[0], data[1]) = if share.swapped { (lo, hi) } else { (hi, lo) };
        (data, 2)
    } else {
        data[0] = lo;
        (data, 1)
    }
}

/// Decides `PUT /api/registers/{name}`. `shares` are the map's, `live`
/// what the running program makes of each ([`crate::api::NodeView`]'s
/// `shares`, in map order), `token` the outcome of checking the
/// request's token. `Err` is a reply for a request that names no shared
/// value or carries no value, which is nothing to log.
///
/// # Errors
///
/// The reply to a request the log does not take: 404 for a name the map
/// does not share, 400 for a body that is not `{"value": ...}` of the
/// share's kind.
pub fn decide(
    shares: &[Share],
    live: &[ShareView],
    name: &str,
    body: &[u8],
    token: &Result<(), Response>,
) -> Result<Decided, Response> {
    let Some((k, share)) = shares
        .iter()
        .enumerate()
        .find(|(_, s)| s.name.eq_ignore_ascii_case(name))
    else {
        return Err(Response::error(
            404,
            "this Skipper shares no value of that name; GET /api/registers lists them. Nothing was changed.",
        ));
    };
    let name = &share.name;
    let raw = slot(share, body)
        .map_err(|why| Response::error(400, &alloc::format!("{why}. Nothing was changed.")))?;
    let (data, data_len) = wire(share, raw);
    let mut shares_reached = [0u8; NAMES];
    shares_reached[0] = u8::try_from(k).unwrap_or(u8::MAX);
    let mut attempt = Attempt {
        function: writelog::JSON_WRITE,
        table: share.table,
        address: share.addr,
        count: share.words(),
        shares: shares_reached,
        reached: 1,
        more: 0,
        data,
        data_len,
        digest: 0,
        refused: None,
    };
    let refuse = |mut attempt: Attempt, code: u8, status: u16, why: String| {
        attempt.refused = Some(code);
        Ok(Decided {
            attempt,
            write: None,
            reply: Response::error(status, &alloc::format!("{why} Nothing was changed.")),
        })
    };
    let writable = live.get(k).is_some_and(|v| v.name == *name && v.writable);
    if !share.writable_table() {
        return refuse(
            attempt,
            writelog::NOT_WRITABLE,
            409,
            alloc::format!("{name} is read-only: the list shares it in a table that is only read."),
        );
    }
    if !writable {
        return refuse(
            attempt,
            writelog::NOT_WRITABLE,
            409,
            alloc::format!(
                "{name} cannot be changed now: only an input (VAR_INPUT) of the program that is loaded takes a value from outside."
            ),
        );
    }
    if share.locked
        && let Err(denied) = token
    {
        let why = if denied.status == 403 {
            alloc::format!(
                "{name} is locked, and this Skipper has no token set to unlock it with; set one on its page."
            )
        } else {
            alloc::format!(
                "{name} is locked: changing it takes this Skipper's token (Authorization: Bearer <token>), and the request carried none that fits."
            )
        };
        return refuse(attempt, writelog::LOCKED, denied.status, why);
    }
    if !within(share, raw) {
        return refuse(
            attempt,
            writelog::OUTSIDE_LIMITS,
            422,
            alloc::format!("{name} takes {}; the value sent is outside that.", limits(share)),
        );
    }
    let write = if share.fmt.is_none() {
        ShareWrite::Bit {
            share: k,
            on: raw[0] != 0,
        }
    } else {
        ShareWrite::Slot { share: k, raw }
    };
    attempt.refused = None;
    Ok(Decided {
        attempt,
        write: Some(write),
        reply: Response::json(200, &serde_json::json!({ "name": name, "written": true })),
    })
}
