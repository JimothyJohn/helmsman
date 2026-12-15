//! Find a name on the diagram (Nick, 2026-12-14: "a search feature that
//! allows the user to find instances of a node/variable/IO point ... on
//! the canvas like you can do with the Find and Replace feature on the
//! code ... jump to points of interest, when highlighted it will show
//! parent and children connections like when you click on them now").
//! His interview answers: Ctrl F by context plus a magnifier among the
//! diagram's corner controls; names only (variables, I/O points, function
//! block instances; not types, literals or comments), any case, anywhere
//! in the name, with a whole-word toggle; "N of M" or "No matches", Enter
//! and Shift Enter step, Esc closes leaving the match selected, a short
//! list of matches with their kind; the current match glides into frame
//! (no closer than the zoom) and is picked and lit as a click on it
//! lights it; the others are marked faintly; the diagram on screen only;
//! the playground and the box page both. Driven through egui.

use eframe::egui::{self, Event, Key, Modifiers, Pos2, Rect, Vec2};
use helmsman_diagram::{NodeId, NodeKind};

use super::{Harness, sim_view};
use crate::app::App;
use crate::st_view::Viewer;

const SRC: &str = "\
PROGRAM finding
VAR
  start AT %IX0.0 : BOOL;
  stop AT %IX0.1 : BOOL;
  motor AT %QX0.0 : BOOL;
  lamp AT %QX0.1 : BOOL;
  motors : BOOL;
  delay : TON;
END_VAR
// the horn sounds here
motors := start AND NOT stop;
delay(IN := motors, PT := T#5s);
motor := delay.Q;
lamp := motors OR stop;
END_PROGRAM
";

/// A latch: its blocks are drawn as one fold.
const LATCH: &str = "\
PROGRAM latch
VAR
  start AT %IX0.0 : BOOL;
  stop AT %IX0.1 : BOOL;
  motor AT %QX0.0 : BOOL;
END_VAR
motor := (start OR motor) AND NOT stop;
END_PROGRAM
";

/// A function block with a name of its own inside, used by a program.
const NESTED: &str = "\
FUNCTION_BLOCK inner
VAR_INPUT go : BOOL; END_VAR
VAR_OUTPUT done : BOOL; END_VAR
VAR secret_inside : BOOL; END_VAR
secret_inside := go;
done := secret_inside;
END_FUNCTION_BLOCK

PROGRAM outer
VAR
  go AT %IX0.0 : BOOL;
  done AT %QX0.0 : BOOL;
  unit : inner;
END_VAR
unit(go := go);
done := unit.done;
END_PROGRAM
";

/// Twelve statements: `o0` ... `o11` written from `a` and `b` inputs.
fn many() -> String {
    use std::fmt::Write;
    let mut s = String::from("PROGRAM many\nVAR\n");
    for k in 0..12 {
        let _ = write!(s, "  a{k} : BOOL;\n  b{k} : BOOL;\n  o{k} : BOOL;\n");
    }
    s.push_str("END_VAR\n");
    for k in 0..12 {
        let _ = writeln!(s, "o{k} := a{k} AND NOT b{k};");
    }
    s.push_str("END_PROGRAM\n");
    s
}

impl Harness {
    /// The simulation with `src` as its one program file, the Code tab
    /// showing, nothing focused.
    fn finding(src: &str) -> Self {
        let mut h = Self::code();
        {
            let v = h.app.sim.as_mut().unwrap();
            v.chat.receive(crate::claude::Incoming::Proxy(true));
            v.proj.create("finding", None);
            v.proj.files.insert("main.st".into(), src.into());
            v.proj.save();
            v.open_project("finding");
        }
        h.wait(0.4);
        h.wait(1.0);
        h
    }

    /// The pointer over the middle of the diagram, a frame to be seen.
    fn over_diagram(&mut self) {
        let at = self.app.chrome.diagram.center();
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![]);
    }

    /// Ctrl F with the pointer over the diagram and nothing focused.
    fn open_find(&mut self) {
        self.over_diagram();
        self.key(Modifiers::COMMAND, Key::F);
        self.wait(0.3);
        assert!(
            self.has("diagram find box"),
            "Ctrl F over the diagram opens its find"
        );
    }

    /// A find open on `q`, settled (the view has glided).
    fn found(src: &str, q: &str) -> Self {
        let mut h = Self::finding(src);
        h.open_find();
        h.typed(q);
        h
    }

    /// `q` typed into the find box in place of what was there.
    fn typed(&mut self, q: &str) {
        let at = self.rect("diagram find box").center();
        self.click(at);
        self.key(Modifiers::COMMAND, Key::A);
        self.frame(vec![Event::Text(q.into())]);
        self.wait(1.5);
    }

    fn matches(&self) -> Vec<(NodeId, String, &'static str)> {
        sim_view(self)
            .find_matches()
            .into_iter()
            .map(|m| (m.shown, m.name, m.what))
            .collect()
    }

    /// The words the last frame drew, one a piece of text.
    fn words(&self) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for c in &self.shapes {
            walk(&c.shape, &mut out);
        }
        out
    }

    /// "N of M" as the box shows it, as (N, M).
    fn counter(&self) -> Option<(usize, usize)> {
        self.words().iter().find_map(|w| {
            let (n, m) = w.split_once(" of ")?;
            Some((n.trim().parse().ok()?, m.trim().parse().ok()?))
        })
    }

    fn says(&self, w: &str) -> bool {
        self.words().iter().any(|x| x == w)
    }

    fn picked_block(&self) -> Option<NodeId> {
        match sim_view(self).pick {
            Some(crate::st_view::Pick::Node(n)) => Some(n),
            _ => None,
        }
    }

    /// Where the camera is: (offset, zoom).
    fn camera(&self) -> (Vec2, f32) {
        let v = sim_view(self);
        (v.cams[v.scope].offset, v.cams[v.scope].zoom)
    }

    /// What a pick leaves: the pick, the path lit, the selection.
    fn lit(&self) -> (Option<crate::st_view::Pick>, String, Vec<NodeId>) {
        let v = sim_view(self);
        (v.pick, format!("{:?}", v.highlighted()), v.selection().to_vec())
    }

    /// `key` pressed and released with `held` down (the keyboard's modifier
    /// state as the browser reports it, not only on the key's own event).
    fn held_key(&mut self, held: Modifiers, key: Key) {
        self.frame(vec![Event::ModifiersChanged(held)]);
        self.key(held, key);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    }

    /// The widget the keyboard is on, as the find box's own hit name.
    fn focused_find_control(&self) -> Option<String> {
        let id = self.ctx.memory(egui::Memory::focused)?;
        let r = self.ctx.read_response(id)?.rect;
        self.app
            .chrome
            .hits
            .iter()
            .filter(|(k, hr)| k.starts_with("diagram find ") && hr.contains(r.center()))
            .min_by(|(_, a), (_, b)| (a.area()).total_cmp(&b.area()))
            .map(|(k, _)| k.clone())
    }

    /// Tab from wherever the keyboard is until it is on find control
    /// `key`, a frame a move.
    #[track_caller]
    fn tab_to(&mut self, key: &str) {
        for _ in 0..24 {
            if self.focused_find_control().as_deref() == Some(key) {
                return;
            }
            self.key(Modifiers::NONE, Key::Tab);
            self.frame(vec![]);
        }
        panic!(
            "Tab never reached {key}; the keyboard is on {:?}",
            self.focused_find_control()
        );
    }

    fn find_marks(&self) -> usize {
        fn walk(s: &egui::Shape, c: egui::Color32, out: &mut usize) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, c, out)),
                egui::Shape::Rect(r) if r.stroke.width > 0.0 && same_hue(r.stroke.color, c) => *out += 1,
                _ => {}
            }
        }
        let c = crate::theme::Theme::dark().find;
        let mut n = 0;
        for s in &self.shapes {
            walk(&s.shape, c, &mut n);
        }
        n
    }
}

/// Whether `a` is `b` at some opacity (premultiplied, so its channels are
/// `b`'s scaled).
fn same_hue(a: egui::Color32, b: egui::Color32) -> bool {
    if a.a() == 0 || b.a() == 0 {
        return false;
    }
    let (ar, ag, ab) = (f32::from(a.r()), f32::from(a.g()), f32::from(a.b()));
    let (br, bg, bb) = (f32::from(b.r()), f32::from(b.g()), f32::from(b.b()));
    let k = f32::from(a.a()) / f32::from(b.a());
    // Within a few steps of rounding.
    (ar - br * k).abs() < 6.0 && (ag - bg * k).abs() < 6.0 && (ab - bb * k).abs() < 6.0
}

/// A block-name oracle read off the diagram itself: every block that
/// draws a name containing `q`, in any case.
fn named(v: &Viewer, q: &str) -> usize {
    let q = q.to_ascii_lowercase();
    v.diagram()
        .nodes
        .iter()
        .filter(|n| match &n.kind {
            NodeKind::Read { path } | NodeKind::Write { path } | NodeKind::Access { path } => {
                path.to_ascii_lowercase().contains(&q)
            }
            NodeKind::Fb { instance, .. } => instance.to_ascii_lowercase().contains(&q),
            _ => false,
        })
        .count()
}

// ---- Ctrl F by context, and the magnifier ----

#[test]
fn ctrl_f_over_the_diagram_is_the_diagrams_find_and_not_the_codes() {
    let mut h = Harness::finding(SRC);
    assert!(!h.has("diagram find box"), "closed to begin with");
    h.open_find();
    assert!(h.app.chrome.find.is_none(), "the code's find stays shut");
    assert!(h.has("diagram find magnifier"), "beside its magnifier");
    // The box has the keyboard: typing goes into it.
    h.frame(vec![Event::Text("mot".into())]);
    h.wait(0.3);
    assert!(h.counter().is_some(), "typing reached the box: {:?}", h.words());
}

#[test]
fn ctrl_f_with_the_code_editor_focused_is_the_codes_find() {
    let mut h = Harness::finding(SRC);
    h.over_diagram();
    let editor = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(editor));
    h.frame(vec![]);
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(h.app.chrome.find.is_some(), "the code's find opens");
    assert!(!h.has("diagram find box"), "the diagram's does not");
}

#[test]
fn ctrl_f_in_the_describe_box_is_not_the_diagrams_find() {
    let mut h = Harness::finding(SRC);
    h.press("tab claude");
    h.wait(0.3);
    let field = h.rect("agent instruction");
    h.click(field.center());
    h.frame(vec![]);
    h.over_diagram();
    assert!(
        h.ctx.egui_wants_keyboard_input(),
        "the Describe box has the keyboard"
    );
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(
        !h.has("diagram find box"),
        "typing in the box is no jump to the diagram"
    );
    assert!(h.app.chrome.find.is_some(), "the code's find, as before");
}

#[test]
fn ctrl_f_in_the_find_box_stays_with_the_diagram_wherever_the_pointer_is() {
    let mut h = Harness::found(SRC, "mot");
    let (n, m) = h.counter().expect("a count");
    for at in [
        // Over the code pane.
        Pos2::new(60.0, 400.0),
        // Off the diagram, up in the header.
        Pos2::new(300.0, 5.0),
    ] {
        h.frame(vec![Event::PointerMoved(at)]);
        h.frame(vec![]);
        h.key(Modifiers::COMMAND, Key::F);
        h.wait(0.3);
        assert!(h.app.chrome.find.is_none(), "the code's find stays shut ({at:?})");
        assert!(h.has("diagram find box"), "the box stays ({at:?})");
        // Still the box's keyboard: a letter lands in it.
        h.frame(vec![Event::Text("z".into())]);
        h.wait(0.2);
        assert!(
            h.says("No matches"),
            "typed into the box ({at:?}): {:?}",
            h.words()
        );
        h.key(Modifiers::COMMAND, Key::A);
        h.frame(vec![Event::Text("mot".into())]);
        h.wait(0.5);
        assert_eq!(h.counter(), Some((n, m)), "back to the same count");
    }
    // The pointer gone from the page altogether.
    h.frame(vec![Event::PointerGone]);
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(h.app.chrome.find.is_none());
    assert!(h.has("diagram find box"));
}

#[test]
fn ctrl_f_with_the_pointer_off_the_diagram_or_off_the_page_is_the_codes_find() {
    // On the code pane.
    let mut h = Harness::finding(SRC);
    h.frame(vec![Event::PointerMoved(Pos2::new(60.0, 400.0))]);
    h.frame(vec![]);
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(h.app.chrome.find.is_some(), "over the code: its find");
    assert!(!h.has("diagram find box"));
    // Off the page.
    let mut h = Harness::finding(SRC);
    h.frame(vec![Event::PointerGone]);
    h.frame(vec![]);
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(
        h.app.chrome.find.is_some(),
        "pointer off the page: the code's find"
    );
    assert!(!h.has("diagram find box"));
}

#[test]
fn ctrl_f_again_over_the_diagram_takes_the_keyboard_back_without_losing_the_query() {
    let mut h = Harness::found(SRC, "mot");
    let at = h.corner_of_diagram();
    h.click(at);
    h.over_diagram();
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(h.has("diagram find box"));
    assert!(h.counter().is_some(), "the query is kept: {:?}", h.words());
    h.frame(vec![Event::Text("o".into())]);
    h.wait(0.5);
    assert!(
        h.counter().is_some() || h.says("No matches"),
        "the box has the keyboard again"
    );
}

impl Harness {
    /// An empty point of the diagram, low on its left.
    fn corner_of_diagram(&self) -> Pos2 {
        let a = self.app.chrome.diagram;
        Pos2::new(a.left() + 10.0, a.bottom() - 10.0)
    }
}

#[test]
fn the_magnifier_among_the_corner_controls_opens_the_find() {
    let mut h = Harness::finding(SRC);
    assert!(h.has("diagram find magnifier"), "the magnifier is drawn");
    let mag = h.rect("diagram find magnifier");
    assert!(
        h.app.chrome.diagram.contains_rect(mag),
        "it sits on the diagram: {mag:?}"
    );
    h.press("diagram find magnifier");
    h.wait(0.3);
    assert!(h.has("diagram find box"), "a click on it opens the box");
    assert!(h.app.chrome.find.is_none(), "not the code's");
    // The box has the keyboard from the first moment.
    h.frame(vec![Event::Text("lamp".into())]);
    h.wait(0.5);
    assert_eq!(
        h.counter().map(|c| c.1),
        Some(1),
        "typed into it: {:?}",
        h.words()
    );
    // A second click shuts it again.
    h.press("diagram find magnifier");
    h.wait(0.3);
    assert!(!h.has("diagram find box"), "and a second closes it");
}

#[test]
fn the_magnifier_is_reached_and_pressed_from_the_keyboard() {
    for key in [Key::Enter, Key::Space] {
        let mut h = Harness::finding(SRC);
        let target = h.rect("diagram find magnifier");
        // Shift Tab from nothing: the end of the page's order first, and
        // the code editor, which keeps a Tab, is not in the way.
        let mut on = false;
        for _ in 0..80 {
            h.held_key(Modifiers::SHIFT, Key::Tab);
            h.frame(vec![]);
            if let Some(id) = h.ctx.memory(egui::Memory::focused)
                && h.ctx
                    .read_response(id)
                    .is_some_and(|r| r.rect.contains(target.center()))
            {
                on = true;
                break;
            }
        }
        assert!(on, "{key:?}: Shift Tab reaches the magnifier");
        h.key(Modifiers::NONE, key);
        h.wait(0.3);
        assert!(
            h.has("diagram find box"),
            "{key:?} on the magnifier opens the find"
        );
        assert!(h.app.chrome.find.is_none(), "{key:?}: not the code's");
    }
}

// ---- what matches ----

#[test]
fn only_names_match_not_a_block_type_a_literal_or_a_comment() {
    // `TON` is the type of `delay`, `5s` is in T#5s, `horn` is in a comment.
    for q in ["ton", "TON", "5s", "t#5s", "horn", "sounds", "AND", "NOT", "BOOL"] {
        let h = Harness::found(SRC, q);
        assert_eq!(h.matches(), vec![], "{q:?} is no name");
        assert!(h.says("No matches"), "{q:?}: {:?}", h.words());
    }
}

#[test]
fn every_kind_of_name_matches_and_says_what_it_is() {
    for (q, name, what) in [
        ("start", "START", "input"),
        ("lamp", "LAMP", "output"),
        ("delay", "DELAY", "block instance"),
        ("motors", "MOTORS", "variable"),
    ] {
        let h = Harness::found(SRC, q);
        let hit = h
            .matches()
            .into_iter()
            .find(|(_, n, _)| n.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("{q}: no match for {name}: {:?}", h.matches()));
        assert_eq!(hit.2, what, "{q}");
        // The row says it too: the name and its kind, in one text or in
        // two side by side.
        let w = h.words();
        let n = name.to_ascii_lowercase();
        assert!(
            w.iter()
                .any(|x| x.to_ascii_lowercase().contains(&n) && x.ends_with(what))
                || w.windows(2)
                    .any(|p| p[0].eq_ignore_ascii_case(name) && p[1] == what),
            "{q}: the list names {name} and its kind {what}: {w:?}"
        );
    }
}

#[test]
fn a_name_matches_in_any_case_and_anywhere_in_it() {
    let want = |h: &Harness| h.matches().into_iter().map(|(_, n, _)| n).collect::<Vec<_>>();
    let base = want(&Harness::found(SRC, "mot"));
    assert_eq!(base.len(), 2, "mot: motor and motors: {base:?}");
    for q in ["MOT", "Mot", "mOt"] {
        assert_eq!(want(&Harness::found(SRC, q)), base, "{q}");
    }
    // Not at the start of the name.
    let mid = want(&Harness::found(SRC, "tor"));
    assert_eq!(mid, base, "tor is in the middle of motor and motors");
    let end = want(&Harness::found(SRC, "ors"));
    assert_eq!(end.len(), 1, "ors: only motors: {end:?}");
    // One block drawn per place: as many as the diagram has such names.
    let h = Harness::found(SRC, "mot");
    assert_eq!(h.matches().len(), named(sim_view(&h), "mot"));
}

#[test]
fn whole_word_is_off_to_begin_with_and_the_toggle_narrows_the_matches() {
    let mut h = Harness::found(SRC, "motor");
    assert_eq!(
        h.counter().map(|c| c.1),
        Some(2),
        "off at first: motor and motors"
    );
    h.press("diagram find whole");
    h.wait(1.0);
    assert_eq!(h.counter().map(|c| c.1), Some(1), "whole words: motor alone");
    let m = h.matches();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].1, "MOTOR");
    // And back.
    h.press("diagram find whole");
    h.wait(1.0);
    assert_eq!(h.counter().map(|c| c.1), Some(2));
}

#[test]
fn a_name_inside_a_closed_fold_matches_the_fold_and_the_fold_is_on_screen() {
    let mut h = Harness::found(LATCH, "start");
    let m = h.matches();
    assert_eq!(m.len(), 1, "{m:?}");
    let shown = m[0].0;
    let on = sim_view(&h)
        .block_on_screen(shown)
        .expect("the block it names is drawn");
    assert!(h.app.chrome.diagram.intersects(on), "and on the diagram: {on:?}");
    // Stepping onto it (the only match) picks that block.
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(0.5);
    assert_eq!(h.picked_block(), Some(shown), "and picked");
}

#[test]
fn only_the_diagram_on_screen_is_searched_not_a_function_blocks_own() {
    let h = Harness::found(NESTED, "secret");
    assert_eq!(h.matches(), vec![], "a name inside the block's own diagram");
    assert!(h.says("No matches"));
    // The names of the program on screen still match.
    let h = Harness::found(NESTED, "unit");
    assert_eq!(h.matches().len(), 1);
}

#[test]
fn matches_come_in_program_order_and_the_list_names_each() {
    let h = Harness::found(&many(), "o");
    let names: Vec<String> = h.matches().into_iter().map(|(_, n, _)| n).collect();
    let want: Vec<String> = (0..12).map(|k| format!("O{k}")).collect();
    assert_eq!(names, want, "statement by statement");
    assert_eq!(h.counter(), Some((1, 12)));
    // The list is short: a few rows show whole inside the box and the
    // rest scroll.
    let b = h.rect("diagram find");
    let whole = (0..12)
        .filter(|k| {
            h.has(&format!("diagram find row {k}"))
                && b.contains_rect(h.rect(&format!("diagram find row {k}")))
        })
        .count();
    assert!(
        (3..12).contains(&whole),
        "a short list: {whole} rows whole in the box {b:?}"
    );
    assert!(h.has("diagram find row 0"));
}

#[test]
fn a_few_matches_show_every_row_whole_inside_the_box() {
    for (q, n) in [("mot", 2), ("st", 2), ("o", 4)] {
        let src = if q == "o" { &many() } else { SRC };
        let h = Harness::found(src, q);
        let all = h.matches().len();
        let b = h.rect("diagram find");
        for k in 0..all.min(n) {
            let r = h.rect(&format!("diagram find row {k}"));
            assert!(
                b.contains_rect(r),
                "{q}: row {k} {r:?} is cut off by the box {b:?} ({all} matches)"
            );
        }
    }
}

// ---- the box ----

#[test]
fn the_box_counts_n_of_m_and_says_no_matches_and_moves_nothing_then() {
    let mut h = Harness::found(SRC, "mot");
    assert_eq!(h.counter(), Some((1, 2)));
    assert!(!h.says("No matches"));
    // A clear query: nothing to count.
    h.typed("zzz");
    assert!(h.says("No matches"), "{:?}", h.words());
    assert_eq!(h.counter(), None, "no N of M beside it");
    // Nothing moves: not the camera, not the pick, not the selection.
    h.typed("");
    h.press("diagram find close");
    h.wait(1.0);
    let before = (h.camera(), h.lit());
    h.open_find();
    h.typed("zzz");
    assert!(h.says("No matches"));
    assert_eq!((h.camera(), h.lit()), before, "no match: nothing moved");
    // Enter and Shift Enter with nothing to go to change nothing either.
    h.key(Modifiers::NONE, Key::Enter);
    h.held_key(Modifiers::SHIFT, Key::Enter);
    h.wait(1.0);
    assert_eq!((h.camera(), h.lit()), before);
    assert!(h.says("No matches"));
}

#[test]
fn an_empty_query_matches_nothing_and_a_hostile_one_is_only_a_name_to_look_for() {
    let mut h = Harness::found(SRC, "mot");
    h.key(Modifiers::COMMAND, Key::A);
    h.key(Modifiers::NONE, Key::Backspace);
    h.wait(0.5);
    assert_eq!(h.matches(), vec![], "an empty query finds nothing");
    for q in [
        "   ",
        "%",
        ".*",
        "(",
        "[a-z]+",
        "\\",
        "motor\nlamp",
        "\u{1F600}",
        &"m".repeat(5000),
    ] {
        h.typed(q);
        let shown: String = q.chars().take(8).collect();
        assert!(h.has("diagram find box"), "{shown:?}: the box survives");
        assert_eq!(h.matches().len(), 0, "{shown:?} is no name");
        assert!(
            h.app.chrome.diagram.contains_rect(h.rect("diagram find")),
            "{shown:?}: the box stays on the diagram"
        );
    }
}

#[test]
fn enter_and_shift_enter_step_through_the_matches_and_wrap() {
    let mut h = Harness::found(&many(), "o");
    let shown: Vec<NodeId> = h.matches().into_iter().map(|(n, _, _)| n).collect();
    assert_eq!(h.counter(), Some((1, 12)));
    // Forward through all twelve and onto the first again.
    for k in 1..=12 {
        h.key(Modifiers::NONE, Key::Enter);
        h.wait(0.2);
        let at = k % 12;
        assert_eq!(h.counter(), Some((at + 1, 12)), "Enter {k}");
        assert_eq!(h.picked_block(), Some(shown[at]), "Enter {k} picks it");
    }
    // Backwards from the first wraps to the last, then one back.
    h.held_key(Modifiers::SHIFT, Key::Enter);
    h.wait(0.2);
    assert_eq!(h.counter(), Some((12, 12)), "Shift Enter wraps");
    assert_eq!(h.picked_block(), Some(shown[11]));
    h.held_key(Modifiers::SHIFT, Key::Enter);
    h.wait(0.2);
    assert_eq!(h.counter(), Some((11, 12)));
    assert_eq!(h.picked_block(), Some(shown[10]));
    // One match: it steps onto itself, picked.
    let mut one = Harness::found(SRC, "lamp");
    assert_eq!(one.counter(), Some((1, 1)));
    for held in [Modifiers::NONE, Modifiers::SHIFT] {
        one.held_key(held, Key::Enter);
        one.wait(0.2);
        assert_eq!(one.counter(), Some((1, 1)));
        assert_eq!(one.picked_block(), Some(one.matches()[0].0));
    }
}

#[test]
fn typing_a_query_makes_the_first_match_current_picked_lit_and_framed() {
    let mut h = Harness::finding(&many());
    h.open_find();
    // Pan far off first, so framing is seen.
    {
        let v = h.app.sim.as_mut().unwrap().viewer.as_mut().unwrap();
        let s = v.scope;
        v.cams[s].offset += Vec2::new(-1500.0, -900.0);
    }
    h.wait(0.3);
    let area = h.app.chrome.diagram;
    let first = h
        .app
        .sim
        .as_ref()
        .unwrap()
        .viewer
        .as_ref()
        .unwrap()
        .diagram()
        .nodes
        .len();
    assert!(first > 0);
    h.frame(vec![Event::Text("o11".into())]);
    h.wait(1.5);
    let m = h.matches();
    assert_eq!(m.len(), 1);
    assert_eq!(h.counter(), Some((1, 1)));
    assert_eq!(
        h.picked_block(),
        Some(m[0].0),
        "the match is picked as soon as it is found"
    );
    assert!(sim_view(&h).highlighted().is_some(), "and lit");
    let r = sim_view(&h).block_on_screen(m[0].0).expect("drawn");
    assert!(area.contains_rect(r), "and framed: {r:?} in {area:?}");
    // And with several: the first of them, and the first Enter goes on to
    // the second.
    h.typed("o");
    let m = h.matches();
    assert_eq!(
        h.picked_block(),
        Some(m[0].0),
        "the first of twelve is the one picked"
    );
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(0.5);
    assert_eq!(h.counter(), Some((2, 12)));
    assert_eq!(h.picked_block(), Some(m[1].0));
}

#[test]
fn the_buttons_step_the_same_way() {
    let mut h = Harness::found(&many(), "o");
    h.press("diagram find next");
    h.wait(0.3);
    assert_eq!(h.counter(), Some((2, 12)));
    h.press("diagram find previous");
    h.wait(0.3);
    assert_eq!(h.counter(), Some((1, 12)));
    h.press("diagram find previous");
    h.wait(0.3);
    assert_eq!(h.counter(), Some((12, 12)), "previous wraps");
    h.press("diagram find next");
    h.wait(0.3);
    assert_eq!(h.counter(), Some((1, 12)), "next wraps");
}

// ---- what a match is: picked, lit, framed, marked ----

/// What a plain click on block `n` leaves, on a fresh page.
fn by_click(src: &str, n: NodeId) -> (Option<crate::st_view::Pick>, String, Vec<NodeId>) {
    let mut h = Harness::finding(src);
    let at = sim_view(&h).block_on_screen(n).expect("drawn").center();
    h.wait(1.0);
    h.click(at);
    h.wait(1.0);
    assert!(
        sim_view(&h).pick.is_some(),
        "a click on block {n:?} at {at:?} picks something"
    );
    h.lit()
}

#[test]
fn the_current_match_is_picked_and_lit_exactly_as_a_click_on_that_block() {
    for (src, q) in [(SRC, "mot"), (SRC, "start"), (SRC, "delay"), (SRC, "lamp")] {
        let mut h = Harness::found(src, q);
        let n = h.matches().len();
        // Step onto each in turn (the first is current already, and is
        // reached again on the wrap).
        for k in 1..=n {
            h.key(Modifiers::NONE, Key::Enter);
            h.wait(0.5);
            let at = k % n;
            let shown = h.matches()[at].0;
            assert_eq!(h.counter(), Some((at + 1, n)));
            let found = h.lit();
            let clicked = by_click(src, shown);
            assert_eq!(found.0, clicked.0, "{q} match {at}: picked as a click picks it");
            assert_eq!(
                found.1, clicked.1,
                "{q} match {at}: lights what a click on it lights"
            );
            assert_eq!(found.2, clicked.2, "{q} match {at}: selects as a click does");
        }
    }
}

#[test]
fn the_current_match_glides_into_frame_and_never_zooms_in() {
    let mut h = Harness::found(&many(), "o");
    let area = h.app.chrome.diagram;
    // Pan the diagram far off, then step to the next match: it comes back.
    {
        let v = h.app.sim.as_mut().unwrap().viewer.as_mut().unwrap();
        let s = v.scope;
        v.cams[s].offset += Vec2::new(-1500.0, -900.0);
    }
    h.wait(0.3);
    let before = h.camera();
    let target = h.matches()[1].0;
    let off = sim_view(&h).block_on_screen(target).expect("drawn");
    assert!(
        !area.intersects(off),
        "the next match starts out of view: {off:?}"
    );
    h.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    let first = h.camera().0;
    h.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    h.wait(1.5);
    let last = h.camera().0;
    assert_ne!(before.0, last, "the view moved");
    assert_ne!(first, last, "it eased over, it did not jump in the first frame");
    let r = sim_view(&h).block_on_screen(target).expect("drawn");
    assert!(area.contains_rect(r), "the match is in frame: {r:?} in {area:?}");
    assert!(
        h.camera().1 <= before.1 + 1e-3,
        "no closer than the zoom was: {} then {}",
        before.1,
        h.camera().1
    );
    // Every step on frames its match, never closer.
    for _ in 0..13 {
        h.key(Modifiers::NONE, Key::Enter);
        h.wait(1.5);
        let k = h.counter().unwrap().0 - 1;
        let r = sim_view(&h).block_on_screen(h.matches()[k].0).expect("drawn");
        assert!(area.contains_rect(r), "match {k} in frame: {r:?}");
        assert!(h.camera().1 <= before.1 + 1e-3, "match {k}: never zoomed in");
    }
}

#[test]
fn a_view_zoomed_out_stays_as_far_out_when_a_match_is_framed() {
    let mut h = Harness::finding(&many());
    h.over_diagram();
    h.frame(vec![Event::Zoom(0.5)]);
    h.wait(0.5);
    let before = h.camera().1;
    h.open_find();
    h.typed("o5");
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(1.5);
    let after = h.camera().1;
    assert!(after <= before + 1e-3, "{before} then {after}: not closer");
    let r = sim_view(&h).block_on_screen(h.matches()[0].0).expect("drawn");
    assert!(h.app.chrome.diagram.contains_rect(r), "in frame: {r:?}");
}

#[test]
fn the_other_matches_are_marked_and_the_marks_go_with_the_box() {
    // Marks the box itself draws (none for a name nothing has).
    let mut h = Harness::finding(&many());
    h.open_find();
    h.typed("zzz");
    let base = h.find_marks();
    h.typed("a3");
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(1.0);
    assert_eq!(h.find_marks(), base, "one match: no other to mark");
    h.typed("o");
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(1.0);
    assert_eq!(h.counter(), Some((2, 12)));
    assert_eq!(
        h.find_marks(),
        base + 11,
        "the eleven others are marked, the current one is picked"
    );
    h.key(Modifiers::NONE, Key::Escape);
    h.wait(0.5);
    assert_eq!(h.find_marks(), 0, "the marks go with the box");
}

#[test]
fn escape_closes_the_box_and_leaves_the_current_match_selected() {
    let mut h = Harness::found(SRC, "mot");
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(0.5);
    assert_eq!(h.counter(), Some((2, 2)));
    let shown = h.matches()[1].0;
    let before = h.lit();
    h.key(Modifiers::NONE, Key::Escape);
    h.wait(0.5);
    assert!(!h.has("diagram find box"), "Escape closes it");
    assert!(h.app.chrome.find.is_none());
    assert_eq!(h.picked_block(), Some(shown), "the match stays picked");
    assert_eq!(h.lit(), before, "and lit, and selected");
    assert!(sim_view(&h).highlighted().is_some());
    // A second Escape clears it, as it does any selection.
    h.key(Modifiers::NONE, Key::Escape);
    h.wait(0.3);
    assert!(h.lit().2.is_empty(), "the next Escape clears the selection");
}

#[test]
fn escape_with_no_match_closes_the_box_and_changes_nothing() {
    let mut h = Harness::found(SRC, "zzz");
    let before = (h.camera(), h.lit());
    h.key(Modifiers::NONE, Key::Escape);
    h.wait(0.5);
    assert!(!h.has("diagram find box"));
    assert_eq!((h.camera(), h.lit()), before);
}

#[test]
fn the_close_button_closes_it_leaving_the_match_as_escape_does() {
    let mut h = Harness::found(SRC, "mot");
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(0.5);
    let shown = h.matches()[1].0;
    h.press("diagram find close");
    h.wait(0.5);
    assert!(!h.has("diagram find box"));
    assert_eq!(h.picked_block(), Some(shown));
}

#[test]
fn a_click_on_a_row_jumps_to_that_match_and_enter_then_steps_not_presses_the_row() {
    let mut h = Harness::found(SRC, "mot");
    assert_eq!(h.counter(), Some((1, 2)));
    let shown = h.matches()[1].0;
    h.press("diagram find row 1");
    h.wait(1.5);
    assert_eq!(h.counter(), Some((2, 2)), "the row's match is current");
    assert_eq!(h.picked_block(), Some(shown), "picked");
    let r = sim_view(&h).block_on_screen(shown).expect("drawn");
    assert!(h.app.chrome.diagram.contains_rect(r), "and in frame");
    // The box has the keyboard back: Enter is a step, which wraps, and is
    // not the row pressed again.
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(0.3);
    assert_eq!(h.counter(), Some((1, 2)), "Enter stepped on");
    // The same after a click on a button.
    h.press("diagram find next");
    h.wait(0.3);
    assert_eq!(h.counter(), Some((2, 2)));
}

#[test]
fn a_click_on_any_row_of_a_long_list_makes_its_match_current() {
    let mut h = Harness::found(&many(), "o");
    let b = h.rect("diagram find");
    let rows: Vec<usize> = (0..12)
        .filter(|k| {
            h.has(&format!("diagram find row {k}"))
                && b.contains_rect(h.rect(&format!("diagram find row {k}")))
        })
        .collect();
    assert!(rows.len() >= 3, "rows are listed: {rows:?}");
    for k in rows.into_iter().rev() {
        h.press(&format!("diagram find row {k}"));
        h.wait(1.0);
        assert_eq!(h.counter(), Some((k + 1, 12)), "row {k}");
        assert_eq!(h.picked_block(), Some(h.matches()[k].0), "row {k} is picked");
    }
}

// ---- the keyboard path to every control ----

#[test]
fn tab_then_enter_or_space_presses_next_previous_whole_and_close() {
    for key in [Key::Enter, Key::Space] {
        // Next, Previous.
        let mut h = Harness::found(&many(), "o");
        h.tab_to("diagram find next");
        h.key(Modifiers::NONE, key);
        h.wait(0.3);
        assert_eq!(h.counter(), Some((2, 12)), "{key:?} on next");
        h.tab_to("diagram find previous");
        h.key(Modifiers::NONE, key);
        h.wait(0.3);
        assert_eq!(h.counter(), Some((1, 12)), "{key:?} on previous");

        // Whole words.
        let mut h = Harness::found(SRC, "motor");
        assert_eq!(h.counter().map(|c| c.1), Some(2));
        h.tab_to("diagram find whole");
        h.key(Modifiers::NONE, key);
        h.wait(1.0);
        assert_eq!(h.counter().map(|c| c.1), Some(1), "{key:?} on whole words");

        // Close, the match staying picked (stepped onto first).
        let mut h = Harness::found(SRC, "mot");
        h.key(Modifiers::NONE, Key::Enter);
        h.wait(0.5);
        let shown = h.matches()[1].0;
        h.tab_to("diagram find close");
        h.key(Modifiers::NONE, key);
        h.wait(0.5);
        assert!(!h.has("diagram find box"), "{key:?} on close");
        assert_eq!(h.picked_block(), Some(shown), "the match stays");
    }
}

#[test]
fn tab_then_enter_or_space_on_a_row_jumps_to_its_match() {
    for key in [Key::Enter, Key::Space] {
        let mut h = Harness::found(SRC, "mot");
        let shown = h.matches()[1].0;
        h.tab_to("diagram find row 1");
        h.key(Modifiers::NONE, key);
        h.wait(1.0);
        assert_eq!(h.counter(), Some((2, 2)), "{key:?} on row 1");
        assert_eq!(h.picked_block(), Some(shown));
    }
}

#[test]
fn the_keyboard_reaches_every_control_of_the_box_and_leaves_it_by_escape() {
    let mut h = Harness::found(SRC, "mot");
    let mut seen = Vec::new();
    for _ in 0..24 {
        h.key(Modifiers::NONE, Key::Tab);
        h.frame(vec![]);
        if let Some(k) = h.focused_find_control()
            && !seen.contains(&k)
        {
            seen.push(k);
        }
    }
    for k in [
        "diagram find previous",
        "diagram find next",
        "diagram find whole",
        "diagram find close",
        "diagram find row 0",
        "diagram find row 1",
    ] {
        assert!(seen.iter().any(|s| s == k), "Tab reaches {k}: {seen:?}");
    }
}

// ---- layout ----

#[test]
fn the_find_leaves_the_panels_their_width_at_the_default_and_a_small_window() {
    for size in [
        None,
        Some(Vec2::new(900.0, 700.0)),
        Some(Vec2::new(1100.0, 800.0)),
    ] {
        let mut h = Harness::finding(&many());
        if let Some(s) = size {
            h.size = s;
            h.wait(0.5);
        }
        // Docked right: a tab on each side, so both panes are measured.
        h.app.chrome.dock(crate::editor::Pane::Io, true);
        h.wait(0.3);
        let (left, right) = (h.rect("left"), h.rect("right"));
        h.open_find();
        // A long query, a full list, every control reached.
        h.typed("o");
        for _ in 0..16 {
            h.key(Modifiers::NONE, Key::Tab);
            h.wait(0.1);
        }
        h.typed(&"o".repeat(200));
        h.wait(0.5);
        let (l, r) = (h.rect("left"), h.rect("right"));
        let what = format!("at {:?}", h.size);
        assert!(
            (0.0..=8.0).contains(&(l.right() - left.right())),
            "{what}: the left pane grew {} pt",
            l.right() - left.right()
        );
        assert!(
            (0.0..=8.0).contains(&(right.left() - r.left())),
            "{what}: the right panel grew {} pt",
            right.left() - r.left()
        );
        let b = h.rect("diagram find");
        assert!(
            h.app.chrome.diagram.contains_rect(b),
            "{what}: the box {b:?} is on the diagram"
        );
        assert!(b.width() >= 150.0, "{what}: the box is {b:?}");
        // No text of the box below the minimum.
        for (size, text) in h.small_text() {
            assert!(size >= crate::theme::MIN_TEXT, "{what}: {size} pt {text:?}");
        }
    }
}

#[test]
fn the_box_does_not_cover_the_corner_controls_or_the_magnifier() {
    let mut h = Harness::found(&many(), "o");
    let b = h.rect("diagram find");
    let mag = h.rect("diagram find magnifier");
    assert!(!b.intersects(mag), "the box {b:?} over the magnifier {mag:?}");
    // And the magnifier still takes a click with the box up.
    h.press("diagram find magnifier");
    h.wait(0.3);
    assert!(!h.has("diagram find box"));
}

// ---- the box page ----

/// The box page with its example program on the Code tab and the box's
/// projects available (the editor is the box's).
fn on_a_box() -> Harness {
    use crate::box_tests::{Bench, watch};
    let bench = Bench::new();
    let (state, _) = watch(&bench);
    let mut h = Harness::new(App::boxed());
    {
        let b = h.app.boxv.as_mut().unwrap();
        b.state = state;
        b.projects.available = Some(true);
    }
    h.app.chrome.show_code();
    h.wait(1.0);
    h
}

/// The name the block the box page's diagram has picked draws.
fn picked_name(h: &Harness) -> Option<String> {
    let v = box_view(h);
    match v.pick {
        Some(crate::st_view::Pick::Node(n)) => match &v.diagram().nodes[n.0 as usize].kind {
            NodeKind::Read { path } | NodeKind::Write { path } | NodeKind::Access { path } => {
                Some(path.clone())
            }
            NodeKind::Fb { instance, .. } => Some(instance.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn box_view(h: &Harness) -> &Viewer {
    h.app
        .boxv
        .as_ref()
        .unwrap()
        .view
        .as_ref()
        .expect("the box's diagram")
}

#[test]
fn on_the_box_page_ctrl_f_over_the_diagram_finds_and_lights_a_name() {
    let mut h = on_a_box();
    assert!(
        h.has("diagram find magnifier"),
        "the magnifier is on the box page too"
    );
    h.over_diagram();
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(h.has("diagram find box"), "Ctrl F opens it");
    assert!(h.app.chrome.find.is_none());
    h.frame(vec![Event::Text("conv".into())]);
    h.wait(1.5);
    assert_eq!(h.counter(), Some((1, 1)), "{:?}", h.words());
    let m = box_view(&h).find_matches();
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].what, "output");
    // Stepping onto it (the only one) picks and lights it.
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(1.0);
    assert_eq!(picked_name(&h).as_deref(), Some("CONVEYOR"), "picked");
    assert!(box_view(&h).highlighted().is_some(), "and lit");
    // Names only: the types in the program are no match.
    h.typed("TON");
    assert!(h.says("No matches"));
    // Several, stepping.
    h.typed("run");
    let n = h.counter().map_or(0, |c| c.1);
    assert!(n >= 1, "{:?}", h.words());
    // Escape closes and keeps the match.
    h.key(Modifiers::NONE, Key::Enter);
    h.wait(0.5);
    h.key(Modifiers::NONE, Key::Escape);
    h.wait(0.3);
    assert!(!h.has("diagram find box"));
    assert!(box_view(&h).highlighted().is_some());
}

#[test]
fn on_the_box_page_the_codes_find_still_opens_from_the_code() {
    let mut h = on_a_box();
    h.frame(vec![Event::PointerGone]);
    h.frame(vec![]);
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(h.app.chrome.find.is_some());
    assert!(!h.has("diagram find box"));
}

#[test]
fn on_the_box_page_the_magnifier_and_the_row_clicks_work() {
    let mut h = on_a_box();
    h.press("diagram find magnifier");
    h.wait(0.3);
    assert!(h.has("diagram find box"));
    h.frame(vec![Event::Text("o".into())]);
    h.wait(1.5);
    let (_, m) = h.counter().expect("some names have an o");
    assert!(m >= 2, "{:?}", h.words());
    h.press("diagram find row 1");
    h.wait(1.5);
    assert_eq!(h.counter().map(|c| c.0), Some(2));
    let want = box_view(&h).find_matches()[1].name.clone();
    assert_eq!(picked_name(&h), Some(want), "the row's block is picked");
}

#[test]
fn on_the_box_page_the_find_leaves_the_panels_their_width() {
    let mut h = on_a_box();
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.3);
    let (left, right) = (h.rect("left"), h.rect("right"));
    h.over_diagram();
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    h.frame(vec![Event::Text("o".into())]);
    h.wait(1.0);
    for _ in 0..16 {
        h.key(Modifiers::NONE, Key::Tab);
        h.wait(0.1);
    }
    let (l, r) = (h.rect("left"), h.rect("right"));
    assert!((0.0..=8.0).contains(&(l.right() - left.right())), "left grew");
    assert!((0.0..=8.0).contains(&(right.left() - r.left())), "right grew");
    assert!(h.app.chrome.diagram.contains_rect(h.rect("diagram find")));
    let _: Rect = h.rect("diagram find");
}

#[test]
fn on_a_box_page_without_projects_the_magnifier_and_ctrl_f_agree() {
    use crate::box_tests::{Bench, watch};
    let bench = Bench::new();
    let (state, _) = watch(&bench);
    let mut h = Harness::new(App::boxed());
    h.app.boxv.as_mut().unwrap().state = state;
    h.app.chrome.show_code();
    h.wait(1.0);
    assert!(
        h.has("diagram find magnifier"),
        "the diagram offers its magnifier"
    );
    h.over_diagram();
    h.key(Modifiers::COMMAND, Key::F);
    h.wait(0.3);
    assert!(
        h.has("diagram find box"),
        "Ctrl F over a diagram that has a magnifier opens the diagram's find (the code's find opened: {})",
        h.app.chrome.find.is_some()
    );
}

#[test]
fn on_a_box_page_without_projects_the_magnifier_opens_the_find() {
    use crate::box_tests::{Bench, watch};
    let bench = Bench::new();
    let (state, _) = watch(&bench);
    let mut h = Harness::new(App::boxed());
    h.app.boxv.as_mut().unwrap().state = state;
    h.app.chrome.show_code();
    h.wait(1.0);
    h.press("diagram find magnifier");
    h.wait(0.3);
    assert!(h.has("diagram find box"));
}
