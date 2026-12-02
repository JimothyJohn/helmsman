//! A function block that writes through a `VAR_IN_OUT` argument, as the
//! diagram shows it. The language side (the callee writes the caller's own
//! variable, at once, by reference) is pinned by the compiler and the
//! interpreter in `helmsman-iec/tests/in_out.rs`; what is asserted here is
//! the diagram's model of it, by what can be observed and not by pixels.
//!
//! The rule (Nick, 2026-12-01: "show the write and stop there"):
//!
//! - An in-out argument keeps its input wire. The call has an output port
//!   named after the parameter with ONE direct wire to a write block of
//!   exactly the caller's path, in the call's own statement and region.
//! - After an in-out call, a read of that variable or of any part of it is
//!   a plain read that names exactly the path it reads. It does not depend
//!   on the call nor on any write made before the call, wherever the
//!   call's write can reach: later in the statement, after the IF, CASE or
//!   loop that holds the call, in a later round of a loop, in WHILE and
//!   UNTIL conditions.
//! - Code with no in-out call keeps the sources it has.

mod common;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::mpsc;
use std::time::Duration;

use common::programs::stmt;
use common::{build, check, prog, shape};
use helmsman_diagram::{Diagram, NodeId, NodeKind};
use proptest::prelude::*;

/// Blocks with one in-out each, two, and an array; one with all three
/// kinds of argument; a function with outputs.
const DECLS: &str = "
TYPE arr4 : ARRAY[0..3] OF INT; END_TYPE
TYPE inn : STRUCT v : INT; w : ARRAY[0..1] OF INT; END_STRUCT; END_TYPE
TYPE rec2 : STRUCT id : INT; data : arr4; in2 : inn; END_STRUCT; END_TYPE
FUNCTION_BLOCK touch2 VAR_IN_OUT p : rec2; END_VAR p.id := 7; END_FUNCTION_BLOCK
FUNCTION_BLOCK toucharr VAR_IN_OUT g : ARRAY[0..1] OF rec2; END_VAR g[0].id := 1; END_FUNCTION_BLOCK
FUNCTION_BLOCK bump4 VAR_IN_OUT buf : arr4; END_VAR buf[0] := buf[0] + 1; END_FUNCTION_BLOCK
FUNCTION_BLOCK plain2 VAR_INPUT n : INT; END_VAR VAR_OUTPUT o : INT; END_VAR o := n; END_FUNCTION_BLOCK
FUNCTION_BLOCK holds_plain VAR_IN_OUT n : INT; END_VAR VAR p : plain2; END_VAR p(n := n); n := n + 1; END_FUNCTION_BLOCK
FUNCTION_BLOCK holds_inc VAR_INPUT n : INT; END_VAR VAR w : inc; m : INT; END_VAR w(n := m); END_FUNCTION_BLOCK
TYPE flags4 : ARRAY[0..3] OF BOOL; END_TYPE
FUNCTION_BLOCK ff2 VAR_IN_OUT buf : flags4; END_VAR buf[1] := TRUE; END_FUNCTION_BLOCK
TYPE myinc : inc; END_TYPE
TYPE incs : ARRAY[0..1] OF inc; END_TYPE
FUNCTION_BLOCK holder_in VAR_INPUT t : inc; END_VAR VAR k : INT; END_VAR k := 1; END_FUNCTION_BLOCK
FUNCTION_BLOCK holder_out VAR_OUTPUT t : inc; END_VAR VAR k : INT; END_VAR k := 1; END_FUNCTION_BLOCK
FUNCTION_BLOCK holder_n VAR_IN_OUT n : INT; END_VAR VAR_INPUT t : plain2; END_VAR n := n + 1; END_FUNCTION_BLOCK
FUNCTION_BLOCK peek VAR_IN_OUT n : INT; END_VAR VAR_OUTPUT o : INT; END_VAR o := n; END_FUNCTION_BLOCK
TYPE rec : STRUCT id : INT; data : ARRAY[0..3] OF INT; END_STRUCT; END_TYPE
FUNCTION_BLOCK inc
  VAR_INPUT step : INT; END_VAR
  VAR_IN_OUT n : INT; END_VAR
  VAR_OUTPUT o : INT; END_VAR
  n := n + step;
  o := n;
END_FUNCTION_BLOCK
FUNCTION_BLOCK swap
  VAR_IN_OUT p, q : INT; END_VAR
  VAR t : INT; END_VAR
  t := p; p := q; q := t;
END_FUNCTION_BLOCK
FUNCTION_BLOCK bump
  VAR_INPUT step : INT; END_VAR
  VAR_IN_OUT buf : ARRAY[0..3] OF INT; END_VAR
  VAR i : INT; END_VAR
  FOR i := 0 TO 3 DO buf[i] := buf[i] + step; END_FOR;
END_FUNCTION_BLOCK
FUNCTION_BLOCK inner
  VAR_IN_OUT cell : INT; END_VAR
  cell := cell + 10;
END_FUNCTION_BLOCK
FUNCTION_BLOCK middle
  VAR_IN_OUT pair : ARRAY[0..1] OF INT; END_VAR
  VAR a, b : inner; k : INT; END_VAR
  a(cell := pair[0]);
  b(cell := pair[0]);
  k := pair[0];
END_FUNCTION_BLOCK
FUNCTION_BLOCK relay
  VAR_IN_OUT n : INT; END_VAR
  VAR a : inner; END_VAR
  a(cell := n);
  n := n + 1;
END_FUNCTION_BLOCK
FUNCTION split : INT
  VAR_INPUT v : INT; END_VAR
  VAR_OUTPUT lo, hi : INT; END_VAR
  lo := v MOD 10; hi := v / 10; split := v;
END_FUNCTION
";

const VARS: &str = "w, w2 : inc; s : swap; bm : bump; m : middle; rl : relay; x, y, z, i, k : INT; c : BOOL; \
                    r : rec; a : ARRAY[0..3] OF INT; \
                    tc2 : touch2; ta : toucharr; b4 : bump4; r2, r3 : rec2; rs : ARRAY[0..1] OF rec2; q, aa, zz : arr4; \
                    iw : ARRAY[0..1] OF inc; ps : ARRAY[0..1] OF plain2; fi : inc; fs : ARRAY[0..1] OF inc; hp : holds_plain; hi : holds_inc; wa : myinc; ia : incs; hin : holder_in; hout : holder_out; hn : holder_n; r4, s2 : rec2; go : BOOL; tm : TON; zt : TIME; zb : BOOL; fa : ff2; f : flags4; pk : peek; r5 : rec2; p2 : ARRAY[0..1] OF INT;";

fn lower_with(vars: &str, body: &str) -> Diagram {
    let src = format!("{DECLS}\n{}", prog(vars, body));
    build(&src).1.program().unwrap().diagram.clone()
}

fn lower(body: &str) -> Diagram {
    lower_with(VARS, body)
}

// ---- helpers: what the model says ----

/// Every node `n` is computed from, through any wires.
fn upstream(d: &Diagram, n: NodeId) -> BTreeSet<NodeId> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![n];
    while let Some(k) = todo.pop() {
        for w in d.wires.iter().filter(|w| w.to == k) {
            if seen.insert(w.from) {
                todo.push(w.from);
            }
        }
    }
    seen
}

/// The calls of `instance`, in node order.
fn calls(d: &Diagram, instance: &str) -> Vec<NodeId> {
    d.nodes
        .iter()
        .filter(|n| matches!(&n.kind, NodeKind::Fb { instance: i, .. } if i == instance))
        .map(|n| n.id)
        .collect()
}

/// The calls of blocks of type `ty` (upper-cased), in node order.
fn fbs(d: &Diagram, ty: &str) -> Vec<NodeId> {
    d.nodes
        .iter()
        .filter(|n| matches!(&n.kind, NodeKind::Fb { fb, .. } if fb == ty))
        .map(|n| n.id)
        .collect()
}

/// The `k`th write block of `path` (`Y`, `A[2]`), in node order.
fn write_of(d: &Diagram, path: &str, k: usize) -> NodeId {
    d.nodes
        .iter()
        .filter(|n| matches!(&n.kind, NodeKind::Write { path: p } if p == path))
        .nth(k)
        .unwrap_or_else(|| panic!("no write #{k} of {path}\n{}", shape(d)))
        .id
}

/// Where the call's output port `param` goes: (target, its input index).
fn port_targets(d: &Diagram, fb: NodeId, param: &str) -> Vec<(NodeId, usize)> {
    let Some(k) = d.node(fb).outs.iter().position(|o| o.eq_ignore_ascii_case(param)) else {
        return Vec::new();
    };
    d.wires
        .iter()
        .filter(|w| w.from == fb && w.out == k)
        .map(|w| (w.to, w.inp))
        .collect()
}

/// The rule: the call has an output port named `param` with exactly one
/// wire, going straight into the value input of a write block of exactly
/// `var`, in the call's own statement and region.
fn call_writes(d: &Diagram, fb: NodeId, param: &str, var: &str) -> bool {
    let [(w, inp)] = port_targets(d, fb, param)[..] else {
        return false;
    };
    matches!(&d.node(w).kind, NodeKind::Write { path } if path == var)
        && inp == 0
        && d.node(w).stmt == d.node(fb).stmt
        && d.node(w).region == d.node(fb).region
}

/// As [`call_writes`] for whatever path the write has.
fn call_writes_somewhere(d: &Diagram, fb: NodeId, param: &str) -> bool {
    let [(w, inp)] = port_targets(d, fb, param)[..] else {
        return false;
    };
    matches!(d.node(w).kind, NodeKind::Write { .. })
        && inp == 0
        && d.node(w).stmt == d.node(fb).stmt
        && d.node(w).region == d.node(fb).region
}

/// How many write blocks the call feeds directly, by any port.
fn writes_fed(d: &Diagram, fb: NodeId) -> usize {
    d.wires
        .iter()
        .filter(|w| w.from == fb && matches!(d.node(w.to).kind, NodeKind::Write { .. }))
        .count()
}

/// Whether the call reads through input port `param`: a wire enters it.
fn call_reads(d: &Diagram, fb: NodeId, param: &str) -> bool {
    let n = d.node(fb);
    n.ins
        .iter()
        .position(|i| i.eq_ignore_ascii_case(param))
        .is_some_and(|k| d.wires.iter().any(|w| w.to == fb && w.inp == k))
}

/// The wire into input port `param` of `fb`.
fn into_port<'a>(d: &'a Diagram, fb: NodeId, param: &str) -> &'a helmsman_diagram::Wire {
    let k = d
        .node(fb)
        .ins
        .iter()
        .position(|i| i.eq_ignore_ascii_case(param))
        .unwrap();
    d.wires.iter().find(|w| w.to == fb && w.inp == k).unwrap()
}

/// The node feeding the first input of `n`.
fn source(d: &Diagram, n: NodeId) -> NodeId {
    d.inputs(n)
        .next()
        .unwrap_or_else(|| panic!("{n:?} has no input\n{}", shape(d)))
        .from
}

/// A read of exactly `path` that nothing feeds: a variable's own block.
fn is_plain_read(d: &Diagram, n: NodeId, path: &str) -> bool {
    matches!(&d.node(n).kind, NodeKind::Read { path: p } if p == path) && d.wires.iter().all(|w| w.to != n)
}

/// The `k`th write of `var` takes its value from a plain read of `path`.
fn reads_plain(d: &Diagram, var: &str, k: usize, path: &str, what: &str) {
    let s = source(d, write_of(d, var, k));
    assert!(
        is_plain_read(d, s, path),
        "{what}: {var} #{k} should be a plain read of {path}\n{}",
        shape(d)
    );
}

/// A write of `var` fed by the constant `lit`.
fn write_of_const(d: &Diagram, var: &str, lit: &str) -> NodeId {
    d.nodes
        .iter()
        .find(|n| {
            matches!(&n.kind, NodeKind::Write { path } if path == var)
                && d.inputs(n.id).any(|w| d.node(w.from).label == lit)
        })
        .unwrap_or_else(|| panic!("no {var} := {lit}\n{}", shape(d)))
        .id
}

fn has_call_upstream(d: &Diagram, n: NodeId) -> bool {
    upstream(d, n)
        .iter()
        .any(|&u| matches!(d.node(u).kind, NodeKind::Fb { .. }))
}

// ---- the write ----

#[test]
fn an_in_out_argument_is_still_an_input_wire_from_the_variable() {
    let d = lower("w(step := 1, n := x);");
    let [fb] = calls(&d, "W")[..] else {
        panic!("{}", shape(&d))
    };
    assert_eq!(d.node(fb).ins, ["STEP", "N"]);
    let wire = into_port(&d, fb, "N");
    assert!(is_plain_read(&d, wire.from, "X"), "{}", shape(&d));
    assert!(!wire.negated);
    assert!(call_reads(&d, fb, "STEP"));
}

#[test]
fn a_call_that_passes_a_variable_in_out_has_one_direct_wire_to_a_write_of_it() {
    let d = lower("w(step := 1, n := x);");
    let [fb] = calls(&d, "W")[..] else {
        panic!("{}", shape(&d))
    };
    assert!(
        call_writes(&d, fb, "N", "X"),
        "the call has an out port N with one wire into a write of X in its own statement and region:\n{}",
        shape(&d)
    );
    assert_eq!(
        writes_fed(&d, fb),
        1,
        "no other write is fed by the call\n{}",
        shape(&d)
    );
    assert_eq!(d.node(fb).outs.iter().filter(|o| *o == "N").count(), 1);
    assert_eq!(
        d.nodes
            .iter()
            .filter(|n| matches!(&n.kind, NodeKind::Write { path } if path == "X"))
            .count(),
        1,
        "{}",
        shape(&d)
    );
}

#[test]
fn the_write_is_shown_with_nothing_after_it_and_with_reads_after_it() {
    for body in [
        "w(step := 1, n := x);",
        "w(step := 1, n := x); y := x;",
        "w(step := 1, n := x); y := x + x;",
    ] {
        let d = lower(body);
        assert!(
            call_writes(&d, calls(&d, "W")[0], "N", "X"),
            "{body}\n{}",
            shape(&d)
        );
    }
}

#[test]
fn the_write_is_of_exactly_the_path_passed() {
    for (body, var) in [
        ("w(step := 1, n := a[2]);", "A[2]"),
        ("w(step := 1, n := r.id);", "R.ID"),
        ("w(step := 1, n := r.data[1]);", "R.DATA[1]"),
        ("w(step := 1, n := a[i]);", "A[I]"),
        ("iw[0](n := x);", "X"),
    ] {
        let d = lower(body);
        let fb = fbs(&d, "INC")[0];
        assert!(call_writes(&d, fb, "N", var), "{body}\n{}", shape(&d));
        assert!(call_reads(&d, fb, "N"), "{body}");
    }
}

#[test]
fn a_whole_array_or_record_passed_in_out_is_written_whole() {
    let d = lower("bm(step := 1, buf := a);");
    assert!(call_writes(&d, calls(&d, "BM")[0], "BUF", "A"), "{}", shape(&d));
    let d = lower("tc2(p := r2);");
    assert!(call_writes(&d, calls(&d, "TC2")[0], "P", "R2"), "{}", shape(&d));
    let d = lower("ta(g := rs);");
    assert!(call_writes(&d, calls(&d, "TA")[0], "G", "RS"), "{}", shape(&d));
}

#[test]
fn one_call_with_two_in_outs_writes_both() {
    let d = lower("s(p := x, q := y);");
    let fb = calls(&d, "S")[0];
    assert!(call_writes(&d, fb, "P", "X"), "{}", shape(&d));
    assert!(call_writes(&d, fb, "Q", "Y"), "{}", shape(&d));
    assert!(call_reads(&d, fb, "P") && call_reads(&d, fb, "Q"));
    assert_eq!(writes_fed(&d, fb), 2);
}

#[test]
fn a_call_in_an_if_arm_a_case_arm_and_a_loop_writes_in_its_own_region() {
    for body in [
        "IF c THEN w(step := 1, n := x); END_IF;",
        "IF c THEN y := 1; ELSE w(step := 1, n := x); END_IF;",
        "CASE i OF 1: w(step := 1, n := x); ELSE y := 0; END_CASE;",
        "FOR k := 0 TO 2 DO w(step := 1, n := x); END_FOR;",
        "WHILE x < 9 DO w(step := 1, n := x); END_WHILE;",
        "REPEAT w(step := 1, n := x); UNTIL x > 9 END_REPEAT;",
    ] {
        let d = lower(body);
        let fb = calls(&d, "W")[0];
        assert!(d.node(fb).region.is_some(), "{body}");
        assert!(call_writes(&d, fb, "N", "X"), "{body}\n{}", shape(&d));
    }
}

#[test]
fn a_block_that_passes_its_own_in_out_on_writes_it_in_the_inner_call() {
    let src = format!("{DECLS}\n{}", prog(VARS, "rl(n := x); y := x;"));
    let (_, m) = build(&src);
    let d = &m.pou("relay").unwrap().diagram;
    let inner = calls(d, "A")[0];
    assert!(call_reads(d, inner, "CELL"));
    assert!(call_writes(d, inner, "CELL", "N"), "{}", shape(d));
    // `n := n + 1` after the call reads N as a plain read.
    let plus = d
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, NodeKind::Op { op } if op == "+"))
        .unwrap();
    let first = d.inputs(plus.id).next().unwrap().from;
    assert!(is_plain_read(d, first, "N"), "{}", shape(d));
    let d = &m.program().unwrap().diagram;
    assert!(call_writes(d, calls(d, "RL")[0], "N", "X"), "{}", shape(d));
    reads_plain(d, "Y", 0, "X", "y := x after rl(n := x)");
}

#[test]
fn an_in_out_forwarded_twice_to_blocks_inside_writes_at_each_call() {
    let src = format!("{DECLS}\n{}", prog(VARS, "m(pair := p2);"));
    let (_, m) = build(&src);
    let d = &m.pou("middle").unwrap().diagram;
    let (first, second) = (calls(d, "A")[0], calls(d, "B")[0]);
    assert!(call_writes(d, first, "CELL", "PAIR[0]"), "{}", shape(d));
    assert!(call_writes(d, second, "CELL", "PAIR[0]"), "{}", shape(d));
    assert!(
        is_plain_read(d, into_port(d, second, "CELL").from, "PAIR[0]"),
        "{}",
        shape(d)
    );
    reads_plain(d, "K", 0, "PAIR[0]", "k := pair[0] after the two calls");
    let d = &m.program().unwrap().diagram;
    assert!(call_writes(d, calls(d, "M")[0], "PAIR", "P2"), "{}", shape(d));
}

// ---- what reads the variable afterwards is a plain read ----

/// (program, the variable the reading statement writes, which of its writes,
/// the path the read names.)
const PLAIN_READS: &[(&str, &str, usize, &str)] = &[
    ("w(step := 1, n := x); y := x;", "Y", 0, "X"),
    ("w(step := 1, n := a[2]); y := a[2];", "Y", 0, "A[2]"),
    ("w(step := 1, n := r.id); y := r.id;", "Y", 0, "R.ID"),
    (
        "w(step := 1, n := r.data[1]); y := r.data[1];",
        "Y",
        0,
        "R.DATA[1]",
    ),
    ("bm(step := 1, buf := a); y := a[0];", "Y", 0, "A[0]"),
    ("tc2(p := r2); y := r2.id;", "Y", 0, "R2.ID"),
    ("tc2(p := r2); y := r2.in2.v;", "Y", 0, "R2.IN2.V"),
    (
        "tc2(p := r2); r2.data := q; y := r2.data[0];",
        "Y",
        0,
        "R2.DATA[0]",
    ),
    (
        "tc2(p := r2); r2.in2 := r3.in2; y := r2.in2.v;",
        "Y",
        0,
        "R2.IN2.V",
    ),
    ("ta(g := rs); rs[0] := r2; y := rs[0].id;", "Y", 0, "RS[0].ID"),
    (
        "ta(g := rs); rs[0].data := q; y := rs[0].data[1];",
        "Y",
        0,
        "RS[0].DATA[1]",
    ),
    ("b4(buf := aa); aa[0] := 5; y := aa[1];", "Y", 0, "AA[1]"),
    (
        "b4(buf := aa); w(step := 1, n := aa[0]); y := aa[0];",
        "Y",
        0,
        "AA[0]",
    ),
    (
        "b4(buf := aa); w(step := 1, n := aa[0]); y := aa[1];",
        "Y",
        0,
        "AA[1]",
    ),
    (
        "w(step := 1, n := aa[0]); b4(buf := aa); y := aa[0];",
        "Y",
        0,
        "AA[0]",
    ),
    // a whole read after an in-out write to a part
    ("b4(buf := aa); aa[0] := 5; zz := aa;", "ZZ", 0, "AA"),
    (
        "b4(buf := aa); w(step := 1, n := aa[0]); zz := aa;",
        "ZZ",
        0,
        "AA",
    ),
    (
        "tc2(p := r2); r2.data[1] := 3; zz := r2.data;",
        "ZZ",
        0,
        "R2.DATA",
    ),
    ("w(step := 1, n := aa[0]); zz := aa;", "ZZ", 0, "AA"),
    // a whole read after a write to a part, then an in-out call (9)
    ("r2 := r3; w(step := 1, n := r2.id); s2 := r2;", "S2", 0, "R2"),
    // after the IF, CASE or loop that holds the call or a later write
    (
        "b4(buf := aa); IF c THEN aa[0] := 5; END_IF; y := aa[0];",
        "Y",
        0,
        "AA[0]",
    ),
    (
        "b4(buf := aa); WHILE x < 3 DO aa[1] := 5; x := x + 1; END_WHILE; y := aa[1];",
        "Y",
        0,
        "AA[1]",
    ),
    (
        "b4(buf := aa); IF c THEN w(step := 1, n := aa[0]); END_IF; y := aa[0];",
        "Y",
        0,
        "AA[0]",
    ),
    ("IF c THEN w(step := 1, n := x); END_IF; y := x;", "Y", 0, "X"),
    (
        "x := 5; IF c THEN w(step := 1, n := x); END_IF; y := x;",
        "Y",
        0,
        "X",
    ),
    (
        "x := 5; CASE i OF 1: w(step := 1, n := x); ELSE y := 0; END_CASE; z := x;",
        "Z",
        0,
        "X",
    ),
    (
        "FOR k := 0 TO 2 DO w(step := 1, n := x); END_FOR; y := x;",
        "Y",
        0,
        "X",
    ),
    (
        "x := 5; WHILE c DO w(step := 1, n := x); END_WHILE; y := x;",
        "Y",
        0,
        "X",
    ),
    // inside the arm, and in the other arm
    (
        "IF c THEN w(step := 1, n := x); y := x; ELSE y := x; END_IF;",
        "Y",
        0,
        "X",
    ),
    (
        "IF c THEN w(step := 1, n := x); y := x; ELSE y := x; END_IF;",
        "Y",
        1,
        "X",
    ),
    (
        "CASE i OF 1: w(step := 1, n := x); y := x; ELSE y := 0; END_CASE;",
        "Y",
        0,
        "X",
    ),
    (
        "FOR k := 0 TO 2 DO w(step := 1, n := x); y := x; END_FOR;",
        "Y",
        0,
        "X",
    ),
    (
        "WHILE x < 9 DO w(step := 1, n := x); y := x; END_WHILE;",
        "Y",
        0,
        "X",
    ),
    (
        "REPEAT w(step := 1, n := x); y := x; UNTIL x > 9 END_REPEAT;",
        "Y",
        0,
        "X",
    ),
    // two in-outs, two calls
    ("s(p := x, q := z); k := x;", "K", 0, "X"),
    ("s(p := x, q := z); k := z;", "K", 0, "Z"),
    ("w(step := 1, n := x); w(step := 2, n := x); y := x;", "Y", 0, "X"),
    (
        "w(step := 1, n := x); w2(step := 5, n := x); y := x;",
        "Y",
        0,
        "X",
    ),
    ("iw[0](n := x); iw[1](n := x); y := x;", "Y", 0, "X"),
    // loops inside loops and inside an IF: the in-out call is in the inner body
    (
        "x := 5; FOR k := 0 TO 2 DO y := x; FOR i := 0 TO 1 DO w(step := 1, n := x); END_FOR; END_FOR;",
        "Y",
        0,
        "X",
    ),
    (
        "x := 5; WHILE c DO FOR i := 0 TO 1 DO w(step := 1, n := x); END_FOR; y := x; END_WHILE;",
        "Y",
        0,
        "X",
    ),
    (
        "x := 5; IF c THEN FOR k := 0 TO 2 DO y := x; w(step := 1, n := x); END_FOR; END_IF;",
        "Y",
        0,
        "X",
    ),
    (
        "x := 5; IF c THEN WHILE c DO y := x; REPEAT w(step := 1, n := x); UNTIL c END_REPEAT; END_WHILE; END_IF;",
        "Y",
        0,
        "X",
    ),
    // a condition that writes x, after an in-out call on x (3)
    (
        "w(step := 1, n := x); IF split(1, lo => x, hi => z) > 0 THEN y := x; END_IF;",
        "Y",
        0,
        "X",
    ),
    (
        "w(step := 1, n := x); IF c THEN y := 1; ELSIF split(2, lo => x, hi => z) > 0 THEN y := x; END_IF;",
        "Y",
        1,
        "X",
    ),
    // a later argument that writes x, in a second call (6)
    (
        "w(step := 1, n := x); w2(n := x, step := split(57, lo => x, hi => z)); y := x;",
        "Y",
        0,
        "X",
    ),
    // an in-out value the later arguments change (6), a condition that writes (3)
    (
        "w(n := x, step := split(57, lo => x, hi => z)); y := x;",
        "Y",
        0,
        "X",
    ),
    (
        "IF split(1, lo => x, hi => z) > 0 THEN w(step := 1, n := x); y := x; END_IF;",
        "Y",
        0,
        "X",
    ),
    (
        "x := 5; FOR k := 0 TO 2 DO y := x; w(step := 1, n := x); END_FOR;",
        "Y",
        0,
        "X",
    ),
];

#[test]
fn a_read_after_an_in_out_call_is_a_plain_read_of_exactly_its_path() {
    // (program, the variable written by the reading statement, which of
    // its writes, the path the read names.) None of these reads depends on
    // the call or on a write made before it.
    let mut bad = Vec::new();
    for &(body, var, k, path) in PLAIN_READS {
        let d = lower(body);
        let s = source(&d, write_of(&d, var, k));
        if !is_plain_read(&d, s, path) {
            bad.push(format!(
                "{body}\n  {var} #{k} should be a plain read of {path}, is {:?}",
                d.node(s).kind
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} reads are not plain:\n{}",
        bad.len(),
        PLAIN_READS.len(),
        bad.join("\n")
    );
}

#[test]
fn an_expression_after_the_call_reads_plain_and_depends_on_no_call() {
    let d = lower("w(step := 1, n := x); y := x * 2; z := x + y;");
    for var in ["Y", "Z"] {
        let wr = write_of(&d, var, 0);
        assert!(!has_call_upstream(&d, wr), "{var}\n{}", shape(&d));
        assert!(
            !upstream(&d, wr)
                .iter()
                .any(|&u| matches!(&d.node(u).kind, NodeKind::Write { path } if path == "X")),
            "{var} takes no write of X\n{}",
            shape(&d)
        );
    }
}

#[test]
fn a_computed_index_read_after_the_call_is_a_plain_access_of_its_own_path() {
    for body in [
        "w(step := 1, n := a[i]); y := a[i];",
        "b4(buf := aa); y := aa[i];",
        "b4(buf := aa); aa[0] := 5; y := aa[i];",
        "b4(buf := aa); aa[i] := 3; y := aa[1];",
    ] {
        let d = lower(body);
        let s = source(&d, write_of(&d, "Y", 0));
        assert!(!has_call_upstream(&d, s), "{body}\n{}", shape(&d));
        match &d.node(s).kind {
            NodeKind::Access { .. } => {
                assert_eq!(
                    d.node(s).ins.len(),
                    1,
                    "{body}: only the index is an input\n{}",
                    shape(&d)
                );
                assert_eq!(d.inputs(s).count(), 1, "{body}\n{}", shape(&d));
            }
            NodeKind::Read { path } => assert_eq!(path, "AA[1]", "{body}\n{}", shape(&d)),
            other => panic!("{body}: {other:?}\n{}", shape(&d)),
        }
    }
}

#[test]
fn a_read_before_the_call_keeps_the_older_value() {
    let d = lower("y := x; w(step := 1, n := x);");
    let fb = calls(&d, "W")[0];
    assert!(!has_call_upstream(&d, write_of(&d, "Y", 0)), "{}", shape(&d));
    assert!(upstream(&d, fb).iter().any(|&n| is_plain_read(&d, n, "X")));
}

#[test]
fn another_variable_or_another_element_is_a_plain_read_of_its_own_path() {
    for (body, reader, path) in [
        ("w(step := 1, n := x); y := z;", "Y", "Z"),
        ("w(step := 1, n := a[1]); y := a[2];", "Y", "A[2]"),
        ("w(step := 1, n := r.id); y := r.data[0];", "Y", "R.DATA[0]"),
        ("w(step := 1, n := r.data[1]); y := r.id;", "Y", "R.ID"),
    ] {
        let d = lower(body);
        reads_plain(&d, reader, 0, path, body);
        assert!(call_writes_somewhere(&d, calls(&d, "W")[0], "N"), "{body}");
    }
}

#[test]
fn a_write_after_the_call_feeds_the_next_call_and_the_calls_do_not_chain() {
    // Two calls in a row read the variable from a plain read; a plain write
    // between them is what the second call reads, as for any write.
    let d = lower("w(step := 1, n := x); w(step := 2, n := x);");
    let [first, second] = calls(&d, "W")[..] else {
        panic!("{}", shape(&d))
    };
    assert!(
        is_plain_read(&d, into_port(&d, second, "N").from, "X"),
        "{}",
        shape(&d)
    );
    assert!(!upstream(&d, second).contains(&first), "{}", shape(&d));
    for fb in [first, second] {
        assert!(call_writes(&d, fb, "N", "X"), "{}", shape(&d));
    }
    let d = lower("w(step := 1, n := x); x := 5; w2(step := 1, n := x); y := x;");
    let (a, b) = (calls(&d, "W")[0], calls(&d, "W2")[0]);
    let five = write_of_const(&d, "X", "5");
    assert_eq!(into_port(&d, b, "N").from, five, "{}", shape(&d));
    assert!(!upstream(&d, b).contains(&a), "{}", shape(&d));
    reads_plain(&d, "Y", 0, "X", "y := x after the second call");
}

// ---- loops and conditions (finding 2) ----

#[test]
fn a_loop_with_an_in_out_call_reads_plain_in_its_conditions_and_in_every_round() {
    // WHILE and UNTIL conditions and the body before the call read a
    // variable the call may have changed in an earlier round: plain reads,
    // not the write made before the loop.
    for (body, op) in [
        ("x := 5; WHILE x < 9 DO w(step := 1, n := x); END_WHILE;", "<"),
        (
            "x := 5; REPEAT w(step := 1, n := x); UNTIL x > 9 END_REPEAT;",
            ">",
        ),
        (
            "x := 5; WHILE x < 9 DO y := x; w(step := 1, n := x); END_WHILE;",
            "<",
        ),
    ] {
        let d = lower(body);
        let cmp = d
            .nodes
            .iter()
            .find(|n| matches!(&n.kind, NodeKind::Op { op: o } if o == op))
            .unwrap();
        let s = d.inputs(cmp.id).next().unwrap().from;
        assert!(
            is_plain_read(&d, s, "X"),
            "{body}: the condition reads x\n{}",
            shape(&d)
        );
    }
    let d = lower("x := 5; FOR k := 0 TO 2 DO y := x; w(step := 1, n := x); END_FOR;");
    let fb = calls(&d, "W")[0];
    assert!(
        is_plain_read(&d, into_port(&d, fb, "N").from, "X"),
        "{}",
        shape(&d)
    );
}

#[test]
fn a_call_in_a_loop_body_does_not_make_the_diagram_loop() {
    let d = lower(
        "FOR k := 0 TO 2 DO w(step := 1, n := x); END_FOR; WHILE x < 99 DO w2(step := 1, n := x); END_WHILE;",
    );
    for w in &d.wires {
        assert!(w.from < w.to, "{w:?}\n{}", shape(&d));
    }
    check(&d);
}

// ---- the block type (finding 4) ----

#[test]
fn the_block_type_of_a_call_is_the_callees_and_every_in_out_shows_its_write() {
    for body in [
        "wa(step := 1, n := x); y := x;",
        "ia[1](step := 1, n := x); y := x;",
        "hin.t(step := 1, n := x); y := x;",
        "hout.t(step := 1, n := x); y := x;",
    ] {
        let d = lower(body);
        let incs = fbs(&d, "INC");
        assert_eq!(
            incs.len(),
            1,
            "{body}: the call's block type is INC\n{}",
            shape(&d)
        );
        assert!(call_writes(&d, incs[0], "N", "X"), "{body}\n{}", shape(&d));
        reads_plain(&d, "Y", 0, "X", body);
    }
}

#[test]
fn a_holder_s_own_in_out_is_written_by_the_holder_call() {
    let d = lower("hn(n := x); y := x;");
    let fb = fbs(&d, "HOLDER_N")[0];
    assert!(call_writes(&d, fb, "N", "X"), "{}", shape(&d));
}

#[test]
fn a_member_block_whose_n_is_an_ordinary_input_invents_no_write() {
    // The holder has an in-out n; its member t is a block whose n is a plain
    // input. The call h.t(n := x) writes nothing.
    let d = lower("x := 3; hn.t(n := x); y := x;");
    let fb = *fbs(&d, "PLAIN2")
        .first()
        .unwrap_or_else(|| panic!("the call hn.t is a call of a PLAIN2 block\n{}", shape(&d)));
    assert_eq!(writes_fed(&d, fb), 0, "{}", shape(&d));
    assert!(!d.node(fb).outs.iter().any(|o| o == "N"), "{}", shape(&d));
    assert_eq!(
        d.nodes
            .iter()
            .filter(|n| matches!(&n.kind, NodeKind::Write { path } if path == "X"))
            .count(),
        1,
        "only x := 3 writes X\n{}",
        shape(&d)
    );
    let s = source(&d, write_of(&d, "Y", 0));
    assert_eq!(
        s,
        write_of_const(&d, "X", "3"),
        "y keeps x := 3 as its source\n{}",
        shape(&d)
    );
}

// ---- a computed index is worked out once (finding 5) ----

#[test]
fn the_index_of_the_element_written_is_the_one_used_before_the_call() {
    let d = lower("i := 1; s(p := i, q := a[i]);");
    let fb = calls(&d, "S")[0];
    let [(wq, inp)] = port_targets(&d, fb, "Q")[..] else {
        panic!("{}", shape(&d))
    };
    assert_eq!(inp, 0);
    assert!(
        matches!(&d.node(wq).kind, NodeKind::Write { path } if path == "A[I]"),
        "{}",
        shape(&d)
    );
    let acc = d
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, NodeKind::Access { path } if path == "A[I]"))
        .unwrap();
    let before = d.inputs(acc.id).next().unwrap();
    let after = d
        .wires
        .iter()
        .find(|w| w.to == wq && w.inp == 1)
        .unwrap_or_else(|| panic!("the write has no index input\n{}", shape(&d)));
    assert_eq!(
        (after.from, after.out),
        (before.from, before.out),
        "the write's index is the value of i before the call, as the argument read it\n{}",
        shape(&d)
    );
    assert_ne!(after.from, fb, "{}", shape(&d));
    // Where the call also writes I (p := i), that is a separate write of I.
    assert!(call_writes(&d, fb, "P", "I"), "{}", shape(&d));
}

#[test]
fn a_call_inside_the_index_is_drawn_once() {
    let d = lower("w(step := 1, n := a[split(2, lo => x, hi => z)]);");
    let count = |p: &str| {
        d.nodes
            .iter()
            .filter(|n| matches!(&n.kind, NodeKind::Write { path } if path == p))
            .count()
    };
    assert_eq!(
        d.nodes
            .iter()
            .filter(|n| matches!(&n.kind, NodeKind::Func { name } if name == "SPLIT"))
            .count(),
        1,
        "{}",
        shape(&d)
    );
    assert_eq!((count("X"), count("Z")), (1, 1), "{}", shape(&d));
    let fb = calls(&d, "W")[0];
    assert!(call_writes_somewhere(&d, fb, "N"), "{}", shape(&d));
}

// ---- what stays as it was ----

#[test]
fn input_and_output_arguments_keep_their_wires_next_to_an_in_out() {
    let d = lower("w(step := 3, n := x, o => y); z := w.o + 1;");
    let fb = calls(&d, "W")[0];
    // VAR_INPUT: a wire from the constant into STEP.
    let step = into_port(&d, fb, "STEP");
    assert_eq!(d.node(step.from).label, "3");
    // VAR_OUTPUT: `o => y` is the write of Y fed by port O, and a later
    // `w.o` is a wire from port O. No other output is invented for them.
    let port = |wire: &helmsman_diagram::Wire| d.node(wire.from).outs[wire.out].clone();
    let y = write_of(&d, "Y", 0);
    let into_y: Vec<_> = d.inputs(y).collect();
    assert_eq!(into_y.len(), 1);
    assert_eq!((into_y[0].from, port(into_y[0]).as_str()), (fb, "O"));
    let from_o: Vec<_> = d
        .wires
        .iter()
        .filter(|w| w.from == fb && port(w) == "O")
        .collect();
    assert_eq!(from_o.len(), 2, "o => y and w.o + 1: {}", shape(&d));
    assert!(!from_o.iter().any(|w| w.negated));
    assert_eq!(d.node(fb).outs.iter().filter(|o| o.as_str() == "O").count(), 1);
}

#[test]
fn a_block_without_in_outs_and_a_function_with_outputs_lower_as_before() {
    // The shapes the lowering gave before in-outs were drawn both ways
    // (recorded at 8be22cb1): nothing here has an in-out.
    let d = lower_with(
        "t : TON; go, lamp : BOOL; et : TIME;",
        "t(IN := go, PT := T#2s, ET => et);\nlamp := t.Q AND go;",
    );
    assert_eq!(
        shape(&d),
        "\
#0 read GO
#1 const T#2s
#2 fb T : TON <- #0 #1
#3 write ET := <- #2.ET
#4 read GO
#5 op AND <- #2.Q #4
#6 write LAMP := <- #5
"
    );
    let d = lower_with("q, r, g : INT;", "q := split(g, lo => r, hi => g);\ng := r;");
    assert_eq!(
        shape(&d),
        "\
#0 read G
#1 func SPLIT <- #0
#2 write R := <- #1.LO
#3 write G := <- #1.HI
#4 write Q := <- #1
#5 write G := <- #2
"
    );
}

#[test]
fn a_program_without_in_outs_lowers_to_exactly_this_diagram() {
    // An IF, a loop, a function block call, a function with outputs and
    // indexed reads and writes in one program, pinned whole.
    let d = lower_with(
        "t : TON; go, lamp : BOOL; q, r, g : INT; a : ARRAY[0..3] OF INT; i : INT;",
        "t(IN := go, PT := T#1s);
IF t.Q THEN
  q := split(g, lo => r, hi => g);
  a[i] := q;
ELSE
  FOR i := 0 TO 3 DO a[i] := a[i] + r; END_FOR;
END_IF;
lamp := t.Q AND NOT go;
g := a[2] + q;",
    );
    assert_eq!(
        shape(&d),
        "\
#0 read GO
#1 const T#1s
#2 fb T : TON <- #0 #1
#3 read G [R0]
#4 func SPLIT [R0] <- #3
#5 write R := [R0] <- #4.LO
#6 write G := [R0] <- #4.HI
#7 write Q := [R0] <- #4
#8 read I [R0]
#9 write A[I] := [R0] <- #7 #8
#10 const 0 [R1]
#11 const 3 [R1]
#12 for FOR I [R1] <- #10 #11
#13 access A[I] [R2] <- #12.I
#14 read R [R2]
#15 op + [R2] <- #13 #14
#16 write A[I] := [R2] <- #15 #12.I
#17 read GO
#18 op AND <- #2.Q !#17
#19 write LAMP := <- #18
#20 read A[2]
#21 read Q
#22 op + <- #20 #21
#23 write G := <- #22
R0 IF T.Q gate=#2 body=2
R1 ELSE gate=- body=1
R2 FOR I := 0 TO 3 gate=#12 body=1
"
    );
}

// ---- the layout ----

#[test]
fn a_function_with_outputs_called_for_its_value_lays_out_without_overlap() {
    for body in [
        "a := split(b, lo => c, hi => n);",
        "IF x > 0 THEN a := split(b, lo => c, hi => n); END_IF;",
        "IF x > 0 THEN n := 1; ELSE a := split(b, lo => c, hi => arr[a MOD 4]); END_IF;",
        "split(b, lo => c, hi => n);",
    ] {
        let d = lower_with("a, b, c, n, x : INT; arr : ARRAY[0..3] OF INT;", body);
        check(&d);
    }
}

#[test]
fn a_program_full_of_in_outs_still_lays_out_and_does_not_loop() {
    let body = "w(step := 1, n := x); w(step := 2, n := x); w2(step := 1, n := x);
s(p := x, q := y); s(p := y, q := x);
bm(step := 1, buf := a); bm(step := 2, buf := a); y := a[0] + a[i];
IF c THEN w(step := 1, n := a[i]); w(step := 1, n := a[2]); ELSE s(p := a[1], q := a[2]); END_IF;
FOR k := 0 TO 3 DO w(step := 1, n := a[k]); rl(n := x); END_FOR;
WHILE x < 99 DO w2(step := 1, n := x); s(p := x, q := z); END_WHILE;
m(pair := p2); z := x + y;";
    let src = format!("{DECLS}\n{}", prog(VARS, body));
    // Lowering and layout run on their own thread: a layout that does not
    // terminate fails here at the deadline and not by hanging the suite.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (_, m) = build(&src);
        let _ = tx.send(m);
    });
    let m = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("lowering and layout of a program with in-outs finished");
    for p in &m.pous {
        let d = &p.diagram;
        check(d);
        let mut r = d.clone();
        helmsman_diagram::layout::refit(&mut r);
        assert_eq!(r.nodes.len(), d.nodes.len());
        assert!(d.size.0.is_finite() && d.size.1.is_finite() && d.size.0 > 0.0);
        for w in &d.wires {
            assert!(w.from < w.to, "{} {w:?}", p.name);
            assert!(w.out < d.node(w.from).outs.len() && w.inp < d.node(w.to).ins.len());
        }
    }
}

/// The text of argument `param` in a call's source text
/// (`W(STEP := 1, N := A[I MOD 4])`), split at the commas outside brackets.
fn argument_text(call: &str, param: &str) -> Option<String> {
    let inner = &call[call.find('(')? + 1..call.rfind(')')?];
    let (mut depth, mut start, mut parts) = (0i32, 0, Vec::new());
    for (k, c) in inner.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(inner[start..k].trim());
                start = k + 1;
            }
            _ => {}
        }
    }
    parts.push(inner[start..].trim());
    let key = format!("{param} := ");
    parts
        .iter()
        .find_map(|p| p.strip_prefix(key.as_str()).map(str::to_string))
}

/// The in-out parameters of the blocks the generator calls.

#[test]
fn plain_writes_keep_their_wires() {
    // The lowering of plain whole and element writes is unchanged: an
    // element read after a whole write is a plain read, a computed index
    // has the index as its only input.
    let d = lower("aa := q; y := aa[1]; y := aa[i];");
    let read = d
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Read { path: "AA[1]".into() })
        .expect("plain read");
    assert!(d.wires.iter().all(|w| w.to != read.id));
    let acc = d
        .nodes
        .iter()
        .find(|n| matches!(n.kind, NodeKind::Access { .. }))
        .unwrap();
    assert_eq!(acc.ins.len(), 1, "{}", shape(&d));
    assert_eq!(d.inputs(acc.id).count(), 1, "{}", shape(&d));
}

// ---- instances in arrays and inside other blocks ----
// (A structure cannot hold a block instance: "a STRUCT cannot hold a
// function block instance"; so only these forms exist.)

#[test]
fn a_call_of_an_array_element_instance_reads_and_writes_its_in_out() {
    for body in [
        "iw[0](n := x); y := x;",
        "iw[i](n := x); y := x;",
        "iw[1](n := x); iw[0](n := x); y := x;",
    ] {
        let d = lower(body);
        let all = fbs(&d, "INC");
        for &fb in &all {
            assert!(
                call_reads(&d, fb, "N") && call_writes(&d, fb, "N", "X"),
                "{body}\n{}",
                shape(&d)
            );
        }
        reads_plain(&d, "Y", 0, "X", body);
    }
}

#[test]
fn an_array_element_instance_without_an_in_out_writes_nothing() {
    let d = lower("ps[0](n := x); ps[i](n := x); y := x;");
    for fb in fbs(&d, "PLAIN2") {
        assert_eq!(writes_fed(&d, fb), 0, "{}", shape(&d));
    }
    reads_plain(&d, "Y", 0, "X", "y := x");
}

#[test]
fn a_block_with_an_in_out_called_by_another_block_uses_its_own_parameters() {
    let src = format!(
        "{DECLS}\n{}",
        prog(VARS, "hp(n := x); y := x; hi(n := x); z := x;")
    );
    let (_, m) = build(&src);
    let d = &m.program().unwrap().diagram;
    let (hp, hi) = (fbs(d, "HOLDS_PLAIN")[0], fbs(d, "HOLDS_INC")[0]);
    assert!(call_writes(d, hp, "N", "X"), "{}", shape(d));
    assert_eq!(writes_fed(d, hi), 0, "an input is not written: {}", shape(d));
    // Inside HOLDS_PLAIN the inner block takes N as a plain input: no write.
    let d = &m.pou("holds_plain").unwrap().diagram;
    let p = fbs(d, "PLAIN2")[0];
    assert!(call_reads(d, p, "N"));
    assert_eq!(writes_fed(d, p), 0, "{}", shape(d));
    // Inside HOLDS_INC the inner block's in-out N is written (to M), though the outer N is an input.
    let d = &m.pou("holds_inc").unwrap().diagram;
    let w = fbs(d, "INC")[0];
    assert!(call_writes(d, w, "N", "M"), "{}", shape(d));
    assert!(
        !d.nodes
            .iter()
            .any(|n| matches!(&n.kind, NodeKind::Write { path } if path == "N")),
        "{}",
        shape(d)
    );
}

// ---- layout (finding 8) ----

/// Every write a function's non-first output feeds is placed (no overlap,
/// `common::check`) and stays in the statement and region of the function.
fn writes_stay_with_their_function(d: &Diagram, what: &str) {
    check(d);
    let mut seen = 0;
    for f in d
        .nodes
        .iter()
        .filter(|n| matches!(&n.kind, NodeKind::Func { name } if name == "SPLIT"))
    {
        for w in d.wires.iter().filter(|w| w.from == f.id && w.out > 0) {
            seen += 1;
            let t = d.node(w.to);
            assert_eq!(
                (t.stmt, t.region),
                (f.stmt, f.region),
                "{what}: {t:?} left its call\n{}",
                shape(d)
            );
            assert!(
                !(t.rect.x == 0.0 && t.rect.y == 0.0),
                "{what}: a write of the call sits at the corner of the diagram\n{}",
                shape(d)
            );
        }
    }
    assert!(
        seen >= 2,
        "{what}: the call's two outputs are written\n{}",
        shape(d)
    );
}

#[test]
fn a_function_with_outputs_in_a_condition_places_its_writes() {
    let conds = [
        "IF split(1, lo => x, hi => z) > 0 THEN y := 1; END_IF;",
        "IF c THEN y := 1; ELSIF split(2, lo => x, hi => z) > 0 THEN y := 2; END_IF;",
        "CASE split(3, lo => x, hi => z) OF 1: y := 1; ELSE y := 2; END_CASE;",
        "FOR k := 0 TO split(4, lo => x, hi => z) DO y := 1; END_FOR;",
        "WHILE split(5, lo => x, hi => z) > 9 DO y := 1; END_WHILE;",
        "REPEAT y := 1; UNTIL split(6, lo => x, hi => z) > 9 END_REPEAT;",
    ];
    for cond in conds {
        writes_stay_with_their_function(&lower(cond), cond);
        for wrap in [
            format!("IF c THEN {cond} END_IF;"),
            format!("FOR i := 0 TO 1 DO {cond} END_FOR;"),
            format!("IF c THEN IF y > 0 THEN {cond} END_IF; END_IF;"),
        ] {
            writes_stay_with_their_function(&lower(&wrap), &wrap);
        }
    }
}

#[test]
fn a_function_with_outputs_used_as_a_value_inside_an_expression_places_its_writes() {
    for body in [
        "y := 1 + split(1, lo => x, hi => z) * 2;",
        "IF c THEN y := 1 + split(1, lo => x, hi => z) * 2; END_IF;",
        "y := split(1, lo => x, hi => z) + split(2, lo => k, hi => i);",
    ] {
        let d = lower(body);
        check(&d);
        for f in d
            .nodes
            .iter()
            .filter(|n| matches!(&n.kind, NodeKind::Func { name } if name == "SPLIT"))
        {
            for w in d.wires.iter().filter(|w| w.from == f.id && w.out > 0) {
                assert_eq!(
                    (d.node(w.to).stmt, d.node(w.to).region),
                    (f.stmt, f.region),
                    "{body}"
                );
            }
        }
    }
}

// ---- explanations (finding 10) ----

mod explanation {
    use super::*;
    use helmsman_diagram::{Words, explain, phrase};
    use helmsman_iec::Image;

    /// The outline and the phrased explanation of `path` after one scan.
    fn texts(vars: &str, body: &str, path: &str) -> (String, String) {
        let src = format!("{DECLS}\n{}", prog(vars, body));
        let (mut prog_, module) = build(&src);
        let mut img = Image::new(common::SIZES);
        let (result, trace) = prog_.scan_traced(&mut img, Duration::from_millis(10));
        result.unwrap();
        let e = explain(&module, &trace, path, 4);
        (e.outline().join("\n"), phrase(&e, &Words::of(&module)).text())
    }

    /// The text says the variable was passed to the instance, which MAY
    /// change it (the diagram cannot tell more): never "changed" as a fact,
    /// never the argument binding, never a made-up `INSTANCE.PARAM` value,
    /// and no prose inside code backticks.
    fn says_it_may_change(what: &str, texts: (String, String), inst: &str, binding: &str, made_up: &[&str]) {
        for (kind, text) in [("outline", texts.0), ("phrase", texts.1)] {
            let lower = text.to_lowercase();
            let tokens: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
            assert!(
                tokens.contains(&inst),
                "{what} {kind} names the instance {inst}:\n{text}"
            );
            assert!(
                lower.contains("may change"),
                "{what} {kind} says the call may change it:\n{text}"
            );
            assert!(
                !tokens.contains(&"changed"),
                "{what} {kind} states a change as fact:\n{text}"
            );
            assert!(
                !lower.contains(&binding.to_lowercase()),
                "{what} {kind} quotes the binding {binding:?}:\n{text}"
            );
            for m in made_up {
                assert!(
                    !lower.contains(&m.to_lowercase()),
                    "{what} {kind} makes up {m}:\n{text}"
                );
            }
            // Between backticks is code: the prose is not.
            for code in lower.split('`').skip(1).step_by(2) {
                for prose in ["may change", "changed", "passed", "in-out"] {
                    assert!(
                        !code.contains(prose),
                        "{what} {kind} quotes prose as code ({code:?}):\n{text}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_scalar_passed_to_a_call_is_explained_as_possibly_changed() {
        let t = texts(
            "w : inc; x : INT := 5; y : INT;",
            "w(step := 1, n := x);\ny := 1;",
            "x",
        );
        says_it_may_change("scalar", t, "w", "N := X", &["W.N"]);
    }

    #[test]
    fn a_whole_array_passed_to_a_call_is_explained_as_possibly_changed() {
        let t = texts("b : bump4; aa : arr4;", "b(buf := aa);", "aa");
        says_it_may_change("array", t, "b", "BUF := AA", &["B.BUF"]);
    }

    #[test]
    fn a_block_that_does_not_write_its_in_out_is_explained_the_same_way() {
        // The diagram cannot tell, and says what the program declares.
        let t = texts("pk : peek; x : INT := 5;", "pk(n := x);", "x");
        says_it_may_change("peek", t, "pk", "N := X", &["PK.N"]);
    }

    #[test]
    fn a_call_that_was_skipped_does_not_claim_to_have_changed_anything() {
        let (outline, phrase) = texts(
            "w : inc; x : INT := 5; c : BOOL;",
            "IF c THEN w(step := 1, n := x); END_IF;",
            "x",
        );
        for (kind, text) in [("outline", outline), ("phrase", phrase)] {
            let lower = text.to_lowercase();
            let tokens: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
            assert!(
                !tokens.contains(&"changed"),
                "{kind} says a skipped call changed it:\n{text}"
            );
            assert!(
                lower.contains("skipped"),
                "{kind} says the call was skipped:\n{text}"
            );
            for code in lower.split('`').skip(1).step_by(2) {
                assert!(
                    !code.contains("change"),
                    "{kind} quotes prose as code ({code:?}):\n{text}"
                );
            }
        }
    }
}

// ---- live values (finding 7) ----

mod live_values {
    use std::time::Duration;

    use super::*;
    use helmsman_diagram::annotate;
    use helmsman_iec::{Image, Value};

    fn run(vars: &str, body: &str) -> (helmsman_iec::Program, Diagram, helmsman_diagram::Live) {
        let src = format!("{DECLS}\n{}", prog(vars, body));
        let (mut prog_, module) = build(&src);
        let mut img = Image::new(common::SIZES);
        let (result, trace) = prog_.scan_traced(&mut img, Duration::from_millis(10));
        result.unwrap();
        let d = module.program().unwrap().diagram.clone();
        let live = annotate(&d, &trace, "");
        (prog_, d, live)
    }

    #[test]
    fn the_in_out_port_shows_no_value_and_the_write_shows_the_variables_own() {
        let (p, d, live) = run("w : inc; x : INT := 5; y : INT;", "w(step := 2, n := x, o => y);");
        assert_eq!(p.get("x"), Some(Value::Int(7)));
        let fb = calls(&d, "W")[0];
        let k = d
            .node(fb)
            .outs
            .iter()
            .position(|o| o == "N")
            .expect("the out port N");
        assert_eq!(
            live.values[fb.0 as usize][k], None,
            "W.N is not a variable of the program"
        );
        let wx = port_targets(&d, fb, "N")[0].0;
        assert_eq!(
            live.values[wx.0 as usize][0],
            Some(Value::Int(7)),
            "{}",
            shape(&d)
        );
        // An ordinary output on the same call keeps its value.
        let k = d.node(fb).outs.iter().position(|o| o == "O").unwrap();
        assert_eq!(live.values[fb.0 as usize][k], Some(Value::Int(7)));
        let wy = write_of(&d, "Y", 0);
        assert_eq!(live.values[wy.0 as usize][0], Some(Value::Int(7)));
    }

    #[test]
    fn after_a_whole_array_is_passed_the_write_shows_the_arrays_value() {
        let (p, d, live) = run("b : bump4; aa : arr4 := [1, 2, 3, 4];", "b(buf := aa);");
        let fb = calls(&d, "B")[0];
        let w = port_targets(&d, fb, "BUF")[0].0;
        assert_eq!(p.get("aa[0]"), Some(Value::Int(2)));
        assert_eq!(live.values[w.0 as usize][0], p.get("aa"), "{}", shape(&d));
        let k = d.node(fb).outs.iter().position(|o| o == "BUF").unwrap();
        assert_eq!(live.values[fb.0 as usize][k], None);
    }

    #[test]
    fn a_block_s_input_read_back_keeps_its_live_value_with_no_in_out_anywhere() {
        let (p, d, live) = run(
            "tm : TON; go : BOOL := TRUE; zt : TIME; zb : BOOL;",
            "tm(IN := go, PT := T#1s);\nzt := tm.PT; zb := tm.IN;",
        );
        let fb = calls(&d, "TM")[0];
        for (port, path) in [("PT", "tm.pt"), ("IN", "tm.in")] {
            let k = d
                .node(fb)
                .outs
                .iter()
                .position(|o| o == port)
                .unwrap_or_else(|| panic!("{}", shape(&d)));
            let want = p.get(path);
            assert!(want.is_some(), "{path}");
            assert_eq!(
                live.values[fb.0 as usize][k],
                want,
                "the live value of {port}\n{}",
                shape(&d)
            );
        }
        let w = write_of(&d, "ZB", 0);
        assert_eq!(live.values[w.0 as usize][0], Some(Value::Bool(true)));
    }
}

// ---- Show Changes (the diagram diff) ----

mod changes {
    use super::*;
    use helmsman_diagram::diff;

    fn module(body: &str) -> helmsman_diagram::Module {
        build(&format!("{DECLS}\n{}", prog("w, w2 : inc; x, y, z : INT;", body))).1
    }

    fn flags(body: &str) -> helmsman_diagram::Module {
        build(&format!(
            "{DECLS}\n{}",
            prog("fa : ff2; f : flags4; lamp : BOOL;", body)
        ))
        .1
    }

    #[test]
    fn the_same_program_twice_shows_no_change() {
        let body = "w(step := 1, n := x);\nw2(step := 2, n := z);\ny := x + z;";
        assert!(diff::modules(&module(body), &module(body)).is_empty());
    }

    #[test]
    fn passing_another_variable_marks_that_call_and_its_write_only() {
        let old = module("w(step := 1, n := x);\nw2(step := 2, n := z);");
        let new = module("w(step := 1, n := y);\nw2(step := 2, n := z);");
        let d = diff::modules(&old, &new);
        assert!(!d.is_empty());
        let what: Vec<String> = d
            .nodes
            .iter()
            .flat_map(|c| {
                [c.old.as_ref(), c.new.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|(_, s)| s.key.what.clone())
            })
            .collect();
        assert!(
            !what
                .iter()
                .any(|w| w.contains("W2") || w.contains(" Z") || w == "read Z"),
            "the untouched call is marked: {what:?}"
        );
        assert!(
            what.iter().any(|w| w.starts_with("fb W") || w.contains("W :")),
            "{what:?}"
        );
        assert!(
            what.iter().any(|w| w.starts_with("write Y")) && what.iter().any(|w| w.starts_with("write X")),
            "its write changes from X to Y: {what:?}"
        );
    }

    #[test]
    fn reading_another_element_of_an_array_an_in_out_call_wrote_is_a_change() {
        let old = flags("fa(buf := f);\nIF f[0] THEN lamp := TRUE; END_IF;");
        let new = flags("fa(buf := f);\nIF f[1] THEN lamp := TRUE; END_IF;");
        let d = diff::modules(&old, &new);
        let (added, removed, changed) = d.counts();
        assert!(
            added + removed + changed > 0,
            "IF f[0] to IF f[1] shows no change: {d:#?}"
        );
        assert!(
            d.regions.iter().any(|r| r.change == diff::Change::Changed),
            "the IF's condition changed: {d:#?}"
        );
        let what: Vec<String> = d
            .nodes
            .iter()
            .flat_map(|c| {
                [c.old.as_ref(), c.new.as_ref()]
                    .into_iter()
                    .flatten()
                    .map(|(_, s)| s.key.what.clone())
            })
            .collect();
        assert!(
            what.iter().any(|w| w.contains("F[0]")) && what.iter().any(|w| w.contains("F[1]")),
            "the changed read names its element: {what:?}"
        );
    }
}

// ---- folds that must not merge elements (finding 1) ----

mod folds {
    use super::*;
    use helmsman_diagram::fold::{self, FoldKind};

    fn diagram(vars: &str, body: &str) -> Diagram {
        build(&format!("{DECLS}\n{}", prog(vars, body)))
            .1
            .program()
            .unwrap()
            .diagram
            .clone()
    }

    #[test]
    fn two_different_elements_never_fold_into_one_range() {
        let d = diagram(
            "b4 : bump4; aa : arr4; c : BOOL;",
            "b4(buf := aa); c := aa[0] > 1 AND aa[1] < 9;",
        );
        let ranges: Vec<_> = fold::auto(&d)
            .into_iter()
            .filter(|f| f.kind == FoldKind::Range)
            .collect();
        assert!(
            ranges.is_empty(),
            "arr[0] > 1 AND arr[1] < 9 is not a range of one variable: {ranges:#?}"
        );
    }

    #[test]
    fn a_table_names_the_element_each_cell_reads() {
        let d = diagram(
            "fa : ff2; f : flags4; c : BOOL;",
            "fa(buf := f); c := (f[0] AND f[1]) OR (f[2] AND NOT f[3]);",
        );
        let tables = fold::table::tables(&d);
        assert_eq!(tables.len(), 1, "{}", shape(&d));
        let rows = &tables[0].table.as_ref().unwrap().rows;
        let labels: Vec<Vec<&str>> = rows
            .iter()
            .map(|r| r.iter().map(|c| c.label.as_str()).collect())
            .collect();
        assert_eq!(labels, [["F[0]", "F[1]"], ["F[2]", "F[3]"]]);
    }
}

// ---- the generators ----

/// The in-out parameters of the blocks the generator calls.
const IN_OUTS: [(&str, &[&str]); 3] = [("INC", &["N"]), ("SWAP", &["P", "Q"]), ("BUMP", &["BUF"])];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(120))]

    /// For any generated program (calls of blocks with in-outs, functions
    /// with outputs, reads of a block's inputs, in every kind of
    /// statement), every call of a block with in-outs reads each of them
    /// through a wire and has one direct wire from the port of that name to
    /// one write block in its own statement and region; and nothing else
    /// leaves that port.
    #[test]
    fn every_in_out_of_every_generated_call_is_read_and_written_directly(
        body in proptest::collection::vec(stmt(), 1..6),
    ) {
        let src = common::programs::program(&body, false);
        let (_, m) = build(&src);
        for pou in &m.pous {
            let d = &pou.diagram;
            for n in &d.nodes {
                let NodeKind::Fb { fb, .. } = &n.kind else { continue };
                let Some((_, params)) = IN_OUTS.iter().find(|(t, _)| t == fb) else { continue };
                for p in *params {
                    prop_assert!(call_reads(d, n.id, p), "{} {} is read\n{}\n{}", n.label, p, shape(d), src);
                    let arg = argument_text(&n.text, p).unwrap_or_else(|| panic!("no argument {p} in {}", n.text));
                    prop_assert!(
                        call_writes(d, n.id, p, &arg),
                        "{} {}: one direct wire to a write of {arg:?} in the call's statement and region\n{}\n{}",
                        n.label, p, shape(d), src
                    );
                }
            }
        }
    }
}

#[test]
fn the_generators_call_blocks_with_in_outs_and_functions_with_outputs() {
    // The generator has to reach them: over a fixed set of seeds, calls of
    // each in-out block, of the function with outputs, and reads of a
    // block's own inputs all show up.
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::TestRunner;
    let mut runner = TestRunner::deterministic();
    let strat = proptest::collection::vec(stmt(), 1..6);
    let mut text = String::new();
    for _ in 0..400 {
        text.push_str(&strat.new_tree(&mut runner).unwrap().current().join("\n"));
    }
    for needle in [
        "ic(",
        "ic2(",
        "iw[",
        "sw(",
        "bm(",
        "n := arr[",
        "buf := arr",
        "= split(",
        "lo =>",
        "tm.IN",
        "tm.PT",
        "f.in",
    ] {
        assert!(
            text.contains(needle),
            "no generated statement contains {needle:?}"
        );
    }
}

// ---- Node.in_out marks exactly the in-out ports ----

#[test]
fn a_node_marks_its_in_out_ports_and_no_others() {
    let d = lower("w(step := 2, n := x, o => y); s(p := x, q := z);");
    let (w, s) = (calls(&d, "W")[0], calls(&d, "S")[0]);
    let names = |fb: NodeId| -> Vec<String> {
        let n = d.node(fb);
        n.in_out.iter().map(|&k| n.outs[k].clone()).collect()
    };
    assert_eq!(
        names(w),
        ["N"],
        "an ordinary output O is not an in-out\n{}",
        shape(&d)
    );
    let mut both = names(s);
    both.sort();
    assert_eq!(both, ["P", "Q"], "{}", shape(&d));
    // A block input read back is a port of the call, not an in-out.
    let d = lower("tm(IN := go, PT := T#1s); zt := tm.PT; zb := tm.IN;");
    let tm = calls(&d, "TM")[0];
    assert!(d.node(tm).outs.iter().any(|o| o == "PT"), "{}", shape(&d));
    assert!(d.node(tm).in_out.is_empty(), "{}", shape(&d));
    // A member block with no in-out, and a block that does declare one.
    let d = lower("hn.t(n := x); pk(n := y);");
    assert!(d.node(fbs(&d, "PLAIN2")[0]).in_out.is_empty(), "{}", shape(&d));
    assert_eq!(d.node(fbs(&d, "PEEK")[0]).in_out.len(), 1, "{}", shape(&d));
    for n in d.nodes.iter().filter(|n| !matches!(n.kind, NodeKind::Fb { .. })) {
        assert!(n.in_out.is_empty(), "{n:?}");
    }
}

#[test]
fn loops_nested_make_the_conditions_plain_too() {
    for (body, op) in [
        (
            "x := 5; WHILE x < 9 DO FOR i := 0 TO 1 DO w(step := 1, n := x); END_FOR; END_WHILE;",
            "<",
        ),
        (
            "x := 5; REPEAT FOR i := 0 TO 1 DO w(step := 1, n := x); END_FOR; UNTIL x > 9 END_REPEAT;",
            ">",
        ),
        (
            "x := 5; IF c THEN WHILE x < 9 DO w(step := 1, n := x); END_WHILE; END_IF;",
            "<",
        ),
    ] {
        let d = lower(body);
        let cmp = d
            .nodes
            .iter()
            .find(|n| matches!(&n.kind, NodeKind::Op { op: o } if o == op))
            .unwrap();
        let s = d.inputs(cmp.id).next().unwrap().from;
        assert!(is_plain_read(&d, s, "X"), "{body}\n{}", shape(&d));
    }
}

// ---- an explanation never names a made-up INSTANCE.PARAM ----

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn an_explanation_of_an_in_out_write_names_no_instance_dot_parameter(
        blk in "[a-z]{1,6}", param in "[a-z]{1,6}", inst in "[a-z]{1,6}", var in "[a-z]{1,6}",
        init in 0i32..50, array in any::<bool>(),
    ) {
        let (blk, param, inst, var) = (format!("b_{blk}"), format!("p_{param}"), format!("i_{inst}"), format!("v_{var}"));
        let (decl, ty, arg) = if array {
            (format!("{var} : arr4;"), "arr4", format!("{param}[0] := {param}[0] + 1;"))
        } else {
            (format!("{var} : INT := {init};"), "INT", format!("{param} := {param} + 1;"))
        };
        let src = format!(
            "{DECLS}\nFUNCTION_BLOCK {blk} VAR_IN_OUT {param} : {ty}; END_VAR {arg} END_FUNCTION_BLOCK\n{}",
            prog(&format!("{inst} : {blk}; {decl}"), &format!("{inst}({param} := {var});"))
        );
        let (mut p, m) = build(&src);
        let mut img = helmsman_iec::Image::new(common::SIZES);
        let (r, t) = p.scan_traced(&mut img, Duration::from_millis(10));
        r.unwrap();
        let e = helmsman_diagram::explain(&m, &t, &var, 4);
        let all = format!("{}\n{}", e.outline().join("\n"), helmsman_diagram::phrase(&e, &helmsman_diagram::Words::of(&m)).text()).to_lowercase();
        prop_assert!(!all.contains(&format!("{inst}.{param}")), "a made-up value: {all}");
        prop_assert!(!all.contains(&format!("{param} := {var}")), "the binding quoted: {all}");
        prop_assert!(all.contains("may change"), "{all}");
        let words: Vec<&str> = all.split(|c: char| !c.is_alphanumeric() && c != '_').collect();
        prop_assert!(words.contains(&inst.as_str()), "the instance is named: {all}");
        prop_assert!(!words.contains(&"changed"), "a change stated as fact: {all}");
    }
}

// ---- a block's input read after an in-out call wrote it (N1) ----

/// (program, the variable the reading statement writes, which write, the
/// path it reads.) A block's input passed in-out to another block is
/// written by that call: a later read of it is a plain read.
const INPUT_PASSED_IN_OUT: &[(&str, &str, usize, &str)] = &[
    (
        "fi(step := 1, n := x); w(step := 4, n := fi.step); y := fi.step;",
        "Y",
        0,
        "FI.STEP",
    ),
    (
        "fs[1](step := 1, n := x); w(step := 4, n := fs[1].step); y := fs[1].step;",
        "Y",
        0,
        "FS[1].STEP",
    ),
    (
        "fi(step := 1, n := x); FOR k := 0 TO 2 DO y := fi.step; w(step := 4, n := fi.step); END_FOR;",
        "Y",
        0,
        "FI.STEP",
    ),
    (
        "fi(step := 1, n := x); IF c THEN w(step := 4, n := fi.step); y := fi.step; END_IF;",
        "Y",
        0,
        "FI.STEP",
    ),
    (
        "fi(step := 1, n := x); IF c THEN w(step := 4, n := fi.step); END_IF; y := fi.step;",
        "Y",
        0,
        "FI.STEP",
    ),
    (
        "fi(step := 1, n := x); WHILE c DO w(step := 4, n := fi.step); y := fi.step; END_WHILE;",
        "Y",
        0,
        "FI.STEP",
    ),
];

#[test]
fn a_block_input_passed_in_out_is_a_plain_read_afterwards() {
    let mut bad = Vec::new();
    for &(body, var, k, path) in INPUT_PASSED_IN_OUT {
        let d = lower(body);
        let s = source(&d, write_of(&d, var, k));
        if !is_plain_read(&d, s, path) || has_call_upstream(&d, s) {
            bad.push(format!(
                "{body}\n  {var} #{k} should be a plain read of {path}, is {:?}",
                d.node(s).kind
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {} are not plain:\n{}",
        bad.len(),
        INPUT_PASSED_IN_OUT.len(),
        bad.join("\n")
    );
}

#[test]
fn the_in_out_call_in_a_loop_reads_the_input_it_writes_as_a_plain_read() {
    let d =
        lower("fi(step := 1, n := x); FOR k := 0 TO 2 DO y := fi.step; w(step := 4, n := fi.step); END_FOR;");
    let w = calls(&d, "W")[0];
    assert!(
        is_plain_read(&d, into_port(&d, w, "N").from, "FI.STEP"),
        "{}",
        shape(&d)
    );
    assert!(call_writes(&d, w, "N", "FI.STEP"), "{}", shape(&d));
}

#[test]
fn the_other_ports_of_that_instance_keep_their_sources() {
    // Before w writes fi.step, the read is the call's port; fi.o after
    // both calls is still the call's output.
    let d = lower("fi(step := 1, n := x); y := fi.step; w(step := 4, n := fi.step); z := fi.o;");
    let fi = calls(&d, "FI")[0];
    for (var, port) in [("Y", "STEP"), ("Z", "O")] {
        let wire = d.inputs(write_of(&d, var, 0)).next().unwrap();
        assert_eq!(
            (wire.from, d.node(wire.from).outs[wire.out].as_str()),
            (fi, port),
            "{var} comes from the port {port} of the call\n{}",
            shape(&d)
        );
    }
}

#[test]
fn a_computed_index_input_passed_in_out_reads_without_a_call_upstream() {
    let d = lower("fs[i](step := 1, n := x); w(step := 4, n := fs[i].step); y := fs[i].step;");
    let s = source(&d, write_of(&d, "Y", 0));
    assert!(!has_call_upstream(&d, s), "{}", shape(&d));
    assert_eq!(
        d.inputs(s).count(),
        1,
        "only the index is an input\n{}",
        shape(&d)
    );
}

// ---- layout speed ----

fn chain(n: usize, calls: bool) -> String {
    let mut b = String::from("IF c THEN y := 0;\n");
    for k in 0..n {
        let cond = if calls {
            format!("split({k}, lo => x, hi => z) > 0")
        } else {
            format!("x > {k}")
        };
        writeln!(b, "ELSIF {cond} THEN y := {k};").unwrap();
    }
    b.push_str("END_IF;");
    b
}

/// The best times of lowering (with layout) two ELSIF chains of `a` and `b`
/// arms with a call in every condition, sampled alternately until the
/// slower chain's best time is within `limit` times the faster one's, or
/// after `rounds` samples of each. The best of many samples is the cost of
/// the work itself: load on the machine only adds to a sample, so more
/// samples can only bring the two bests nearer their true ratio. Work that
/// is not linear never gets within the limit, however many are taken.
fn lowering_times(a: usize, b: usize, limit: u32, rounds: usize) -> (Duration, Duration) {
    let prepare = |n: usize| {
        let src = format!("{DECLS}\n{}", prog(VARS, &chain(n, true)));
        let map = helmsman_iec::compile(&src, common::SIZES).unwrap().trace_map();
        (src, map)
    };
    let (sa, ma) = prepare(a);
    let (sb, mb) = prepare(b);
    let once = |src: &str, map: &_| {
        let t0 = std::time::Instant::now();
        let m = helmsman_diagram::lower(src, map).unwrap();
        let took = t0.elapsed();
        drop(m);
        took
    };
    let (mut best_a, mut best_b) = (Duration::MAX, Duration::MAX);
    for _ in 0..rounds {
        best_a = best_a.min(once(&sa, &ma));
        best_b = best_b.min(once(&sb, &mb));
        if best_b <= best_a * limit {
            break;
        }
    }
    (best_a, best_b)
}

#[test]
fn a_call_in_every_arm_of_an_elsif_chain_costs_work_that_grows_with_the_arms() {
    // The cost of lowering and laying out a chain with a
    // split(.., lo => x, hi => z) call in every condition must grow about
    // linearly with the number of arms. The fault was a quadratic cost:
    // doubling 200 arms to 400 took over 20 times as long. Doubling the
    // work takes 2 to 3.5 times as long when it is linear; the limit is 6.
    // (Not a wall-clock limit and not a ratio to the call-free chain: a
    // call and its two writes per arm are many more blocks, so that ratio
    // sits near 3 with nothing wrong.)
    let (n, doubled) = lowering_times(150, 300, 6, 40);
    println!(
        "150 arms {n:?}, 300 arms {doubled:?}, ratio {:.2}",
        doubled.as_secs_f64() / n.as_secs_f64()
    );
    assert!(
        doubled <= n * 6,
        "300 arms took {doubled:?} and 150 arms {n:?}: more than 6 times as long for twice the arms"
    );
}
