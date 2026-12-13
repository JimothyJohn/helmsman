//! The write log (docs/EDGE.md, "Guarding what an HMI may change, and the
//! register list", paragraph "The write log", 2026-12-13): every Modbus
//! write request the Skipper answers, written or refused, with when, the
//! IPv4 address it came from, the function, the table, the first address
//! and the count as the request carried them, the shared values that range
//! reaches (four names, then a count of the rest) and, for a refusal, the
//! exception with what it means. The last 64 entries; an identical repeat
//! from the same address with the same result counts up `times`. Reads are
//! not logged. Served as `GET /writes` (a page) and `GET /api/writes`
//! (JSON), both open reads.
//!
//! Requests are real frames answered by the Skipper's own server
//! (`modbus_server::serve`), so the log is judged on what an HMI sends and
//! what it was told.

use helmsman_modbus::{MBAP_LEN, mbap, pdu};
use helmsman_nodecore::http::{self, Read, Request};
use helmsman_nodecore::iomap::{self, Share, Table};
use helmsman_nodecore::modbus_server::{self, ShareBank};
use helmsman_nodecore::router::{self, Effect, Outcome};
use helmsman_nodecore::settings::Settings;
use helmsman_nodecore::writelog::{self, Attempt, KEPT, NAMES, WriteLog};
use proptest::prelude::*;
use serde_json::Value as Json;

/// Every guard the doc names, one share each. The comment says whether
/// the running program takes it as an input (`writable`).
const MAP: &str = "\
share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1
share run_cmd     bool coil:0
share recipe      int  hr:30 locked
share level       real ir:4:f32 unit=mm min=0 max=1200
share out_word    int  hr:40
share lamp        bool coil:5 locked
share flag        bool coil:6
share at_home     bool di:0
share sp          int  hr:0:i16 min=-5 max=5
share edge        int  hr:65535
";
// Inputs: fill_weight, run_cmd, recipe, lamp, sp, edge.
const WRITABLE: u32 = 0b10_0010_0111 | 1 << 8;

const PEER: [u8; 4] = [10, 0, 0, 7];

fn shares() -> Vec<Share> {
    iomap::parse(MAP).unwrap_or_else(|e| panic!("{MAP}: {e}")).shares
}

fn bank() -> ShareBank {
    ShareBank {
        writable: WRITABLE,
        bound: u32::MAX,
        ..ShareBank::default()
    }
}

/// The request frame, the reply the server gave it, and what the log
/// makes of the pair.
fn ask(shares: &[Share], bank: &ShareBank, request_pdu: &[u8]) -> (Vec<u8>, Vec<u8>, Option<Attempt>) {
    let request = mbap::frame(0x1234, 1, request_pdu).unwrap();
    let reply = modbus_server::serve(shares, bank, &request)
        .unwrap_or_else(|| panic!("the server dropped {request:02X?}"))
        .frame;
    let a = writelog::attempt(shares, &request, &reply);
    (request, reply, a)
}

/// The exception code in a reply, if it is one.
fn exception(reply: &[u8]) -> Option<u8> {
    (reply[MBAP_LEN] & 0x80 != 0).then(|| reply[MBAP_LEN + 1])
}

fn f32_words(x: f32) -> [u16; 2] {
    let b = x.to_bits();
    [(b >> 16) as u16, (b & 0xFFFF) as u16]
}

/// One case: the request, then what the entry must say.
struct Case {
    what: &'static str,
    pdu: Vec<u8>,
    function: u8,
    table: Table,
    address: u16,
    count: u16,
    names: &'static [&'static str],
    refused: Option<u8>,
}

#[allow(clippy::too_many_lines)]
fn cases() -> Vec<Case> {
    let fw = |x: f32| f32_words(x);
    let regs = |a: u16, v: &[u16]| pdu::write_registers(a, v).unwrap();
    let coils = |a: u16, v: &[bool]| pdu::write_coils(a, v).unwrap();
    vec![
        // FC 5
        Case {
            what: "FC 5 on an input coil",
            pdu: pdu::write_single(5, 0, 0xFF00),
            function: 5,
            table: Table::Coil,
            address: 0,
            count: 1,
            names: &["run_cmd"],
            refused: None,
        },
        Case {
            what: "FC 5 off an input coil",
            pdu: pdu::write_single(5, 0, 0),
            function: 5,
            table: Table::Coil,
            address: 0,
            count: 1,
            names: &["run_cmd"],
            refused: None,
        },
        Case {
            what: "FC 5 on a locked coil",
            pdu: pdu::write_single(5, 5, 0xFF00),
            function: 5,
            table: Table::Coil,
            address: 5,
            count: 1,
            names: &["lamp"],
            refused: Some(2),
        },
        Case {
            what: "FC 5 on a coil the program does not take",
            pdu: pdu::write_single(5, 6, 0xFF00),
            function: 5,
            table: Table::Coil,
            address: 6,
            count: 1,
            names: &["flag"],
            refused: Some(2),
        },
        Case {
            what: "FC 5 on an unshared coil",
            pdu: pdu::write_single(5, 9, 0xFF00),
            function: 5,
            table: Table::Coil,
            address: 9,
            count: 1,
            names: &[],
            refused: Some(2),
        },
        Case {
            what: "FC 5 on the address of a di share",
            pdu: pdu::write_single(5, 1000, 0xFF00),
            function: 5,
            table: Table::Coil,
            address: 1000,
            count: 1,
            names: &[],
            refused: Some(2),
        },
        Case {
            what: "FC 5 with a value that is neither on nor off",
            pdu: pdu::write_single(5, 0, 0x1234),
            function: 5,
            table: Table::Coil,
            address: 0,
            count: 1,
            names: &["run_cmd"],
            refused: Some(3),
        },
        // FC 6
        Case {
            what: "FC 6 inside the limits",
            pdu: pdu::write_single(6, 0, 3),
            function: 6,
            table: Table::Holding,
            address: 0,
            count: 1,
            names: &["sp"],
            refused: None,
        },
        Case {
            what: "FC 6 at min (-5 as i16)",
            pdu: pdu::write_single(6, 0, 0xFFFB),
            function: 6,
            table: Table::Holding,
            address: 0,
            count: 1,
            names: &["sp"],
            refused: None,
        },
        Case {
            what: "FC 6 above max",
            pdu: pdu::write_single(6, 0, 6),
            function: 6,
            table: Table::Holding,
            address: 0,
            count: 1,
            names: &["sp"],
            refused: Some(3),
        },
        Case {
            what: "FC 6 below min",
            pdu: pdu::write_single(6, 0, 0xFFFA),
            function: 6,
            table: Table::Holding,
            address: 0,
            count: 1,
            names: &["sp"],
            refused: Some(3),
        },
        Case {
            what: "FC 6 to a locked hr",
            pdu: pdu::write_single(6, 30, 7),
            function: 6,
            table: Table::Holding,
            address: 30,
            count: 1,
            names: &["recipe"],
            refused: Some(2),
        },
        Case {
            what: "FC 6 to an output hr",
            pdu: pdu::write_single(6, 40, 7),
            function: 6,
            table: Table::Holding,
            address: 40,
            count: 1,
            names: &["out_word"],
            refused: Some(2),
        },
        Case {
            what: "FC 6 to an unshared hr",
            pdu: pdu::write_single(6, 41, 7),
            function: 6,
            table: Table::Holding,
            address: 41,
            count: 1,
            names: &[],
            refused: Some(2),
        },
        Case {
            what: "FC 6 to the ir address of an ir share",
            pdu: pdu::write_single(6, 4, 7),
            function: 6,
            table: Table::Holding,
            address: 4,
            count: 1,
            names: &[],
            refused: Some(2),
        },
        Case {
            what: "FC 6 to the last address",
            pdu: pdu::write_single(6, 65535, 7),
            function: 6,
            table: Table::Holding,
            address: 65535,
            count: 1,
            names: &["edge"],
            refused: None,
        },
        // FC 15
        Case {
            what: "FC 15 of one input coil",
            pdu: coils(0, &[true]),
            function: 15,
            table: Table::Coil,
            address: 0,
            count: 1,
            names: &["run_cmd"],
            refused: None,
        },
        Case {
            what: "FC 15 across an input, a locked and an output coil",
            pdu: coils(0, &[true; 7]),
            function: 15,
            table: Table::Coil,
            address: 0,
            count: 7,
            names: &["run_cmd", "lamp", "flag"],
            refused: Some(2),
        },
        Case {
            what: "FC 15 of unshared coils",
            pdu: coils(100, &[true; 3]),
            function: 15,
            table: Table::Coil,
            address: 100,
            count: 3,
            names: &[],
            refused: Some(2),
        },
        Case {
            what: "FC 15 whose byte count is not its quantity's",
            pdu: vec![0x0F, 0, 0, 0, 1, 2, 1, 0],
            function: 15,
            table: Table::Coil,
            address: 0,
            count: 1,
            names: &["run_cmd"],
            refused: Some(3),
        },
        Case {
            what: "FC 15 cut after its byte count",
            pdu: vec![0x0F, 0, 0, 0, 9, 2],
            function: 15,
            table: Table::Coil,
            address: 0,
            count: 9,
            names: &["run_cmd", "lamp", "flag"],
            refused: Some(3),
        },
        // FC 16
        Case {
            what: "FC 16 of a real inside its limits",
            pdu: regs(20, &fw(100.0)),
            function: 16,
            table: Table::Holding,
            address: 20,
            count: 2,
            names: &["fill_weight"],
            refused: None,
        },
        Case {
            what: "FC 16 of a real at max",
            pdu: regs(20, &fw(500.0)),
            function: 16,
            table: Table::Holding,
            address: 20,
            count: 2,
            names: &["fill_weight"],
            refused: None,
        },
        Case {
            what: "FC 16 of a real above max",
            pdu: regs(20, &fw(500.1)),
            function: 16,
            table: Table::Holding,
            address: 20,
            count: 2,
            names: &["fill_weight"],
            refused: Some(3),
        },
        Case {
            what: "FC 16 of a real below min",
            pdu: regs(20, &fw(49.9)),
            function: 16,
            table: Table::Holding,
            address: 20,
            count: 2,
            names: &["fill_weight"],
            refused: Some(3),
        },
        Case {
            what: "FC 16 to the second word of a real alone",
            pdu: regs(21, &[0]),
            function: 16,
            table: Table::Holding,
            address: 21,
            count: 1,
            names: &["fill_weight"],
            refused: None,
        },
        Case {
            what: "FC 16 with a byte count that is not its quantity's",
            pdu: vec![0x10, 0, 20, 0, 2, 2, 0x42, 0xC8],
            function: 16,
            table: Table::Holding,
            address: 20,
            count: 2,
            names: &["fill_weight"],
            refused: Some(3),
        },
        Case {
            what: "FC 16 of no registers",
            pdu: vec![0x10, 0, 0, 0, 0, 0],
            function: 16,
            table: Table::Holding,
            address: 0,
            count: 0,
            names: &[],
            refused: Some(3),
        },
        Case {
            what: "FC 16 of 124 registers, one over the limit, its values cut short",
            pdu: {
                let mut p = vec![0x10, 0, 0, 0, 124, 248];
                p.resize(6 + 240, 0);
                p
            },
            function: 16,
            table: Table::Holding,
            address: 0,
            count: 124,
            names: &["fill_weight", "recipe", "out_word", "sp"],
            refused: Some(3),
        },
        Case {
            what: "FC 16 over every hr share, one locked",
            pdu: regs(0, &[0; 41]),
            function: 16,
            table: Table::Holding,
            address: 0,
            count: 41,
            names: &["fill_weight", "recipe", "out_word", "sp"],
            refused: Some(2),
        },
    ]
}

/// Each guard of the doc, through the real server, gives the entry the doc
/// describes: function, table, first address and count as carried, the
/// shares reached in map order, and the exception the HMI was answered.
#[test]
fn every_write_function_written_and_refused_is_logged_as_answered() {
    let shares = shares();
    let bank = bank();
    let mut wrong = Vec::new();
    for c in cases() {
        let (req, reply, a) = ask(&shares, &bank, &c.pdu);
        let Some(a) = a else {
            wrong.push(format!("{}: {req:02X?} -> {reply:02X?} was not logged", c.what));
            continue;
        };
        // The one case whose result the doc leaves open (half of a real).
        let refused = if c.what.contains("second word") {
            a.refused
        } else {
            c.refused
        };
        let want = Attempt {
            function: c.function,
            table: c.table,
            address: c.address,
            count: c.count,
            names: c.names.iter().map(|s| (*s).to_string()).collect(),
            more: 0,
            refused,
        };
        if a.refused != exception(&reply) {
            wrong.push(format!(
                "{}: {req:02X?} -> {reply:02X?}: the log says {:?}, other than the HMI was told",
                c.what, a.refused
            ));
        }
        if a != want {
            wrong.push(format!(
                "{}: {req:02X?} -> {reply:02X?}\n   gave {a:?}\n   want {want:?}",
                c.what
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A write the server refuses is still a write: the doc logs "every Modbus
/// write request the Skipper answers". Read/write multiple registers
/// (FC 23) and mask write register (FC 22) change holding registers; this
/// Skipper refuses them with exception 01, and an HMI set up with either
/// must find out why in the log.
#[test]
fn the_other_write_functions_are_logged_as_refused() {
    let shares = shares();
    let bank = bank();
    for (what, p) in [
        ("FC 22 mask write", vec![0x16, 0, 20, 0xFF, 0xFF, 0, 0]),
        ("FC 23 read/write", vec![0x17, 0, 20, 0, 1, 0, 0, 0, 1, 2, 0, 3]),
    ] {
        let (req, reply, a) = ask(&shares, &bank, &p);
        let code = exception(&reply);
        assert!(code.is_some(), "{what}: the server took {req:02X?}: {reply:02X?}");
        let a = a.unwrap_or_else(|| panic!("{what}: {req:02X?} answered {reply:02X?} left no entry"));
        assert_eq!((a.function, a.refused), (p[0], code), "{what}: {a:?}");
    }
}

/// Reads, functions that write nothing, and requests too short to name
/// their address leave nothing in the log.
#[test]
fn reads_other_functions_and_frames_without_an_address_are_not_logged() {
    let shares = shares();
    let bank = bank();
    let mut pdus: Vec<(&str, Vec<u8>)> = vec![
        ("FC 1", pdu::read(1, 0, 8).unwrap()),
        ("FC 2", pdu::read(2, 0, 8).unwrap()),
        ("FC 3", pdu::read(3, 20, 2).unwrap()),
        ("FC 4", pdu::read(4, 4, 2).unwrap()),
        ("FC 3 refused", pdu::read(3, 99, 1).unwrap()),
        ("FC 8 diagnostics", vec![0x08, 0, 0, 0x12, 0x34]),
        ("FC 43 identification", vec![0x2B, 0x0E, 1, 0]),
        ("FC 65 unknown", vec![0x41, 0, 0, 0, 1]),
        (
            "FC 0x85, an exception code as a request",
            vec![0x85, 0, 0, 0xFF, 0],
        ),
        ("FC 0", vec![0x00, 0, 0, 0, 1]),
    ];
    for fc in [5u8, 6, 15, 16] {
        pdus.push(("a write of its code alone", vec![fc]));
        pdus.push(("a write with half an address", vec![fc, 0]));
    }
    for (what, p) in pdus {
        let (req, reply, a) = ask(&shares, &bank, &p);
        assert_eq!(a, None, "{what}: {req:02X?} -> {reply:02X?}");
    }
}

/// The transaction id and the unit id are not the request: a panel that
/// counts its transaction ids up every cycle is still one request.
#[test]
fn a_panel_writing_every_cycle_takes_one_entry() {
    let shares = shares();
    let bank = bank();
    let mut log = WriteLog::new();
    let p = pdu::write_single(6, 0, 3);
    for tid in 0..500u16 {
        let req = mbap::frame(tid, u8::try_from(tid % 3).unwrap(), &p).unwrap();
        let reply = modbus_server::serve(&shares, &bank, &req).unwrap().frame;
        let a = writelog::attempt(&shares, &req, &reply).unwrap();
        log.push(u64::from(tid) * 10, PEER, a);
    }
    let e: Vec<_> = log.entries().collect();
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!((e[0].seq, e[0].times, e[0].uptime_ms), (1, 500, 4990), "{e:?}");
    assert_eq!(log.dropped(), 0);
}

// ---------------------------------------------------------------- names

/// A range reaching more than four shares names four, in map order, and
/// counts the rest in `more`; a 32-bit share is reached by either word.
#[test]
fn a_range_names_four_in_map_order_and_counts_the_rest() {
    let map = "\
share n5 int hr:105
share n4 int hr:104
share n3 int hr:103
share wide int hr:110:i32
share n2 int hr:102
share n1 int hr:101
share n0 int hr:100
share c0 bool coil:100
";
    let shares = iomap::parse(map).unwrap().shares;
    let bank = ShareBank {
        writable: u32::MAX,
        bound: u32::MAX,
        ..ShareBank::default()
    };
    let at = |a: u16, n: usize| {
        ask(&shares, &bank, &pdu::write_registers(a, &vec![0; n]).unwrap())
            .2
            .unwrap()
    };
    let a = at(100, 6);
    assert_eq!(got(&a), (join(&["n5", "n4", "n3", "n2"]), 2), "{a:?}");
    let a = at(100, 12);
    assert_eq!(got(&a), (join(&["n5", "n4", "n3", "wide"]), 3), "{a:?}");
    let a = at(100, 4);
    assert_eq!(got(&a), (join(&["n3", "n2", "n1", "n0"]), 0), "{a:?}");
    for (addr, n, want) in [
        (110, 1, join(&["wide"])),
        (111, 1, join(&["wide"])),
        (111, 3, join(&["wide"])),
        (109, 1, String::new()),
        (112, 5, String::new()),
    ] {
        let a = at(addr, n);
        assert_eq!(got(&a), (want.clone(), 0), "hr:{addr} x{n}: {a:?}");
    }
    let s = ask(&shares, &bank, &pdu::write_single(6, 111, 0)).2.unwrap();
    assert_eq!(s.names, ["wide"], "FC 6 to the low word: {s:?}");
    // A coil at the same number is another table.
    let c = ask(&shares, &bank, &pdu::write_coils(100, &[true; 8]).unwrap())
        .2
        .unwrap();
    assert_eq!(got(&c), (join(&["c0"]), 0), "{c:?}");
    assert_eq!(NAMES, 4);
}

// ---------------------------------------------------------------- the ring

fn att(address: u16, refused: Option<u8>) -> Attempt {
    Attempt {
        function: 6,
        table: Table::Holding,
        address,
        count: 1,
        names: vec![format!("v{address}")],
        more: 0,
        refused,
    }
}

#[test]
fn the_log_keeps_the_last_64_and_counts_what_went() {
    assert_eq!(KEPT, 64);
    let mut log = WriteLog::new();
    assert_eq!((log.entries().count(), log.dropped()), (0, 0));
    for i in 0..200u16 {
        log.push(u64::from(i), PEER, att(i, None));
        let n = usize::from(i) + 1;
        assert_eq!(log.entries().count(), n.min(KEPT), "after {n}");
        assert_eq!(log.dropped(), (n.saturating_sub(KEPT)) as u64, "after {n}");
    }
    let e: Vec<_> = log.entries().collect();
    let seqs: Vec<u64> = e.iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        (137..=200).collect::<Vec<u64>>(),
        "oldest first, the oldest gone"
    );
    let addrs: Vec<u16> = e.iter().map(|e| e.attempt.address).collect();
    assert_eq!(addrs, (136..200).collect::<Vec<u16>>());
}

/// The doc: "the same request from the same address with the same result,
/// repeated, counts up `times` on its entry"; anything else is a new one.
#[test]
fn only_the_same_request_from_the_same_address_with_the_same_result_counts_up() {
    let base = att(7, None);
    let variants: Vec<(&str, [u8; 4], Attempt)> = vec![
        ("another peer", [10, 0, 0, 8], base.clone()),
        ("another address", PEER, att(8, None)),
        (
            "another count",
            PEER,
            Attempt {
                count: 2,
                ..base.clone()
            },
        ),
        (
            "another function",
            PEER,
            Attempt {
                function: 16,
                ..base.clone()
            },
        ),
        (
            "another table",
            PEER,
            Attempt {
                table: Table::Coil,
                function: 5,
                ..base.clone()
            },
        ),
        ("refused, not written", PEER, att(7, Some(2))),
    ];
    for (what, peer, other) in variants {
        let mut log = WriteLog::new();
        log.push(1, PEER, base.clone());
        log.push(2, PEER, base.clone());
        log.push(3, peer, other.clone());
        let e: Vec<_> = log.entries().collect();
        assert_eq!(e.len(), 2, "{what}: {e:?}");
        assert_eq!((e[0].times, e[0].seq, e[0].uptime_ms), (2, 1, 2), "{what}: {e:?}");
        assert_eq!((e[1].times, e[1].seq, e[1].peer), (1, 2, peer), "{what}: {e:?}");
        assert_eq!(e[1].attempt, other, "{what}");
    }
    // Refused with another exception is another result: its why differs.
    let mut log = WriteLog::new();
    log.push(1, PEER, att(7, Some(2)));
    log.push(2, PEER, att(7, Some(3)));
    assert_eq!(
        log.entries().count(),
        2,
        "02 then 03: {:?}",
        log.entries().collect::<Vec<_>>()
    );
}

#[test]
fn a_flood_of_one_request_pushes_nothing_out() {
    let mut log = WriteLog::new();
    for i in 0..10u16 {
        log.push(u64::from(i), PEER, att(i, None));
    }
    for t in 0..100_000u64 {
        log.push(1000 + t, [10, 0, 0, 99], att(500, Some(2)));
    }
    let e: Vec<_> = log.entries().collect();
    assert_eq!(e.len(), 11);
    assert_eq!(log.dropped(), 0);
    let last = e.last().unwrap();
    assert_eq!(
        (last.times, last.seq, last.uptime_ms),
        (100_000, 11, 100_999),
        "{last:?}"
    );
    assert_eq!(e[0].attempt.address, 0, "the first is still there");
}

#[test]
fn two_alternating_requests_do_fill_it() {
    let mut log = WriteLog::new();
    log.push(0, PEER, att(999, None));
    for i in 0..200u64 {
        log.push(i + 1, PEER, att(u16::from(i % 2 == 0), None));
    }
    assert_eq!(log.entries().count(), KEPT);
    assert_eq!(log.dropped(), 201 - KEPT as u64);
    assert!(
        log.entries().all(|e| e.times == 1 && e.attempt.address < 2),
        "{:?}",
        log.entries().collect::<Vec<_>>()
    );
    assert_eq!(log.entries().next_back().unwrap().seq, 201);
}

// ---------------------------------------------------------------- JSON

fn filled() -> WriteLog {
    let mut log = WriteLog::new();
    log.push(1_000, [192, 168, 33, 9], att(30, Some(2)));
    log.push(2_000, PEER, att(0, None));
    log.push(2_500, PEER, att(0, None));
    log.push(3_000, [255, 255, 255, 255], att(20, Some(3)));
    log
}

#[test]
fn the_json_is_newest_first_with_the_fields_the_doc_names() {
    let j = writelog::json(&filled(), 9_000, None);
    assert_eq!(j["uptime_ms"], 9_000, "{j}");
    assert_eq!(j["kept"], 64, "{j}");
    assert_eq!(j["dropped"], 0, "{j}");
    let w = j["writes"].as_array().unwrap_or_else(|| panic!("{j}"));
    assert_eq!(w.len(), 3, "{j}");
    let seqs: Vec<_> = w.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, [3, 2, 1], "newest first: {j}");
    let fields = [
        "seq",
        "uptime_ms",
        "unix_ms",
        "peer",
        "function",
        "table",
        "address",
        "count",
        "names",
        "more",
        "result",
        "exception",
        "why",
        "times",
    ];
    for e in w {
        let mut keys: Vec<_> = e.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut want = fields.to_vec();
        want.sort_unstable();
        assert_eq!(keys, want, "{e}");
        assert_eq!(e["unix_ms"], Json::Null, "no clock set: {e}");
    }
    assert_eq!(w[0]["peer"], "255.255.255.255");
    assert_eq!(w[1]["peer"], "10.0.0.7");
    assert_eq!(w[2]["peer"], "192.168.33.9");
    assert_eq!(
        (&w[1]["times"], &w[1]["uptime_ms"]),
        (&Json::from(2), &Json::from(2_500)),
        "{j}"
    );
    assert_eq!(
        (
            &w[0]["function"],
            &w[0]["table"],
            &w[0]["address"],
            &w[0]["count"]
        ),
        (&Json::from(6), &Json::from("hr"), &Json::from(20), &Json::from(1))
    );
    assert_eq!(w[0]["names"], serde_json::json!(["v20"]));
    assert_eq!(w[0]["more"], 0);
}

#[test]
fn result_exception_and_why_agree() {
    let mut log = filled();
    for code in [1u8, 2, 3, 4, 0x0B] {
        log.push(
            10_000 + u64::from(code),
            PEER,
            att(100 + u16::from(code), Some(code)),
        );
    }
    let j = writelog::json(&log, 20_000, None);
    for e in j["writes"].as_array().unwrap() {
        match e["result"].as_str() {
            Some("written") => {
                assert_eq!((&e["exception"], &e["why"]), (&Json::Null, &Json::Null), "{e}");
            }
            Some("refused") => {
                let code = u8::try_from(e["exception"].as_u64().unwrap_or_else(|| panic!("{e}"))).unwrap();
                let why = e["why"].as_str().unwrap_or_else(|| panic!("{e}"));
                assert_eq!(why, writelog::why(code), "{e}");
                assert!(!why.trim().is_empty(), "{e}");
            }
            _ => panic!("result is written or refused: {e}"),
        }
    }
    // What 02 and 03 mean on this node, told apart and in words.
    assert_ne!(writelog::why(2), writelog::why(3));
    assert!(writelog::why(2).contains("locked"), "{}", writelog::why(2));
    assert!(writelog::why(3).contains("limits"), "{}", writelog::why(3));
}

#[test]
fn with_the_clock_set_unix_ms_is_the_offset_plus_the_uptime() {
    let off = 1_765_600_000_000u64;
    let j = writelog::json(&filled(), 9_000, Some(off));
    let w = j["writes"].as_array().unwrap();
    for e in w {
        assert_eq!(
            e["unix_ms"].as_u64(),
            Some(off + e["uptime_ms"].as_u64().unwrap()),
            "{e}"
        );
    }
    assert_eq!(w[1]["unix_ms"], off + 2_500, "the newest time of a repeat");
}

#[test]
fn dropped_and_kept_in_the_json_after_overflow() {
    let mut log = WriteLog::new();
    for i in 0..100u16 {
        log.push(u64::from(i), PEER, att(i, None));
    }
    let j = writelog::json(&log, 100, None);
    assert_eq!(
        (&j["kept"], &j["dropped"]),
        (&Json::from(64), &Json::from(36)),
        "{j}"
    );
    let w = j["writes"].as_array().unwrap();
    assert_eq!(w.len(), 64);
    assert_eq!((&w[0]["seq"], &w[63]["seq"]), (&Json::from(100), &Json::from(37)));
}

#[test]
fn peer_text_is_dotted_decimal() {
    for (p, t) in [
        ([0, 0, 0, 0], "0.0.0.0"),
        ([255, 255, 255, 255], "255.255.255.255"),
        ([192, 168, 33, 56], "192.168.33.56"),
        ([10, 0, 100, 1], "10.0.100.1"),
    ] {
        assert_eq!(writelog::peer_text(p), t);
    }
}

// ---------------------------------------------------------------- page

#[test]
fn the_empty_page_says_nothing_has_written() {
    let p = writelog::page(&WriteLog::new(), 5_000, None);
    assert!(p.starts_with("<!doctype html>"), "{p}");
    assert!(p.contains("Nothing has tried to change a shared value"), "{p}");
    assert!(!p.contains("<td>"), "{p}");
}

#[test]
fn the_page_is_newest_first_and_says_what_a_refusal_means() {
    let mut log = WriteLog::new();
    log.push(1_000, [192, 168, 33, 9], att(1111, Some(2)));
    log.push(2_000, PEER, att(2222, None));
    log.push(3_000, PEER, att(3333, Some(3)));
    let p = writelog::page(&log, 9_000, None);
    let at = |s: &str| p.find(s).unwrap_or_else(|| panic!("{s} not on the page: {p}"));
    assert!(
        at("3333") < at("2222") && at("2222") < at("1111"),
        "newest first: {p}"
    );
    assert!(p.contains("192.168.33.9") && p.contains("10.0.0.7"), "{p}");
    assert!(
        p.contains(writelog::why(2)) && p.contains(writelog::why(3)),
        "{p}"
    );
    assert!(p.contains("written"), "{p}");
    assert!(p.contains("v1111"), "the shares a write reached: {p}");
}

/// Names are identifiers today, but the page must hold its escaping if
/// that ever changes: nothing in an entry reaches the page as markup.
#[test]
fn nothing_in_an_entry_is_markup_on_the_page() {
    let mut log = WriteLog::new();
    let evil = [
        "<script>alert(1)</script>",
        "\"><img src=x onerror=alert(1)>",
        "a&b",
        "</td></tr></table><h1>x",
    ];
    log.push(
        1,
        PEER,
        Attempt {
            names: evil.iter().map(|s| (*s).to_string()).collect(),
            more: 9,
            ..att(1, Some(2))
        },
    );
    let p = writelog::page(&log, 2, None);
    for bad in ["<script", "<img", "</table><h1>", "a&b"] {
        assert!(!p.contains(bad), "{bad:?} reached the page: {p}");
    }
    assert!(p.contains("&lt;script&gt;"), "{p}");
    assert!(p.contains("a&amp;b"), "{p}");
}

// ---------------------------------------------------------------- routes

fn req(method: &str, path: &str, auth: &str) -> Request {
    let text = format!("{method} {path} HTTP/1.1\r\n{auth}Content-Length: 0\r\n\r\n");
    match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{path}: {other:?}"),
    }
}

fn node() -> Settings {
    Settings {
        token: "secret".into(),
        ..Settings::default()
    }
}

/// `router::writes` serves the log: the page as HTML, the JSON as JSON.
#[test]
fn the_reply_to_read_writes_is_the_page_or_the_json() {
    let log = filled();
    let r = router::writes(&log, 9_000, Some(7), true);
    assert_eq!((r.status, r.content_type), (200, "text/html; charset=utf-8"));
    assert_eq!(
        String::from_utf8(r.body).unwrap(),
        writelog::page(&log, 9_000, Some(7))
    );
    let r = router::writes(&log, 9_000, Some(7), false);
    assert_eq!(r.status, 200);
    assert!(
        r.content_type.starts_with("application/json"),
        "{}",
        r.content_type
    );
    let j: Json = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(j, writelog::json(&log, 9_000, Some(7)));
}

/// Both are open reads, as the doc says; the `/api` 404 lists `writes`.
#[test]
fn the_routes_are_open_reads_and_the_404_names_them() {
    let v = blank_view();
    for (path, page) in [
        ("/writes", true),
        ("/api/writes", false),
        ("/api/writes?x=1", false),
    ] {
        for auth in ["", "Authorization: Bearer wrong\r\n"] {
            match router::handle(&req("GET", path, auth), &v, &node()) {
                Outcome::Effect(Effect::ReadWrites { page: p }) => assert_eq!(p, page, "{path}"),
                other => panic!("GET {path} with {auth:?}: {other:?}"),
            }
        }
    }
    match router::handle(&req("GET", "/api/nope", ""), &v, &node()) {
        Outcome::Reply(r) => {
            assert_eq!(r.status, 404);
            let t = String::from_utf8(r.body).unwrap();
            assert!(t.contains("writes"), "{t}");
        }
        other => panic!("{other:?}"),
    }
}

fn blank_view() -> helmsman_nodecore::api::NodeView {
    use helmsman_nodecore::api::NodeView;
    NodeView {
        module: None,
        signals: Vec::new(),
        devices: Vec::new(),
        seq: 0,
        at_ms: 0,
        uptime_ms: 0,
        clock_offset_ms: None,
        heap_used: 0,
        heap_peak: 0,
        heap_size: 0,
        heap_external: None,
        mac: [0x02, 0, 0, 0, 0, 1],
        ip: None,
        link_up: false,
        version: "test",
        board: "test",
        io_map: String::new(),
        shares: Vec::new(),
        one_block: false,
        check: None,
        firmware: None,
        keeps_stop: true,
        stopped: None,
        map_error: None,
    }
}

// ---------------------------------------------------------------- hostile

/// Every cut of every request, against every cut of its reply: the log
/// never panics on bytes a peer sent or a reply it was given.
#[test]
fn no_cut_of_a_request_or_its_reply_panics() {
    let shares = shares();
    let bank = bank();
    for c in cases() {
        let (req, reply, _) = ask(&shares, &bank, &c.pdu);
        for i in 0..=req.len() {
            for j in 0..=reply.len() {
                let _ = writelog::attempt(&shares, &req[..i], &reply[..j]);
            }
        }
    }
}

/// A write whose range runs past the last address names what it reaches
/// and does not overflow.
#[test]
fn a_range_past_the_last_address_is_logged_without_overflow() {
    let shares = shares();
    let bank = bank();
    for p in [
        vec![0x10, 0xFF, 0xFF, 0xFF, 0xFF, 0],
        vec![0x10, 0xFF, 0xFF, 0x00, 0x7B, 0xF6],
        vec![0x0F, 0xFF, 0xFF, 0xFF, 0xFF, 0],
    ] {
        let (req, reply, a) = ask(&shares, &bank, &p);
        let a = a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?}"));
        assert_eq!(a.refused, exception(&reply), "{a:?}");
        assert!(a.refused.is_some(), "{a:?}");
        assert_eq!(a.address, 0xFFFF);
        assert_eq!(
            a.count,
            u16::from_be_bytes([p[3], p[4]]),
            "as the request carried it"
        );
        if p[0] == 0x10 {
            assert_eq!(a.names, ["edge"], "{a:?}");
        }
    }
}

fn naive_reached(shares: &[Share], table: Table, start: u16, count: u16) -> Vec<String> {
    let (b0, b1) = (u32::from(start), u32::from(start) + u32::from(count));
    shares
        .iter()
        .filter(|s| {
            s.table == table && u32::from(s.addr) < b1 && b0 < u32::from(s.addr) + u32::from(s.words())
        })
        .map(|s| s.name.clone())
        .collect()
}

fn write_pdu() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        (any::<u16>(), any::<u16>()).prop_map(|(a, v)| pdu::write_single(5, a, v)),
        (0u16..64, prop_oneof![Just(0u16), Just(0xFF00)]).prop_map(|(a, v)| pdu::write_single(5, a, v)),
        (prop_oneof![0u16..64, any::<u16>()], any::<u16>()).prop_map(|(a, v)| pdu::write_single(6, a, v)),
        (0u16..64, prop::collection::vec(any::<bool>(), 1..40))
            .prop_map(|(a, v)| pdu::write_coils(a, &v).unwrap()),
        (0u16..64, prop::collection::vec(any::<u16>(), 1..50))
            .prop_map(|(a, v)| pdu::write_registers(a, &v).unwrap()),
        // Headers that lie about their quantity or byte count.
        (
            prop_oneof![Just(0x0Fu8), Just(0x10)],
            prop_oneof![0u16..80, any::<u16>()],
            prop_oneof![Just(0u16), 0u16..200, any::<u16>()],
            any::<u8>(),
            prop::collection::vec(any::<u8>(), 0..20)
        )
            .prop_map(|(fc, a, q, n, rest)| {
                let mut p = vec![fc];
                p.extend(a.to_be_bytes());
                p.extend(q.to_be_bytes());
                p.push(n);
                p.extend(rest);
                p
            }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 3000, ..ProptestConfig::default() })]

    /// For any write the server answers, the entry is the request as
    /// carried and the answer as given, and its names are the shares a
    /// naive overlap finds, four kept and the rest counted.
    #[test]
    fn an_entry_is_the_request_and_the_answer(p in write_pdu()) {
        let shares = shares();
        let bank = bank();
        let (req, reply, a) = ask(&shares, &bank, &p);
        let a = a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?} left no entry"));
        prop_assert_eq!(a.refused, exception(&reply));
        prop_assert_eq!(a.function, p[0]);
        let table = if matches!(p[0], 5 | 15) { Table::Coil } else { Table::Holding };
        prop_assert_eq!(a.table, table);
        let start = u16::from_be_bytes([p[1], p[2]]);
        prop_assert_eq!(a.address, start);
        let count = if matches!(p[0], 5 | 6) { 1 } else { u16::from_be_bytes([p[3], p[4]]) };
        prop_assert_eq!(a.count, count);
        let reached = naive_reached(&shares, table, start, count);
        let kept = reached.len().min(NAMES);
        prop_assert_eq!(&a.names[..], &reached[..kept], "{:02X?}", req);
        prop_assert_eq!(usize::from(a.more), reached.len() - kept);
    }

    /// Any bytes at all, as request and reply.
    #[test]
    fn garbage_never_panics(
        fc in prop_oneof![Just(5u8), Just(6), Just(15), Just(16), Just(22), Just(23), any::<u8>()],
        rest in prop::collection::vec(any::<u8>(), 0..300),
        reply in prop::collection::vec(any::<u8>(), 0..20),
        head in prop::collection::vec(any::<u8>(), 0..=MBAP_LEN),
    ) {
        let mut req = head;
        req.push(fc);
        req.extend(rest);
        let mut log = WriteLog::new();
        if let Some(a) = writelog::attempt(&shares(), &req, &reply) {
            log.push(0, PEER, a);
        }
        let _ = writelog::json(&log, 1_000_000, Some(1_765_600_000_000));
        let _ = writelog::page(&log, 1_000_000, Some(1_765_600_000_000));
    }
}

fn got(a: &Attempt) -> (String, u16) {
    (a.names.join(","), a.more)
}

fn join(names: &[&str]) -> String {
    names.join(",")
}

/// Without a clock the page tells how long ago; once entries have gone it
/// says so, as `dropped` does in the JSON.
#[test]
fn the_page_says_how_long_ago_and_that_older_ones_went() {
    let mut log = WriteLog::new();
    log.push(1_000, PEER, att(1, None));
    let p = writelog::page(&log, 9_500, None);
    assert!(p.contains("8 s ago"), "{p}");
    assert!(!p.contains("gone"), "{p}");
    for i in 0..u16::try_from(KEPT).unwrap() {
        log.push(2_000, PEER, att(100 + i, None));
    }
    assert_eq!(log.dropped(), 1);
    let p = writelog::page(&log, 9_500, None);
    assert!(p.contains("older attempts have gone"), "{p}");
}

// ---------------------------------------------------------------- round 2
//
// docs/EDGE.md as of 02ccb49b: FC 22 and FC 23 are listed, refused with
// 01, an FC 23 by its write half; a request cut before its count is
// listed with a count of 0 and no names; the page gives the time in UTC
// once the clock was set.

/// FC 23 carries a read range and a write range. The entry is the write
/// half: its start, its quantity, and the shares it reaches, not those
/// the read half reaches.
#[test]
fn an_fc_23_is_listed_by_its_write_half() {
    let map = "\
share rd_a int hr:10
share rd_b int hr:11
share wr_a int hr:50
share wr_b int hr:51:i32
";
    let shares = iomap::parse(map).unwrap().shares;
    let bank = ShareBank {
        writable: u32::MAX,
        bound: u32::MAX,
        ..ShareBank::default()
    };
    // Read hr:10 x2, write hr:51 x2 (four bytes).
    let p = vec![0x17, 0, 10, 0, 2, 0, 51, 0, 2, 4, 0, 1, 0, 2];
    let (req, reply, a) = ask(&shares, &bank, &p);
    let a = a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?} left no entry"));
    assert_eq!(exception(&reply), Some(1), "{reply:02X?}");
    let want = Attempt {
        function: 0x17,
        table: Table::Holding,
        address: 51,
        count: 2,
        names: vec!["wr_b".into()],
        more: 0,
        refused: Some(1),
    };
    assert_eq!(a, want, "{req:02X?}");
    // The write range reaches two shares, the read range none.
    let p = vec![0x17, 0, 200, 0, 5, 0, 50, 0, 3, 6, 0, 0, 0, 0, 0, 0];
    let a = ask(&shares, &bank, &p).2.unwrap();
    assert_eq!(
        (a.address, a.count, got(&a)),
        (50, 3, (join(&["wr_a", "wr_b"]), 0)),
        "{a:?}"
    );
    // Read and write ranges the same length but apart: still the write's.
    let p = vec![0x17, 0, 10, 0, 1, 0, 50, 0, 1, 2, 0, 0];
    let a = ask(&shares, &bank, &p).2.unwrap();
    assert_eq!(
        (a.address, a.count, got(&a)),
        (50, 1, (join(&["wr_a"]), 0)),
        "{a:?}"
    );
}

/// FC 22 names one holding register, as FC 6 does.
#[test]
fn an_fc_22_is_listed_refused_with_01() {
    let shares = shares();
    let bank = bank();
    let (req, reply, a) = ask(&shares, &bank, &[0x16, 0, 20, 0xFF, 0xFF, 0, 0]);
    let a = a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?} left no entry"));
    let want = Attempt {
        function: 0x16,
        table: Table::Holding,
        address: 20,
        count: 1,
        names: vec!["fill_weight".into()],
        more: 0,
        refused: Some(1),
    };
    assert_eq!(a, want, "{reply:02X?}");
    let j = {
        let mut log = WriteLog::new();
        log.push(5, PEER, a);
        writelog::json(&log, 6, None)
    };
    let e = &j["writes"][0];
    assert_eq!(
        (&e["result"], &e["exception"], &e["why"]),
        (
            &Json::from("refused"),
            &Json::from(1),
            &Json::from(writelog::why(1))
        ),
        "{j}"
    );
}

/// A write cut before its count is listed with a count of 0 and no names;
/// cut before its address, it is not listed.
#[test]
fn a_write_cut_before_its_count_is_listed_with_none() {
    let shares = shares();
    let bank = bank();
    for (p, address) in [
        (vec![0x10, 0, 20], 20),
        (vec![0x10, 0, 20, 0], 20),
        (vec![0x0F, 0, 7], 7),
        (vec![0x0F, 0, 7, 0], 7),
        // FC 23: the write address is bytes 5-6 and its count 7-8.
        (vec![0x17, 0, 10, 0, 1, 0, 20], 20),
        (vec![0x17, 0, 10, 0, 1, 0, 20, 0], 20),
    ] {
        let (req, reply, a) = ask(&shares, &bank, &p);
        let a = a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?} left no entry"));
        assert_eq!(
            (a.function, a.address, a.count, got(&a)),
            (p[0], address, 0, (String::new(), 0)),
            "{req:02X?}: {a:?}"
        );
        assert_eq!(a.refused, exception(&reply), "{a:?}");
        assert!(a.refused.is_some(), "{a:?}");
    }
    for p in [
        vec![0x16],
        vec![0x16, 0],
        vec![0x17, 0, 20, 0, 1],
        vec![0x17, 0, 20, 0, 1, 0],
    ] {
        let (req, reply, a) = ask(&shares, &bank, &p);
        assert_eq!(a, None, "{req:02X?} -> {reply:02X?}");
    }
}

/// A day-by-day count from 1970, sharing nothing with a day-number
/// formula: the oracle for `utc`.
fn naive_utc(unix_s: u64) -> String {
    let mut days = unix_s / 86_400;
    let mut y = 1970;
    loop {
        let n = if leap(y) { 366 } else { 365 };
        if days < n {
            break;
        }
        days -= n;
        y += 1;
    }
    let lens = [
        31,
        if leap(y) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut m = 0;
    while days >= lens[m] {
        days -= lens[m];
        m += 1;
    }
    let s = unix_s % 86_400;
    format!(
        "{y:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        m + 1,
        days + 1,
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

#[test]
fn utc_gives_the_civil_date_and_time() {
    // Reference values from Python's datetime (UTC).
    for (unix_s, text) in [
        (0, "1970-01-01 00:00:00 UTC"),
        (86_399, "1970-01-01 23:59:59 UTC"),
        (68_169_600, "1972-02-29 00:00:00 UTC"),
        (946_684_799, "1999-12-31 23:59:59 UTC"),
        (946_684_800, "2000-01-01 00:00:00 UTC"),
        (951_782_400, "2000-02-29 00:00:00 UTC"),
        (951_868_799, "2000-02-29 23:59:59 UTC"),
        (951_868_800, "2000-03-01 00:00:00 UTC"),
        (1_709_208_000, "2024-02-29 12:00:00 UTC"),
        (1_767_225_599, "2025-12-31 23:59:59 UTC"),
        (1_767_225_600, "2026-01-01 00:00:00 UTC"),
        (4_102_444_799, "2099-12-31 23:59:59 UTC"),
        (4_107_542_399, "2100-02-28 23:59:59 UTC"),
        (4_107_542_400, "2100-03-01 00:00:00 UTC"),
    ] {
        assert_eq!(writelog::utc(unix_s * 1000), text, "{unix_s} s");
        assert_eq!(writelog::utc(unix_s * 1000 + 999), text, "{unix_s} s and 999 ms");
    }
    assert_eq!(writelog::utc(1_765_600_002_500), "2025-12-13 04:26:42 UTC");
}

/// Every day from 1970 to 2200, at its first and last second, against
/// the day-by-day count.
#[test]
fn utc_agrees_with_a_day_by_day_count_to_2200() {
    let end = naive_end_of(2200);
    let mut day = 0u64;
    while day < end {
        for s in [day * 86_400, day * 86_400 + 43_210, day * 86_400 + 86_399] {
            assert_eq!(writelog::utc(s * 1000), naive_utc(s), "{s} s");
        }
        day += 1;
    }
}

fn naive_end_of(year: u64) -> u64 {
    (1970..year).map(|y| if leap(y) { 366 } else { 365 }).sum()
}

/// No time a clock can be set to makes the page or `utc` panic.
#[test]
fn utc_takes_any_number() {
    for ms in [
        u64::MAX,
        u64::MAX - 1,
        u64::MAX / 2,
        253_402_300_799_999,
        253_402_300_800_000,
    ] {
        let t = writelog::utc(ms);
        assert!(t.ends_with(" UTC"), "{ms}: {t}");
    }
    let mut log = WriteLog::new();
    log.push(u64::MAX, PEER, att(1, None));
    let p = writelog::page(&log, u64::MAX, Some(u64::MAX));
    assert!(p.contains(" UTC"), "{p}");
}

#[test]
fn the_page_gives_utc_once_the_clock_is_set_and_seconds_ago_before() {
    let mut log = WriteLog::new();
    log.push(2_500, PEER, att(1, None));
    let set = writelog::page(&log, 9_500, Some(1_765_600_000_000));
    assert!(set.contains("2025-12-13 04:26:42 UTC"), "{set}");
    assert!(
        !set.contains("ms since 1970") && !set.contains("1765600002500"),
        "{set}"
    );
    let unset = writelog::page(&log, 9_500, None);
    assert!(unset.contains("7 s ago") && !unset.contains("UTC"), "{unset}");
    // The JSON keeps the number.
    let j = writelog::json(&log, 9_500, Some(1_765_600_000_000));
    assert_eq!(j["writes"][0]["unix_ms"], 1_765_600_002_500_u64, "{j}");
}

/// Gregorian: every fourth year, but not a century unless its number
/// divides by 400.
fn leap(y: u64) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
}
