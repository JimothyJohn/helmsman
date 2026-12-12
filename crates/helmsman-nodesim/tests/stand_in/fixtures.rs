//! The maps and programs the tests run, and a check that the node's own
//! parser and compiler take them, so a red test is the stand-in's fault.
//!
//! The device addresses are in the factory settings' 192.168.0.0/16 (so the
//! check's subnet rule lets them through) and belong to nothing on the
//! bench.

use helmsman_iec::{ImageSizes, compile};
use helmsman_nodecore::{iomap, program};

/// The firmware's image: crates/helmsman-node-p4/src/bin/node.rs:77-81.
const SIZES: ImageSizes = ImageSizes {
    i: iomap::IMAGE_BYTES,
    q: iomap::IMAGE_BYTES,
    m: 64,
};

/// Two devices (nothing is read from or written to `spare`), points of
/// each kind, sim points, and shares. `lamp` is an output and a share, so
/// its share value is seen beside its point; nothing answers to `orphan`.
/// `tally` is the first numeric output: `%QW32`.
pub const MAP: &str = "\
# The press   (kept as written)
device rio   modbus-tcp 192.168.254.60 unit=1
device spare modbus-tcp 192.168.254.61
in  guard bool rio di:0
in  level int  rio ir:4
out lamp  bool rio coil:0
out tally int  rio hr:0
in  go    bool sim
in  trip  bool sim
in  setpt int  sim
in  gain  real sim
out echo  int  sim
out twice real sim
share lamp   bool di:1
share passes int  hr:0:i32
share orphan bool coil:0
";

/// [`MAP`] with the sim input `go` gone and a point added at the end.
pub const MAP_2: &str = "\
device rio modbus-tcp 192.168.254.60 unit=1
in  guard bool rio di:0
in  level int  rio ir:4
out lamp  bool rio coil:0
out tally int  rio hr:0
in  trip  bool sim
in  setpt int  sim
in  gain  real sim
out echo  int  sim
out twice real sim
in  extra bool sim
";

/// Sim points alone: no device to ask.
pub const MAP_SIM: &str = "in go bool sim\nout lamp bool sim\n";

/// A map whose third line is not one.
pub const MAP_BAD: &str = "device rio modbus-tcp 192.168.254.60\nin guard bool rio di:0\nnonsense\n";

/// Drives `lamp` from `go`, keeps `latched` once `go` was seen, counts its
/// scans in `passes` (a variable of its own) and in `%QW32` (which lives
/// in the output image), and divides by zero while `trip` is set.
pub const PRESS: &str = "\
PROGRAM press
VAR_INPUT
  go : BOOL;
  trip : BOOL;
  guard : BOOL;
  level : INT;
  setpt : DINT;
  gain : REAL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
  echo : DINT;
  twice : REAL;
  latched : BOOL;
  passes : DINT;
END_VAR
VAR
  zero : DINT;
  bad : DINT;
  n AT %QW32 : INT;
END_VAR
  IF trip THEN bad := 1 / zero; END_IF;
  IF go THEN latched := TRUE; END_IF;
  lamp := go;
  echo := setpt + level;
  twice := gain * 2.0;
  passes := passes + 1;
  n := n + 1;
END_PROGRAM
";

/// Another program for the same map, which has no `lamp`, as text that a
/// careless store would tidy: CRLF, tabs, trailing blanks, a comment in
/// other scripts, no newline at the end.
pub const OTHER: &str = "PROGRAM other\r\nVAR_INPUT\tgo : BOOL; END_VAR   \r\nVAR_OUTPUT mark : BOOL; END_VAR\r\n\r\n(* gr\u{f6}\u{df}e \u{2265} 5 \u{b5}m *)\r\nmark := TRUE;\r\nEND_PROGRAM\t ";

/// Does not compile: two faults, so the reply has a list to show.
pub const BROKEN: &str = "PROGRAM press\nVAR a : BOOL; END_VAR\na := nothing_here;\na := 12;\nEND_PROGRAM\n";

/// Drives `lamp` on, always.
pub const LIT: &str = "\
PROGRAM lit
VAR_OUTPUT lamp : BOOL; END_VAR
  lamp := TRUE;
END_PROGRAM
";

/// Compiles, and faults on its first scan.
pub const FAULTY: &str = "\
PROGRAM faulty
VAR_OUTPUT lamp : BOOL; END_VAR
VAR zero : DINT; bad : DINT; END_VAR
  bad := 1 / zero;
  lamp := TRUE;
END_PROGRAM
";

/// How long a timer says it has run, ms.
pub const TIMED: &str = "\
PROGRAM timed
VAR_OUTPUT ms : DINT; END_VAR
VAR t : TON; END_VAR
  t(IN := TRUE, PT := T#1h);
  ms := TIME_TO_DINT(t.ET);
END_PROGRAM
";

/// A program that touches memory byte `%MB{byte}`.
pub fn with_memory(byte: usize) -> String {
    format!("PROGRAM mem\nVAR b AT %MB{byte} : BYTE; END_VAR\nb := b;\nEND_PROGRAM\n")
}

/// A program that touches output byte `%QB{byte}`.
pub fn with_output(byte: usize) -> String {
    format!("PROGRAM out\nVAR b AT %QB{byte} : BYTE; END_VAR\nb := b;\nEND_PROGRAM\n")
}

/// `source` padded with a comment to `bytes` bytes.
pub fn padded(source: &str, bytes: usize) -> String {
    let room = bytes - source.len() - "(**)\n".len();
    let s = format!("(*{}*)\n{source}", "x".repeat(room));
    assert_eq!(s.len(), bytes);
    s
}

/// `map` padded with comment lines to at least `bytes` bytes.
pub fn padded_map(map: &str, bytes: usize) -> String {
    let mut s = map.to_string();
    while s.len() < bytes {
        s.push_str("# padding that counts against the slot the program is in\n");
    }
    assert!(s.len() <= iomap::MAX_TEXT);
    s
}

#[test]
fn the_fixtures_are_what_a_node_takes() {
    for (name, src) in [
        ("PRESS", PRESS),
        ("OTHER", OTHER),
        ("TIMED", TIMED),
        ("LIT", LIT),
        ("FAULTY", FAULTY),
    ] {
        if let Err(e) = compile(src, SIZES) {
            panic!("{name}: {e:?}");
        }
    }
    for src in [with_memory(63), with_output(iomap::IMAGE_BYTES - 1)] {
        assert!(compile(&src, SIZES).is_ok(), "{src}");
    }
    for src in [with_memory(64), with_output(iomap::IMAGE_BYTES), BROKEN.into()] {
        assert!(compile(&src, SIZES).is_err(), "{src}");
    }
    for map in [MAP, MAP_2, MAP_SIM] {
        if let Err(e) = iomap::parse(map) {
            panic!("{e}: {map}");
        }
    }
    let m = iomap::parse(MAP).unwrap();
    let tally = m.points.iter().find(|p| p.name == "tally").unwrap();
    assert_eq!(tally.at.st(tally.dir), "%QW32", "PRESS counts there");
    let bad = iomap::parse(MAP_BAD).unwrap_err();
    assert_eq!(bad.line, 3, "{bad}");
    assert_eq!(padded(PRESS, 5000).len(), 5000);
    assert!(padded_map(MAP_2, 3500).len() + 5000 > program::MAX_SOURCE);
}
