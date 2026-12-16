//! A diagram with one traced scan on it: a value per node output (so per
//! wire), and per region whether its gate let it run.
//!
//! Variables read and written show their value when the scan ended (the
//! trace's values). Logic and comparisons in between are re-evaluated from
//! those, so a gate shows the value its condition has now: what the scan
//! saw unless the scan itself changed an input after testing it.
//! Arithmetic, functions and computed indices are not re-evaluated (their
//! overflow and rounding are the interpreter's business): no value.
//!
//! A negated wire ([`crate::Wire::negated`]) carries its source's value
//! (what [`Live::wire`] gives and the drawing shows); the block it feeds
//! sees the inverse ([`Live::input`]). A negated gate's value is the
//! inverse of its node's output ([`Live::gate_value`]).
//!
//! A POU other than the program (a function block) is viewed through one
//! instance: `prefix` is its path with a trailing dot (`M.`). Its statement
//! counts are totals over every instance (see [`helmsman_iec::trace`]).

use helmsman_iec::Value;
use helmsman_iec::trace::{StmtId, Trace};

use crate::model::{Diagram, NodeKind, Region, RegionId, RegionKind};

/// One traced scan, as the diagram reads it: a [`Trace`] taken in-process,
/// or the same scan rebuilt from the box API's JSON in a browser. Its
/// [`StmtId`]s index the statement table the diagram was lowered against.
pub trait Scan {
    /// Times the statement started this scan (0: it did not run).
    fn hits(&self, id: StmtId) -> u32;
    /// How many times each arm of an IF or CASE was taken, the ELSE (or
    /// none) last; empty for other statements.
    fn arm_hits(&self, id: StmtId) -> &[u32];
    /// Passes a loop made through its body; `None` for other statements.
    fn passes(&self, id: StmtId) -> Option<u32>;
    /// A scalar's value when the scan ended, by path (case-insensitive).
    fn get(&self, path: &str) -> Option<Value>;
    /// The source line the statement starts on.
    fn line(&self, id: StmtId) -> Option<u32>;

    /// Whether the statement started at least once this scan.
    fn ran(&self, id: StmtId) -> bool {
        self.hits(id) > 0
    }

    /// Whether this scan knows which statements ran. One that carries
    /// values alone (an edge node publishes its I/O points, not a trace)
    /// says `false`: every block is drawn as running and no gate as taken
    /// or skipped, so nothing is dimmed for want of a count.
    fn flow(&self) -> bool {
        true
    }
}

impl Scan for Trace {
    fn hits(&self, id: StmtId) -> u32 {
        Self::hits(self, id)
    }

    fn arm_hits(&self, id: StmtId) -> &[u32] {
        Self::arm_hits(self, id)
    }

    fn passes(&self, id: StmtId) -> Option<u32> {
        Self::passes(self, id)
    }

    fn get(&self, path: &str) -> Option<Value> {
        Self::get(self, path)
    }

    fn line(&self, id: StmtId) -> Option<u32> {
        self.map().stmt(id).map(|s| s.line)
    }
}

/// What a region's gate did this scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Its IF/CASE/loop statement did not run.
    NotReached,
    /// The statement ran; this arm was not taken (or the loop made no pass).
    Closed,
    /// Taken this many times (arm hits, or loop passes).
    Open(u32),
    /// The scan does not say ([`Scan::flow`]).
    Unknown,
}

impl Gate {
    #[must_use]
    pub const fn open(self) -> bool {
        matches!(self, Self::Open(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Live {
    /// Per node, per output port.
    pub values: Vec<Vec<Option<Value>>>,
    /// Per node: whether its statement ran this scan.
    pub ran: Vec<bool>,
    /// Per region.
    pub gates: Vec<Gate>,
}

impl Live {
    /// The value on wire `w` of the diagram, as its source has it (before
    /// any negation bubble).
    #[must_use]
    pub fn wire(&self, d: &Diagram, w: usize) -> Option<Value> {
        let w = d.wires.get(w)?;
        self.values.get(w.from.0 as usize)?.get(w.out).copied().flatten()
    }

    /// What wire `w`'s consumer sees: through its bubble, if negated.
    #[must_use]
    pub fn input(&self, d: &Diagram, w: usize) -> Option<Value> {
        let v = self.wire(d, w)?;
        if d.wires[w].negated { not(v) } else { Some(v) }
    }

    /// The value region `r`'s gate tests (its condition, through its
    /// bubble), or `None` for an ELSE or a value not re-evaluated.
    #[must_use]
    pub fn gate_value(&self, d: &Diagram, r: RegionId) -> Option<Value> {
        let r = d.region(r);
        let (n, port) = r.gate?;
        let v = self.values.get(n.0 as usize)?.get(port).copied().flatten()?;
        if r.negated { not(v) } else { Some(v) }
    }
}

/// Boolean negation; nothing for a non-BOOL value.
#[must_use]
pub const fn not(v: Value) -> Option<Value> {
    match v {
        Value::Bool(b) => Some(Value::Bool(!b)),
        _ => None,
    }
}

/// How `r`'s gate did in `t`.
#[must_use]
pub fn gate(t: &dyn Scan, r: &Region) -> Gate {
    if !t.flow() {
        return Gate::Unknown;
    }
    if !t.ran(r.stmt) {
        return Gate::NotReached;
    }
    let hits = match r.kind {
        RegionKind::For | RegionKind::While | RegionKind::Repeat => t.passes(r.stmt).unwrap_or(0),
        _ => t.arm_hits(r.stmt).get(r.arm).copied().unwrap_or(0),
    };
    if hits > 0 { Gate::Open(hits) } else { Gate::Closed }
}

/// `d` (the POU at `prefix`) with `t` on it.
#[must_use]
pub fn annotate(d: &Diagram, t: &dyn Scan, prefix: &str) -> Live {
    let get = |path: &str| t.get(&format!("{prefix}{path}"));
    let mut srcs: Vec<Vec<Option<(usize, usize, bool)>>> =
        d.nodes.iter().map(|n| vec![None; n.ins.len()]).collect();
    for w in &d.wires {
        if let Some(slot) = srcs[w.to.0 as usize].get_mut(w.inp) {
            *slot = Some((w.from.0 as usize, w.out, w.negated));
        }
    }
    let mut values: Vec<Vec<Option<Value>>> = Vec::with_capacity(d.nodes.len());
    for n in &d.nodes {
        // Inputs come from nodes created earlier, so already valued.
        let input = |k: usize| -> Option<Value> {
            let (from, out, neg) = srcs[n.id.0 as usize].get(k).copied().flatten()?;
            let v = values.get(from)?.get(out).copied().flatten()?;
            if neg { not(v) } else { Some(v) }
        };
        let out: Vec<Option<Value>> = match &n.kind {
            NodeKind::Read { path } | NodeKind::Write { path } => vec![get(path)],
            NodeKind::For { var } => vec![get(var)],
            NodeKind::Const { value } => vec![*value],
            // A `VAR_IN_OUT` port (marked by the lowering) has no
            // `INSTANCE.PORT` in the program (a reference, not a slot), so it
            // has no value here; the write it feeds shows the variable's own.
            NodeKind::Fb { instance, .. } => n
                .outs
                .iter()
                .enumerate()
                .map(|(k, o)| {
                    if n.in_out.contains(&k) {
                        None
                    } else {
                        get(&format!("{instance}.{o}"))
                    }
                })
                .collect(),
            NodeKind::Op { op } => {
                // A run of one operator is one block: left to right.
                let first = eval_one(op, input(0), n.ins.len());
                vec![(1..n.ins.len()).fold(first, |acc, k| eval(op, acc, input(k)))]
            }
            // A fold's values come from the diagram it folds (`View::live`).
            NodeKind::Func { .. } | NodeKind::Access { .. } | NodeKind::Jump | NodeKind::Fold { .. } => {
                vec![None; n.outs.len()]
            }
        };
        values.push(out);
    }
    Live {
        values,
        ran: d.nodes.iter().map(|n| !t.flow() || t.ran(n.stmt)).collect(),
        gates: d.regions.iter().map(|r| gate(t, r)).collect(),
    }
}

fn num(v: Value) -> Option<f64> {
    match v {
        #[allow(clippy::cast_precision_loss)]
        Value::Int(i) => Some(i as f64),
        Value::Real(r) => Some(r),
        Value::Bool(_) => None,
    }
}

/// The first input of an operator with `inputs` of them: the value itself,
/// or for the one-input NOT block its result.
fn eval_one(op: &str, a: Option<Value>, inputs: usize) -> Option<Value> {
    if inputs == 1 {
        return match (op, a?) {
            ("NOT", Value::Bool(x)) => Some(Value::Bool(!x)),
            _ => None,
        };
    }
    a
}

/// Logic and comparisons only; see the module docs.
fn eval(op: &str, a: Option<Value>, b: Option<Value>) -> Option<Value> {
    use Value::{Bool, Int};
    let a = a?;
    let b = b?;
    Some(match (op, a, b) {
        ("AND", Bool(x), Bool(y)) => Bool(x && y),
        ("OR", Bool(x), Bool(y)) => Bool(x || y),
        ("XOR", Bool(x), Bool(y)) => Bool(x ^ y),
        ("=", Bool(x), Bool(y)) => Bool(x == y),
        ("<>", Bool(x), Bool(y)) => Bool(x != y),
        (_, Int(x), Int(y)) => Bool(match op {
            "=" => x == y,
            "<>" => x != y,
            "<" => x < y,
            "<=" => x <= y,
            ">" => x > y,
            ">=" => x >= y,
            _ => return None,
        }),
        _ => {
            let (x, y) = (num(a)?, num(b)?);
            Bool(match op {
                "=" => (x - y).abs() == 0.0,
                "<>" => (x - y).abs() != 0.0,
                "<" => x < y,
                "<=" => x <= y,
                ">" => x > y,
                ">=" => x >= y,
                _ => return None,
            })
        }
    })
}
