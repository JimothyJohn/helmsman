//! Find on the diagram (Ctrl F over it, or the magnifier in its corner;
//! Nick, 2026-12-14: "a search feature that allows the user to find
//! instances of a node/variable/IO point whatever on the canvas like you
//! can do with the Find and Replace feature on the code ... quickly jump
//! to points of interest, when highlighted it will show parent and
//! children connections like when you click on them now").
//!
//! What it finds is names, as the diagram draws them: a variable or I/O
//! point (each block that reads or writes it) and a function block
//! instance. Not a block's type, a literal or a comment. Each place a
//! matching name is drawn is one match, in reading order (a statement at
//! a time as the layout lays them out, left to right within one). Only
//! the diagram on screen is searched.
//!
//! The current match is picked by the very path a click on its block
//! takes ([`Viewer::pick_found`]), so what it lights is what a click
//! lights; the view eases over to it as a `,` or `.` jump does. The other
//! matches wear an outline in the theme's find colour.

use eframe::egui::{self, CornerRadius, Key, Pos2, Rect, RichText, Stroke, StrokeKind, Vec2};
use helmsman_diagram::{NodeId, NodeKind};
use helmsman_iec::ast::Section;

use super::{CORNER_GAP, GLYPH_BAND, Pick, TAP, Viewer};
use crate::find::Find;
use crate::theme::Theme;
use crate::tips::Tip;

/// The rows the list under the box shows before it scrolls.
const LIST_ROWS: f32 = 5.0;

/// The find box's state: what is looked for and which match is current.
#[derive(Clone, Debug)]
pub(super) struct Search {
    /// The query and the whole-words toggle, with the code Find's rules.
    find: Find,
    /// The current match, an index into the matches.
    current: usize,
    /// Matches to move by when next drawn.
    step: isize,
    /// The box takes the keyboard when next drawn.
    focus: bool,
    /// The current match is to be picked and framed when next drawn.
    reveal: bool,
}

impl Search {
    fn new() -> Self {
        let mut find = Find::default();
        // Anywhere in a name unless the toggle says whole words: `mot`
        // finds `motor`, which is what a quick jump to a name wants.
        find.whole = Some(false);
        Self {
            find,
            current: 0,
            step: 0,
            focus: true,
            reveal: false,
        }
    }
}

/// One place a matching name is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Match {
    /// The block as drawn that holds it (a fold when it is in one).
    pub shown: NodeId,
    /// The name.
    pub name: String,
    /// What it is: input, output, variable or block instance.
    pub what: &'static str,
}

/// The name a block draws, the part of it the find reads.
fn drawn_name(kind: &NodeKind) -> Option<&str> {
    match kind {
        NodeKind::Read { path } | NodeKind::Write { path } | NodeKind::Access { path } => Some(path),
        NodeKind::Fb { instance, .. } => Some(instance),
        NodeKind::For { var } => Some(var),
        _ => None,
    }
}

/// The id of the main diagram's find box text field. A viewer asks for
/// its own ([`Viewer::find_text_id`]); this is salt 0, the main one.
#[must_use]
pub fn find_box_id() -> egui::Id {
    egui::Id::NULL.with("diagram find box")
}

impl Viewer {
    /// Ctrl F over the diagram, or the magnifier: the find box opens, or
    /// takes the keyboard again.
    pub fn open_find(&mut self) {
        if self.find_off {
            return;
        }
        match &mut self.search {
            Some(s) => s.focus = true,
            None => self.search = Some(Search::new()),
        }
    }

    /// The id of this viewer's find box text field: what a Ctrl F routes
    /// by. Plain for the main diagram, salted for any other on screen.
    #[must_use]
    pub fn find_text_id(&self) -> egui::Id {
        match self.find_salt {
            0 => find_box_id(),
            k => egui::Id::NULL.with(("diagram find box", k)),
        }
    }

    /// Whether this viewer's find box has the keyboard.
    #[must_use]
    pub fn find_focused(&self, ctx: &egui::Context) -> bool {
        self.search.is_some() && ctx.memory(egui::Memory::focused) == Some(self.find_text_id())
    }

    /// Moves the current match by `by` when next drawn (Ctrl G, Ctrl
    /// Shift G while the find box has the keyboard).
    pub fn step_find(&mut self, by: isize) {
        if let Some(s) = &mut self.search {
            s.step += by;
            s.reveal = true;
        }
    }

    /// Where the find button sits: left of the corner controls `at`.
    #[allow(clippy::unused_self)]
    pub(super) fn find_button_rect(&self, at: Rect) -> Rect {
        if self.find_off {
            // No button: a rect inside the controls, adding nothing.
            return Rect::from_min_size(at.min, Vec2::ZERO);
        }
        Rect::from_min_size(
            Pos2::new(at.left() - CORNER_GAP - TAP, at.top()),
            Vec2::splat(TAP),
        )
    }

    /// The magnifier beside the corner controls `at`: opens the box, or
    /// shuts it.
    pub(super) fn find_button(&mut self, ui: &mut egui::Ui, at: Rect) {
        if self.find_off {
            return;
        }
        let place = self.find_button_rect(at);
        let mut cell = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(place)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let r = crate::glyphs::button_sized(
            &mut cell,
            crate::glyphs::Icon::Find,
            TAP,
            true,
            self.search.is_some(),
            "Find a name on the diagram (Ctrl F)",
        );
        self.find_hits
            .push(("diagram find magnifier".to_string(), r.rect));
        if r.clicked() {
            if self.search.is_some() {
                self.search = None;
            } else {
                self.open_find();
            }
        }
    }

    /// Every place a name the box matches is drawn on the diagram shown,
    /// in reading order. Nothing for an empty query or a closed box.
    pub(crate) fn find_matches(&self) -> Vec<Match> {
        let Some(s) = &self.search else {
            return Vec::new();
        };
        if s.find.query.is_empty() {
            return Vec::new();
        }
        // What the matches depend on: the query, the toggle, the scope,
        // the source and the blocks as drawn (folds included). The same
        // key gives the last frame's matches.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.find.query.hash(&mut h);
            s.find.whole_words().hash(&mut h);
            self.scope.hash(&mut h);
            self.src.hash(&mut h);
            for sn in &self.shown().nodes {
                (sn.id.0, sn.stmt.0, sn.rect.x.to_bits(), sn.rect.y.to_bits()).hash(&mut h);
            }
            h.finish()
        };
        if let Some((k, m)) = &*self.find_cache.borrow()
            && *k == key
        {
            return m.clone();
        }
        let found = self.find_matches_uncached(s);
        *self.find_cache.borrow_mut() = Some((key, found.clone()));
        found
    }

    /// [`Self::find_matches`] without the cache.
    fn find_matches_uncached(&self, s: &Search) -> Vec<Match> {
        let d = self.diagram();
        let vars = self.module.pous.get(self.scopes[self.scope].pou).map(|p| &p.vars);
        let written: std::collections::HashSet<String> = d
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Write { path } => path.split(['.', '[']).next().map(str::to_ascii_uppercase),
                _ => None,
            })
            .collect();
        let mut out: Vec<((u32, f32, f32), Match)> = Vec::new();
        for sn in &self.shown().nodes {
            // A fold stands for the blocks inside it: its first matching
            // one names it.
            let hit = self.members(sn.id).into_iter().find_map(|m| {
                let n = d.nodes.get(m.0 as usize)?;
                let name = drawn_name(&n.kind)?;
                (!s.find.all(name).is_empty()).then_some((n, name))
            });
            let Some((n, name)) = hit else { continue };
            let what = match &n.kind {
                NodeKind::Fb { .. } => "block instance",
                NodeKind::For { .. } => "variable",
                _ => {
                    let head = name.split(['.', '[']).next().unwrap_or(name);
                    let upper = head.to_ascii_uppercase();
                    if let Some(c) = head.strip_prefix('%') {
                        if c.starts_with(['Q', 'q']) {
                            "output"
                        } else {
                            "input"
                        }
                    } else {
                        match vars.and_then(|v| v.get(&upper)) {
                            Some(v) if v.fb.is_some() => "block instance",
                            Some(v) if v.section == Section::Input => "input",
                            Some(v) if v.section == Section::Output => "output",
                            Some(v) if v.located => {
                                if written.contains(&upper) {
                                    "output"
                                } else {
                                    "input"
                                }
                            }
                            _ => "variable",
                        }
                    }
                }
            };
            out.push((
                (sn.stmt.0, sn.rect.x, sn.rect.y),
                Match {
                    shown: sn.id,
                    name: name.to_string(),
                    what,
                },
            ));
        }
        out.sort_by(|(a, _), (b, _)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.total_cmp(&b.2)));
        out.into_iter().map(|(_, m)| m).collect()
    }

    /// Picks block `n` as drawn as a plain click on it does: it alone is
    /// selected and picked, and what it is "on because" of lights.
    pub(crate) fn pick_found(&mut self, n: NodeId) {
        let members = self.members(n);
        self.select(members, false);
        self.pick = self.pick_of(n).map(Pick::Node);
        self.settle_pick();
    }

    /// The find box over the diagram in `area`, and the matches it holds
    /// this frame. A step, a typed query or a click on a row picks the
    /// current match and starts the view easing over to it.
    pub(super) fn find_ui(&mut self, ui: &mut egui::Ui, area: Rect, now: f64) -> Vec<Match> {
        self.find_hits.clear();
        if self.find_off {
            self.search = None;
            return Vec::new();
        }
        if self.search.is_none() {
            return Vec::new();
        }
        let matches = self.find_matches();
        let n = matches.len();
        let Some(mut s) = self.search.take() else {
            return Vec::new();
        };
        let mut close = false;
        let mut changed = false;
        // A row clicked, or a button: the box takes the keyboard back, so
        // Enter steps and does not press the button that was clicked.
        let mut refocus = false;
        let width = (area.width() - 16.0).clamp(160.0, 380.0);
        let at = Pos2::new(
            (area.right() - width - 8.0).max(area.left() + 4.0),
            area.top() + GLYPH_BAND + 4.0,
        );
        let mut hits: Vec<(String, Rect)> = Vec::new();
        let text_id = self.find_text_id();
        s.current = s.current.min(n.saturating_sub(1));
        let current_before = s.current;
        let shown = egui::Area::new(match self.find_salt {
            0 => egui::Id::NULL.with("diagram find"),
            k => egui::Id::NULL.with(("diagram find", k)),
        })
            .order(egui::Order::Foreground)
            .fixed_pos(at)
            .constrain_to(area)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(width - 16.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let field = (ui.available_width() - 2.0 * ui.spacing().button_padding.x - 8.0).max(60.0);
                    let r = ui
                        .add(
                            egui::TextEdit::singleline(&mut s.find.query)
                                .id(text_id)
                                .hint_text("find a name")
                                .desired_width(field),
                        )
                        .tip("Finds a variable, input, output or block instance by name, whatever the case. Enter: next; Shift Enter: previous; Esc closes.");
                    hits.push(("diagram find box".to_string(), r.rect));
                    if std::mem::take(&mut s.focus) {
                        r.request_focus();
                    }
                    if r.changed() {
                        changed = true;
                    }
                    if r.lost_focus() {
                        let (enter, shift, esc) =
                            ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
                        if esc {
                            close = true;
                        } else if enter {
                            s.step += if shift { -1 } else { 1 };
                            refocus = true;
                        }
                    } else if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                    let count = match n {
                        0 if s.find.query.is_empty() => String::new(),
                        0 => "No matches".to_string(),
                        n => format!("{} of {n}", current_before + 1),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(count).monospace())
                            .tip("Which match is current, of how many.");
                        let prev = ui
                            .add_enabled(n > 0, egui::Button::new("▲"))
                            .tip("The previous match (Shift Enter).");
                        hits.push(("diagram find previous".to_string(), prev.rect));
                        if prev.clicked() {
                            s.step -= 1;
                            refocus = true;
                        }
                        let next = ui
                            .add_enabled(n > 0, egui::Button::new("▼"))
                            .tip("The next match (Enter).");
                        hits.push(("diagram find next".to_string(), next.rect));
                        if next.clicked() {
                            s.step += 1;
                            refocus = true;
                        }
                        let whole = s.find.whole_words();
                        let w = ui
                            .add(egui::Button::new(RichText::new("ab").underline()).selected(whole))
                            .tip("Whole words only");
                        hits.push(("diagram find whole".to_string(), w.rect));
                        if w.clicked() {
                            s.find.whole = Some(!whole);
                            changed = true;
                            refocus = true;
                        }
                        let x = ui.button("✕").tip("Closes the find box (Esc). The current match stays selected.");
                        hits.push(("diagram find close".to_string(), x.rect));
                        if x.clicked() {
                            close = true;
                        }
                    });
                    if n > 0 {
                        #[allow(clippy::cast_precision_loss)]
                        let shown_rows = (n as f32).min(LIST_ROWS);
                        // A row as tall as the button makes it, and its gap.
                        let row_h = ui
                            .spacing()
                            .interact_size
                            .y
                            .max(ui.text_style_height(&egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.y)
                            + ui.spacing().item_spacing.y;
                        egui::ScrollArea::vertical()
                            .id_salt("diagram find list")
                            .max_height(row_h * LIST_ROWS)
                            .min_scrolled_height(row_h * shown_rows)
                            .auto_shrink([false, true])
                            .show_rows(ui, row_h - ui.spacing().item_spacing.y, n, |ui, range| {
                                for k in range {
                                    let m = &matches[k];
                                    // The kind stays whole at the right; a
                                    // long name is what is cut.
                                    let row = ui
                                        .with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                                            ui.add(
                                                egui::Button::selectable(k == current_before, m.name.as_str())
                                                    .right_text(RichText::new(m.what).weak())
                                                    .truncate(),
                                            )
                                            .tip(format!("{}: goes to this {} on the diagram.", m.name, m.what))
                                        })
                                        .inner;
                                    hits.push((format!("diagram find row {k}"), row.rect));
                                    if row.clicked() {
                                        s.current = k;
                                        s.reveal = true;
                                        refocus = true;
                                    }
                                }
                            });
                    }
                });
            });
        hits.push(("diagram find".to_string(), shown.response.rect));
        self.find_hits.extend(hits);
        if refocus {
            ui.ctx().memory_mut(|m| m.request_focus(text_id));
        }
        if close {
            // The current match stays picked and selected: it was when
            // it was moved to.
            return matches;
        }
        self.search = Some(s);
        // A typed query or the toggle changed what matches: the matches
        // are of the new query, and the first is current.
        let matches = if changed { self.find_matches() } else { matches };
        let n = matches.len();
        let Some(s) = self.search.as_mut() else {
            return matches;
        };
        if changed {
            s.current = 0;
            s.reveal = true;
        }
        if n > 0 && s.step != 0 {
            #[allow(clippy::cast_possible_wrap, clippy::cast_sign_loss)]
            {
                s.current = (s.current as isize + s.step).rem_euclid(n as isize) as usize;
            }
            s.reveal = true;
        }
        s.step = 0;
        let go = std::mem::take(&mut s.reveal);
        let current = (n > 0).then(|| s.current.min(n - 1));
        // A query with no match moves nothing.
        if go && let Some(m) = current.and_then(|k| matches.get(k)) {
            self.pick_found(m.shown);
            let rect = self.shown().node(m.shown).rect;
            self.frame_rect(&rect, area, now);
            ui.ctx().request_repaint();
        }
        matches
    }

    /// The matches but the one picked, outlined in the find colour.
    pub(super) fn find_marks(
        &self,
        painter: &egui::Painter,
        t: &Theme,
        cam: super::Cam,
        area: Rect,
        found: &[Match],
    ) {
        if self.search.is_none() {
            return;
        }
        let z = cam.zoom;
        for m in found {
            if self.pick.is_some() && self.pick == self.pick_of(m.shown).map(Pick::Node) {
                continue;
            }
            let r = cam.rect(&self.shown().node(m.shown).rect);
            if !area.intersects(r) {
                continue;
            }
            painter.rect_stroke(
                r.expand(3.0 * z),
                CornerRadius::same(6),
                Stroke::new(2.0 * z.max(0.6), t.find.gamma_multiply(0.7)),
                StrokeKind::Outside,
            );
        }
    }
}
