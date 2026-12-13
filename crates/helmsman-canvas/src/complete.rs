//! Names as you type (Nick, 2026-12-13): the word before the cursor, once
//! it is two characters long, is looked for inside the names of the open
//! project, anywhere in them and not only at their start, and the ones
//! that hold it show in a list beside the caret (over it in the Describe
//! box, under it in the editor) while the word is typed. Tab takes the
//! highlighted one (so does a click on a row), Up and Down move, Esc closes
//! it; Enter keeps its own meaning and only closes the list.
//! It serves two fields: the Describe tab's instruction box and the Code
//! tab's editor.
//!
//! The first half is plain text and data ([`word_at`], [`matching`],
//! [`replace`], [`names_of_source`]), tested natively. The second half
//! ([`before`], [`after`]) is the egui side: [`before`] runs ahead of the
//! text field and takes the keys the list owns, so the field never sees
//! them (no indent); [`after`] runs on the field's
//! output and draws the list on a layer above the panels, so a side panel
//! never grows for it.

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use eframe::egui::{
    self, Align2, Event, Id, Key, Order, Rect, Sense, TextBuffer, text::CCursor, text::CCursorRange,
    text::CharIndex, text_edit::TextEditOutput,
};
use helmsman_iec::ast::{self, Pou, PouKind, Section, TypeDef, TypeRef, VarDecl};

use crate::tips::Tip;

/// Fewest characters of a word before names are offered.
pub const MIN_CHARS: usize = 2;
/// Most rows in the list.
pub const MAX_ROWS: usize = 8;
/// Widest the list is drawn, points.
const MAX_WIDTH: f32 = 460.0;

/// One name the engineer may mean, with what it is, for the dimmer half
/// of its row (`BOOL input`, `TON`, `program`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub name: String,
    pub kind: String,
}

impl Name {
    #[must_use]
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
        }
    }
}

/// The word being typed: the identifier characters just before the
/// cursor, and where they are (character indexes, `start..end`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

const fn ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The word before `cursor` (a character index into `text`): `None` when
/// the character before it is not an identifier character, when the word
/// is shorter than [`MIN_CHARS`] or is only digits.
#[must_use]
pub fn word_at(text: &str, cursor: usize) -> Option<Word> {
    let before: Vec<char> = text.chars().take(cursor).collect();
    if before.len() < cursor {
        return None;
    }
    let len = before.iter().rev().take_while(|c| ident(**c)).count();
    if len < MIN_CHARS {
        return None;
    }
    let chars = &before[before.len() - len..];
    if chars.iter().all(char::is_ascii_digit) {
        return None;
    }
    Some(Word {
        start: cursor - len,
        end: cursor,
        text: chars.iter().collect(),
    })
}

/// The names that hold `word` as a case-insensitive substring, best
/// first: the word itself (any case), then those that start with it,
/// then the rest; shorter before longer, then alphabetical. At most
/// [`MAX_ROWS`]. Nothing when the only match is the word as typed: there
/// is nothing left to choose.
#[must_use]
pub fn matching(word: &str, names: &[Name]) -> Vec<Name> {
    let w = word.to_lowercase();
    if w.is_empty() {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let mut hits: Vec<(u8, &Name)> = names
        .iter()
        .filter(|n| seen.insert(n.name.to_lowercase()))
        .filter_map(|n| {
            let l = n.name.to_lowercase();
            let rank = if l == w {
                0
            } else if l.starts_with(&w) {
                1
            } else if l.contains(&w) {
                2
            } else {
                return None;
            };
            Some((rank, n))
        })
        .collect();
    hits.sort_by(|(ra, a), (rb, b)| {
        ra.cmp(rb)
            .then_with(|| a.name.chars().count().cmp(&b.name.chars().count()))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    if let [(_, only)] = hits.as_slice()
        && only.name == word
    {
        return Vec::new();
    }
    hits.into_iter().take(MAX_ROWS).map(|(_, n)| n.clone()).collect()
}

/// `text` with the word replaced by `name`, and the caret's character
/// index after it.
#[must_use]
pub fn replace(text: &str, word: &Word, name: &str) -> (String, usize) {
    let mut out: String = text.chars().take(word.start).collect();
    out.push_str(name);
    out.extend(text.chars().skip(word.end));
    (out, word.start + name.chars().count())
}

fn type_name(t: &TypeRef) -> String {
    match t {
        TypeRef::Named(n, _) => n.clone(),
        TypeRef::Array { elem, .. } => format!("ARRAY OF {}", type_name(elem)),
        TypeRef::Str(n, _) => format!("STRING[{n}]"),
    }
}

fn var_kind(v: &VarDecl) -> String {
    let ty = type_name(&v.ty);
    let how = match v.section {
        Section::Input => "input",
        Section::Output => "output",
        Section::InOut => "in/out",
        Section::External => "global",
        Section::Var | Section::Temp if v.constant => "constant",
        Section::Var | Section::Temp => "",
    };
    if how.is_empty() { ty } else { format!("{ty} {how}") }
}

fn pou_names(p: &Pou, out: &mut Vec<Name>) {
    let kind = match &p.kind {
        PouKind::Program => "program",
        PouKind::Function(_) => "function",
        PouKind::FunctionBlock => "function block",
    };
    out.push(Name::new(&p.name, kind));
    out.extend(p.vars.iter().map(|v| Name::new(&v.name, var_kind(v))));
}

/// What the program in `src` declares: its POUs, their variables with
/// their types, the globals, the types and the values of an enumeration.
/// `None` when it does not parse (mid-edit). The standard function blocks
/// are not listed: they are not the project's.
#[must_use]
pub fn names_of_source(src: &str) -> Option<Vec<Name>> {
    let unit = ast::parse(src).ok()?;
    let mut out = Vec::new();
    for t in &unit.types {
        match &t.def {
            TypeDef::Enum(values) => {
                out.push(Name::new(&t.name, "type"));
                out.extend(
                    values
                        .iter()
                        .map(|(v, _, _)| Name::new(v, format!("{} value", t.name))),
                );
            }
            TypeDef::Struct(_) | TypeDef::Alias(..) => out.push(Name::new(&t.name, "type")),
        }
    }
    out.extend(
        unit.globals
            .iter()
            .map(|v| Name::new(&v.name, format!("{} global", type_name(&v.ty)))),
    );
    for p in &unit.pous {
        pou_names(p, &mut out);
    }
    // The parser holds names in capitals: offer each as the source spells it.
    let spelled = spellings(src);
    for n in &mut out {
        if let Some(s) = spelled.get(&n.name.to_ascii_lowercase()) {
            n.name.clone_from(s);
        }
    }
    Some(out)
}

/// Every identifier in `src` by its lower-case form, as first spelled
/// outside comments and strings: one pass, for any number of names.
#[must_use]
pub fn spellings(src: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let b = src.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let rest = &src[i..];
        if rest.starts_with("(*") {
            i += rest.find("*)").map_or(rest.len(), |e| e + 2);
        } else if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if b[i] == b'\'' || b[i] == b'"' {
            let q = b[i];
            i += 1 + src[i + 1..]
                .bytes()
                .position(|c| c == q)
                .map_or(src.len() - i - 1, |e| e + 1);
        } else if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let n = rest
                .bytes()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                .count();
            out.entry(rest[..n].to_ascii_lowercase())
                .or_insert_with(|| rest[..n].to_string());
            i += n;
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// The names of a project's files, `(file name, text)`. A file that does
/// not parse (it is being typed in) keeps the names it had when it last
/// did, so the list does not blink out between keystrokes. The result of
/// each file is kept by the hash of its text: a frame that changed
/// nothing parses nothing.
pub fn names_of_files<'a>(
    ctx: &egui::Context,
    files: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<Name> {
    let mut out = Vec::new();
    for (file, text) in files {
        let key = Id::unique(("complete-names-of", file));
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        let hash = h.finish();
        let kept: Option<(u64, Arc<Vec<Name>>)> = ctx.data(|d| d.get_temp(key));
        let names = match kept {
            Some((was, names)) if was == hash => names,
            old => {
                let names = names_of_source(text)
                    .map_or_else(|| old.map_or_else(|| Arc::new(Vec::new()), |(_, n)| n), Arc::new);
                ctx.data_mut(|d| d.insert_temp(key, (hash, names.clone())));
                names
            }
        };
        out.extend(names.iter().cloned());
    }
    out
}

/// Which side of the caret's line the list prefers. It goes to the other
/// when there is no room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Under the line, as a menu drops.
    Below,
    /// Over the line: for a field whose buttons sit just under it, which a
    /// list under the line would cover (a press meant for Send would take
    /// a name).
    Above,
}

/// What the list remembers of one field between frames.
#[derive(Clone, Debug, Default)]
struct Mem {
    /// The list as last drawn: the word and its rows.
    open: Option<(Word, Vec<Name>)>,
    /// The highlighted row.
    picked: usize,
    /// Esc, or a name just taken: no list for this word, here.
    dismissed: Option<(usize, String)>,
    /// Where the list was drawn.
    rect: Option<Rect>,
    /// A click on a row took a name: the field keeps the keyboard through
    /// the release of that click, which would drop it.
    refocus: bool,
}

fn mem_key(id: Id) -> Id {
    id.with("complete")
}

fn flag_key() -> Id {
    Id::unique("complete-open-field")
}

/// The field whose list is open as of the last frame, if one is (the
/// tests' handle on it).
#[cfg(test)]
#[must_use]
pub fn open_field(ctx: &egui::Context) -> Option<Id> {
    ctx.data(|d| d.get_temp::<Option<Id>>(flag_key())).flatten()
}

/// Takes, from this frame's input, a key without modifiers: whether it
/// was pressed.
fn take_key(ui: &egui::Ui, key: Key) -> bool {
    ui.input_mut(|i| {
        let before = i.events.len();
        i.events.retain(|e| {
            !matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none())
        });
        i.events.len() != before
    })
}

fn pressed(ui: &egui::Ui, key: Key) -> bool {
    ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, Event::Key { key: k, pressed: true, modifiers, .. } if *k == key && modifiers.is_none())
        })
    })
}

/// Keeps the keyboard in the field while `mem.refocus` holds, until the
/// pointer's click is over.
fn keep_focus(ui: &egui::Ui, id: Id, mem: &mut Mem) {
    if mem.refocus {
        ui.ctx().memory_mut(|m| m.request_focus(id));
        if !ui.input(|i| i.pointer.any_down() || i.pointer.any_click()) {
            mem.refocus = false;
        }
    }
}

fn set_caret(ctx: &egui::Context, id: Id, at: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default(); // tip: exempt, the caret, no control
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(CharIndex(at)))));
    state.store(ctx, id);
}

fn take(ctx: &egui::Context, id: Id, text: &mut dyn TextBuffer, word: &Word, name: &str, mem: &mut Mem) {
    let (new, caret) = replace(text.as_str(), word, name);
    text.replace_with(&new);
    set_caret(ctx, id, caret);
    mem.open = None;
    mem.picked = 0;
    mem.dismissed = Some((word.start, name.to_string()));
}

/// Ahead of the text field `id`: while its list is open and the field has
/// the keyboard, the keys the list owns are taken out of the input, so
/// the field never sees them. Up and Down move the highlight, Esc closes
/// the list (the field keeps the keyboard), Tab takes the highlighted
/// name. Enter is never taken: it reaches the field as it always did and
/// closes the list. Keys with a modifier are never taken. With the list
/// closed, nothing is touched. Says whether it took a name: the text
/// changed outside the field, which the caller marks as an edit.
pub fn before(ui: &egui::Ui, id: Id, text: &mut dyn TextBuffer) -> bool {
    let ctx = ui.ctx();
    if !text.is_mutable() {
        return false;
    }
    let Some(mut mem) = ctx.data(|d| d.get_temp::<Mem>(mem_key(id))) else {
        return false;
    };
    keep_focus(ui, id, &mut mem);
    let Some((word, rows)) = mem.open.clone() else {
        ctx.data_mut(|d| d.insert_temp(mem_key(id), mem));
        return false;
    };
    // The text moved under the list (another writer): it is stale.
    let now: String = text
        .as_str()
        .chars()
        .skip(word.start)
        .take(word.end - word.start)
        .collect();
    // egui drops the keyboard on Escape before this runs.
    let held = ui.memory(|m| m.has_focus(id)) || pressed(ui, Key::Escape);
    if !held || now != word.text {
        mem.open = None;
        ctx.data_mut(|d| d.insert_temp(mem_key(id), mem));
        return false;
    }
    let last = rows.len().saturating_sub(1);
    mem.picked = mem.picked.min(last);
    let mut took = false;
    if take_key(ui, Key::ArrowDown) {
        mem.picked = if mem.picked >= last { 0 } else { mem.picked + 1 };
    }
    if take_key(ui, Key::ArrowUp) {
        mem.picked = if mem.picked == 0 { last } else { mem.picked - 1 };
    }
    if take_key(ui, Key::Escape) {
        // egui drops the keyboard on Escape before this runs: the field
        // keeps it, the list is what closes.
        ctx.memory_mut(|m| m.request_focus(id));
        mem.dismissed = Some((word.start, word.text.clone()));
        mem.open = None;
    } else if take_key(ui, Key::Tab) {
        let name = rows[mem.picked].name.clone();
        take(ctx, id, text, &word, &name, &mut mem);
        took = true;
    } else if pressed(ui, Key::Enter) {
        // Enter is never the list's: it does what it does without one,
        // and the list closes.
        mem.dismissed = Some((word.start, word.text.clone()));
        mem.open = None;
    }
    ctx.data_mut(|d| d.insert_temp(mem_key(id), mem));
    took
}

/// After the text field `id` showed, `out` its output: works out the word
/// at the cursor, and draws the list beside the caret on a layer above
/// the panels. The list opens only on a frame the text changed (typing),
/// and stays while the same word is typed on; a caret moved by an arrow
/// or a click opens nothing. No list with the caret inside a name (an
/// identifier character after it: taking a name there would leave half a
/// word) or in a read-only field. A click on a row takes it and keeps the
/// keyboard in the field. Says whether a name was taken, as [`before`].
pub fn after(
    ui: &egui::Ui,
    id: Id,
    out: &TextEditOutput,
    text: &mut dyn TextBuffer,
    names: &[Name],
    side: Side,
) -> bool {
    let ctx = ui.ctx();
    let mut mem = ctx.data(|d| d.get_temp::<Mem>(mem_key(id))).unwrap_or_default();
    keep_focus(ui, id, &mut mem);
    // A press on the list takes the keyboard from the field for a frame:
    // the list stays up for it.
    let over = mem
        .rect
        .zip(ctx.pointer_interact_pos())
        .is_some_and(|(r, p)| r.contains(p))
        && ui.input(|i| i.pointer.any_down() || i.pointer.any_click());
    let focused = out.response.has_focus() || over;
    let range = out
        .cursor_range
        .filter(|r| r.primary == r.secondary && text.is_mutable());
    let typed = out.response.changed();
    let word = range
        .filter(|_| focused)
        .filter(|r| !text.as_str().chars().nth(r.primary.index.0).is_some_and(ident))
        .and_then(|r| word_at(text.as_str(), r.primary.index.0))
        .filter(|w| typed || mem.open.as_ref().is_some_and(|(o, _)| o.start == w.start));
    let word = word.filter(|w| {
        let dismissed = mem
            .dismissed
            .as_ref()
            .is_some_and(|(s, t)| *s == w.start && *t == w.text);
        if !dismissed {
            mem.dismissed = None;
        }
        !dismissed
    });
    let rows = word
        .as_ref()
        .map(|w| matching(&w.text, names))
        .unwrap_or_default();
    let (Some(word), false) = (word, rows.is_empty()) else {
        mem.open = None;
        mem.rect = None;
        mem.picked = 0;
        ctx.data_mut(|d| {
            d.insert_temp(mem_key(id), mem);
            d.insert_temp::<Option<Id>>(flag_key(), None);
        });
        return false;
    };
    if mem
        .open
        .as_ref()
        .is_none_or(|(w, r)| w.text != word.text || *r != rows)
    {
        mem.picked = 0;
    }
    mem.picked = mem.picked.min(rows.len() - 1);
    let caret = out.cursor_range.map_or(Rect::NOTHING, |r| {
        out.galley
            .pos_from_cursor(r.primary)
            .translate(out.galley_pos.to_vec2())
    });
    let (rect, click) = list(ui, id, caret, &rows, mem.picked, side);
    mem.rect = Some(rect);
    if let Some(k) = click {
        let name = rows[k].name.clone();
        take(ctx, id, text, &word, &name, &mut mem);
        mem.refocus = true;
        ctx.memory_mut(|m| m.request_focus(id));
        ctx.request_repaint();
        ctx.data_mut(|d| {
            d.insert_temp(mem_key(id), mem);
            d.insert_temp::<Option<Id>>(flag_key(), None);
        });
        return true;
    }
    mem.open = Some((word, rows));
    ctx.data_mut(|d| {
        d.insert_temp(mem_key(id), mem);
        d.insert_temp(flag_key(), Some(id));
    });
    false
}

/// Draws the rows on a layer above the panels, just under the caret (over
/// it when there is no room below), and says where it sat and which row
/// was pressed.
fn list(
    ui: &egui::Ui,
    id: Id,
    caret: Rect,
    rows: &[Name],
    picked: usize,
    side: Side,
) -> (Rect, Option<usize>) {
    let ctx = ui.ctx();
    let t = crate::theme::theme(ui);
    let body = egui::FontId::proportional(crate::theme::BODY);
    let dim = egui::FontId::proportional(crate::theme::MIN_TEXT);
    let screen = ctx.content_rect();
    let pad = 6.0;
    let gap = 12.0;
    let row_h = crate::theme::BODY + 10.0;
    #[allow(clippy::cast_precision_loss)]
    let height = rows.len() as f32 * row_h + 2.0 * pad;
    let room_below = caret.bottom() + 2.0 + height <= screen.bottom();
    let room_above = caret.top() - 2.0 - height >= screen.top();
    let below = match side {
        Side::Below => room_below || !room_above,
        Side::Above => !room_above,
    };
    let (at, pivot) = if below {
        (egui::pos2(caret.left(), caret.bottom() + 2.0), Align2::LEFT_TOP)
    } else {
        (egui::pos2(caret.left(), caret.top() - 2.0), Align2::LEFT_BOTTOM)
    };
    let mut click = None;
    let mut rect = Rect::NOTHING;
    let area = egui::Area::new(id.with("complete-list"))
        .order(Order::Tooltip)
        .fixed_pos(at)
        .pivot(pivot)
        .constrain_to(screen)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    let cells: Vec<_> = rows
                        .iter()
                        .map(|n| {
                            let a = ui.painter().layout_no_wrap(n.name.clone(), body.clone(), t.fg);
                            let b = ui.painter().layout_no_wrap(n.kind.clone(), dim.clone(), t.muted);
                            (a, b)
                        })
                        .collect();
                    let w = cells
                        .iter()
                        .map(|(a, b)| a.size().x + gap + b.size().x)
                        .fold(0.0, f32::max)
                        .min(MAX_WIDTH - 2.0 * pad - 12.0)
                        + 12.0;
                    for (k, (a, b)) in cells.into_iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(egui::vec2(w, row_h), Sense::click());
                        let resp = resp.tip(format!(
                            "{} ({}). Tab puts it in place of what you typed; Up and Down choose; Esc closes the list.",
                            rows[k].name, rows[k].kind
                        ));
                        if k == picked || resp.hovered() {
                            let fill = if k == picked { t.rule } else { t.shade };
                            ui.painter().rect_filled(r, 3.0, fill);
                        }
                        let y = r.center().y;
                        let clip = ui.painter().with_clip_rect(r);
                        clip.galley(egui::pos2(r.left() + 4.0, y - a.size().y / 2.0), a.clone(), t.fg);
                        clip.galley(
                            egui::pos2(r.right() - 4.0 - b.size().x, y - b.size().y / 2.0),
                            b,
                            t.muted,
                        );
                        if resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
                            click = Some(k);
                        }
                    }
                });
        });
    rect = rect.union(area.response.rect);
    (rect, click)
}

/// A project's names as the views keep them for both fields.
pub type Names = Arc<Vec<Name>>;
