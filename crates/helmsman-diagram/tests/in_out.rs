//! A function block that writes through a `VAR_IN_OUT` argument, as the
//! diagram shows it. The language side (the callee writes the caller's own
//! variable, at once, by reference) is pinned by the compiler and the
//! interpreter in `helmsman-iec/tests/in_out.rs`; what is asserted here is
//! the diagram's model of it, by what can be observed and not by pixels:
//!
//! - the call reads the variable (a wire into the in-out's input port) and
//!   writes it (the variable's new value leaves the call, either as an
//!   output port of the call or as a write block fed by the call: the
//!   tests accept both, see `call_writes`);
//! - what reads that variable after the call, on the same path, takes it
//!   from the call, and a read before the call, or of another variable,
//!   does not;
//! - `VAR_INPUT` and `VAR_OUTPUT` arguments and programs without in-outs
//!   lower exactly as they did.

mod common;

use std::collections::BTreeSet;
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
                    iw : ARRAY[0..1] OF inc; ps : ARRAY[0..1] OF plain2; hp : holds_plain; hi : holds_inc; p2 : ARRAY[0..1] OF INT;";

fn lower_with(vars: &str, body: &str) -> Diagram {
    let src = format!("{DECLS}\n{}", prog(vars, body));
    build(&src).1.program().unwrap().diagram.clone()
}

fn lower(body: &str) -> Diagram {
    lower_with(VARS, body)
}

// ---- helpers: what the model says, not how it says it ----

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

/// The `k`th write block of `path` (`Y`, `A[2]`), in node order.
fn write_of(d: &Diagram, path: &str, k: usize) -> NodeId {
    d.nodes
        .iter()
        .filter(|n| matches!(&n.kind, NodeKind::Write { path: p } if p == path))
        .nth(k)
        .unwrap_or_else(|| panic!("no write #{k} of {path}\n{}", shape(d)))
        .id
}

/// Whether the call `fb` writes `var` through its in-out `param`: the
/// call has an output port of that name, or a write block of `var` is
/// fed (through any wires) by the call. Either way the picture says the
/// call changes the variable. A representation that says neither fails.
fn call_writes(d: &Diagram, fb: NodeId, param: &str, var: &str) -> bool {
    d.node(fb).outs.iter().any(|o| o.eq_ignore_ascii_case(param))
        || d.nodes.iter().any(|n| {
            matches!(&n.kind, NodeKind::Write { path } if path == var) && upstream(d, n.id).contains(&fb)
        })
}

/// Whether the call reads `var` through input port `param`: a wire enters
/// that port, from a read of `var` or from an earlier call or write.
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

// ---- both ways ----

#[test]
fn an_in_out_argument_is_still_an_input_wire_from_the_variable() {
    // Holds today and must go on holding: the read half.
    let d = lower("w(step := 1, n := x);");
    let [fb] = calls(&d, "W")[..] else {
        panic!("{}", shape(&d))
    };
    assert_eq!(d.node(fb).ins, ["STEP", "N"]);
    let wire = into_port(&d, fb, "N");
    assert_eq!(d.node(wire.from).kind, NodeKind::Read { path: "X".into() });
    assert!(!wire.negated);
    assert!(call_reads(&d, fb, "STEP"));
}

#[test]
fn a_call_that_passes_a_variable_in_out_shows_a_write_of_it() {
    let d = lower("w(step := 1, n := x);");
    let [fb] = calls(&d, "W")[..] else {
        panic!("{}", shape(&d))
    };
    assert!(
        call_writes(&d, fb, "N", "X"),
        "the call reads X and writes it back, and the diagram shows only the read:\n{}",
        shape(&d)
    );
}

#[test]
fn the_write_is_shown_when_nothing_reads_the_variable_afterwards_and_when_something_does() {
    for body in [
        "w(step := 1, n := x);",
        "w(step := 1, n := x); y := x;",
        "w(step := 1, n := x); y := x + x;",
    ] {
        let d = lower(body);
        let fb = calls(&d, "W")[0];
        assert!(call_writes(&d, fb, "N", "X"), "{body}\n{}", shape(&d));
    }
}

#[test]
fn what_reads_the_variable_after_the_call_depends_on_the_call() {
    let d = lower("w(step := 1, n := x); y := x;");
    let fb = calls(&d, "W")[0];
    let y = write_of(&d, "Y", 0);
    assert!(
        upstream(&d, y).contains(&fb),
        "y := x reads the value the call wrote, not the older one:\n{}",
        shape(&d)
    );
}

#[test]
fn every_later_read_in_the_statement_and_after_it_takes_the_call_s_write() {
    let d = lower("w(step := 1, n := x); y := x * 2; z := x + y;");
    let fb = calls(&d, "W")[0];
    for (p, k) in [("Y", 0), ("Z", 0)] {
        assert!(
            upstream(&d, write_of(&d, p, k)).contains(&fb),
            "{p}\n{}",
            shape(&d)
        );
    }
}

#[test]
fn a_read_before_the_call_keeps_the_older_value() {
    // Holds today and must go on holding.
    let d = lower("y := x; w(step := 1, n := x);");
    let fb = calls(&d, "W")[0];
    assert!(!upstream(&d, write_of(&d, "Y", 0)).contains(&fb), "{}", shape(&d));
    // And the call itself reads what was there, from a read of X.
    assert!(
        upstream(&d, fb)
            .iter()
            .any(|&n| d.node(n).kind == NodeKind::Read { path: "X".into() })
    );
}

#[test]
fn another_variable_or_another_element_does_not_depend_on_the_call() {
    for (body, reader, var) in [
        ("w(step := 1, n := x); y := z;", "Y", "X"),
        ("w(step := 1, n := a[1]); y := a[2];", "Y", "A[1]"),
        ("w(step := 1, n := r.id); y := r.data[0];", "Y", "R.ID"),
        ("w(step := 1, n := r.data[1]); y := r.id;", "Y", "R.DATA[1]"),
    ] {
        let d = lower(body);
        let fb = calls(&d, "W")[0];
        assert!(
            call_writes(&d, fb, "N", var),
            "{body}: the write itself is shown\n{}",
            shape(&d)
        );
        assert!(
            !upstream(&d, write_of(&d, reader, 0)).contains(&fb),
            "{body}: {reader} does not read {var}\n{}",
            shape(&d)
        );
    }
}

#[test]
fn an_element_with_a_constant_index_and_a_member_are_tracked_like_a_variable() {
    for (body, var) in [
        ("w(step := 1, n := a[2]); y := a[2];", "A[2]"),
        ("w(step := 1, n := r.id); y := r.id;", "R.ID"),
        ("w(step := 1, n := r.data[1]); y := r.data[1];", "R.DATA[1]"),
    ] {
        let d = lower(body);
        let fb = calls(&d, "W")[0];
        assert!(call_writes(&d, fb, "N", var), "{body}\n{}", shape(&d));
        assert!(
            upstream(&d, write_of(&d, "Y", 0)).contains(&fb),
            "{body}\n{}",
            shape(&d)
        );
    }
}

#[test]
fn an_element_with_a_computed_index_still_shows_the_write() {
    // Later reads of a[i] are not asserted: a write `a[i] :=` does not
    // feed a later `a[i]` either (an index may have changed in between).
    let d = lower("w(step := 1, n := a[i]);");
    let fb = calls(&d, "W")[0];
    assert!(call_writes(&d, fb, "N", "A[I]"), "{}", shape(&d));
    assert!(call_reads(&d, fb, "N"));
    // The index expression is still read to find the element.
    assert!(
        upstream(&d, fb)
            .iter()
            .any(|&n| d.node(n).kind == NodeKind::Read { path: "I".into() }),
        "{}",
        shape(&d)
    );
}

#[test]
fn a_whole_array_passed_in_out_is_written_for_a_later_read_of_an_element() {
    // The one test that goes past what a plain `a := b` write does (it
    // feeds no later read of a[0]): an in-out call changes every element
    // of the array it is given, so a diagram where `y := a[0]` does not
    // follow the call is the missing write this card is about.
    let d = lower("bm(step := 1, buf := a); y := a[0];");
    let fb = calls(&d, "BM")[0];
    assert!(call_writes(&d, fb, "BUF", "A"), "{}", shape(&d));
    assert!(upstream(&d, write_of(&d, "Y", 0)).contains(&fb), "{}", shape(&d));
    let d = lower("bm(step := 1, buf := a); y := a[i];");
    assert!(
        upstream(&d, write_of(&d, "Y", 0)).contains(&calls(&d, "BM")[0]),
        "a computed index reads the same array\n{}",
        shape(&d)
    );
}

#[test]
fn a_whole_record_passed_in_out_is_written_for_a_later_read_of_a_member() {
    let src = format!(
        "{DECLS}
FUNCTION_BLOCK touch VAR_IN_OUT p : rec; END_VAR p.id := 7; END_FUNCTION_BLOCK
{}",
        prog("tc : touch; r : rec; y : INT;", "tc(p := r); y := r.id;")
    );
    let d = build(&src).1.program().unwrap().diagram.clone();
    let fb = calls(&d, "TC")[0];
    assert!(call_writes(&d, fb, "P", "R"), "{}", shape(&d));
    assert!(upstream(&d, write_of(&d, "Y", 0)).contains(&fb), "{}", shape(&d));
}

// ---- several calls ----

#[test]
fn two_calls_in_a_row_on_one_variable_chain_through_each_other() {
    let d = lower("w(step := 1, n := x); w(step := 2, n := x); y := x;");
    let [first, second] = calls(&d, "W")[..] else {
        panic!("{}", shape(&d))
    };
    for fb in [first, second] {
        assert!(call_writes(&d, fb, "N", "X"), "{}", shape(&d));
    }
    assert!(
        upstream(&d, second).contains(&first),
        "the second call reads what the first wrote:\n{}",
        shape(&d)
    );
    assert!(!upstream(&d, first).contains(&second));
    assert!(
        upstream(&d, write_of(&d, "Y", 0)).contains(&second),
        "{}",
        shape(&d)
    );
}

#[test]
fn two_instances_on_one_variable_chain_the_same_way() {
    let d = lower("w(step := 1, n := x); w2(step := 5, n := x); y := x;");
    let (a, b) = (calls(&d, "W")[0], calls(&d, "W2")[0]);
    assert!(upstream(&d, b).contains(&a), "{}", shape(&d));
    assert!(upstream(&d, write_of(&d, "Y", 0)).contains(&b), "{}", shape(&d));
}

#[test]
fn a_write_between_two_calls_is_what_the_second_call_reads() {
    let d = lower("w(step := 1, n := x); x := 5; w2(step := 1, n := x); y := x;");
    let (a, b) = (calls(&d, "W")[0], calls(&d, "W2")[0]);
    // The plain write is the one of X fed by the constant 5 (the calls'
    // own in-out writes of X, if drawn as write blocks, are not).
    let wr = d
        .nodes
        .iter()
        .find(|n| {
            matches!(&n.kind, NodeKind::Write { path } if path == "X")
                && d.inputs(n.id).any(|w| d.node(w.from).label == "5")
        })
        .unwrap_or_else(|| panic!("no x := 5\n{}", shape(&d)))
        .id;
    assert!(upstream(&d, b).contains(&wr), "{}", shape(&d));
    assert!(
        !upstream(&d, b).contains(&a),
        "the later write replaces the call's value:\n{}",
        shape(&d)
    );
    assert!(upstream(&d, write_of(&d, "Y", 0)).contains(&b));
}

#[test]
fn one_call_with_two_in_outs_writes_both_and_each_later_read_follows_it() {
    let d = lower("s(p := x, q := y); z := x - y;");
    let fb = calls(&d, "S")[0];
    assert!(call_writes(&d, fb, "P", "X"), "{}", shape(&d));
    assert!(call_writes(&d, fb, "Q", "Y"), "{}", shape(&d));
    assert!(call_reads(&d, fb, "P") && call_reads(&d, fb, "Q"));
    assert!(upstream(&d, write_of(&d, "Z", 0)).contains(&fb));
}

#[test]
fn the_two_in_outs_of_one_call_are_told_apart() {
    // A read of X after swap(p := x, q := y) comes from the P side, a read of Y
    // from the Q side: both depend on the call, but a variable the call was
    // not given does not.
    let d = lower("s(p := x, q := y); k := x; z := i;");
    let fb = calls(&d, "S")[0];
    assert!(upstream(&d, write_of(&d, "K", 0)).contains(&fb));
    assert!(!upstream(&d, write_of(&d, "Z", 0)).contains(&fb));
}

// ---- regions ----

#[test]
fn a_call_in_an_if_arm_shows_its_write_and_feeds_the_reads_after_it_in_the_arm() {
    let d = lower("IF c THEN w(step := 1, n := x); y := x; ELSE w2(step := 1, n := x); z := x; END_IF;");
    let (a, b) = (calls(&d, "W")[0], calls(&d, "W2")[0]);
    assert!(
        call_writes(&d, a, "N", "X") && call_writes(&d, b, "N", "X"),
        "{}",
        shape(&d)
    );
    assert!(upstream(&d, write_of(&d, "Y", 0)).contains(&a), "{}", shape(&d));
    assert!(upstream(&d, write_of(&d, "Z", 0)).contains(&b), "{}", shape(&d));
    assert!(
        !upstream(&d, write_of(&d, "Z", 0)).contains(&a),
        "the other arm's call did not run before this read:\n{}",
        shape(&d)
    );
    // The call is still gated by its arm.
    assert_eq!(d.node(a).region, d.node(write_of(&d, "Y", 0)).region);
    assert!(d.node(a).region.is_some());
}

#[test]
fn a_call_in_a_case_arm_and_in_loops_shows_its_write_and_feeds_the_arm() {
    for body in [
        "CASE i OF 1: w(step := 1, n := x); y := x; ELSE y := 0; END_CASE;",
        "FOR k := 0 TO 2 DO w(step := 1, n := x); y := x; END_FOR;",
        "WHILE x < 9 DO w(step := 1, n := x); y := x; END_WHILE;",
        "REPEAT w(step := 1, n := x); y := x; UNTIL x > 9 END_REPEAT;",
    ] {
        let d = lower(body);
        let fb = calls(&d, "W")[0];
        assert!(call_writes(&d, fb, "N", "X"), "{body}\n{}", shape(&d));
        let y = d
            .nodes
            .iter()
            .find(|n| {
                matches!(&n.kind, NodeKind::Write { path } if path == "Y") && n.region == d.node(fb).region
            })
            .unwrap_or_else(|| panic!("{body}\n{}", shape(&d)));
        assert!(upstream(&d, y.id).contains(&fb), "{body}\n{}", shape(&d));
    }
}

#[test]
fn a_call_in_a_loop_body_does_not_make_the_diagram_loop() {
    // The body of a loop reads what the previous round wrote, but the
    // diagram stays acyclic and a producer comes before its consumer.
    let d = lower(
        "FOR k := 0 TO 2 DO w(step := 1, n := x); END_FOR; WHILE x < 9 DO w2(step := 1, n := x); END_WHILE;",
    );
    for w in &d.wires {
        assert!(w.from < w.to, "{w:?}\n{}", shape(&d));
    }
    check(&d);
}

// ---- blocks inside blocks ----

#[test]
fn a_block_that_passes_its_own_in_out_on_shows_the_inner_call_both_ways() {
    let src = format!("{DECLS}\n{}", prog(VARS, "rl(n := x); y := x;"));
    let (_, m) = build(&src);
    // Inside RELAY: n is its own in-out, passed to the inner block.
    let d = &m.pou("relay").unwrap().diagram;
    let inner = calls(d, "A")[0];
    assert!(call_reads(d, inner, "CELL"));
    assert!(call_writes(d, inner, "CELL", "N"), "{}", shape(d));
    // `n := n + 1` after the call reads the value the inner call wrote.
    let read_after = d
        .nodes
        .iter()
        .find(|n| matches!(&n.kind, NodeKind::Op { op } if op == "+"))
        .unwrap();
    assert!(upstream(d, read_after.id).contains(&inner), "{}", shape(d));
    // And in the program, the call of RELAY writes X and Y reads it.
    let d = &m.program().unwrap().diagram;
    let fb = calls(d, "RL")[0];
    assert!(call_writes(d, fb, "N", "X"), "{}", shape(d));
    assert!(upstream(d, write_of(d, "Y", 0)).contains(&fb), "{}", shape(d));
}

#[test]
fn an_in_out_forwarded_twice_to_blocks_inside_chains_the_calls() {
    let src = format!("{DECLS}\n{}", prog(VARS, "m(pair := p2);"));
    let (_, m) = build(&src);
    let d = &m.pou("middle").unwrap().diagram;
    let (first, second) = (calls(d, "A")[0], calls(d, "B")[0]);
    assert!(
        call_writes(d, first, "CELL", "PAIR[0]") && call_writes(d, second, "CELL", "PAIR[0]"),
        "{}",
        shape(d)
    );
    assert!(upstream(d, second).contains(&first), "{}", shape(d));
    let k = write_of(d, "K", 0);
    assert!(upstream(d, k).contains(&second), "{}", shape(d));
    // The enclosing call writes the whole array it was given.
    let d = &m.program().unwrap().diagram;
    assert!(call_writes(d, calls(d, "M")[0], "PAIR", "P2"), "{}", shape(d));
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

// ---- the layout and the generators ----

#[test]
fn a_function_with_outputs_called_for_its_value_lays_out_without_overlap() {
    // Found by the generators once they called functions with VAR_OUTPUTs:
    // the write a `lo => c` binds is drawn at the corner of the diagram,
    // over the first block there. The statement form (no result kept) is
    // fine; the same call as an expression, bare or inside an arm, is not.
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

/// The in-out parameters of the blocks the generator calls.
const IN_OUTS: [(&str, &[&str]); 3] = [("INC", &["N"]), ("SWAP", &["P", "Q"]), ("BUMP", &["BUF"])];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(120))]

    /// For any generated program (calls of blocks with in-outs, functions
    /// with outputs, in every kind of statement), every call of a block
    /// reads each of its in-outs through a wire and shows a write of it.
    #[test]
    fn every_in_out_of_every_generated_call_is_read_and_written(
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
                    let wrote = d.node(n.id).outs.iter().any(|o| o == p)
                        || d.nodes.iter().any(|w| matches!(w.kind, NodeKind::Write { .. }) && upstream(d, w.id).contains(&n.id));
                    prop_assert!(wrote, "{} {} is written\n{}\n{}", n.label, p, shape(d), src);
                }
            }
        }
    }
}

#[test]
fn the_generators_call_blocks_with_in_outs_and_functions_with_outputs() {
    // The generator has to reach them: over a fixed set of seeds, calls of
    // each in-out block and of the function with outputs all show up.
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
    ] {
        assert!(
            text.contains(needle),
            "no generated statement contains {needle:?}"
        );
    }
}

// ---- a value that a later write replaced is not drawn as the call's ----

/// The last write block of `path` that no function block feeds: a plain
/// assignment.
fn plain_write(d: &Diagram, path: &str) -> NodeId {
    d.nodes
        .iter()
        .rfind(|n| {
            matches!(&n.kind, NodeKind::Write { path: p } if p == path)
                && !upstream(d, n.id)
                    .iter()
                    .any(|&u| matches!(d.node(u).kind, NodeKind::Fb { .. }))
        })
        .unwrap_or_else(|| panic!("no plain write of {path}\n{}", shape(d)))
        .id
}

/// The last write block of `path` that the call `fb` feeds.
fn write_by(d: &Diagram, path: &str, fb: NodeId) -> NodeId {
    d.nodes
        .iter()
        .rfind(|n| {
            matches!(&n.kind, NodeKind::Write { path: p } if p == path) && upstream(d, n.id).contains(&fb)
        })
        .unwrap_or_else(|| panic!("no write of {path} by the call\n{}", shape(d)))
        .id
}

/// A read of something a later write replaced must not be drawn as coming
/// from the call alone: it comes from the newer write too, or from a plain
/// read (as before in-outs were drawn).
fn not_the_calls_alone(d: &Diagram, reader: NodeId, call: NodeId, newer: NodeId, what: &str) {
    let up = upstream(d, reader);
    assert!(
        up.contains(&newer) || !up.contains(&call),
        "{what}: drawn as the call's value although a later write replaced it\n{}",
        shape(d)
    );
}

/// The `n`th write of `path`, `Y` for the reader.
fn y(d: &Diagram, n: usize) -> NodeId {
    write_of(d, "Y", n)
}

#[test]
fn a_member_replaced_after_the_call_is_not_read_from_the_call() {
    let d = lower("tc2(p := r2); r2.data := q; y := r2.data[0];");
    let (call, newer) = (calls(&d, "TC2")[0], plain_write(&d, "R2.DATA"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "r2.data[0] after r2.data := q");
}

#[test]
fn a_nested_member_replaced_after_the_call_is_not_read_from_the_call() {
    let d = lower("tc2(p := r2); r2.in2 := r3.in2; y := r2.in2.v;");
    let (call, newer) = (calls(&d, "TC2")[0], plain_write(&d, "R2.IN2"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "r2.in2.v after r2.in2 := ..");
}

#[test]
fn an_element_of_an_array_of_records_replaced_after_the_call_is_not_read_from_the_call() {
    let d = lower("ta(g := rs); rs[0] := r2; y := rs[0].id;");
    let (call, newer) = (calls(&d, "TA")[0], plain_write(&d, "RS[0]"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "rs[0].id after rs[0] := r2");
    let d = lower("ta(g := rs); rs[0].data := q; y := rs[0].data[1];");
    let (call, newer) = (calls(&d, "TA")[0], plain_write(&d, "RS[0].DATA"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "rs[0].data[1] after rs[0].data := q");
}

#[test]
fn what_a_later_write_did_not_touch_still_comes_from_the_call() {
    // Guards against clearing too much: these hold today and must hold.
    for (body, reader) in [
        ("tc2(p := r2); r2.data := q; y := r2.id;", 0),
        ("tc2(p := r2); r2.data[1] := 3; y := r2.data[0];", 0),
        ("tc2(p := r2); r2.in2 := r3.in2; y := r2.data[2];", 0),
        ("ta(g := rs); rs[1].data := q; y := rs[0].data[1];", 0),
        ("b4(buf := aa); aa[0] := 5; y := aa[1];", 0),
        ("b4(buf := aa); aa[0] := 5; y := aa[0]; y := aa[1];", 1),
        ("b4(buf := aa); IF c THEN y := 1; END_IF; y := aa[2];", 1),
    ] {
        let d = lower(body);
        let call = d
            .nodes
            .iter()
            .find(|n| matches!(n.kind, NodeKind::Fb { .. }))
            .unwrap()
            .id;
        assert!(
            upstream(&d, y(&d, reader)).contains(&call),
            "{body}\n{}",
            shape(&d)
        );
    }
}

#[test]
fn a_computed_index_read_after_a_newer_element_write_is_not_the_calls_alone() {
    let d = lower("b4(buf := aa); aa[0] := 5; y := aa[i];");
    let (call, newer) = (calls(&d, "B4")[0], plain_write(&d, "AA[0]"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "aa[i] after aa[0] := 5");
}

#[test]
fn a_fixed_element_read_after_a_computed_index_write_is_not_the_calls_alone() {
    // Holds today (a plain read): the write at an unknown index may have hit it.
    let d = lower("b4(buf := aa); aa[i] := 3; y := aa[1];");
    let (call, newer) = (calls(&d, "B4")[0], plain_write(&d, "AA[I]"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "aa[1] after aa[i] := 3");
}

#[test]
fn a_whole_read_after_a_newer_element_or_member_write_is_not_the_calls_alone() {
    let d = lower("b4(buf := aa); aa[0] := 5; zz := aa;");
    let (call, newer) = (calls(&d, "B4")[0], plain_write(&d, "AA[0]"));
    not_the_calls_alone(
        &d,
        write_of(&d, "ZZ", 0),
        call,
        newer,
        "zz := aa after aa[0] := 5",
    );
    let d = lower("b4(buf := aa); w(n := aa[0]); zz := aa;");
    let (call, w) = (calls(&d, "B4")[0], calls(&d, "W")[0]);
    let newer = write_by(&d, "AA[0]", w);
    not_the_calls_alone(
        &d,
        write_of(&d, "ZZ", 0),
        call,
        newer,
        "zz := aa after w(n := aa[0])",
    );
    let d = lower("tc2(p := r2); r2.data[1] := 3; zz := r2.data;");
    let (call, newer) = (calls(&d, "TC2")[0], plain_write(&d, "R2.DATA[1]"));
    not_the_calls_alone(
        &d,
        write_of(&d, "ZZ", 0),
        call,
        newer,
        "zz := r2.data after r2.data[1] := 3",
    );
}

#[test]
fn an_element_passed_in_out_after_its_whole_and_the_other_way_round() {
    // Hold today.
    let d = lower("b4(buf := aa); w(n := aa[0]); y := aa[0]; y := aa[1];");
    let (whole, el) = (calls(&d, "B4")[0], calls(&d, "W")[0]);
    assert!(upstream(&d, y(&d, 0)).contains(&el), "{}", shape(&d));
    assert!(
        upstream(&d, y(&d, 1)).contains(&whole) && !upstream(&d, y(&d, 1)).contains(&el),
        "{}",
        shape(&d)
    );
    let d = lower("w(n := aa[0]); b4(buf := aa); y := aa[0];");
    let (el, whole) = (calls(&d, "W")[0], calls(&d, "B4")[0]);
    assert!(upstream(&d, y(&d, 0)).contains(&whole), "{}", shape(&d));
    assert!(
        !upstream(&d, y(&d, 0)).contains(&el),
        "the whole replaced the element:\n{}",
        shape(&d)
    );
}

#[test]
fn a_write_in_an_if_or_a_loop_after_the_call_means_a_read_after_it_is_not_the_calls_alone() {
    let d = lower("b4(buf := aa); IF c THEN aa[0] := 5; END_IF; y := aa[0];");
    let (call, newer) = (calls(&d, "B4")[0], plain_write(&d, "AA[0]"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "aa[0] after an IF that may write it");
    let d = lower("b4(buf := aa); WHILE x < 3 DO aa[1] := 5; x := x + 1; END_WHILE; y := aa[1];");
    let (call, newer) = (calls(&d, "B4")[0], plain_write(&d, "AA[1]"));
    not_the_calls_alone(&d, y(&d, 0), call, newer, "aa[1] after a loop that writes it");
    let d = lower("b4(buf := aa); IF c THEN w(step := 1, n := aa[0]); END_IF; y := aa[0];");
    let (call, w) = (calls(&d, "B4")[0], calls(&d, "W")[0]);
    let newer = write_by(&d, "AA[0]", w);
    not_the_calls_alone(
        &d,
        y(&d, 0),
        call,
        newer,
        "aa[0] after an IF whose arm passes it in-out",
    );
}

#[test]
fn a_whole_passed_in_an_arm_feeds_the_reads_in_that_arm_only() {
    // Holds today.
    let d = lower("IF c THEN b4(buf := aa); y := aa[2]; ELSE y := aa[2]; END_IF;");
    let call = calls(&d, "B4")[0];
    assert!(upstream(&d, y(&d, 0)).contains(&call), "{}", shape(&d));
    assert!(!upstream(&d, y(&d, 1)).contains(&call), "{}", shape(&d));
}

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

fn fbs(d: &Diagram, ty: &str) -> Vec<NodeId> {
    d.nodes
        .iter()
        .filter(|n| matches!(&n.kind, NodeKind::Fb { fb, .. } if fb == ty))
        .map(|n| n.id)
        .collect()
}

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
        assert!(
            upstream(&d, y(&d, 0)).contains(all.last().unwrap()),
            "{body}\n{}",
            shape(&d)
        );
        if all.len() == 2 {
            assert!(upstream(&d, all[1]).contains(&all[0]), "{body}\n{}", shape(&d));
        }
    }
}

#[test]
fn an_array_element_instance_without_an_in_out_writes_nothing() {
    let d = lower("ps[0](n := x); ps[i](n := x); y := x;");
    for fb in fbs(&d, "PLAIN2") {
        assert!(!call_writes(&d, fb, "N", "X"), "{}", shape(&d));
        assert!(!upstream(&d, y(&d, 0)).contains(&fb));
    }
}

#[test]
fn a_block_with_an_in_out_called_by_another_block_uses_its_own_parameters() {
    let src = format!(
        "{DECLS}\n{}",
        prog(VARS, "hp(n := x); y := x; hi(n := x); z := x;")
    );
    let (_, m) = build(&src);
    // Program: HOLDS_PLAIN has the in-out N, HOLDS_INC has an input N.
    let d = &m.program().unwrap().diagram;
    let (hp, hi) = (fbs(d, "HOLDS_PLAIN")[0], fbs(d, "HOLDS_INC")[0]);
    assert!(call_writes(d, hp, "N", "X"), "{}", shape(d));
    assert!(
        !call_writes(d, hi, "N", "X"),
        "an input is not written: {}",
        shape(d)
    );
    assert!(upstream(d, y(d, 0)).contains(&hp));
    assert!(!upstream(d, write_of(d, "Z", 0)).contains(&hi), "{}", shape(d));
    // Inside HOLDS_PLAIN the inner block takes N as a plain input: no write.
    let d = &m.pou("holds_plain").unwrap().diagram;
    let p = fbs(d, "PLAIN2")[0];
    assert!(call_reads(d, p, "N"));
    assert!(!call_writes(d, p, "N", "N"), "{}", shape(d));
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

// ---- live values ----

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
        if let Some(k) = d.node(fb).outs.iter().position(|o| o == "N") {
            assert_eq!(
                live.values[fb.0 as usize][k], None,
                "W.N is not a variable of the program"
            );
        }
        let wx = write_by(&d, "X", fb);
        assert_eq!(
            live.values[wx.0 as usize][0],
            Some(Value::Int(7)),
            "{}",
            shape(&d)
        );
        // An ordinary output keeps its value.
        let k = d.node(fb).outs.iter().position(|o| o == "O").unwrap();
        assert_eq!(live.values[fb.0 as usize][k], Some(Value::Int(7)));
        let wy = write_of(&d, "Y", 0);
        assert_eq!(live.values[wy.0 as usize][0], Some(Value::Int(7)));
    }

    #[test]
    fn after_a_whole_array_is_passed_the_write_shows_the_arrays_value() {
        let (p, d, live) = run("b : bump4; aa : arr4 := [1, 2, 3, 4];", "b(buf := aa);");
        let fb = calls(&d, "B")[0];
        let w = write_by(&d, "AA", fb);
        assert_eq!(p.get("aa[0]"), Some(Value::Int(2)));
        assert_eq!(live.values[w.0 as usize][0], p.get("aa"), "{}", shape(&d));
        if let Some(k) = d.node(fb).outs.iter().position(|o| o == "BUF") {
            assert_eq!(live.values[fb.0 as usize][k], None);
        }
    }
}

// ---- Show Changes (the diagram diff) ----

mod changes {
    use super::*;
    use helmsman_diagram::diff;

    fn module(body: &str) -> helmsman_diagram::Module {
        build(&format!("{DECLS}\n{}", prog("w, w2 : inc; x, y, z : INT;", body))).1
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
            "the call is marked: {what:?}"
        );
        assert!(
            what.iter().any(|w| w.starts_with("write Y")) && what.iter().any(|w| w.starts_with("write X")),
            "its write changes from X to Y: {what:?}"
        );
    }
}
