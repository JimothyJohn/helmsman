//! Deterministic left-to-right layout.
//!
//! Statements flow left to right in source order and wrap into a new row
//! past [`WRAP_W`] (Nick, 2026-11-01: a program should fill a screen,
//! not a column), each in its own band; within a band its nodes are
//! layered by longest path from the band's
//! sources (reads and literals in column 0, the assignment in the last
//! column) and stacked as a tidy tree from the band's roots. An IF or CASE
//! puts each arm's condition on the left of the arm's region box, the box
//! holding the arm's statements as a nested block; loops alike.
//!
//! Positions depend only on the statement and those before it in its
//! block, so editing a statement moves nothing above it, and the same
//! source always lays out the same. Sizes come from label lengths, never
//! from a font, so the library needs no UI.

use std::collections::HashSet;

use crate::model::{Diagram, Node, NodeId, Rect, RegionId};

/// Width of one character of a label, in diagram units.
pub const CHAR_W: f32 = 7.0;
pub const HEADER: f32 = 17.0;
pub const PORT_ROW: f32 = 14.0;
const COL_GAP: f32 = 26.0;
const ROW_GAP: f32 = 6.0;
const STMT_GAP: f32 = 22.0;
/// Between statements on one row.
const STMT_GAP_X: f32 = 32.0;
/// A row of statements wraps past this width (diagram units): about one
/// screen, so a program reads as rows of statements, not one column.
pub const WRAP_W: f32 = 1000.0;
const PAD: f32 = 8.0;
/// Room for a region's label above its statements.
pub const LABEL_H: f32 = 20.0;
/// Room under a group's title for the small label a block's top edge may
/// carry (a wiring or SIM mark, a diff tag), so it never meets the title.
pub const TAG_H: f32 = 14.0;
const MIN_BOX_W: f32 = 120.0;

/// Vertical padding of a headerless block, above and below its port rows.
const BARE_PAD: f32 = 3.0;

/// What a block carries between its pins, beside their names: `rows`
/// lines of text, none longer than `chars` characters. A fold that is more
/// than its pins (a row per state, a row per condition) asks for it, and
/// the block grows in height by its rows and in width by the longest. See
/// [`layout_with`] and [`body_row`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Body {
    pub rows: usize,
    pub chars: usize,
}

/// Room for a pin's dot and a gap, on each side of a block's body.
const BODY_GAP: f32 = 12.0;

/// The width a pin side's names take, in diagram units.
fn names_w(names: &[String]) -> f32 {
    names
        .iter()
        .map(String::len)
        .max()
        .map_or(0.0, |c| c as f32 * CHAR_W)
        + BODY_GAP
}

/// A block's box: wide enough for its label and port names, one row per
/// port (or per row of its body, when that is more); a headed block adds
/// its header band, a bare one (an operator) is its port rows alone, so
/// its height follows the larger side's count.
fn size(n: &Node, body: Body) -> (f32, f32) {
    let (label, ins, outs) = (&n.label, &n.ins, &n.outs);
    let port_chars =
        ins.iter().map(String::len).max().unwrap_or(0) + outs.iter().map(String::len).max().unwrap_or(0);
    let chars = if n.kind.headed() {
        label.chars().count().max(port_chars + 2)
    } else {
        // A bare block's label shares its row with the pin names: room for
        // both, so `IN1` never prints over `LIMIT`.
        label.chars().count() + if port_chars > 0 { port_chars + 3 } else { 0 }
    } as f32;
    let rows = ins.len().max(outs.len()).max(body.rows).max(1) as f32;
    let h = if n.kind.headed() {
        HEADER + rows * PORT_ROW + 3.0
    } else {
        rows * PORT_ROW + 2.0 * BARE_PAD
    };
    let mut w = (chars * CHAR_W + 14.0).max(56.0);
    if matches!(n.kind, crate::model::NodeKind::Read { .. }) {
        // An input carries its control or value over the body: `name FALSE`
        // as a switch, a number of a few digits. Room for both, so the text
        // is not cut at the fit zoom.
        w = w
            .max((label.chars().count() + 6) as f32 * 5.0 + 14.0)
            .max(8.0 * CHAR_W + 14.0);
    }
    if body.rows > 0 {
        w = w.max(names_w(ins) + body.chars as f32 * CHAR_W + 2.0 * BODY_GAP + names_w(outs));
    }
    (w, h)
}

/// Row `k` of the body of fold block `n` (laid out with [`layout_with`]):
/// level with pin row `k`, between the input names and the output names.
#[must_use]
pub fn body_row(n: &Node, k: usize) -> Rect {
    let (left, right) = (names_w(&n.ins), names_w(&n.outs));
    let mid = port_y(&n.rect, n.kind.headed(), k);
    Rect {
        x: n.rect.x + left,
        y: mid - PORT_ROW / 2.0 + 1.0,
        w: (n.rect.w - left - right).max(0.0),
        h: PORT_ROW - 2.0,
    }
}

/// Cell `j` of `of` in row `k` of the body of fold block `n`: the row
/// ([`body_row`]) shared out evenly, a hair of gap between neighbours.
#[must_use]
pub fn body_cell(n: &Node, k: usize, j: usize, of: usize) -> Rect {
    let row = body_row(n, k);
    let of = of.max(1);
    let w = row.w / of as f32;
    Rect {
        x: row.x + w * j as f32,
        y: row.y,
        w: (w - 2.0).max(0.0),
        h: row.h,
    }
}

/// Lays out every node and region of `d` in place.
pub fn layout(d: &mut Diagram) {
    layout_with(d, &|_| Body::default());
}

/// [`layout`], with the body each block carries asked of `body`.
pub fn layout_with(d: &mut Diagram, body: &dyn Fn(&Node) -> Body) {
    for n in &mut d.nodes {
        let (w, h) = size(n, body(n));
        n.rect = Rect { x: 0.0, y: 0.0, w, h };
    }
    let mut srcs = vec![Vec::new(); d.nodes.len()];
    for w in &d.wires {
        srcs[w.to.0 as usize].push(w.from);
    }
    let mut l = Layout {
        srcs,
        d,
        placed: HashSet::new(),
        order: Vec::new(),
        touched: Vec::new(),
    };
    let top = l.d.top.clone();
    let (w, h) = l.block(&top, 0.0, 0.0);
    d.size = (w, h);
}

/// The nodes inside region `r`, nested regions' too: what moves with it.
#[must_use]
pub fn inside(d: &Diagram, r: RegionId) -> Vec<NodeId> {
    let within = |mut at: Option<RegionId>| {
        while let Some(q) = at {
            if q == r {
                return true;
            }
            at = d.region(q).parent;
        }
        false
    };
    d.nodes
        .iter()
        .filter(|n| within(n.region))
        .map(|n| n.id)
        .collect()
}

/// Each region's box around what is in it, after nodes moved (the inner
/// regions first), and the diagram's size around everything. On a fresh
/// layout it changes nothing.
pub fn refit(d: &mut Diagram) {
    let depth = |d: &Diagram, r: &crate::model::Region| {
        let (mut k, mut at) = (0, r.parent);
        while let Some(q) = at {
            k += 1;
            at = d.region(q).parent;
        }
        k
    };
    let mut order: Vec<(usize, usize)> = d.regions.iter().map(|r| (depth(d, r), r.id.0 as usize)).collect();
    order.sort_unstable_by(|a, b| b.cmp(a));
    for (_, i) in order {
        let id = d.regions[i].id;
        let inner = d
            .nodes
            .iter()
            .filter(|n| n.region == Some(id))
            .map(|n| n.rect)
            .chain(d.regions.iter().filter(|q| q.parent == Some(id)).map(|q| q.rect));
        let Some((x0, y0, x1, y1)) = bounds(inner) else {
            continue;
        };
        let label_w = d.regions[i].label.chars().count() as f32 * CHAR_W + 2.0 * PAD;
        d.regions[i].rect = Rect {
            x: x0 - PAD,
            y: y0 - LABEL_H - TAG_H,
            w: (x1 - x0 + 2.0 * PAD).max(MIN_BOX_W).max(label_w),
            h: y1 - y0 + LABEL_H + TAG_H + PAD,
        };
    }
    let all = d
        .nodes
        .iter()
        .map(|n| n.rect)
        .chain(d.regions.iter().map(|r| r.rect));
    if let Some((_, _, x1, y1)) = bounds(all) {
        d.size = (x1.max(0.0), y1.max(0.0));
    }
}

fn bounds(rects: impl Iterator<Item = Rect>) -> Option<(f32, f32, f32, f32)> {
    rects.fold(None, |acc, r| {
        Some(match acc {
            None => (r.x, r.y, r.right(), r.bottom()),
            Some((a, b, c, e)) => (a.min(r.x), b.min(r.y), c.max(r.right()), e.max(r.bottom())),
        })
    })
}

struct Layout<'a> {
    /// Per node, the nodes its inputs come from (built once: a diagram's
    /// wires are not searched for each block).
    srcs: Vec<Vec<NodeId>>,
    d: &'a mut Diagram,
    placed: HashSet<NodeId>,
    /// Nodes in the order placed, so a statement can be moved as a whole.
    order: Vec<NodeId>,
    /// Regions in the order their box was set, likewise.
    touched: Vec<usize>,
}

impl Layout<'_> {
    /// Stacks statements from `(x0, y0)`; returns the block's size.
    fn block(&mut self, stmts: &[usize], x0: f32, y0: f32) -> (f32, f32) {
        let (mut x, mut y, mut row_h, mut w) = (x0, y0, 0.0f32, 0.0f32);
        for (k, &s) in stmts.iter().enumerate() {
            let (np, nr) = (self.order.len(), self.touched.len());
            let (sw, sh) = self.stmt(s, x, y);
            if k > 0 && x > x0 && x + sw > x0 + WRAP_W {
                // Past the row's end: this statement starts the next row.
                let (dx, dy) = (x0 - x, row_h + STMT_GAP);
                let moved: Vec<NodeId> = self.order[np..].to_vec();
                self.shift(&moved, dx, dy);
                for &r in &self.touched[nr..] {
                    let rect = &mut self.d.regions[r].rect;
                    rect.x += dx;
                    rect.y += dy;
                }
                y += row_h + STMT_GAP;
                x = x0;
                row_h = 0.0;
            }
            w = w.max(x + sw - x0);
            row_h = row_h.max(sh);
            x += sw + STMT_GAP_X;
        }
        (w, y + row_h - y0)
    }

    fn stmt(&mut self, s: usize, x0: f32, y0: f32) -> (f32, f32) {
        let st = self.d.stmts[s].clone();
        if st.arms.is_empty() {
            let (members, w, h) = self.group(&st.roots, st.id, st.region);
            self.shift(&members, x0, y0);
            return (w, h);
        }
        // Gates first, at the origin, to learn their sizes. What else the
        // statement ends in (the writes of a call made inside a condition, a
        // selector or a bound) goes with the gate whose blocks it reads.
        let gate_nodes: Vec<NodeId> = st
            .arms
            .iter()
            .filter_map(|&r| self.d.region(r).gate.map(|g| g.0))
            .collect();
        let mut loose: Vec<NodeId> = st
            .roots
            .iter()
            .copied()
            .filter(|n| !gate_nodes.contains(n))
            .collect();
        let mut plan: Vec<Option<Vec<NodeId>>> = Vec::new();
        let mut seen: Vec<NodeId> = Vec::new();
        for &r in &st.arms {
            plan.push(match self.d.region(r).gate {
                Some((n, _)) if !self.placed.contains(&n) && !seen.contains(&n) => {
                    seen.push(n);
                    let cone = self.cone(n, st.id, st.region);
                    let (mine, other): (Vec<NodeId>, Vec<NodeId>) = loose
                        .iter()
                        .partition(|&&w| self.srcs[w.0 as usize].iter().any(|i| cone.contains(i)));
                    loose = other;
                    let mut roots = vec![n];
                    roots.extend(mine);
                    Some(roots)
                }
                _ => None,
            });
        }
        if let Some(Some(roots)) = plan.iter_mut().find(|p| p.is_some()) {
            roots.append(&mut loose);
        }
        let mut gates: Vec<Option<(Vec<NodeId>, f32, f32)>> = Vec::new();
        for roots in plan {
            gates.push(roots.map(|roots| self.group(&roots, st.id, st.region)));
        }
        let gate_w = gates.iter().flatten().map(|g| g.1).fold(0.0f32, f32::max);
        let bx = if gate_w > 0.0 { x0 + gate_w + COL_GAP } else { x0 };
        let (mut y, mut w) = (y0, 0.0f32);
        for (k, (&r, gate)) in st.arms.iter().zip(gates).enumerate() {
            if k > 0 {
                y += ROW_GAP;
            }
            let body = self.d.region(r).body.clone();
            let (iw, ih) = self.block(&body, bx + PAD, y + LABEL_H + TAG_H);
            let label_w = self.d.region(r).label.chars().count() as f32 * CHAR_W + 2.0 * PAD;
            let rect = Rect {
                x: bx,
                y,
                w: (iw + 2.0 * PAD).max(MIN_BOX_W).max(label_w),
                h: LABEL_H + TAG_H + ih + PAD,
            };
            self.d.regions[r.0 as usize].rect = rect;
            self.touched.push(r.0 as usize);
            let mut band = rect.h;
            if let Some((members, gw, gh)) = gate {
                // Right-aligned against the box, level with its label.
                self.shift(&members, bx - COL_GAP - gw, y + 2.0);
                band = band.max(gh + 2.0);
            }
            w = w.max(rect.right() - x0);
            y += band;
        }
        (w, y - y0)
    }

    /// `n` and the blocks of statement `stmt` in `region` it reads from,
    /// directly or not.
    fn cone(
        &self,
        n: NodeId,
        stmt: helmsman_iec::trace::StmtId,
        region: Option<RegionId>,
    ) -> HashSet<NodeId> {
        let mut seen = HashSet::new();
        let mut stack = vec![n];
        while let Some(m) = stack.pop() {
            if !seen.insert(m) {
                continue;
            }
            for &from in &self.srcs[m.0 as usize] {
                let src = self.d.node(from);
                if src.stmt == stmt && src.region == region {
                    stack.push(from);
                }
            }
        }
        seen
    }

    /// The nodes of one statement part reachable backwards from `roots`
    /// without leaving statement `stmt` and region `region`, laid out with
    /// their top-left at the origin. Returns them and the group's size.
    fn group(
        &mut self,
        roots: &[NodeId],
        stmt: helmsman_iec::trace::StmtId,
        region: Option<RegionId>,
    ) -> (Vec<NodeId>, f32, f32) {
        // Members, by backward search.
        let mut members: Vec<NodeId> = Vec::new();
        let mut seen: HashSet<NodeId> = HashSet::new();
        let mut stack: Vec<NodeId> = roots.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if self.placed.contains(&n) || !seen.insert(n) {
                continue;
            }
            members.push(n);
            for w in self.d.inputs(n).collect::<Vec<_>>().into_iter().rev() {
                let src = self.d.node(w.from);
                if src.stmt == stmt && src.region == region {
                    stack.push(w.from);
                }
            }
        }
        members.sort_unstable();
        let is_member = |n: NodeId| members.binary_search(&n).is_ok();
        let preds = |d: &Diagram, n: NodeId| -> Vec<NodeId> {
            let mut p: Vec<NodeId> = d.inputs(n).map(|w| w.from).filter(|&f| is_member(f)).collect();
            p.dedup();
            p
        };
        // Columns: longest path from the group's sources. Ids are a
        // topological order (a producer is always created first).
        let mut col = vec![0usize; members.len()];
        for (i, &n) in members.iter().enumerate() {
            col[i] = preds(self.d, n)
                .iter()
                .filter_map(|p| members.binary_search(p).ok())
                .map(|j| col[j] + 1)
                .max()
                .unwrap_or(0);
        }
        // Statement ends sit in the last column.
        let last = col.iter().copied().max().unwrap_or(0);
        let feeds: HashSet<NodeId> = members.iter().flat_map(|&n| preds(self.d, n)).collect();
        for (i, n) in members.iter().enumerate() {
            if roots.contains(n) && !feeds.contains(n) && !preds(self.d, *n).is_empty() {
                col[i] = last;
            }
        }
        let cols = last + 1;
        let mut col_w = vec![0.0f32; cols];
        for (i, &n) in members.iter().enumerate() {
            col_w[col[i]] = col_w[col[i]].max(self.d.node(n).rect.w);
        }
        let mut col_x = vec![0.0f32; cols];
        for c in 1..cols {
            col_x[c] = col_x[c - 1] + col_w[c - 1] + COL_GAP;
        }
        // Rows: a tidy tree from the roots, leaves stacked in visit order,
        // each parent centred on its inputs, pushed down if its column is
        // taken there.
        let mut col_bottom = vec![0.0f32; cols];
        let mut cursor = 0.0f32;
        let mut done: HashSet<NodeId> = HashSet::new();
        let mut order: Vec<NodeId> = roots.iter().copied().filter(|n| is_member(*n)).collect();
        order.extend(members.iter().copied().filter(|n| !roots.contains(n)));
        for r in order {
            self.visit(r, &members, &col, &col_x, &mut col_bottom, &mut cursor, &mut done);
        }
        let w = col_x[cols - 1] + col_w[cols - 1];
        let h = members
            .iter()
            .map(|&n| self.d.node(n).rect.bottom())
            .fold(0.0f32, f32::max);
        for &n in &members {
            self.placed.insert(n);
            self.order.push(n);
        }
        (members, w, h)
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        n: NodeId,
        members: &[NodeId],
        col: &[usize],
        col_x: &[f32],
        col_bottom: &mut [f32],
        cursor: &mut f32,
        done: &mut HashSet<NodeId>,
    ) {
        let Ok(i) = members.binary_search(&n) else {
            return;
        };
        if !done.insert(n) {
            return;
        }
        let mut preds: Vec<NodeId> = self
            .d
            .inputs(n)
            .map(|w| w.from)
            .filter(|f| members.binary_search(f).is_ok())
            .collect();
        preds.dedup();
        for &p in &preds {
            self.visit(p, members, col, col_x, col_bottom, cursor, done);
        }
        let c = col[i];
        let h = self.d.node(n).rect.h;
        let want = if preds.is_empty() {
            *cursor
        } else {
            let centres: f32 = preds
                .iter()
                .map(|&p| {
                    let r = self.d.node(p).rect;
                    r.y + r.h / 2.0
                })
                .sum();
            centres / preds.len() as f32 - h / 2.0
        };
        let y = want.max(col_bottom[c]).max(0.0);
        col_bottom[c] = y + h + ROW_GAP;
        *cursor = cursor.max(y + h + ROW_GAP);
        let r = &mut self.d.nodes[n.0 as usize].rect;
        r.x = col_x[c];
        r.y = y;
    }

    fn shift(&mut self, members: &[NodeId], dx: f32, dy: f32) {
        for &n in members {
            let r = &mut self.d.nodes[n.0 as usize].rect;
            r.x += dx;
            r.y += dy;
        }
    }
}

/// Where input `k` of a node with box `r` meets its left edge.
#[must_use]
pub fn in_port(n: &Node, k: usize) -> (f32, f32) {
    in_port_at(&n.rect, n.kind.headed(), k)
}

/// [`in_port`] for a box `r` drawn for a node elsewhere (a ghost of a
/// removed block): `headed` as its kind says.
#[must_use]
pub fn in_port_at(r: &Rect, headed: bool, k: usize) -> (f32, f32) {
    (r.x, port_y(r, headed, k))
}

/// Where output `k` of a node with box `r` meets its right edge.
#[must_use]
pub fn out_port(n: &Node, k: usize) -> (f32, f32) {
    out_port_at(&n.rect, n.kind.headed(), k)
}

/// [`out_port`] for a box `r` drawn for a node elsewhere.
#[must_use]
pub fn out_port_at(r: &Rect, headed: bool, k: usize) -> (f32, f32) {
    (r.right(), port_y(r, headed, k))
}

fn port_y(r: &Rect, headed: bool, k: usize) -> f32 {
    let top = if headed { HEADER + 2.0 } else { BARE_PAD };
    r.y + top + PORT_ROW * (k as f32 + 0.5)
}
