//! What an outside HMI may change on a Skipper (docs/EDGE.md, "Guarding
//! what an HMI may change, and the register list", 2026-12-13), asked the
//! way the box asks any Modbus device: its own request encoder and reply
//! checks against the node's server. A `locked` share answers exception 02
//! to every write and still reads; a value outside `min=`/`max=` answers
//! exception 03 and nothing of the request is written; the limits are
//! judged on the value in the share's format, word order included.

use helmsman_modbus::{COIL_OFF, COIL_ON, Error, MBAP_LEN, mbap, pdu, reply};
use helmsman_nodecore::api::SignalValue;
use helmsman_nodecore::iomap::{self, IoMap};
use helmsman_nodecore::ioplan::{put_slot, value_slot};
use helmsman_nodecore::modbus_server::ShareBank;

const DATA_ADDRESS: Error = Error::Exception(0x02);
const DATA_VALUE: Error = Error::Exception(0x03);

/// A map and a bank on which the shares named in `inputs` are what the
/// running program takes as `VAR_INPUT`s.
fn node(text: &str, inputs: &[&str]) -> (IoMap, ShareBank) {
    let m = iomap::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"));
    let mut writable = 0u32;
    for (k, s) in m.shares.iter().enumerate() {
        if inputs.contains(&s.name.as_str()) {
            writable |= 1 << k;
        }
    }
    let bank = ShareBank {
        writable,
        bound: u32::MAX >> (32 - m.shares.len()),
        ..ShareBank::default()
    };
    (m, bank)
}

/// One request through the box's encoder, the node's server and the box's
/// reply checks: `Ok(reply PDU)` or the exception the box's codec reads.
fn ask(bank: &mut ShareBank, m: &IoMap, pdu: &[u8]) -> Result<Vec<u8>, Error> {
    let request = mbap::frame(0x0BAD, 7, pdu).unwrap();
    let reply = bank.handle(&m.shares, &request).expect("a frame");
    let head: [u8; MBAP_LEN] = reply[..MBAP_LEN].try_into().unwrap();
    let body = mbap::check_head(&head, 0x0BAD, 7).expect("the box accepts the header");
    assert_eq!(reply.len(), MBAP_LEN + body);
    let reply_pdu = reply[MBAP_LEN..].to_vec();
    reply::body(pdu[0], &reply_pdu)?;
    Ok(reply_pdu)
}

/// A write the node must refuse with `code`, changing no byte of the bank.
fn refused(bank: &mut ShareBank, m: &IoMap, pdu: &[u8], code: &Error, what: &str) {
    let before = bank.image;
    assert_eq!(ask(bank, m, pdu).as_ref().map(|_| ()), Err(code), "{what}");
    assert_eq!(bank.image, before, "{what}: a refused write changed the bank");
}

/// A write the node must take, echoed as the spec says.
fn taken(bank: &mut ShareBank, m: &IoMap, pdu: &[u8], what: &str) {
    let r = ask(bank, m, pdu).unwrap_or_else(|e| panic!("{what}: {e}"));
    reply::echo(pdu, &r).unwrap_or_else(|e| panic!("{what}: {e}"));
}

fn value(bank: &ShareBank, m: &IoMap, name: &str) -> SignalValue {
    let s = m.shares.iter().find(|s| s.name == name).unwrap();
    value_slot(&bank.image, s.fmt, s.at).unwrap()
}

fn set(bank: &mut ShareBank, m: &IoMap, name: &str, v: SignalValue) {
    let s = m.shares.iter().find(|s| s.name == name).unwrap();
    put_slot(&mut bank.image, s.fmt, s.at, v);
    assert_eq!(value(bank, m, name), v, "set {name}");
}

fn hi_lo(bits: u32) -> [u16; 2] {
    let [a, b, c, d] = bits.to_be_bytes();
    [u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d])]
}

fn lo_hi(bits: u32) -> [u16; 2] {
    let [hi, lo] = hi_lo(bits);
    [lo, hi]
}

fn regs(fc: u8, start: u16, qty: u16, bank: &mut ShareBank, m: &IoMap) -> Vec<u16> {
    let r = ask(bank, m, &pdu::read(fc, start, qty).unwrap()).unwrap();
    reply::registers(fc, qty, &r).unwrap()
}

// ---- locked ----

#[test]
fn a_locked_coil_refuses_every_write_and_still_reads() {
    let (m, mut bank) = node(
        "share run bool coil:0 locked\nshare jog bool coil:1\n",
        &["run", "jog"],
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x05, 0, COIL_ON),
        &DATA_ADDRESS,
        "FC 5 on",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x05, 0, COIL_OFF),
        &DATA_ADDRESS,
        "FC 5 off",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_coils(0, &[true]).unwrap(),
        &DATA_ADDRESS,
        "FC 15 of the locked coil",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_coils(0, &[true, true]).unwrap(),
        &DATA_ADDRESS,
        "FC 15 over the locked coil and a free one",
    );
    assert_eq!(value(&bank, &m, "jog"), SignalValue::Bool(false));
    // The coil beside it is written as before.
    taken(
        &mut bank,
        &m,
        &pdu::write_single(0x05, 1, COIL_ON),
        "FC 5 on the free coil",
    );
    assert_eq!(value(&bank, &m, "jog"), SignalValue::Bool(true));
    // The program sets the locked one, and an HMI reads it.
    set(&mut bank, &m, "run", SignalValue::Bool(true));
    let r = ask(&mut bank, &m, &pdu::read(0x01, 0, 2).unwrap()).unwrap();
    assert_eq!(reply::bits(0x01, 2, &r).unwrap(), [true, true]);
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x05, 0, COIL_OFF),
        &DATA_ADDRESS,
        "FC 5 off, set",
    );
    assert_eq!(value(&bank, &m, "run"), SignalValue::Bool(true));
}

#[test]
fn a_locked_holding_register_refuses_every_write_and_still_reads() {
    let (m, mut bank) = node(
        "share recipe int hr:30 locked min=0 max=100\nshare speed int hr:31 min=0 max=100\nshare big int hr:32:u32 locked\nshare gain real hr:34:f32sw locked\n",
        &["recipe", "speed", "big", "gain"],
    );
    set(&mut bank, &m, "recipe", SignalValue::Int(7));
    set(&mut bank, &m, "big", SignalValue::Int(70_000));
    set(&mut bank, &m, "gain", SignalValue::Real(1.25));
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 30, 8),
        &DATA_ADDRESS,
        "FC 6, in range",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 30, 7),
        &DATA_ADDRESS,
        "FC 6, the same value",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(30, &[8]).unwrap(),
        &DATA_ADDRESS,
        "FC 16 of the locked one",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(30, &[8, 9]).unwrap(),
        &DATA_ADDRESS,
        "FC 16 over the locked one and a free one",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(31, &[9, 0, 1]).unwrap(),
        &DATA_ADDRESS,
        "FC 16 over a free one and a locked u32",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(32, &hi_lo(5)).unwrap(),
        &DATA_ADDRESS,
        "FC 16 of a locked u32",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(34, &lo_hi(2.0f32.to_bits())).unwrap(),
        &DATA_ADDRESS,
        "FC 16 of a locked f32sw",
    );
    // The free one beside them is written as before.
    taken(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 31, 50),
        "FC 6 of the free one",
    );
    // And every locked one reads.
    let r = regs(0x03, 30, 6, &mut bank, &m);
    assert_eq!(r[0], 7);
    assert_eq!(r[1], 50);
    assert_eq!((u32::from(r[2]) << 16) | u32::from(r[3]), 70_000);
    assert_eq!(f32::from_bits((u32::from(r[5]) << 16) | u32::from(r[4])), 1.25);
}

#[test]
fn a_locked_share_the_program_does_not_take_as_input_still_reads() {
    let (m, mut bank) = node(
        "share out int hr:0 locked min=0 max=9\nshare lamp bool coil:0 locked\n",
        &[],
    );
    set(&mut bank, &m, "out", SignalValue::Int(4));
    set(&mut bank, &m, "lamp", SignalValue::Bool(true));
    assert_eq!(regs(0x03, 0, 1, &mut bank, &m), [4]);
    let r = ask(&mut bank, &m, &pdu::read(0x01, 0, 1).unwrap()).unwrap();
    assert_eq!(reply::bits(0x01, 1, &r).unwrap(), [true]);
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, 5),
        &DATA_ADDRESS,
        "FC 6",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x05, 0, COIL_OFF),
        &DATA_ADDRESS,
        "FC 5",
    );
}

// ---- limits ----

#[test]
fn a_value_out_of_range_anywhere_in_an_fc16_writes_nothing() {
    let (m, mut bank) = node(
        "share a int hr:0 min=10 max=20\nshare b int hr:1:i16 min=-5 max=5\nshare c real hr:2:f32 min=0 max=1\nshare d int hr:4:i32sw min=-100000 max=100000\n",
        &["a", "b", "c", "d"],
    );
    set(&mut bank, &m, "a", SignalValue::Int(15));
    set(&mut bank, &m, "b", SignalValue::Int(0));
    set(&mut bank, &m, "c", SignalValue::Real(0.5));
    set(&mut bank, &m, "d", SignalValue::Int(7));
    let good = |a: u16, b: i16, c: f32, d: i32| -> Vec<u16> {
        let mut v = vec![a, b.cast_unsigned()];
        v.extend(hi_lo(c.to_bits()));
        v.extend(lo_hi(d.cast_unsigned()));
        v
    };
    for (what, words) in [
        ("a above max", good(21, 3, 0.25, -99_999)),
        ("a below min", good(9, 3, 0.25, -99_999)),
        ("b above max", good(12, 6, 0.25, -99_999)),
        ("b below min (0xFFFA)", good(12, -6, 0.25, -99_999)),
        ("c above max", good(12, 3, 1.5, -99_999)),
        ("c below min", good(12, 3, -0.25, -99_999)),
        ("d above max", good(12, 3, 0.25, 100_001)),
        ("d below min", good(12, 3, 0.25, -100_001)),
    ] {
        refused(
            &mut bank,
            &m,
            &pdu::write_registers(0, &words).unwrap(),
            &DATA_VALUE,
            what,
        );
    }
    assert_eq!(value(&bank, &m, "a"), SignalValue::Int(15));
    // All in range: all written.
    taken(
        &mut bank,
        &m,
        &pdu::write_registers(0, &good(12, -3, 0.25, -99_999)).unwrap(),
        "every value in range",
    );
    assert_eq!(value(&bank, &m, "a"), SignalValue::Int(12));
    assert_eq!(value(&bank, &m, "b"), SignalValue::Int(-3));
    assert_eq!(value(&bank, &m, "c"), SignalValue::Real(0.25));
    assert_eq!(value(&bank, &m, "d"), SignalValue::Int(-99_999));
}

/// `(format, min, max, [(words, taken?)])` for one share at hr:0.
type Case = (&'static str, &'static str, Vec<(Vec<u16>, bool)>);

#[test]
#[allow(clippy::too_many_lines)] // one table of cases, a format to a row
fn limits_are_judged_on_the_value_in_its_format_at_and_past_each_end() {
    let f = |x: f32| x.to_bits();
    let cases: Vec<Case> = vec![
        (
            "u16",
            "min=100 max=60000",
            vec![
                (vec![100], true),
                (vec![60_000], true),
                (vec![99], false),
                (vec![60_001], false),
                (vec![0xFFFF], false),
                (vec![0], false),
            ],
        ),
        (
            // 0xFFFF is -1 in an i16.
            "i16",
            "min=-1 max=10",
            vec![
                (vec![0xFFFF], true),
                (vec![10], true),
                (vec![0xFFFE], false),
                (vec![11], false),
                (vec![0x8000], false),
            ],
        ),
        (
            "i16",
            "min=0 max=100",
            vec![(vec![0xFFFF], false), (vec![0], true)],
        ),
        (
            "u16",
            "max=10",
            vec![(vec![0], true), (vec![10], true), (vec![11], false)],
        ),
        (
            "i16",
            "min=-10",
            vec![
                (vec![0x7FFF], true),
                (vec![(-10i16).cast_unsigned()], true),
                (vec![(-11i16).cast_unsigned()], false),
            ],
        ),
        (
            "u32",
            "min=0 max=4000000000",
            vec![
                (hi_lo(4_000_000_000).to_vec(), true),
                (hi_lo(4_000_000_001).to_vec(), false),
                (hi_lo(u32::MAX).to_vec(), false),
                (hi_lo(0).to_vec(), true),
            ],
        ),
        (
            // The low word first: 2 is in range, 0x0002_0000 is not, and a
            // server that read the words the other way round would say the
            // opposite of each.
            "u32sw",
            "max=65536",
            vec![
                (lo_hi(2).to_vec(), true),
                (lo_hi(0x0002_0000).to_vec(), false),
                (lo_hi(65_536).to_vec(), true),
                (lo_hi(65_537).to_vec(), false),
            ],
        ),
        (
            "i32",
            "min=-70000 max=70000",
            vec![
                (hi_lo((-70_000i32).cast_unsigned()).to_vec(), true),
                (hi_lo(70_000).to_vec(), true),
                (hi_lo((-70_001i32).cast_unsigned()).to_vec(), false),
                (hi_lo(70_001).to_vec(), false),
                (hi_lo(u32::MAX).to_vec(), true), // -1
            ],
        ),
        (
            "i32sw",
            "min=-70000 max=70000",
            vec![
                (lo_hi((-70_000i32).cast_unsigned()).to_vec(), true),
                (lo_hi(70_000).to_vec(), true),
                (lo_hi((-70_001i32).cast_unsigned()).to_vec(), false),
                (lo_hi(70_001).to_vec(), false),
                // 0x0002_0000 read the wrong way round is 2.
                (lo_hi(0x0002_0000).to_vec(), false),
            ],
        ),
        (
            "f32",
            "min=-1.5 max=2.5",
            vec![
                (hi_lo(f(-1.5)).to_vec(), true),
                (hi_lo(f(2.5)).to_vec(), true),
                (hi_lo(f(2.5).wrapping_add(1)).to_vec(), false), // the next f32 up
                (hi_lo(f(-1.5).wrapping_add(1)).to_vec(), false), // the next one down
                (hi_lo(f(-0.0)).to_vec(), true),
                (hi_lo(f(f32::MAX)).to_vec(), false),
                (hi_lo(f(f32::NAN)).to_vec(), false),
                (hi_lo(f(f32::INFINITY)).to_vec(), false),
                (hi_lo(f(f32::NEG_INFINITY)).to_vec(), false),
            ],
        ),
        (
            // -500.0 is out of range; its words read the wrong way round
            // are a tiny positive number, which is in.
            "f32sw",
            "min=0 max=1000",
            vec![
                (lo_hi(f(1000.0)).to_vec(), true),
                (lo_hi(f(0.0)).to_vec(), true),
                (lo_hi(f(1000.0) + 1).to_vec(), false),
                (lo_hi(f(-500.0)).to_vec(), false),
                (lo_hi(f(-f32::MIN_POSITIVE)).to_vec(), false),
            ],
        ),
    ];
    for (fmt, limits, writes) in cases {
        let ty = if fmt.starts_with('f') { "real" } else { "int" };
        let text = format!("share v {ty} hr:0:{fmt} {limits}\n");
        let (m, mut bank) = node(&text, &["v"]);
        for (words, ok) in writes {
            let what = format!("{text:?} {words:04X?}");
            let w = pdu::write_registers(0, &words).unwrap();
            if ok {
                taken(&mut bank, &m, &w, &what);
                assert_eq!(
                    regs(0x03, 0, u16::try_from(words.len()).unwrap(), &mut bank, &m),
                    words,
                    "{what}: read back"
                );
            } else {
                refused(&mut bank, &m, &w, &DATA_VALUE, &what);
            }
            // The single-register write says the same of a 16-bit value.
            if words.len() == 1 {
                let w = pdu::write_single(0x06, 0, words[0]);
                if ok {
                    taken(&mut bank, &m, &w, &format!("FC 6 {what}"));
                } else {
                    refused(&mut bank, &m, &w, &DATA_VALUE, &format!("FC 6 {what}"));
                }
            }
        }
    }
}

#[test]
fn decimals_do_not_scale_the_limits_of_an_int() {
    // decimals is how a value is shown; the register holds the value.
    let (m, mut bank) = node("share t int hr:0 min=0 max=100 decimals=1\n", &["t"]);
    taken(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, 100),
        "100 with decimals=1",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, 101),
        &DATA_VALUE,
        "101 with decimals=1",
    );
    taken(&mut bank, &m, &pdu::write_single(0x06, 0, 0), "0 with decimals=1");
}

#[test]
fn fractional_limits_on_an_int_hold_the_whole_numbers_inside_them() {
    let (m, mut bank) = node("share t int hr:0:i16 min=-0.5 max=10.5 decimals=2\n", &["t"]);
    for (v, ok) in [(-1i16, false), (0, true), (10, true), (11, false)] {
        let w = pdu::write_single(0x06, 0, v.cast_unsigned());
        if ok {
            taken(&mut bank, &m, &w, &format!("{v}"));
        } else {
            refused(&mut bank, &m, &w, &DATA_VALUE, &format!("{v}"));
        }
    }
}

#[test]
fn a_limit_alone_guards_its_own_end() {
    let (m, mut bank) = node(
        "share lo int hr:0:i16 min=-3\nshare hi int hr:1:i16 max=3\n",
        &["lo", "hi"],
    );
    taken(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, 0x7FFF),
        "lo: the most an i16 holds",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, (-4i16).cast_unsigned()),
        &DATA_VALUE,
        "lo: -4",
    );
    taken(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 1, 0x8000),
        "hi: the least an i16 holds",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 1, 4),
        &DATA_VALUE,
        "hi: 4",
    );
}

#[test]
fn a_share_with_limits_the_program_does_not_take_as_input_reads_and_is_not_written() {
    let (m, mut bank) = node(
        "share level int hr:0 min=0 max=100\nshare temp real ir:0:f32 min=0 max=10\n",
        &[],
    );
    set(&mut bank, &m, "level", SignalValue::Int(250)); // the program's own value may be anything
    set(&mut bank, &m, "temp", SignalValue::Real(-4.0));
    assert_eq!(regs(0x03, 0, 1, &mut bank, &m), [250]);
    let r = regs(0x04, 0, 2, &mut bank, &m);
    assert_eq!(f32::from_bits((u32::from(r[0]) << 16) | u32::from(r[1])), -4.0);
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, 50),
        &DATA_ADDRESS,
        "in range, not an input",
    );
    let before = bank.image;
    assert!(ask(&mut bank, &m, &pdu::write_single(0x06, 0, 500)).is_err());
    assert_eq!(bank.image, before, "out of range, not an input");
}

#[test]
fn a_limit_never_lets_through_what_was_refused_before() {
    // The older rules hold on a share with limits: a part of a 32-bit
    // value, a NaN, a coil value other than on or off.
    let (m, mut bank) = node(
        "share p int hr:0:i32 min=-10 max=10\nshare r real hr:2:f32 min=-1 max=1\nshare c bool coil:0\n",
        &["p", "r", "c"],
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 0, 0),
        &DATA_VALUE,
        "FC 6 into an i32",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 1, 5),
        &DATA_VALUE,
        "FC 6 into an i32's low word",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(1, &[5]).unwrap(),
        &DATA_VALUE,
        "FC 16 of half an i32",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(1, &[0, 0]).unwrap(),
        &DATA_VALUE,
        "FC 16 of the end of one value and the start of another",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_registers(2, &hi_lo(f32::NAN.to_bits())).unwrap(),
        &DATA_VALUE,
        "NaN",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x05, 0, 0x1234),
        &DATA_VALUE,
        "a coil value",
    );
    refused(
        &mut bank,
        &m,
        &pdu::write_single(0x06, 50, 0),
        &DATA_ADDRESS,
        "an address no share holds",
    );
    taken(
        &mut bank,
        &m,
        &pdu::write_registers(0, &[0xFFFF, 0xFFF6]).unwrap(),
        "p = -10",
    );
    assert_eq!(value(&bank, &m, "p"), SignalValue::Int(-10));
}

#[test]
fn a_request_with_a_locked_value_and_one_out_of_range_writes_nothing() {
    let (m, mut bank) = node("share a int hr:0 locked\nshare b int hr:1 max=5\n", &["a", "b"]);
    let before = bank.image;
    assert!(ask(&mut bank, &m, &pdu::write_registers(0, &[1, 9]).unwrap()).is_err());
    assert_eq!(bank.image, before);
}

/// A real's limits are judged as the f32 it is (decided 2026-12-13):
/// `max=0.1` lets through the f32 nearest 0.1, which as an f64 lies a hair
/// above 0.1, and `min=0.7` the f32 nearest 0.7, a hair below; the next
/// f32 past either end is refused, and so are NaN and the infinities. In
/// both word orders, by FC 16.
#[test]
fn a_reals_limits_are_judged_as_the_f32_it_is() {
    let f = f32::to_bits;
    for fmt in ["f32", "f32sw"] {
        let words = |x: u32| if fmt == "f32" { hi_lo(x) } else { lo_hi(x) };
        let text = format!(
            "share hi real hr:0:{fmt} min=-1 max=0.1\nshare lo real hr:2:{fmt} min=0.7 max=1\nshare both real hr:4:{fmt} min=0.1 max=0.7\n"
        );
        let (m, mut bank) = node(&text, &["hi", "lo", "both"]);
        // The limits as written, and the f32 nearest each: the two cases
        // where an f64 comparison would refuse what the engineer wrote.
        assert!(f64::from(0.1f32) > 0.1 && f64::from(0.7f32) < 0.7);
        for (addr, bits, ok, what) in [
            (0u16, f(0.1), true, "0.1 at max=0.1"),
            (0, f(0.1) + 1, false, "the next f32 above max=0.1"),
            (0, f(-1.0), true, "-1 at min=-1"),
            (0, f(-1.0) + 1, false, "the next f32 below min=-1"),
            (2, f(0.7), true, "0.7 at min=0.7"),
            (2, f(0.7) - 1, false, "the next f32 below min=0.7"),
            (2, f(1.0), true, "1 at max=1"),
            (2, f(1.0) + 1, false, "the next f32 above max=1"),
            (4, f(0.1), true, "0.1 at min=0.1"),
            (4, f(0.7), true, "0.7 at max=0.7"),
            (4, f(0.1) - 1, false, "the next f32 below min=0.1"),
            (4, f(0.7) + 1, false, "the next f32 above max=0.7"),
            (4, f(f32::NAN), false, "NaN"),
            (4, f(f32::INFINITY), false, "+inf"),
            (4, f(f32::NEG_INFINITY), false, "-inf"),
            (0, f(f32::NEG_INFINITY), false, "-inf at min=-1"),
        ] {
            let what = format!("{fmt} {what}");
            let w = pdu::write_registers(addr, &words(bits)).unwrap();
            if ok {
                taken(&mut bank, &m, &w, &what);
                assert_eq!(
                    regs(0x03, addr, 2, &mut bank, &m),
                    words(bits),
                    "{what}: read back"
                );
            } else {
                refused(&mut bank, &m, &w, &DATA_VALUE, &what);
            }
        }
        // All three at their limits in one request, and one past them.
        let mut all = Vec::new();
        for x in [0.1f32, 0.7, 0.1] {
            all.extend(words(f(x)));
        }
        taken(
            &mut bank,
            &m,
            &pdu::write_registers(0, &all).unwrap(),
            &format!("{fmt} all at the limits"),
        );
        let mut past = all.clone();
        past[4..].copy_from_slice(&words(f(0.7) + 1));
        refused(
            &mut bank,
            &m,
            &pdu::write_registers(0, &past).unwrap(),
            &DATA_VALUE,
            &format!("{fmt} one past its limit"),
        );
    }
}
