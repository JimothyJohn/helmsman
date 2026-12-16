//! The write log (docs/EDGE.md, "Guarding what an HMI may change, and the
//! register list", paragraph "The write log"): every Modbus write request
//! the Skipper answers, written or refused, with when, the IPv4 address it
//! came from, the function, the table, the first address and the count as
//! the request carried them, the shared values that range reaches (four
//! names, then a count of the rest) with what each was asked to become,
//! the request's first eight values as sent, and for a refusal the
//! exception with what it means. Three rules decide what it holds: the
//! same request (function, address, count and values) from the same
//! address with the same result is one entry wherever it is, and becomes
//! the newest; a different value is a different entry; written (64) and
//! refused (32) are kept apart. Reads are not logged. Served as
//! `GET /writes` (a page) and `GET /api/writes` (JSON), both open reads.
//!
//! Requests are real frames answered by the Skipper's own server
//! (`modbus_server::serve`), so the log is judged on what an HMI sends and
//! what it was told.

use helmsman_modbus::{MBAP_LEN, mbap, pdu};
use helmsman_nodecore::http::{self, Read, Request};
use helmsman_nodecore::iomap::{self, Fmt, Share, Table};
use helmsman_nodecore::modbus_server::{self, ShareBank};
use helmsman_nodecore::router::{self, Effect, Outcome};
use helmsman_nodecore::settings::Settings;
use helmsman_nodecore::writelog::{self, Asked, Attempt, DATA, KEPT, KEPT_REFUSED, NAMES, WriteLog};
use proptest::prelude::*;
use serde_json::{Value as Json, json};

/// Every guard the doc names, one share each.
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

const PEER: Option<[u8; 4]> = Some([10, 0, 0, 7]);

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

fn open_bank() -> ShareBank {
    ShareBank {
        writable: u32::MAX,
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

/// What the log makes of one write, which must be logged.
#[track_caller]
fn logged(shares: &[Share], bank: &ShareBank, request_pdu: &[u8]) -> Attempt {
    let (req, reply, a) = ask(shares, bank, request_pdu);
    a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?} left no entry"))
}

/// The exception code in a reply, if it is one.
fn exception(reply: &[u8]) -> Option<u8> {
    (reply[MBAP_LEN] & 0x80 != 0).then(|| reply[MBAP_LEN + 1])
}

fn f32_words(x: f32) -> [u16; 2] {
    let b = x.to_bits();
    [(b >> 16) as u16, (b & 0xFFFF) as u16]
}

/// The names of the shares an attempt reaches, as the log keeps them.
fn names(a: &Attempt, shares: &[Share]) -> Vec<String> {
    a.reached()
        .iter()
        .map(|&k| shares[usize::from(k)].name.clone())
        .collect()
}

fn got(a: &Attempt, shares: &[Share]) -> (String, u16) {
    (names(a, shares).join(","), a.more)
}

fn join(names: &[&str]) -> String {
    names.join(",")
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
    let fw = f32_words;
    let regs = |a: u16, v: &[u16]| pdu::write_registers(a, v).unwrap();
    let coils = |a: u16, v: &[bool]| pdu::write_coils(a, v).unwrap();
    let c = |what, pdu, function, table, address, count, names, refused| Case {
        what,
        pdu,
        function,
        table,
        address,
        count,
        names,
        refused,
    };
    let (coil, hr) = (Table::Coil, Table::Holding);
    vec![
        // FC 5
        c(
            "FC 5 on an input coil",
            pdu::write_single(5, 0, 0xFF00),
            5,
            coil,
            0,
            1,
            &["run_cmd"],
            None,
        ),
        c(
            "FC 5 off an input coil",
            pdu::write_single(5, 0, 0),
            5,
            coil,
            0,
            1,
            &["run_cmd"],
            None,
        ),
        c(
            "FC 5 on a locked coil",
            pdu::write_single(5, 5, 0xFF00),
            5,
            coil,
            5,
            1,
            &["lamp"],
            Some(2),
        ),
        c(
            "FC 5 on a coil the program does not take",
            pdu::write_single(5, 6, 0xFF00),
            5,
            coil,
            6,
            1,
            &["flag"],
            Some(2),
        ),
        c(
            "FC 5 on an unshared coil",
            pdu::write_single(5, 9, 0xFF00),
            5,
            coil,
            9,
            1,
            &[],
            Some(2),
        ),
        c(
            "FC 5 on the address of a di share",
            pdu::write_single(5, 1000, 0xFF00),
            5,
            coil,
            1000,
            1,
            &[],
            Some(2),
        ),
        c(
            "FC 5 with a value that is neither on nor off",
            pdu::write_single(5, 0, 0x1234),
            5,
            coil,
            0,
            1,
            &["run_cmd"],
            Some(3),
        ),
        // FC 6
        c(
            "FC 6 inside the limits",
            pdu::write_single(6, 0, 3),
            6,
            hr,
            0,
            1,
            &["sp"],
            None,
        ),
        c(
            "FC 6 at min (-5 as i16)",
            pdu::write_single(6, 0, 0xFFFB),
            6,
            hr,
            0,
            1,
            &["sp"],
            None,
        ),
        c(
            "FC 6 above max",
            pdu::write_single(6, 0, 6),
            6,
            hr,
            0,
            1,
            &["sp"],
            Some(3),
        ),
        c(
            "FC 6 below min",
            pdu::write_single(6, 0, 0xFFFA),
            6,
            hr,
            0,
            1,
            &["sp"],
            Some(3),
        ),
        c(
            "FC 6 to a locked hr",
            pdu::write_single(6, 30, 7),
            6,
            hr,
            30,
            1,
            &["recipe"],
            Some(2),
        ),
        c(
            "FC 6 to an output hr",
            pdu::write_single(6, 40, 7),
            6,
            hr,
            40,
            1,
            &["out_word"],
            Some(2),
        ),
        c(
            "FC 6 to an unshared hr",
            pdu::write_single(6, 41, 7),
            6,
            hr,
            41,
            1,
            &[],
            Some(2),
        ),
        c(
            "FC 6 to the ir address of an ir share",
            pdu::write_single(6, 4, 7),
            6,
            hr,
            4,
            1,
            &[],
            Some(2),
        ),
        c(
            "FC 6 to the last address",
            pdu::write_single(6, 65535, 7),
            6,
            hr,
            65535,
            1,
            &["edge"],
            None,
        ),
        // FC 15
        c(
            "FC 15 of one input coil",
            coils(0, &[true]),
            15,
            coil,
            0,
            1,
            &["run_cmd"],
            None,
        ),
        c(
            "FC 15 across an input, a locked and an output coil",
            coils(0, &[true; 7]),
            15,
            coil,
            0,
            7,
            &["run_cmd", "lamp", "flag"],
            Some(2),
        ),
        c(
            "FC 15 of unshared coils",
            coils(100, &[true; 3]),
            15,
            coil,
            100,
            3,
            &[],
            Some(2),
        ),
        c(
            "FC 15 whose byte count is not its quantity's",
            vec![0x0F, 0, 0, 0, 1, 2, 1, 0],
            15,
            coil,
            0,
            1,
            &["run_cmd"],
            Some(3),
        ),
        c(
            "FC 15 cut after its byte count",
            vec![0x0F, 0, 0, 0, 9, 2],
            15,
            coil,
            0,
            9,
            &["run_cmd", "lamp", "flag"],
            Some(3),
        ),
        c(
            "FC 15 of no coils",
            vec![0x0F, 0, 5, 0, 0, 0],
            15,
            coil,
            5,
            0,
            &[],
            Some(3),
        ),
        // FC 16
        c(
            "FC 16 of a real inside its limits",
            regs(20, &fw(100.0)),
            16,
            hr,
            20,
            2,
            &["fill_weight"],
            None,
        ),
        c(
            "FC 16 of a real at max",
            regs(20, &fw(500.0)),
            16,
            hr,
            20,
            2,
            &["fill_weight"],
            None,
        ),
        c(
            "FC 16 of a real above max",
            regs(20, &fw(500.1)),
            16,
            hr,
            20,
            2,
            &["fill_weight"],
            Some(3),
        ),
        c(
            "FC 16 of a real below min",
            regs(20, &fw(49.9)),
            16,
            hr,
            20,
            2,
            &["fill_weight"],
            Some(3),
        ),
        // The one case whose result the doc leaves open (half of a real).
        c(
            "FC 16 to the second word of a real alone",
            regs(21, &[0]),
            16,
            hr,
            21,
            1,
            &["fill_weight"],
            None,
        ),
        c(
            "FC 16 with a byte count that is not its quantity's",
            vec![0x10, 0, 20, 0, 2, 2, 0x42, 0xC8],
            16,
            hr,
            20,
            2,
            &["fill_weight"],
            Some(3),
        ),
        c(
            "FC 16 of no registers",
            vec![0x10, 0, 0, 0, 0, 0],
            16,
            hr,
            0,
            0,
            &[],
            Some(3),
        ),
        c(
            "FC 16 of 124 registers, one over the limit, its values cut short",
            {
                let mut p = vec![0x10, 0, 0, 0, 124, 248];
                p.resize(6 + 240, 0);
                p
            },
            16,
            hr,
            0,
            124,
            &["fill_weight", "recipe", "out_word", "sp"],
            Some(3),
        ),
        c(
            "FC 16 over every hr share, one locked",
            regs(0, &[0; 41]),
            16,
            hr,
            0,
            41,
            &["fill_weight", "recipe", "out_word", "sp"],
            Some(2),
        ),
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
        let refused = if c.what.contains("second word") {
            a.refused
        } else {
            c.refused
        };
        let have = (
            a.function,
            a.table,
            a.address,
            a.count,
            names(&a, &shares),
            a.more,
            a.refused,
        );
        let want = (
            c.function,
            c.table,
            c.address,
            c.count,
            c.names.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
            0,
            refused,
        );
        if a.refused != exception(&reply) {
            wrong.push(format!(
                "{}: {req:02X?} -> {reply:02X?}: the log says {:?}, other than the HMI was told",
                c.what, a.refused
            ));
        }
        if have != want {
            wrong.push(format!(
                "{}: {req:02X?} -> {reply:02X?}\n   gave {have:?}\n   want {want:?}",
                c.what
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A write the server refuses is still a write: the doc logs "every Modbus
/// write request the Skipper answers", FC 22 and 23 among them.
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
    let e = log.newest_first();
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!((e[0].seq, e[0].times, e[0].uptime_ms), (1, 500, 4990), "{e:?}");
    assert_eq!(log.dropped(), 0);
}

/// The doc: "A panel that writes a value that changes every cycle (a
/// counter, a ramp) fills the written half in 64 cycles".
#[test]
fn a_panel_writing_a_changing_value_fills_the_written_half() {
    let shares = shares();
    let bank = bank();
    let mut log = WriteLog::new();
    for v in 0..500u16 {
        let a = logged(&shares, &bank, &pdu::write_single(6, 65535, v));
        assert_eq!(a.refused, None);
        log.push(u64::from(v), PEER, a);
    }
    let e = log.newest_first();
    assert_eq!((e.len(), log.dropped()), (KEPT, 500 - KEPT as u64));
    let newest: Vec<u16> = e.iter().map(|e| e.attempt.data()[0]).collect();
    assert_eq!(
        newest,
        (436..500).rev().collect::<Vec<u16>>(),
        "the last 64 values, newest first"
    );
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
    let bank = open_bank();
    let at = |a: u16, n: usize| logged(&shares, &bank, &pdu::write_registers(a, &vec![0; n]).unwrap());
    assert_eq!(got(&at(100, 6), &shares), (join(&["n5", "n4", "n3", "n2"]), 2));
    assert_eq!(got(&at(100, 12), &shares), (join(&["n5", "n4", "n3", "wide"]), 3));
    assert_eq!(got(&at(100, 4), &shares), (join(&["n3", "n2", "n1", "n0"]), 0));
    for (addr, n, want) in [
        (110, 1, join(&["wide"])),
        (111, 1, join(&["wide"])),
        (111, 3, join(&["wide"])),
        (109, 1, String::new()),
        (112, 5, String::new()),
    ] {
        let a = at(addr, n);
        assert_eq!(got(&a, &shares), (want.clone(), 0), "hr:{addr} x{n}: {a:?}");
    }
    let s = logged(&shares, &bank, &pdu::write_single(6, 111, 0));
    assert_eq!(names(&s, &shares), ["wide"], "FC 6 to the low word: {s:?}");
    // A coil at the same number is another table.
    let c = logged(&shares, &bank, &pdu::write_coils(100, &[true; 8]).unwrap());
    assert_eq!(got(&c, &shares), (join(&["c0"]), 0), "{c:?}");
    assert_eq!(NAMES, 4);
}

// ---------------------------------------------------------------- values

/// One share of each format, every one writable.
const FMT_MAP: &str = "\
share b0 bool coil:0
share b1 bool coil:1
share a  int  hr:0
share s  int  hr:1:i16
share u  int  hr:2:u32
share us int  hr:4:u32sw
share i  int  hr:6:i32
share is int  hr:8:i32sw
share f  real hr:10:f32 unit=kg
share fs real hr:12:f32sw
share p  int  hr:15:i32
";

fn fmt_shares() -> Vec<Share> {
    iomap::parse(FMT_MAP)
        .unwrap_or_else(|e| panic!("{FMT_MAP}: {e}"))
        .shares
}

/// What each reached share was asked to become, by name.
fn asked_by_name(a: &Attempt, shares: &[Share]) -> Vec<(String, Option<Asked>)> {
    a.reached()
        .iter()
        .map(|&k| {
            let s = &shares[usize::from(k)];
            (s.name.clone(), writelog::asked(a, s))
        })
        .collect()
}

fn one(name: &str, v: Option<Asked>) -> Vec<(String, Option<Asked>)> {
    vec![(name.to_string(), v)]
}

/// Every format decoded as the share holds it: a bool by FC 5 and FC 15,
/// u16, i16, u32, i32 and f32, high word first and `sw` low word first.
#[test]
fn the_value_asked_for_is_decoded_in_the_shares_format() {
    let shares = fmt_shares();
    let bank = open_bank();
    let regs = |a: u16, v: &[u16]| logged(&shares, &bank, &pdu::write_registers(a, v).unwrap());
    let (hi, lo) = (f32_words(120.5)[0], f32_words(120.5)[1]);
    for (what, a, want) in [
        (
            "FC 5 on",
            logged(&shares, &bank, &pdu::write_single(5, 0, 0xFF00)),
            one("b0", Some(Asked::Bool(true))),
        ),
        (
            "FC 5 off",
            logged(&shares, &bank, &pdu::write_single(5, 1, 0)),
            one("b1", Some(Asked::Bool(false))),
        ),
        (
            "FC 5 neither",
            logged(&shares, &bank, &pdu::write_single(5, 0, 0x1234)),
            one("b0", None),
        ),
        ("u16", regs(0, &[0xFFFF]), one("a", Some(Asked::Int(65535)))),
        (
            "u16 by FC 6",
            logged(&shares, &bank, &pdu::write_single(6, 0, 1234)),
            one("a", Some(Asked::Int(1234))),
        ),
        ("i16 negative", regs(1, &[0xFFFF]), one("s", Some(Asked::Int(-1)))),
        (
            "i16 by FC 6",
            logged(&shares, &bank, &pdu::write_single(6, 1, 0x8000)),
            one("s", Some(Asked::Int(-32768))),
        ),
        (
            "u32 high first",
            regs(2, &[1, 2]),
            one("u", Some(Asked::Int(65538))),
        ),
        (
            "u32sw low first",
            regs(4, &[2, 1]),
            one("us", Some(Asked::Int(65538))),
        ),
        (
            "u32 top",
            regs(2, &[0xFFFF, 0xFFFF]),
            one("u", Some(Asked::Int(4_294_967_295))),
        ),
        (
            "i32 negative",
            regs(6, &[0xFFFF, 0xFFFE]),
            one("i", Some(Asked::Int(-2))),
        ),
        (
            "i32sw negative",
            regs(8, &[0xFFFE, 0xFFFF]),
            one("is", Some(Asked::Int(-2))),
        ),
        (
            "i32 min",
            regs(6, &[0x8000, 0]),
            one("i", Some(Asked::Int(-2_147_483_648))),
        ),
        ("f32", regs(10, &[hi, lo]), one("f", Some(Asked::Real(120.5)))),
        ("f32sw", regs(12, &[lo, hi]), one("fs", Some(Asked::Real(120.5)))),
    ] {
        assert_eq!(asked_by_name(&a, &shares), want, "{what}: {a:?}");
    }
    let c = logged(&shares, &bank, &pdu::write_coils(0, &[true, false]).unwrap());
    assert_eq!(
        asked_by_name(&c, &shares),
        vec![
            ("b0".into(), Some(Asked::Bool(true))),
            ("b1".into(), Some(Asked::Bool(false)))
        ],
        "FC 15: {c:?}"
    );
}

/// Null where the request carried only part of the share, masks (FC 22),
/// or more than the log keeps; `data` is the first eight values as sent.
#[test]
fn a_value_not_carried_whole_is_null_and_data_is_the_first_eight_as_sent() {
    let shares = fmt_shares();
    let bank = open_bank();
    // Part of a share: its low word, its high word, or a range ending in it.
    for (start, words, name) in [
        (3u16, 1usize, "u"),
        (2, 1, "u"),
        (11, 1, "f"),
        (13, 1, "fs"),
        (7, 1, "i"),
    ] {
        let a = logged(
            &shares,
            &bank,
            &pdu::write_registers(start, &vec![7; words]).unwrap(),
        );
        assert_eq!(
            asked_by_name(&a, &shares),
            one(name, None),
            "hr:{start} x{words}: {a:?}"
        );
    }
    // Past the eight kept: hr:0..=17, of which hr:0..=7 are kept. `i`
    // (hr:6-7) is whole among them; `is` (hr:8-9) and later are not.
    let words: Vec<u16> = (1..=18).collect();
    let a = logged(&shares, &bank, &pdu::write_registers(0, &words).unwrap());
    assert_eq!(a.data(), &words[..DATA], "{a:?}");
    assert_eq!(DATA, 8);
    assert_eq!(a.count, 18);
    assert_eq!(got(&a, &shares), (join(&["a", "s", "u", "us"]), 5), "{a:?}");
    // From 9 the kept values are hr:9-16: `is` (hr:8-9) is cut, `p`
    // (hr:15-16) the seventh and eighth, whole.
    let a = logged(&shares, &bank, &pdu::write_registers(9, &[0; 10]).unwrap());
    assert_eq!(
        asked_by_name(&a, &shares),
        vec![
            ("is".into(), None),
            ("f".into(), Some(Asked::Real(0.0))),
            ("fs".into(), Some(Asked::Real(0.0))),
            ("p".into(), Some(Asked::Int(0))),
        ],
        "{a:?}"
    );
    // From 8, `p` is the eighth and ninth: past what is kept.
    let a = logged(&shares, &bank, &pdu::write_registers(8, &[0; 10]).unwrap());
    assert_eq!(
        asked_by_name(&a, &shares).last().unwrap(),
        &("p".into(), None),
        "hr:15-16 is the 8th and 9th from 8"
    );
    // FC 22 carries masks.
    let a = logged(&shares, &bank, &[0x16, 0, 0, 0xFF, 0xF0, 0x00, 0x0F]);
    assert_eq!(
        (asked_by_name(&a, &shares), a.data()),
        (one("a", None), &[0xFFF0, 0x000F][..]),
        "{a:?}"
    );
    // FC 23: its write words, not its read range.
    let a = logged(&shares, &bank, &[0x17, 0, 2, 0, 2, 0, 1, 0, 1, 2, 0xFF, 0xFF]);
    assert_eq!(
        (asked_by_name(&a, &shares), a.data()),
        (one("s", Some(Asked::Int(-1))), &[0xFFFF][..]),
        "{a:?}"
    );
    // FC 5 keeps the word it sent; FC 15 its coils as 1 or 0.
    assert_eq!(
        logged(&shares, &bank, &pdu::write_single(5, 0, 0xFF00)).data(),
        &[0xFF00]
    );
    assert_eq!(
        logged(&shares, &bank, &pdu::write_single(5, 0, 0x1234)).data(),
        &[0x1234]
    );
    let a = logged(
        &shares,
        &bank,
        &pdu::write_coils(
            0,
            &[true, false, true, true, false, false, true, false, true, true],
        )
        .unwrap(),
    );
    assert_eq!(a.data(), &[1, 0, 1, 1, 0, 0, 1, 0], "{a:?}");
}

/// The doc: "A refused entry shows what was asked for, which is how a
/// write of 999 to a value limited to 500 reads in the list."
#[test]
fn a_refused_write_shows_the_value_asked_for() {
    let shares = shares();
    let bank = bank();
    let a = logged(
        &shares,
        &bank,
        &pdu::write_registers(20, &f32_words(999.0)).unwrap(),
    );
    assert_eq!(a.refused, Some(3));
    assert_eq!(writelog::asked(&a, &shares[0]), Some(Asked::Real(999.0)));
    let a6 = logged(&shares, &bank, &pdu::write_single(6, 0, 6));
    assert_eq!(
        (a6.refused, writelog::asked(&a6, &shares[8])),
        (Some(3), Some(Asked::Int(6)))
    );
    let mut log = WriteLog::new();
    log.push(1, PEER, a);
    log.push(2, PEER, a6);
    let j = writelog::json(&log, &shares, 3, None);
    assert_eq!(j["writes"][1]["values"], json!([999.0]), "{j}");
    assert_eq!(j["writes"][0]["values"], json!([6]), "{j}");
    let p = writelog::page(&log, &shares, 3, None);
    assert!(p.contains("fill_weight = 999 g"), "{p}");
    assert!(p.contains("sp = 6"), "{p}");
}

// ---------------------------------------------------------------- the ring

fn att(address: u16, value: u16, refused: Option<u8>) -> Attempt {
    let mut data = [0u16; DATA];
    data[0] = value;
    Attempt {
        function: 6,
        table: Table::Holding,
        address,
        count: 1,
        shares: [0; NAMES],
        reached: 0,
        more: 0,
        data,
        data_len: 1,
        // A stand-in for the digest of an FC 6 of `value` at `address`: the
        // request is those two words.
        digest: u32::from(address) << 16 | u32::from(value),
        refused,
    }
}

fn addresses(log: &WriteLog) -> Vec<u16> {
    log.newest_first().iter().map(|e| e.attempt.address).collect()
}

#[test]
fn the_log_keeps_the_last_64_written_and_counts_what_went() {
    assert_eq!(KEPT, 64);
    let mut log = WriteLog::new();
    assert!(log.is_empty());
    assert_eq!((log.newest_first().len(), log.dropped()), (0, 0));
    for i in 0..200u16 {
        log.push(u64::from(i), PEER, att(i, 1, None));
        let n = usize::from(i) + 1;
        assert_eq!(log.newest_first().len(), n.min(KEPT), "after {n}");
        assert_eq!(log.dropped(), (n.saturating_sub(KEPT)) as u64, "after {n}");
    }
    assert!(!log.is_empty());
    let seqs: Vec<u64> = log.newest_first().iter().map(|e| e.seq).collect();
    assert_eq!(
        seqs,
        (137..=200).rev().collect::<Vec<u64>>(),
        "newest first, the oldest gone"
    );
    assert_eq!(addresses(&log), (136..200).rev().collect::<Vec<u16>>());
}

#[test]
fn the_log_keeps_the_last_32_refused_and_counts_what_went() {
    assert_eq!(KEPT_REFUSED, 32);
    let mut log = WriteLog::new();
    for i in 0..200u16 {
        log.push(u64::from(i), PEER, att(i, 1, Some(2)));
    }
    assert_eq!((log.newest_first().len(), log.dropped()), (32, 168));
    let seqs: Vec<u64> = log.newest_first().iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (169..=200).rev().collect::<Vec<u64>>());
}

/// The doc: "the same request (function, address, count and values) from
/// the same address with the same result is one entry"; anything else is
/// a new one, a different value included.
#[test]
fn only_the_same_request_from_the_same_address_with_the_same_result_counts_up() {
    let base = att(7, 1, None);
    let variants: Vec<(&str, Option<[u8; 4]>, Attempt)> = vec![
        ("another peer", Some([10, 0, 0, 8]), base),
        ("no peer", None, base),
        ("another address", PEER, att(8, 1, None)),
        ("another value", PEER, att(7, 2, None)),
        ("another count", PEER, Attempt { count: 2, ..base }),
        ("another function", PEER, Attempt { function: 16, ..base }),
        (
            "another table",
            PEER,
            Attempt {
                table: Table::Coil,
                function: 5,
                ..base
            },
        ),
        ("refused, not written", PEER, att(7, 1, Some(2))),
    ];
    for (what, peer, other) in variants {
        let mut log = WriteLog::new();
        log.push(1, PEER, base);
        log.push(2, PEER, base);
        log.push(3, peer, other);
        let e = log.newest_first();
        assert_eq!(e.len(), 2, "{what}: {e:?}");
        assert_eq!((e[0].times, e[0].seq, e[0].peer), (1, 2, peer), "{what}: {e:?}");
        assert_eq!(e[0].attempt, other, "{what}");
        assert_eq!((e[1].times, e[1].seq, e[1].uptime_ms), (2, 1, 2), "{what}: {e:?}");
    }
    // Refused with another exception is another result: its why differs.
    let mut log = WriteLog::new();
    log.push(1, PEER, att(7, 1, Some(2)));
    log.push(2, PEER, att(7, 1, Some(3)));
    assert_eq!(
        log.newest_first().len(),
        2,
        "02 then 03: {:?}",
        log.newest_first()
    );
    // The same with no peer twice is one.
    let mut log = WriteLog::new();
    log.push(1, None, base);
    log.push(2, None, base);
    assert_eq!(log.newest_first().len(), 1);
}

/// A setpoint changed twice from one panel is two rows, each with its
/// time, and real frames carry the value that tells them apart.
#[test]
fn a_different_value_is_a_different_entry() {
    let shares = shares();
    let bank = bank();
    let mut log = WriteLog::new();
    for (t, v) in [(1_000u64, 120.5f32), (2_000, 130.0), (3_000, 130.0)] {
        log.push(
            t,
            PEER,
            logged(&shares, &bank, &pdu::write_registers(20, &f32_words(v)).unwrap()),
        );
    }
    let e = log.newest_first();
    assert_eq!(e.len(), 2, "{e:?}");
    assert_eq!(
        (
            writelog::asked(&e[0].attempt, &shares[0]),
            e[0].times,
            e[0].uptime_ms
        ),
        (Some(Asked::Real(130.0)), 2, 3_000)
    );
    assert_eq!(
        (
            writelog::asked(&e[1].attempt, &shares[0]),
            e[1].times,
            e[1].uptime_ms
        ),
        (Some(Asked::Real(120.5)), 1, 1_000)
    );
}

/// The doc: a repeat is one entry "wherever it is in the list: `times`
/// counts up and the entry becomes the newest".
#[test]
fn a_repeat_anywhere_counts_up_and_becomes_the_newest() {
    let mut log = WriteLog::new();
    log.push(1, PEER, att(1, 0, None));
    log.push(2, PEER, att(2, 0, None));
    log.push(3, PEER, att(3, 0, None));
    log.push(4, PEER, att(1, 0, None));
    assert_eq!(addresses(&log), [1, 3, 2]);
    let e = log.newest_first();
    assert_eq!((e[0].seq, e[0].times, e[0].uptime_ms), (1, 2, 4), "{e:?}");
    assert_eq!(log.dropped(), 0);
}

/// The same within one millisecond: two panels on one switch write
/// within a millisecond of each other, and the repeat seen last is still
/// the newest, in the list and in the JSON (found by the stand-in's
/// `a_repeated_locked_attempt_is_one_row`, round 2, 2026-12-13).
#[test]
fn a_repeat_in_the_same_millisecond_still_becomes_the_newest() {
    let mut log = WriteLog::new();
    log.push(41, PEER, att(8, 0, None));
    log.push(41, PEER, att(9, 0, None));
    log.push(41, PEER, att(8, 0, None));
    assert_eq!(addresses(&log), [8, 9], "the repeat of 8 came last");
    let shares = shares();
    let j = writelog::json(&log, &shares, 50, None);
    let order: Vec<_> = j["writes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["address"].as_u64().unwrap())
        .collect();
    assert_eq!(order, [8, 9], "{j}");
}

#[test]
fn a_flood_of_one_refused_request_pushes_nothing_out() {
    let mut log = WriteLog::new();
    for i in 0..10u16 {
        log.push(u64::from(i), PEER, att(i, 0, None));
    }
    for t in 0..100_000u64 {
        log.push(1000 + t, Some([10, 0, 0, 99]), att(500, 0, Some(2)));
    }
    let e = log.newest_first();
    assert_eq!(e.len(), 11);
    assert_eq!(log.dropped(), 0);
    assert_eq!(
        (e[0].times, e[0].seq, e[0].uptime_ms),
        (100_000, 11, 100_999),
        "{:?}",
        e[0]
    );
    assert_eq!(e[10].attempt.address, 0, "the first is still there");
}

/// The doc: "No number of refused requests pushes out a write that went
/// through" — and refusals are kept apart the other way too.
#[test]
fn thousands_of_refusals_never_push_out_a_write() {
    let mut log = WriteLog::new();
    for i in 0..64u16 {
        log.push(u64::from(i), PEER, att(i, 0, None));
    }
    for i in 0..5_000u16 {
        log.push(100 + u64::from(i), Some([10, 9, 9, 9]), att(1000 + i, i, Some(2)));
    }
    let e = log.newest_first();
    let mut written: Vec<u16> = e
        .iter()
        .filter(|e| e.attempt.refused.is_none())
        .map(|e| e.attempt.address)
        .collect();
    written.sort_unstable();
    assert_eq!(written, (0..64).collect::<Vec<u16>>());
    assert_eq!(
        e.iter().filter(|e| e.attempt.refused.is_some()).count(),
        KEPT_REFUSED
    );
    assert_eq!(log.dropped(), 5_000 - KEPT_REFUSED as u64);
}

#[test]
fn thousands_of_writes_never_push_out_a_refusal() {
    let mut log = WriteLog::new();
    for i in 0..32u16 {
        log.push(u64::from(i), PEER, att(i, 0, Some(3)));
    }
    for i in 0..1_000u16 {
        log.push(100 + u64::from(i), PEER, att(1000 + i, i, None));
    }
    let e = log.newest_first();
    let mut refused: Vec<u16> = e
        .iter()
        .filter(|e| e.attempt.refused.is_some())
        .map(|e| e.attempt.address)
        .collect();
    refused.sort_unstable();
    assert_eq!(refused, (0..32).collect::<Vec<u16>>());
    assert_eq!(e.iter().filter(|e| e.attempt.refused.is_none()).count(), KEPT);
    assert_eq!(log.dropped(), 1_000 - KEPT as u64);
}

/// Round 3 replaces round 2's "two alternating requests fill the list"
/// (the doc changed in 31e0310d): panels that write the same values every
/// cycle take one entry each, however many panels and tags alternate.
#[test]
fn panels_and_tags_written_every_cycle_take_one_entry_each() {
    let mut log = WriteLog::new();
    log.push(0, PEER, att(9_999, 0, None));
    let (panels, tags, cycles) = (6u8, 10u16, 50u64);
    let mut t = 1;
    for _ in 0..cycles {
        for p in 0..panels {
            for tag in 0..tags {
                log.push(t, Some([10, 0, 1, p]), att(tag, tag * 3, None));
                t += 1;
            }
        }
    }
    let e = log.newest_first();
    assert_eq!(e.len(), usize::from(panels) * usize::from(tags) + 1, "{e:?}");
    assert_eq!(log.dropped(), 0);
    assert!(
        e.iter()
            .filter(|e| e.attempt.address != 9_999)
            .all(|e| e.times == 50),
        "{e:?}"
    );
    assert_eq!(
        e.last().unwrap().attempt.address,
        9_999,
        "the early write is still there"
    );
    // Two requests alternating from one panel: two entries.
    let mut log = WriteLog::new();
    log.push(0, PEER, att(999, 0, None));
    for i in 0..200u64 {
        log.push(i + 1, PEER, att(u16::from(i % 2 == 0), 0, None));
    }
    assert_eq!(log.newest_first().len(), 3);
    assert_eq!(log.dropped(), 0);
}

/// From one address, which then holds every row: 65 distinct writes drop
/// exactly one, the one longest unseen, so a repeat refreshes an entry
/// and it is not the next to go. (Round 4: with several addresses the
/// one that holds the most loses first; see the tests below.)
#[test]
fn the_written_entry_longest_unseen_goes_first() {
    let mut log = WriteLog::new();
    for i in 0..64u16 {
        log.push(u64::from(i), PEER, att(i, 0, None));
    }
    log.push(100, PEER, att(64, 0, None));
    let mut have = addresses(&log);
    have.sort_unstable();
    assert_eq!(have, (1..=64).collect::<Vec<u16>>(), "w0 went");
    assert_eq!(log.dropped(), 1);

    let mut log = WriteLog::new();
    for i in 0..64u16 {
        log.push(u64::from(i), PEER, att(i, 0, None));
    }
    log.push(90, PEER, att(0, 0, None));
    log.push(100, PEER, att(64, 0, None));
    let mut have = addresses(&log);
    have.sort_unstable();
    let mut want: Vec<u16> = (2..=64).collect();
    want.insert(0, 0);
    assert_eq!(have, want, "w0 was refreshed, so w1 went");
    let w0 = log
        .newest_first()
        .into_iter()
        .find(|e| e.attempt.address == 0)
        .unwrap();
    assert_eq!((w0.times, w0.seq, w0.uptime_ms), (2, 1, 90));
}

/// Newest first by the latest attempt's time, written and refused
/// together; in one millisecond, the entry begun later first.
#[test]
fn the_list_is_newest_first_across_written_and_refused() {
    let mut log = WriteLog::new();
    log.push(1, PEER, att(1, 0, None));
    log.push(2, PEER, att(2, 0, Some(2)));
    log.push(3, PEER, att(3, 0, None));
    log.push(3, PEER, att(4, 0, Some(3)));
    assert_eq!(addresses(&log), [4, 3, 2, 1]);
    log.push(5, PEER, att(1, 0, None));
    assert_eq!(addresses(&log), [1, 4, 3, 2]);
    log.push(6, PEER, att(2, 0, Some(2)));
    assert_eq!(addresses(&log), [2, 1, 4, 3]);
    let j = writelog::json(&log, &[], 7, None);
    let order: Vec<_> = j["writes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["address"].as_u64().unwrap())
        .collect();
    assert_eq!(order, [2, 1, 4, 3], "{j}");
}

// ---------------------------------------------------------------- JSON

/// The log built from real frames: a refusal from one panel, a write
/// repeated from another, a refusal of 999 g, and a coil from a
/// connection that never gave its address.
fn filled(shares: &[Share]) -> WriteLog {
    let bank = bank();
    let mut log = WriteLog::new();
    log.push(
        1_000,
        Some([192, 168, 33, 9]),
        logged(shares, &bank, &pdu::write_single(6, 30, 7)),
    );
    let w = logged(
        shares,
        &bank,
        &pdu::write_registers(20, &f32_words(120.5)).unwrap(),
    );
    log.push(2_000, PEER, w);
    log.push(2_500, PEER, w);
    log.push(
        3_000,
        Some([255, 255, 255, 255]),
        logged(
            shares,
            &bank,
            &pdu::write_registers(20, &f32_words(999.0)).unwrap(),
        ),
    );
    log.push(
        3_500,
        None,
        logged(shares, &bank, &pdu::write_single(5, 0, 0xFF00)),
    );
    log
}

#[test]
fn the_json_is_newest_first_with_the_fields_the_doc_names() {
    let shares = shares();
    let j = writelog::json(&filled(&shares), &shares, 9_000, None);
    assert_eq!(j["uptime_ms"], 9_000, "{j}");
    assert_eq!((&j["kept"], &j["kept_refused"]), (&json!(64), &json!(32)), "{j}");
    assert_eq!(j["dropped"], 0, "{j}");
    let w = j["writes"].as_array().unwrap_or_else(|| panic!("{j}"));
    assert_eq!(w.len(), 4, "{j}");
    let seqs: Vec<_> = w.iter().map(|e| e["seq"].as_u64().unwrap()).collect();
    assert_eq!(seqs, [4, 3, 2, 1], "newest first: {j}");
    let mut want = vec![
        "seq",
        "uptime_ms",
        "unix_ms",
        "peer",
        "function",
        "by",
        "table",
        "address",
        "count",
        "names",
        "values",
        "more",
        "data",
        "result",
        "exception",
        "why",
        "times",
    ];
    want.sort_unstable();
    for e in w {
        let mut keys: Vec<_> = e.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, want, "{e}");
        // docs/EDGE.md, "The write log": a Modbus write has `by` "modbus".
        assert_eq!(e["by"], "modbus", "{e}");
        assert_eq!(e["unix_ms"], Json::Null, "no clock set: {e}");
        assert_eq!(
            e["names"].as_array().unwrap().len(),
            e["values"].as_array().unwrap().len(),
            "{e}"
        );
    }
    assert_eq!(
        w.iter().map(|e| e["peer"].clone()).collect::<Vec<_>>(),
        [
            json!(null),
            json!("255.255.255.255"),
            json!("10.0.0.7"),
            json!("192.168.33.9")
        ]
    );
    let [hi, lo] = f32_words(999.0);
    assert_eq!(
        w[1],
        json!({
            "seq": 3, "uptime_ms": 3_000, "unix_ms": null, "peer": "255.255.255.255", "function": 16, "by": "modbus",
            "table": "hr", "address": 20, "count": 2, "names": ["fill_weight"], "values": [999.0],
            "more": 0, "data": [hi, lo], "result": "refused", "exception": 3,
            "why": writelog::why(3), "times": 1,
        })
    );
    assert_eq!(
        (&w[2]["times"], &w[2]["uptime_ms"], &w[2]["values"]),
        (&json!(2), &json!(2_500), &json!([120.5]))
    );
    assert_eq!(
        (
            &w[0]["table"],
            &w[0]["names"],
            &w[0]["values"],
            &w[0]["data"],
            &w[0]["result"]
        ),
        (
            &json!("coil"),
            &json!(["run_cmd"]),
            &json!([true]),
            &json!([65280]),
            &json!("written")
        )
    );
    assert_eq!(
        (&w[3]["names"], &w[3]["values"], &w[3]["exception"]),
        (&json!(["recipe"]), &json!([7]), &json!(2))
    );
}

#[test]
fn result_exception_and_why_agree() {
    let shares = shares();
    let mut log = filled(&shares);
    for code in [1u8, 2, 3, 4, 0x0B] {
        log.push(
            10_000 + u64::from(code),
            PEER,
            att(100 + u16::from(code), 0, Some(code)),
        );
    }
    let j = writelog::json(&log, &shares, 20_000, None);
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
    // What 01, 02 and 03 mean on a Skipper, told apart and in words.
    assert_ne!(writelog::why(2), writelog::why(3));
    assert!(writelog::why(1).contains("this Skipper"), "{}", writelog::why(1));
    assert!(writelog::why(2).contains("locked"), "{}", writelog::why(2));
    assert!(writelog::why(3).contains("limits"), "{}", writelog::why(3));
}

#[test]
fn with_the_clock_set_unix_ms_is_the_offset_plus_the_uptime() {
    let shares = shares();
    let off = 1_765_600_000_000u64;
    let j = writelog::json(&filled(&shares), &shares, 9_000, Some(off));
    let w = j["writes"].as_array().unwrap();
    for e in w {
        assert_eq!(
            e["unix_ms"].as_u64(),
            Some(off + e["uptime_ms"].as_u64().unwrap()),
            "{e}"
        );
    }
    assert_eq!(w[2]["unix_ms"], off + 2_500, "the newest time of a repeat");
}

#[test]
fn dropped_and_kept_in_the_json_after_overflow() {
    let mut log = WriteLog::new();
    for i in 0..100u16 {
        log.push(u64::from(i), PEER, att(i, 0, None));
    }
    let j = writelog::json(&log, &[], 100, None);
    assert_eq!(
        (&j["kept"], &j["kept_refused"], &j["dropped"]),
        (&json!(64), &json!(32), &json!(36)),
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
    let p = writelog::page(&WriteLog::new(), &shares(), 5_000, None);
    assert!(p.starts_with("<!doctype html>"), "{p}");
    assert!(p.contains("Nothing has tried to change a shared value"), "{p}");
    assert!(!p.contains("<td>"), "{p}");
    assert!(
        p.contains("href=\"/registers\""),
        "linked back to the register list: {p}"
    );
}

#[test]
fn the_page_is_newest_first_and_says_what_was_asked_and_what_a_refusal_means() {
    let shares = shares();
    let log = filled(&shares);
    let p = writelog::page(&log, &shares, 9_000, None);
    let at = |s: &str| p.find(s).unwrap_or_else(|| panic!("{s} not on the page: {p}"));
    assert!(
        at("run_cmd = on") < at("fill_weight = 999 g")
            && at("fill_weight = 999 g") < at("fill_weight = 120.5 g")
            && at("fill_weight = 120.5 g") < at("recipe = 7"),
        "newest first: {p}"
    );
    assert!(p.contains("Asked for"), "{p}");
    assert!(
        p.contains("192.168.33.9") && p.contains("10.0.0.7") && p.contains("unknown"),
        "{p}"
    );
    assert!(
        p.contains(writelog::why(2)) && p.contains(writelog::why(3)),
        "{p}"
    );
    assert!(p.contains("written"), "{p}");
    assert!(
        p.contains("64") && p.contains("32"),
        "how many of each it keeps: {p}"
    );
    assert!(p.contains("href=\"/registers\""), "{p}");
    // FC 15 lists every value it reached.
    let bank = open_bank();
    let fs = fmt_shares();
    let mut log = WriteLog::new();
    log.push(
        1,
        PEER,
        logged(&fs, &bank, &pdu::write_coils(0, &[true, false]).unwrap()),
    );
    let [hi, lo] = f32_words(120.5);
    log.push(
        2,
        PEER,
        logged(&fs, &bank, &pdu::write_registers(10, &[hi, lo]).unwrap()),
    );
    let p = writelog::page(&log, &fs, 3, None);
    assert!(p.contains("b0 = on, b1 = off"), "{p}");
    assert!(p.contains("f = 120.5 kg"), "{p}");
}

/// A unit is the one piece of text an engineer writes into a row; the
/// page must not take it as markup.
#[test]
fn nothing_in_an_entry_is_markup_on_the_page() {
    let map = "share w real hr:0:f32 unit=<i>&x\nshare q real hr:2:f32 unit=\"/><b>\n";
    let shares = iomap::parse(map).unwrap_or_else(|e| panic!("{map}: {e}")).shares;
    let bank = open_bank();
    let mut log = WriteLog::new();
    log.push(
        1,
        PEER,
        logged(&shares, &bank, &pdu::write_registers(0, &[0, 0, 0, 0]).unwrap()),
    );
    let p = writelog::page(&log, &shares, 2, None);
    for bad in ["<i>", "&x", "<b>"] {
        assert!(!p.contains(bad), "{bad:?} reached the page: {p}");
    }
    assert!(p.contains("&lt;i&gt;&amp;x"), "{p}");
    assert!(p.contains("&lt;b&gt;"), "{p}");
}

/// Without a clock the page tells how long ago; once entries have gone it
/// says so, as `dropped` does in the JSON.
#[test]
fn the_page_says_how_long_ago() {
    let mut log = WriteLog::new();
    log.push(1_000, PEER, att(1, 0, None));
    assert!(writelog::page(&log, &[], 9_500, None).contains("8 s ago"));
    assert!(writelog::page(&log, &[], 1_000 + 187_200_000, None).contains("2 d 4 h ago"));
    assert!(!writelog::page(&log, &[], 9_500, None).contains("gone"));
    for i in 0..u16::try_from(KEPT).unwrap() {
        log.push(2_000, PEER, att(100 + i, 0, None));
    }
    assert_eq!(log.dropped(), 1);
    let p = writelog::page(&log, &[], 9_500, None);
    assert!(p.contains("older rows have gone"), "{p}");
}

#[test]
fn ago_reads_like_a_person_would_say_it() {
    for (ms, text) in [
        (0, "0 s ago"),
        (40_000, "40 s ago"),
        (59_999, "59 s ago"),
        (60_000, "1 min ago"),
        (720_000, "12 min ago"),
        (3_599_999, "59 min ago"),
        (11_100_000, "3 h 5 min ago"),
        (86_399_999, "23 h 59 min ago"),
        (187_200_000, "2 d 4 h ago"),
    ] {
        assert_eq!(writelog::ago(ms), text, "{ms} ms");
    }
    assert!(writelog::ago(u64::MAX).ends_with(" ago"));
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
    let shares = shares();
    let log = filled(&shares);
    let r = router::writes(&log, &shares, 9_000, Some(7), true);
    assert_eq!((r.status, r.content_type), (200, "text/html; charset=utf-8"));
    assert_eq!(
        String::from_utf8(r.body).unwrap(),
        writelog::page(&log, &shares, 9_000, Some(7))
    );
    let r = router::writes(&log, &shares, 9_000, Some(7), false);
    assert_eq!(r.status, 200);
    assert!(
        r.content_type.starts_with("application/json"),
        "{}",
        r.content_type
    );
    let j: Json = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(j, writelog::json(&log, &shares, 9_000, Some(7)));
}

/// Both are open reads, as the doc says; the `/api` 404 lists `writes`;
/// the register list links to the write log.
#[test]
fn the_routes_are_open_reads_and_linked() {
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
    let mut v = v;
    v.io_map = "share x int hr:0\n".into();
    v.shares = iomap::parse(&v.io_map)
        .unwrap()
        .shares
        .iter()
        .map(|s| helmsman_nodecore::api::ShareView {
            name: s.name.clone(),
            ty: s.ty.word(),
            address: s.token(),
            writable: true,
            bound: true,
            value: None,
        })
        .collect();
    match router::handle(&req("GET", "/registers", ""), &v, &node()) {
        Outcome::Reply(r) => {
            let t = String::from_utf8(r.body).unwrap();
            assert!(t.contains("href=\"/writes\""), "{t}");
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
                if let Some(a) = writelog::attempt(&shares, &req[..i], &reply[..j]) {
                    for s in &shares {
                        let _ = writelog::asked(&a, s);
                    }
                }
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
        let a = logged(&shares, &bank, &p);
        assert_eq!(a.refused, exception(&ask(&shares, &bank, &p).1), "{a:?}");
        assert!(a.refused.is_some(), "{a:?}");
        assert_eq!(a.address, 0xFFFF);
        assert_eq!(
            a.count,
            u16::from_be_bytes([p[3], p[4]]),
            "as the request carried it"
        );
        if p[0] == 0x10 {
            assert_eq!(names(&a, &shares), ["edge"], "{a:?}");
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

/// A well-formed write over the format map's addresses.
fn whole_write() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        (0u16..12, prop_oneof![Just(0u16), Just(0xFF00), any::<u16>()])
            .prop_map(|(a, v)| pdu::write_single(5, a, v)),
        (0u16..20, any::<u16>()).prop_map(|(a, v)| pdu::write_single(6, a, v)),
        (0u16..12, prop::collection::vec(any::<bool>(), 1..12))
            .prop_map(|(a, v)| pdu::write_coils(a, &v).unwrap()),
        (0u16..20, prop::collection::vec(any::<u16>(), 1..20))
            .prop_map(|(a, v)| pdu::write_registers(a, &v).unwrap()),
    ]
}

/// The request's values as sent, one a coil or register, from its PDU.
fn sent(p: &[u8]) -> Vec<u16> {
    match p[0] {
        5 | 6 => vec![u16::from_be_bytes([p[3], p[4]])],
        15 => {
            let q = usize::from(u16::from_be_bytes([p[3], p[4]]));
            (0..q).map(|i| u16::from(p[6 + i / 8] >> (i % 8) & 1)).collect()
        }
        _ => p[6..]
            .chunks(2)
            .map(|w| u16::from_be_bytes([w[0], w[1]]))
            .collect(),
    }
}

/// What a share holds of whole words, decoded by hand.
fn naive_value(s: &Share, words: &[u16]) -> Asked {
    let v32 = || {
        let (a, b) = (u32::from(words[0]), u32::from(words[1]));
        if s.swapped { b << 16 | a } else { a << 16 | b }
    };
    match s.fmt {
        Some(Fmt::U16) => Asked::Int(i64::from(words[0])),
        Some(Fmt::I16) => Asked::Int(i64::from(words[0].cast_signed())),
        Some(Fmt::U32) => Asked::Int(i64::from(v32())),
        Some(Fmt::I32) => Asked::Int(i64::from(v32().cast_signed())),
        Some(Fmt::F32) => Asked::Real(f32::from_bits(v32())),
        other => panic!("{}: a format the map does not use here: {other:?}", s.name),
    }
}

fn same(a: Option<Asked>, b: Option<Asked>) -> bool {
    match (a, b) {
        (Some(Asked::Real(x)), Some(Asked::Real(y))) => x.to_bits() == y.to_bits(),
        _ => a == b,
    }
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
        prop_assert_eq!(&names(&a, &shares)[..], &reached[..kept], "{:02X?}", req);
        prop_assert_eq!(usize::from(a.more), reached.len() - kept);
        prop_assert!(a.data().len() <= DATA);
    }

    /// For a whole write, `data` is the first eight values as sent, and
    /// each share reached is asked the value a hand decode of the words
    /// gives, or null where the kept values do not hold the whole of it.
    #[test]
    fn the_values_are_what_was_sent(p in whole_write()) {
        let shares = fmt_shares();
        let bank = open_bank();
        let a = logged(&shares, &bank, &p);
        let words = sent(&p);
        prop_assert_eq!(a.data(), &words[..words.len().min(DATA)], "{:02X?}", p);
        let start = u32::from(a.address);
        let kept_end = start + u32::try_from(a.data().len()).unwrap();
        for &k in a.reached() {
            let s = &shares[usize::from(k)];
            let (first, end) = (u32::from(s.addr), u32::from(s.addr) + u32::from(s.words()));
            let whole = first >= start && end <= kept_end;
            let want = if whole {
                let at = usize::try_from(first - start).unwrap();
                if s.table == Table::Coil {
                    match (p[0], a.data()[at]) {
                        (5, 0xFF00) | (15, 1) => Some(Asked::Bool(true)),
                        (5 | 15, 0) => Some(Asked::Bool(false)),
                        _ => None,
                    }
                } else {
                    Some(naive_value(s, &a.data()[at..at + usize::from(s.words())]))
                }
            } else {
                None
            };
            let have = writelog::asked(&a, s);
            prop_assert!(same(have, want), "{}: {:?} where {:?}, {:02X?}", s.name, have, want, p);
        }
    }

    /// Any bytes at all, as request and reply.
    #[test]
    fn garbage_never_panics(
        fc in prop_oneof![Just(5u8), Just(6), Just(15), Just(16), Just(22), Just(23), any::<u8>()],
        rest in prop::collection::vec(any::<u8>(), 0..300),
        reply in prop::collection::vec(any::<u8>(), 0..20),
        head in prop::collection::vec(any::<u8>(), 0..=MBAP_LEN),
        peer in prop::option::of(any::<[u8; 4]>()),
    ) {
        let shares = fmt_shares();
        let mut req = head;
        req.push(fc);
        req.extend(rest);
        let mut log = WriteLog::new();
        if let Some(a) = writelog::attempt(&shares, &req, &reply) {
            for s in &shares {
                let _ = writelog::asked(&a, s);
            }
            log.push(0, peer, a);
        }
        let _ = writelog::json(&log, &shares, 1_000_000, Some(1_765_600_000_000));
        let _ = writelog::page(&log, &shares, 1_000_000, Some(1_765_600_000_000));
        // The log read against a map that is not the one it was made with.
        let _ = writelog::json(&log, &[], 1_000_000, None);
        let _ = writelog::page(&log, &[], 1_000_000, None);
    }
}

// ---------------------------------------------------------------- round 2
//
// FC 22 and FC 23 are listed, refused with 01, an FC 23 by its write
// half; a request cut before its count is listed with a count of 0 and
// no names; the page gives the time in UTC once the clock was set.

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
    let bank = open_bank();
    // Read hr:10 x2, write hr:51 x2 (four bytes).
    let p = vec![0x17, 0, 10, 0, 2, 0, 51, 0, 2, 4, 0, 1, 0, 2];
    let (req, reply, a) = ask(&shares, &bank, &p);
    let a = a.unwrap_or_else(|| panic!("{req:02X?} -> {reply:02X?} left no entry"));
    assert_eq!(exception(&reply), Some(1), "{reply:02X?}");
    assert_eq!(
        (
            a.function,
            a.table,
            a.address,
            a.count,
            got(&a, &shares),
            a.refused
        ),
        (0x17, Table::Holding, 51, 2, (join(&["wr_b"]), 0), Some(1)),
        "{req:02X?}"
    );
    assert_eq!(
        (a.data(), writelog::asked(&a, &shares[3])),
        (&[1, 2][..], Some(Asked::Int(65538)))
    );
    // The write range reaches two shares, the read range none.
    let a = logged(
        &shares,
        &bank,
        &[0x17, 0, 200, 0, 5, 0, 50, 0, 3, 6, 0, 0, 0, 0, 0, 0],
    );
    assert_eq!(
        (a.address, a.count, got(&a, &shares)),
        (50, 3, (join(&["wr_a", "wr_b"]), 0)),
        "{a:?}"
    );
    // Read and write ranges the same length but apart: still the write's.
    let a = logged(&shares, &bank, &[0x17, 0, 10, 0, 1, 0, 50, 0, 1, 2, 0, 0]);
    assert_eq!(
        (a.address, a.count, got(&a, &shares)),
        (50, 1, (join(&["wr_a"]), 0)),
        "{a:?}"
    );
}

/// FC 22 names one holding register, as FC 6 does.
#[test]
fn an_fc_22_is_listed_refused_with_01() {
    let shares = shares();
    let bank = bank();
    let a = logged(&shares, &bank, &[0x16, 0, 20, 0xFF, 0xFF, 0, 0]);
    assert_eq!(
        (
            a.function,
            a.table,
            a.address,
            a.count,
            got(&a, &shares),
            a.refused,
            a.data()
        ),
        (
            0x16,
            Table::Holding,
            20,
            1,
            (join(&["fill_weight"]), 0),
            Some(1),
            &[0xFFFF, 0][..]
        ),
    );
    let mut log = WriteLog::new();
    log.push(5, PEER, a);
    let j = writelog::json(&log, &shares, 6, None);
    let e = &j["writes"][0];
    assert_eq!(
        (&e["result"], &e["exception"], &e["why"], &e["values"]),
        (
            &json!("refused"),
            &json!(1),
            &json!(writelog::why(1)),
            &json!([null])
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
            (a.function, a.address, a.count, got(&a, &shares), a.data().len()),
            (p[0], address, 0, (String::new(), 0), 0),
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

/// Gregorian: every fourth year, but not a century unless its number
/// divides by 400.
fn leap(y: u64) -> bool {
    (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400)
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
    let end: u64 = (1970..2200).map(|y| if leap(y) { 366 } else { 365 }).sum();
    for day in 0..end {
        for s in [day * 86_400, day * 86_400 + 43_210, day * 86_400 + 86_399] {
            assert_eq!(writelog::utc(s * 1000), naive_utc(s), "{s} s");
        }
    }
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
    log.push(u64::MAX, PEER, att(1, 0, None));
    let p = writelog::page(&log, &[], u64::MAX, Some(u64::MAX));
    assert!(p.contains(" UTC"), "{p}");
}

#[test]
fn the_page_gives_utc_once_the_clock_is_set_and_time_ago_before() {
    let mut log = WriteLog::new();
    log.push(2_500, PEER, att(1, 0, None));
    let set = writelog::page(&log, &[], 9_500, Some(1_765_600_000_000));
    assert!(set.contains("2025-12-13 04:26:42 UTC"), "{set}");
    assert!(
        !set.contains("ms since 1970") && !set.contains("1765600002500"),
        "{set}"
    );
    let unset = writelog::page(&log, &[], 9_500, None);
    assert!(unset.contains("7 s ago") && !unset.contains("UTC"), "{unset}");
    // The JSON keeps the number.
    let j = writelog::json(&log, &[], 9_500, Some(1_765_600_000_000));
    assert_eq!(j["writes"][0]["unix_ms"], 1_765_600_002_500_u64, "{j}");
}

// ---------------------------------------------------------------- round 4
//
// docs/EDGE.md as of 2a9e892a: when a half is full, the entry that goes
// is the oldest of the address that holds the most entries there; among
// addresses that hold as many, of the one whose oldest entry was unseen
// longest. A connection with no address counts as one address. The whole
// request is compared, also past the eight values the entry shows.

const SPEED_MAP: &str = "\
share fill_weight real hr:20:f32 unit=g min=50 max=500 decimals=1
share line_speed  int  hr:60
";

const PANEL: Option<[u8; 4]> = Some([10, 0, 0, 9]);
const CONTROLLER: Option<[u8; 4]> = Some([10, 0, 0, 5]);

/// The case the rule exists for: a controller writes a changing
/// `line_speed` every cycle for thousands of cycles; a panel wrote
/// `fill_weight` before and once in the middle. Both of the panel's rows
/// are still there at the end, with their values and times.
#[test]
fn a_controllers_changing_value_does_not_push_out_a_panels_writes() {
    let shares = iomap::parse(SPEED_MAP).unwrap().shares;
    let bank = open_bank();
    let fill = |x: f32| logged(&shares, &bank, &pdu::write_registers(20, &f32_words(x)).unwrap());
    let mut log = WriteLog::new();
    log.push(0, PANEL, fill(480.0));
    for cycle in 0..5_000u16 {
        let t = 10 + u64::from(cycle) * 10;
        if cycle == 2_500 {
            log.push(t - 5, PANEL, fill(490.0));
        }
        let a = logged(&shares, &bank, &pdu::write_single(6, 60, cycle));
        assert_eq!(a.refused, None);
        log.push(t, CONTROLLER, a);
    }
    let e = log.newest_first();
    assert_eq!(e.len(), KEPT);
    assert_eq!(log.dropped(), 5_002 - KEPT as u64);
    let panel: Vec<_> = e
        .iter()
        .filter(|e| e.peer == PANEL)
        .map(|e| (writelog::asked(&e.attempt, &shares[0]), e.uptime_ms))
        .collect();
    assert_eq!(
        panel,
        [(Some(Asked::Real(490.0)), 25_005), (Some(Asked::Real(480.0)), 0)],
        "the panel's rows"
    );
    let speeds: Vec<u16> = e
        .iter()
        .filter(|e| e.peer == CONTROLLER)
        .map(|e| e.attempt.data()[0])
        .collect();
    assert_eq!(
        speeds,
        (4_938..5_000).rev().collect::<Vec<u16>>(),
        "the controller keeps its newest"
    );
    let j = writelog::json(&log, &shares, 60_000, None);
    let rows: Vec<_> = j["writes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|w| w["peer"] == "10.0.0.9")
        .map(|w| (w["values"].clone(), w["uptime_ms"].clone()))
        .collect();
    assert_eq!(
        rows,
        [(json!([490.0]), json!(25_005)), (json!([480.0]), json!(0))],
        "{j}"
    );
}

// The log takes a peer as `Option`; this helper always has one.
#[allow(clippy::unnecessary_wraps)]
fn peer(n: u8) -> Option<[u8; 4]> {
    Some([10, 0, 0, n])
}

fn held(log: &WriteLog, p: Option<[u8; 4]>) -> Vec<u16> {
    let mut a: Vec<u16> = log
        .newest_first()
        .iter()
        .filter(|e| e.peer == p)
        .map(|e| e.attempt.address)
        .collect();
    a.sort_unstable();
    a
}

/// Three writers of 40, 16 and 8 rows; the second then writes 30 new
/// ones. Each new row takes the oldest of whoever holds the most: the
/// first loses 13 (down to 27 while the second reaches 29), then the
/// second pays for its own; the third is never touched.
#[test]
fn three_writers_of_unequal_volume() {
    let (a, b, c) = (peer(1), peer(2), peer(3));
    let mut log = WriteLog::new();
    let mut t = 0;
    let mut put = |log: &mut WriteLog, p, address| {
        log.push(t, p, att(address, 0, None));
        t += 1;
    };
    for i in 0..40 {
        put(&mut log, a, i);
    }
    for i in 0..16 {
        put(&mut log, b, 100 + i);
    }
    for i in 0..8 {
        put(&mut log, c, 200 + i);
    }
    for i in 0..30 {
        put(&mut log, b, 116 + i);
    }
    assert_eq!(held(&log, a), (13..40).collect::<Vec<u16>>());
    assert_eq!(held(&log, b), (117..146).collect::<Vec<u16>>());
    assert_eq!(held(&log, c), (200..208).collect::<Vec<u16>>());
    assert_eq!(log.dropped(), 30);
}

/// A peer sending thousands of distinct valid writes cannot push out
/// another's rows while it holds more than they do.
#[test]
fn a_flood_of_distinct_writes_from_one_address_spares_the_others() {
    let mut log = WriteLog::new();
    for i in 0..3 {
        log.push(u64::from(i), peer(1), att(i, 7, None));
    }
    for i in 0..2 {
        log.push(10 + u64::from(i), peer(2), att(50 + i, 7, None));
    }
    for i in 0..5_000u16 {
        log.push(100 + u64::from(i), peer(66), att(i % 300, i, None));
    }
    assert_eq!(held(&log, peer(1)), [0, 1, 2]);
    assert_eq!(held(&log, peer(2)), [50, 51]);
    assert_eq!(log.newest_first().len(), KEPT);
    assert_eq!(log.dropped(), 5_000 - 59);
    // The same in the refused half.
    let mut log = WriteLog::new();
    log.push(0, PANEL, att(9, 9, Some(2)));
    for i in 0..1_000u16 {
        log.push(1 + u64::from(i), peer(66), att(1_000 + i, 0, Some(2)));
    }
    assert_eq!(held(&log, PANEL), [9]);
    assert_eq!(log.dropped(), 1_000 - 31);
}

/// The doc's admitted limit: distinct writes from many addresses do push
/// entries out, the longest unseen first.
#[test]
fn distinct_writes_from_many_addresses_do_push_out() {
    let mut log = WriteLog::new();
    for i in 0..100u8 {
        log.push(u64::from(i), peer(i), att(u16::from(i), 0, None));
    }
    assert_eq!(log.dropped(), 36);
    let mut kept: Vec<u16> = addresses(&log);
    kept.sort_unstable();
    assert_eq!(kept, (36..100).collect::<Vec<u16>>());
}

/// Connections with no address are one address between them, so a burst
/// of them pays for itself.
#[test]
fn no_address_counts_as_one_address() {
    let mut log = WriteLog::new();
    for i in 0..10 {
        log.push(u64::from(i), peer(1), att(i, 0, None));
    }
    for i in 0..154u16 {
        log.push(100 + u64::from(i), None, att(1_000 + i, 0, None));
    }
    assert_eq!(held(&log, peer(1)), (0..10).collect::<Vec<u16>>());
    assert_eq!(held(&log, None), (1_100..1_154).collect::<Vec<u16>>());
}

/// Among addresses that hold as many, the one whose oldest entry was
/// unseen longest loses it: A's first row (t 0) goes, not B's, though A
/// wrote last.
#[test]
fn a_tie_goes_against_the_address_whose_oldest_row_is_oldest() {
    let (a, b) = (peer(1), peer(2));
    let mut log = WriteLog::new();
    log.push(0, a, att(0, 0, None));
    for i in 0..32 {
        log.push(1 + u64::from(i), b, att(100 + i, 0, None));
    }
    for i in 1..32 {
        log.push(40 + u64::from(i), a, att(i, 0, None));
    }
    log.push(100, peer(3), att(500, 0, None));
    assert_eq!(held(&log, a), (1..32).collect::<Vec<u16>>(), "A's oldest went");
    assert_eq!(held(&log, b).len(), 32);
}

/// The whole request is compared: requests that differ only past the
/// eight values an entry shows are two entries; another transaction or
/// unit id is the same request.
#[test]
fn the_whole_request_is_compared() {
    let shares = shares();
    let bank = open_bank();
    let mut words: Vec<u16> = (1..=10).collect();
    let first = logged(&shares, &bank, &pdu::write_registers(100, &words).unwrap());
    words[9] = 99;
    let second = logged(&shares, &bank, &pdu::write_registers(100, &words).unwrap());
    assert_eq!(first.data(), second.data(), "the eight shown are the same");
    let mut log = WriteLog::new();
    log.push(1, PEER, first);
    log.push(2, PEER, second);
    assert_eq!(log.newest_first().len(), 2, "the tenth register differs");
    // The same bytes under other transaction and unit ids: one entry.
    let p = pdu::write_registers(100, &words).unwrap();
    for (tid, unit) in [(1u16, 1u8), (2, 1), (3, 7), (0xFFFF, 0)] {
        let req = mbap::frame(tid, unit, &p).unwrap();
        let reply = modbus_server::serve(&shares, &bank, &req).unwrap().frame;
        log.push(
            3 + u64::from(tid),
            PEER,
            writelog::attempt(&shares, &req, &reply).unwrap(),
        );
    }
    let e = log.newest_first();
    assert_eq!(e.len(), 2, "{e:?}");
    assert_eq!(e[0].times, 5);
    // Coils past the eighth.
    let mut bits = [true; 12];
    let c1 = logged(&shares, &bank, &pdu::write_coils(100, &bits).unwrap());
    bits[11] = false;
    let c2 = logged(&shares, &bank, &pdu::write_coils(100, &bits).unwrap());
    let mut log = WriteLog::new();
    log.push(1, PEER, c1);
    log.push(2, PEER, c2);
    assert_eq!(log.newest_first().len(), 2, "the twelfth coil differs");
    // FC 23 with the same write half and another read range.
    let r1 = logged(&shares, &bank, &[0x17, 0, 1, 0, 1, 0, 50, 0, 1, 2, 0, 5]);
    let r2 = logged(&shares, &bank, &[0x17, 0, 2, 0, 1, 0, 50, 0, 1, 2, 0, 5]);
    let mut log = WriteLog::new();
    log.push(1, PEER, r1);
    log.push(2, PEER, r2);
    assert_eq!(log.newest_first().len(), 2, "another read range");
    // The digest is not served.
    let j = writelog::json(&log, &shares, 3, None);
    assert!(j["writes"][0].get("digest").is_none(), "{j}");
}

/// The rules written out by hand, against which the log is run: merge
/// anywhere, written and refused apart, and the oldest entry of the
/// address holding the most (ties: the one whose oldest is oldest) goes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    peer: Option<[u8; 4]>,
    address: u16,
    value: u16,
    refused: Option<u8>,
    times: u32,
    last: u64,
    seq: u64,
}

#[derive(Default)]
struct Model {
    halves: [Vec<Row>; 2],
    made: u64,
}

impl Model {
    fn push(&mut self, t: u64, peer: Option<[u8; 4]>, address: u16, value: u16, refused: Option<u8>) {
        let (half, cap) = if refused.is_some() {
            (1, KEPT_REFUSED)
        } else {
            (0, KEPT)
        };
        let rows = &mut self.halves[half];
        if let Some(r) = rows
            .iter_mut()
            .find(|r| r.peer == peer && r.address == address && r.value == value && r.refused == refused)
        {
            r.times += 1;
            r.last = t;
            return;
        }
        if rows.len() == cap {
            let count = |p: Option<[u8; 4]>| rows.iter().filter(|r| r.peer == p).count();
            let oldest =
                |p: Option<[u8; 4]>| rows.iter().filter(|r| r.peer == p).map(|r| r.last).min().unwrap();
            let most = rows.iter().map(|r| count(r.peer)).max().unwrap();
            let victim = rows
                .iter()
                .map(|r| r.peer)
                .filter(|&p| count(p) == most)
                .min_by_key(|&p| oldest(p))
                .unwrap();
            let at = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| r.peer == victim)
                .min_by_key(|(_, r)| r.last)
                .unwrap()
                .0;
            rows.remove(at);
        }
        self.made += 1;
        rows.push(Row {
            peer,
            address,
            value,
            refused,
            times: 1,
            last: t,
            seq: self.made,
        });
    }

    fn rows(&self) -> Vec<Row> {
        let mut all: Vec<Row> = self.halves.iter().flatten().cloned().collect();
        all.sort();
        all
    }
}

fn log_rows(log: &WriteLog) -> Vec<Row> {
    let mut all: Vec<Row> = log
        .newest_first()
        .iter()
        .map(|e| Row {
            peer: e.peer,
            address: e.attempt.address,
            value: e.attempt.data()[0],
            refused: e.attempt.refused,
            times: e.times,
            last: e.uptime_ms,
            seq: e.seq,
        })
        .collect();
    all.sort();
    all
}

fn op() -> impl Strategy<Value = (Option<[u8; 4]>, u16, u16, bool)> {
    let who = prop_oneof![
        6 => Just(Some([10, 0, 0, 1])),
        3 => Just(Some([10, 0, 0, 2])),
        1 => Just(Some([10, 0, 0, 3])),
        1 => Just(None),
    ];
    (who, 0u16..40, 0u16..4, prop::bool::weighted(0.3))
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 300, ..ProptestConfig::default() })]

    /// Any sequence of writes and refusals from a few addresses leaves
    /// the log holding what the rules, written out by hand, hold.
    #[test]
    fn the_log_holds_what_the_four_rules_hold(ops in prop::collection::vec(op(), 0..700)) {
        let mut log = WriteLog::new();
        let mut model = Model::default();
        for (t, (p, address, value, refused)) in ops.into_iter().enumerate() {
            let t = t as u64;
            let refused = refused.then_some(2);
            log.push(t, p, att(address, value, refused));
            model.push(t, p, address, value, refused);
            prop_assert_eq!(log_rows(&log), model.rows(), "after {} pushes", t + 1);
            prop_assert_eq!(log.dropped(), model.made - model.rows().len() as u64);
        }
    }
}
