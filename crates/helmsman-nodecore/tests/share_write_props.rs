//! The write guards (docs/EDGE.md, "Guarding what an HMI may change, and
//! the register list") as properties, over random maps and random writes:
//! a refused write changes no byte of the bank; an accepted one changes
//! only shares the program takes as input that are not `locked`, and never
//! leaves a value it wrote outside that share's `min=` and `max=`.

use helmsman_modbus::{MBAP_LEN, mbap, pdu};
use helmsman_nodecore::api::SignalValue;
use helmsman_nodecore::iomap::{self, Share, Table};
use helmsman_nodecore::ioplan::{put_slot, value_slot};
use helmsman_nodecore::modbus_server::ShareBank;
use proptest::prelude::*;
use std::fmt::Write as _;

/// One generated share line, before its address is given.
#[derive(Debug, Clone)]
struct Spec {
    table: u8, // 0 coil, 1 di, 2 hr, 3 ir
    fmt: u8,   // index into FMTS
    gap: u16,  // unused addresses before it
    locked: bool,
    min: Option<i32>,
    span: Option<u32>, // max = min + span, or max alone
    input: bool,
}

const FMTS: [&str; 8] = ["u16", "i16", "u32", "u32sw", "i32", "i32sw", "f32", "f32sw"];

fn spec() -> impl Strategy<Value = Spec> {
    (
        0u8..4,
        0u8..8,
        0u16..3,
        any::<bool>(),
        prop::option::of(-40_000i32..40_000),
        prop::option::of(1u32..80_000),
        any::<bool>(),
    )
        .prop_map(|(table, fmt, gap, locked, min, span, input)| Spec {
            table,
            fmt,
            gap,
            locked,
            min,
            span,
            input,
        })
}

/// The map text and which shares are inputs.
fn map_text(specs: &[Spec]) -> (String, u32) {
    let mut text = String::new();
    let mut next = [0u16; 4];
    let mut writable = 0u32;
    for (k, s) in specs.iter().enumerate() {
        let addr = next[usize::from(s.table)] + s.gap;
        let (ty, table, fmt, width) = match s.table {
            0 => ("bool", "coil", None, 1),
            1 => ("bool", "di", None, 1),
            t => {
                let f = FMTS[usize::from(s.fmt)];
                let ty = if f.starts_with('f') { "real" } else { "int" };
                let w = if f.ends_with("16") { 1 } else { 2 };
                (ty, if t == 2 { "hr" } else { "ir" }, Some(f), w)
            }
        };
        next[usize::from(s.table)] = addr + width;
        let _ = write!(text, "share v{k} {ty} {table}:{addr}");
        if let Some(f) = fmt {
            let _ = write!(text, ":{f}");
        }
        if s.locked && (table == "coil" || table == "hr") {
            text.push_str(" locked");
        }
        if ty != "bool" {
            match (s.min, s.span) {
                (Some(min), Some(span)) => {
                    let _ = write!(text, " min={min} max={}", i64::from(min) + i64::from(span));
                }
                (Some(min), None) => {
                    let _ = write!(text, " min={min}");
                }
                (None, Some(span)) => {
                    let _ = write!(text, " max={span}");
                }
                (None, None) => {}
            }
        }
        text.push('\n');
        if s.input && (table == "coil" || table == "hr") {
            writable |= 1 << k;
        }
    }
    (text, writable)
}

/// A random write: FC 5, 6, 15 or 16 at an address near the shares.
fn write() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        (0u16..24, any::<bool>()).prop_map(|(a, on)| pdu::write_single(0x05, a, if on { 0xFF00 } else { 0 })),
        (0u16..24, any::<u16>()).prop_map(|(a, v)| pdu::write_single(0x06, a, v)),
        (0u16..24, prop::collection::vec(any::<bool>(), 1..8))
            .prop_map(|(a, v)| pdu::write_coils(a, &v).unwrap()),
        (0u16..24, prop::collection::vec(word(), 1..8))
            .prop_map(|(a, v)| pdu::write_registers(a, &v).unwrap()),
    ]
}

/// A register word: anything, small numbers either sign, or a half of an
/// f32 near the limits' scale.
fn word() -> impl Strategy<Value = u16> {
    prop_oneof![
        any::<u16>(),
        (-200i16..200).prop_map(i16::cast_unsigned),
        (-50_000.0f32..50_000.0).prop_map(|x| (x.to_bits() >> 16) as u16),
        Just(0u16),
    ]
}

fn limits_hold(s: &Share, v: SignalValue) -> bool {
    let x = match v {
        SignalValue::Bool(_) => return true,
        // Every share here holds at most 32 bits: exact in an f64.
        SignalValue::Int(i) => {
            i32::try_from(i).map_or_else(|_| f64::from(u32::try_from(i).unwrap()), f64::from)
        }
        SignalValue::Real(r) => r,
    };
    s.show.min.is_none_or(|m| x >= m) && s.show.max.is_none_or(|m| x <= m)
}

/// The share's coils or registers a write reaches: its table and range.
fn touched(s: &Share, fc: u8, start: u16, qty: u16) -> bool {
    let table = match fc {
        0x05 | 0x0F => Table::Coil,
        _ => Table::Holding,
    };
    let (a0, a1) = (u32::from(s.addr), u32::from(s.addr) + u32::from(s.words()));
    let (b0, b1) = (u32::from(start), u32::from(start) + u32::from(qty));
    s.table == table && a0 < b1 && b0 < a1
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]

    #[test]
    fn a_refused_write_changes_nothing_and_a_taken_one_keeps_every_guard(
        specs in prop::collection::vec(spec(), 1..8),
        seed in prop::collection::vec(any::<u8>(), 32 * 4),
        request in write(),
    ) {
        let (text, writable) = map_text(&specs);
        let m = iomap::parse(&text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let mut bank = ShareBank { writable, bound: u32::MAX, ..ShareBank::default() };
        // Start every share at a value inside its limits where it has
        // some, else anything.
        for (k, s) in m.shares.iter().enumerate() {
            let r = u32::from_le_bytes(seed[k * 4..k * 4 + 4].try_into().unwrap());
            let v = if s.fmt.is_none() {
                SignalValue::Bool(r & 1 == 1)
            } else {
                let lo = s.show.min.unwrap_or(0.0).max(-30_000.0);
                let hi = s.show.max.unwrap_or(lo + 1000.0).min(lo + 30_000.0);
                let x = lo + (hi - lo) * f64::from(r % 1000) / 1000.0;
                // x is within +-70 000 here: it fits an f32 and an i64.
                #[allow(clippy::cast_possible_truncation)]
                if s.ty == iomap::Ty::Real {
                    SignalValue::Real(f64::from(x as f32))
                } else {
                    SignalValue::Int(x.ceil() as i64)
                }
            };
            put_slot(&mut bank.image, s.fmt, s.at, v);
        }
        let before = bank.clone();
        let frame = mbap::frame(1, 1, &request).unwrap();
        let reply = bank.handle(&m.shares, &frame).expect("a frame");
        let fc = request[0];
        let start = u16::from_be_bytes([request[1], request[2]]);
        let qty = match fc {
            0x05 | 0x06 => 1,
            _ => u16::from_be_bytes([request[3], request[4]]),
        };
        let exception = reply[MBAP_LEN] & 0x80 != 0;
        if exception {
            prop_assert_eq!(bank.image, before.image, "{} refused {:02X?} but changed the bank", text, request);
        } else {
            for (k, s) in m.shares.iter().enumerate() {
                let was = value_slot(&before.image, s.fmt, s.at);
                let now = value_slot(&bank.image, s.fmt, s.at);
                if !touched(s, fc, start, qty) {
                    prop_assert_eq!(was, now, "{}: {:02X?} changed {}, which it does not reach", text, request, s.name);
                    continue;
                }
                prop_assert!(writable & (1 << k) != 0, "{}: {:02X?} was taken over {}, which is no input", text, request, s.name);
                prop_assert!(!s.locked, "{}: {:02X?} was taken over the locked {}", text, request, s.name);
                let now = now.unwrap();
                prop_assert!(limits_hold(s, now), "{}: {:02X?} left {} at {:?}", text, request, s.name, now);
            }
            // A write answered as taken wrote all it asked for: read back,
            // the addresses hold the request's values, none skipped.
            let (read_fc, req_data) = match fc {
                0x05 => (0x01, vec![u16::from(request[3] == 0xFF)]),
                0x06 => (0x03, vec![u16::from_be_bytes([request[3], request[4]])]),
                0x0F => (
                    0x01,
                    (0..usize::from(qty))
                        .map(|i| u16::from(request[6 + i / 8] >> (i % 8) & 1))
                        .collect(),
                ),
                _ => (
                    0x03,
                    request[6..].chunks(2).map(|w| u16::from_be_bytes([w[0], w[1]])).collect(),
                ),
            };
            let read = mbap::frame(2, 1, &pdu::read(read_fc, start, qty).unwrap()).unwrap();
            let back = bank.handle(&m.shares, &read).expect("a frame");
            prop_assert!(back[MBAP_LEN] & 0x80 == 0, "{}: {:02X?} was taken but its addresses do not read: {:02X?}", text, request, back);
            let body = &back[MBAP_LEN + 2..];
            let got: Vec<u16> = if read_fc == 0x01 {
                (0..usize::from(qty)).map(|i| u16::from(body[i / 8] >> (i % 8) & 1)).collect()
            } else {
                body.chunks(2).map(|w| u16::from_be_bytes([w[0], w[1]])).collect()
            };
            prop_assert_eq!(got, req_data, "{}: {:02X?} was taken but did not write what it asked", text, request);
        }
    }
}
