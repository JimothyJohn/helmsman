//! What the Code editor shows is what its inputs say, frame for frame,
//! whatever it keeps between frames: a new token colour, a diagnostic, a
//! hint, a fold, a find mark, the current line, an added line, the theme,
//! the scale and the width each change the picture on the next frame, and
//! two editors never show each other's. And what a running page asks of
//! the frame clock and of the requirement tests: a running simulation
//! asks for a frame about once a scan (never faster than 33 ms nor slower
//! than 250 ms), a wire's flow asks for its own, the tests of an edit run
//! the frame after its errors show, and the same build, plant and scan
//! period are not tested twice.
//!
//! The editor half drives `st_editor` as the page does and compares each
//! frame to an editor that never saw the earlier states (the same inputs
//! in a fresh egui context): a picture that depends on what was drawn
//! before is a stale one.

use std::time::Duration;

use eframe::egui::{self, Event, Key, Modifiers, Vec2};

use super::Harness;
use crate::agent_marks::StMarks;
use crate::app::App;
use crate::editor::{self, Chrome};
use crate::find::Find;

// ---- the editor on its own ----

/// Wide enough to keep the long line below it on one row; narrow
/// enough to wrap it.
const WIDE: f32 = 520.0;
const NARROW: f32 = 190.0;

/// Lines 2 and 5 open a fold, 6 holds the word that the edits below change,
/// 8 is long enough to wrap in a narrow pane.
const BASE: &str = "PROGRAM p\nVAR\n  x : BOOL;\nEND_VAR\nIF x THEN\n  x := FALSE;\nEND_IF;\n  (* a comment long enough that it wraps when the pane is narrow, and not when wide *)\nEND_PROGRAM\n";

/// One editor: its id, its text and what the page tells it about.
#[derive(Clone)]
struct Pane {
    id: &'static str,
    text: String,
    diags: Vec<(u32, u32)>,
    warns: Vec<(u32, u32)>,
    chrome: Chrome,
}

impl Pane {
    fn new(id: &'static str, text: &str) -> Self {
        Self {
            id,
            text: text.into(),
            diags: vec![],
            warns: vec![],
            chrome: Chrome::default(),
        }
    }
}

/// An egui context that draws panes the way the page does.
struct Rig {
    ctx: egui::Context,
    time: f64,
    width: f32,
}

impl Rig {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        Self {
            ctx,
            time: 0.0,
            width: WIDE,
        }
    }

    /// One frame with `panes` one above the other; what it drew, as text.
    fn frame(&mut self, panes: &mut [&mut Pane]) -> Vec<String> {
        self.frame_with(panes, vec![])
    }

    fn frame_with(&mut self, panes: &mut [&mut Pane], events: Vec<Event>) -> Vec<String> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(900.0, 1400.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.time += 1.0 / 60.0;
        let width = self.width;
        let mut out = self.ctx.run_ui(input, |ui| {
            for p in panes.iter_mut() {
                let p: &mut Pane = p;
                ui.allocate_ui(Vec2::new(width, 300.0), |ui| {
                    editor::st_editor(
                        ui,
                        egui::Id::NULL.with(p.id),
                        &mut p.text,
                        &p.diags,
                        &p.warns,
                        usize::MAX,
                        &mut p.chrome,
                    );
                });
            }
        });
        out.textures_delta.clear();
        let mut sig = Vec::new();
        for c in &out.shapes {
            walk(&c.shape, &mut sig);
        }
        sig
    }

    /// Frames until the page settles (a width read back from the last one).
    fn settle(&mut self, panes: &mut [&mut Pane]) -> Vec<String> {
        let mut last = Vec::new();
        for _ in 0..5 {
            last = self.frame(panes);
        }
        last
    }
}

/// Everything about a shape that a user sees: text with each run's colour
/// and ground, the rest as it is.
fn walk(s: &egui::Shape, out: &mut Vec<String>) {
    match s {
        egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
        egui::Shape::Text(t) => {
            let job = &t.galley.job;
            let runs: Vec<String> = job
                .sections
                .iter()
                .map(|sec| {
                    format!(
                        "{}..{} {:?} {:?} {:?} {:?}",
                        sec.byte_range.start.0,
                        sec.byte_range.end.0,
                        sec.format.color,
                        sec.format.background,
                        sec.format.underline,
                        sec.format.font_id,
                    )
                })
                .collect();
            out.push(format!(
                "text {:?} at {:.1},{:.1} rows {} size {:.1}x{:.1} [{}]",
                job.text,
                t.pos.x,
                t.pos.y,
                t.galley.rows.len(),
                t.galley.size().x,
                t.galley.size().y,
                runs.join("; "),
            ));
        }
        other => {
            let d = format!("{other:?}");
            // An invisible rect (the scroll bar's fading track) is no picture.
            if !d.contains("fill: #00_00_00_00, stroke: Stroke { width: 0.0") {
                out.push(d);
            }
        }
    }
}

/// Panics naming the first drawn thing `a` and `b` differ in.
#[track_caller]
fn same(what: &str, a: &[String], b: &[String]) {
    let cut = |s: &str| s.chars().take(700).collect::<String>();
    for k in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(k), b.get(k));
        assert!(
            x == y,
            "{what}: shape {k} of {} / {} differs\n  got:  {}\n  want: {}",
            a.len(),
            b.len(),
            x.map_or("nothing".into(), |s| cut(s)),
            y.map_or("nothing".into(), |s| cut(s)),
        );
    }
}

/// The drawn text of the editor's own galley (the text, not the gutter).
fn editor_runs<'a>(sig: &'a [String], text: &str) -> Vec<&'a String> {
    let head = format!("text {text:?} at");
    sig.iter().filter(|l| l.starts_with(&head)).collect()
}

/// A change a user or the page can make to an editor's inputs.
type Change = fn(&mut Rig, &mut Pane);

/// Each input the picture depends on, with a change to it.
fn inputs() -> Vec<(&'static str, Change)> {
    vec![
        ("a new token colour in the text", |_, p| {
            p.text = p.text.replace("FALSE", "xxxxx");
        }),
        ("a keyword typed where a name was", |_, p| {
            p.text = p.text.replace("IF x", "IF TRUE");
        }),
        ("a new error", |_, p| p.diags = vec![(6, 3)]),
        ("a new warning", |_, p| p.warns = vec![(6, 3)]),
        ("a new hint", |_, p| {
            p.text = p.text.replace("  x : BOOL;", "  spare : INT;\n  x : BOOL;");
        }),
        ("a find mark", |_, p| {
            let mut f = Find::default();
            f.query = "x".into();
            p.chrome.find = Some(f);
        }),
        ("the current line moving", |_, p| p.chrome.line = Some(6)),
        ("a line the Agent added", |_, p| {
            p.chrome.st_marks = Some(StMarks {
                after: p.text.clone(),
                added: vec![6],
                removed: vec![],
            });
        }),
        ("the light theme", |r, _| {
            r.ctx.set_visuals(egui::Visuals::light());
        }),
        ("a new scale", |r, _| r.ctx.set_pixels_per_point(2.0)),
        ("a narrower pane", |r, _| r.width = NARROW),
        ("word wrap switched off", |_, p| p.chrome.wrap = false),
    ]
}

/// The picture after `change`, the very next frame, and settled, and the
/// same inputs in a context that never drew anything else, settled.
fn warm_and_fresh(change: Change) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
    let mut warm = Rig::new();
    let mut p = Pane::new("ed", BASE);
    let before = warm.settle(&mut [&mut p]);
    change(&mut warm, &mut p);
    let next = warm.frame(&mut [&mut p]);
    let mut settled = next.clone();
    for _ in 0..4 {
        settled = warm.frame(&mut [&mut p]);
    }
    let mut fresh = Rig::new();
    let mut q = Pane::new("ed", BASE);
    change(&mut fresh, &mut q);
    let fresh = fresh.settle(&mut [&mut q]);
    (before, next, settled, fresh)
}

#[test]
fn every_input_changes_what_the_editor_shows_and_the_picture_is_the_fresh_one() {
    for (what, change) in inputs() {
        let (before, _, settled, fresh) = warm_and_fresh(change);
        assert_ne!(before, settled, "{what}: it changes nothing on screen");
        same(&format!("{what} (settled)"), &settled, &fresh);
    }
}

#[test]
fn the_frame_after_an_edit_or_a_new_mark_already_shows_it() {
    // The inputs the very next frame must show: not a width (read back
    // from the frame before) and not the scale (egui applies it a frame
    // later).
    for (what, change) in inputs() {
        if what.contains("narrower") || what.contains("scale") {
            continue;
        }
        let (_, next, _, fresh) = warm_and_fresh(change);
        same(&format!("{what} (first frame)"), &next, &fresh);
    }
}

#[test]
fn a_typed_token_has_its_new_colour_on_the_same_frame_in_the_text_and_the_gutter() {
    // The same length on the same line: a cache keyed by length or by
    // line count would keep the old colours.
    let mut rig = Rig::new();
    let mut p = Pane::new("ed", "x := 1;\nfoo := 2;\n");
    let before = rig.settle(&mut [&mut p]);
    p.text = "x := 1;\nIF  := 2;\n".into();
    let same_frame = rig.frame(&mut [&mut p]);
    assert_ne!(
        editor_runs(&before, "x := 1;\nfoo := 2;\n"),
        editor_runs(&same_frame, "x := 1;\nIF  := 2;\n"),
        "the keyword is not drawn as the name was"
    );
    let mut fresh = Rig::new();
    let mut q = Pane::new("ed", "x := 1;\nIF  := 2;\n");
    same("text and gutter", &same_frame, &fresh.settle(&mut [&mut q]));

    // A line added: the gutter has another number the same frame.
    p.text.push_str("y := 3;\n");
    let more = rig.frame(&mut [&mut p]);
    assert!(
        more.iter().any(|l| l.contains("3\\n  4")),
        "the gutter numbers three lines: {:?}",
        more.iter().filter(|l| l.contains("\\n2")).collect::<Vec<_>>()
    );
}

#[test]
fn a_hint_is_marked_the_frame_its_variable_is_declared_and_goes_when_it_is_used() {
    let mut rig = Rig::new();
    let mut p = Pane::new("ed", BASE);
    let plain = rig.settle(&mut [&mut p]);
    assert!(p.chrome.rect("hint 3").is_none(), "nothing to hint at");
    p.text = BASE.replace("  x : BOOL;", "  spare : INT;\n  x : BOOL;");
    rig.frame(&mut [&mut p]);
    let band = p.chrome.rect("hint 3").expect("line 3 is marked");
    assert!(band.height() > 0.0);
    p.text = p.text.replace("END_IF;", "END_IF;\nspare := spare + 1;");
    p.chrome.hits.clear();
    let used = rig.settle(&mut [&mut p]);
    assert!(p.chrome.rect("hint 3").is_none(), "used, the hint is gone");
    let mut fresh = Rig::new();
    let mut q = Pane::new("ed", &p.text);
    same(
        "used, as an editor that never hinted",
        &used,
        &fresh.settle(&mut [&mut q]),
    );
    assert_ne!(plain, used);
}

#[test]
fn a_fold_closes_and_opens_the_picture_it_was_and_hides_the_lines_inside() {
    let mut rig = Rig::new();
    let mut p = Pane::new("ed", BASE);
    let open = rig.settle(&mut [&mut p]);
    p.chrome.folds.toggle(2);
    let shut = rig.settle(&mut [&mut p]);
    assert_ne!(open, shut, "folding changes what is drawn");
    assert!(
        p.chrome.rect("folded 2").is_some(),
        "and the mark says lines are hidden"
    );
    // The gutter has no number for the hidden line: it is one shorter.
    let numbered = |sig: &[String]| {
        sig.iter()
            .find(|l| l.contains("  1\\n"))
            .cloned()
            .unwrap_or_default()
    };
    assert_ne!(numbered(&open), numbered(&shut), "the numbers follow the fold");
    p.chrome.folds.toggle(2);
    p.chrome.hits.clear();
    let again = rig.settle(&mut [&mut p]);
    same("opened again", &again, &open);
    assert!(p.chrome.rect("folded 2").is_none());
}

#[test]
fn two_editors_with_different_text_never_show_each_others_highlight() {
    let a_text = "a := TRUE;\nIF a THEN b := 1; END_IF;\n";
    let b_text = "(* only a comment *)\nc := 1.5;\n";
    let alone = |text: &str| {
        let mut rig = Rig::new();
        let mut p = Pane::new("only", text);
        let sig = rig.settle(&mut [&mut p]);
        editor_runs(&sig, text)
            .into_iter()
            .map(|l| strip_pos(l))
            .collect::<Vec<_>>()
    };
    let (want_a, want_b) = (alone(a_text), alone(b_text));
    assert!(!want_a.is_empty() && !want_b.is_empty());
    assert_ne!(want_a, want_b);

    let mut rig = Rig::new();
    let mut a = Pane::new("a", a_text);
    let mut b = Pane::new("b", b_text);
    for round in 0..3 {
        // Both orders: the editor drawn last must not leave its cache to
        // the other.
        let sig = if round % 2 == 0 {
            rig.settle(&mut [&mut a, &mut b])
        } else {
            rig.settle(&mut [&mut b, &mut a])
        };
        let got = |t: &str| {
            editor_runs(&sig, t)
                .into_iter()
                .map(|l| strip_pos(l))
                .collect::<Vec<_>>()
        };
        assert_eq!(got(a_text), want_a, "round {round}: editor a");
        assert_eq!(got(b_text), want_b, "round {round}: editor b");
    }
    // An edit in one leaves the other as it was, and the other's own
    // text is not coloured with the first's runs.
    let b_edit = "(* only a comment *)\nIF c THEN c := 2.5; END_IF;\n";
    b.text = b_edit.into();
    let sig = rig.frame(&mut [&mut a, &mut b]);
    let got = |t: &str| {
        editor_runs(&sig, t)
            .into_iter()
            .map(|l| strip_pos(l))
            .collect::<Vec<_>>()
    };
    assert_eq!(got(a_text), want_a, "a is untouched by b's edit");
    assert_eq!(got(b_edit), alone(b_edit), "b shows its own edit");
    // And a's error does not mark b.
    a.diags = vec![(1, 1)];
    let sig = rig.settle(&mut [&mut a, &mut b]);
    let got_b = editor_runs(&sig, b_edit)
        .into_iter()
        .map(|l| strip_pos(l))
        .collect::<Vec<_>>();
    assert_eq!(got_b, alone(b_edit), "a's error is not drawn in b");
    assert_ne!(
        editor_runs(&sig, a_text)
            .into_iter()
            .map(|l| strip_pos(l))
            .collect::<Vec<_>>(),
        want_a,
        "but it is in a"
    );
}

/// A drawn line without where it was drawn (two panes are one above the other).
fn strip_pos(l: &str) -> String {
    let at = l.find(" at ").unwrap_or(0);
    let rest = &l[at..];
    let from = rest.find(" rows ").unwrap_or(0);
    format!("{}{}", &l[..at], &rest[from..])
}

// ---- the frame clock of a running simulation ----

/// A page of the simulation with the program running, wait over.
fn running() -> Harness {
    let mut h = Harness::new(App::sim());
    h.app.chrome.show_code();
    h.wait(0.5);
    assert!(h.app.sim.as_ref().unwrap().session.running);
    h
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// A program that does nothing visible: no output ever true, so no wire
/// flows and nothing flashes.
fn idle_program(h: &mut Harness) {
    {
        let v = h.app.sim.as_mut().unwrap();
        v.proj.create("quiet", None);
        v.proj.files.insert(
            "main.st".into(),
            "PROGRAM quiet\nVAR_INPUT go : BOOL; END_VAR\nVAR_OUTPUT out : BOOL; END_VAR\nout := go AND NOT go;\nEND_PROGRAM\n"
                .into(),
        );
        v.proj.save_as("quiet", None);
        v.open_project("quiet");
    }
    h.wait(0.5);
}

#[test]
fn an_idle_running_simulation_asks_for_a_frame_about_once_a_scan_held_between_33_and_250_ms() {
    for (period, want) in [(10_u64, 33.0), (50, 50.0), (100, 100.0), (400, 250.0)] {
        let mut h = Harness::new(App::sim());
        idle_program(&mut h);
        h.app.sim.as_mut().unwrap().session.set_period(period);
        h.wait(1.0);
        let session = &h.app.sim.as_ref().unwrap().session;
        assert!(session.running, "period {period}: it is running");
        let got = ms(h.repaint_in);
        assert!(
            (32.0..=250.5).contains(&got),
            "period {period} ms: the next frame is asked for in {got} ms"
        );
        assert!(
            (got - want).abs() < 1.0,
            "period {period} ms: asked for a frame in {got} ms, not about {want}"
        );
    }
}

#[test]
fn a_stopped_simulation_asks_for_no_continuous_frames() {
    let mut h = running();
    h.press("stop");
    h.wait(1.0);
    assert!(
        h.repaint_in > Duration::from_millis(250),
        "stopped, the next frame is asked for in {:?}",
        h.repaint_in
    );
}

#[test]
fn while_a_wire_flows_the_page_asks_for_a_frame_within_33_ms() {
    // The traffic-light example drives lamps from a timer: its wires flow.
    let mut h = Harness::new(App::sim());
    h.wait(1.5);
    let mut flowing = 0;
    for _ in 0..240 {
        h.frame(vec![]);
        // A frame in which something animates says so within 33 ms.
        let got = ms(h.repaint_in);
        if got <= 33.5 {
            flowing += 1;
        }
    }
    assert!(
        flowing > 0,
        "something flows in the example, and the page says so"
    );
    assert!(h.app.sim.as_ref().unwrap().session.running, "it is still running");
}

#[test]
fn the_frame_interval_is_the_scan_period_held_between_33_and_250_ms_and_within_32_scans() {
    let mut h = Harness::new(App::sim());
    idle_program(&mut h);
    for period in [1_u64, 2, 5, 33, 250, 1000] {
        h.app.sim.as_mut().unwrap().session.set_period(period);
        h.wait(0.6);
        let want = period.clamp(33, 250).min(period * 32);
        #[allow(clippy::cast_precision_loss)]
        let want = want as f64;
        let got = ms(h.repaint_in);
        assert!(
            (got - want).abs() < 1.5,
            "period {period} ms: a frame in {got} ms, not {want}"
        );
    }
}

/// Frames the way the page is given them: each as late as the last one
/// said it could wait, for `secs` of page time.
fn drive(h: &mut Harness, secs: f64) {
    let end = h.time + secs;
    while h.time < end {
        let wait = h.repaint_in.as_secs_f64().clamp(1.0 / 60.0, 1.0);
        h.time += wait - 1.0 / 60.0;
        h.frame(vec![]);
    }
}

#[test]
fn at_the_lower_frame_rate_a_running_simulation_still_scans_in_step_with_the_clock() {
    for period in [10_u64, 50, 100, 250] {
        let mut h = Harness::new(App::sim());
        idle_program(&mut h);
        h.app.sim.as_mut().unwrap().session.set_period(period);
        drive(&mut h, 0.5);
        let from = h.app.sim.as_ref().unwrap().session.scans;
        let t0 = h.time;
        drive(&mut h, 4.0);
        let scans = h.app.sim.as_ref().unwrap().session.scans - from;
        let elapsed_ms = (h.time - t0) * 1000.0;
        #[allow(clippy::cast_precision_loss)]
        let want = elapsed_ms / period as f64;
        #[allow(clippy::cast_precision_loss)]
        let got = scans as f64;
        assert!(
            (got - want).abs() <= want * 0.15 + 3.0,
            "period {period} ms: {got} scans in {elapsed_ms:.0} ms of page time, about {want:.0} expected"
        );
    }
}

// ---- the requirement tests of an edit ----

const MAIN: &str = "PROGRAM lamp\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nlamp := FALSE;\nEND_PROGRAM\n";
const TEST_OFF: &str = "(* The lamp stays off while start is held. *)\nPROGRAM test_lamp\nVAR_INPUT lamp : BOOL; END_VAR\nVAR_OUTPUT start : BOOL; done : BOOL; END_VAR\nVAR n : INT; lamp_stays_off : ASSERT; END_VAR\nstart := TRUE;\nn := n + 1;\nIF n > 3 THEN lamp_stays_off(COND := NOT lamp); done := TRUE; END_IF;\nEND_PROGRAM\n";

/// Project `mine` with `MAIN` and a test that is green on it, in the
/// Code tab.
fn tested() -> Harness {
    let mut h = Harness::new(App::sim());
    h.app.chrome.show_code();
    {
        let v = h.app.sim.as_mut().unwrap();
        v.proj.create("mine", None);
        v.proj.files.insert("main.st".into(), MAIN.into());
        v.proj.add_file("test_lamp.st", TEST_OFF.into());
        v.proj.save();
        v.open_project("mine");
    }
    h.wait(0.5);
    let sim = h.app.sim.as_ref().unwrap();
    assert!(sim.tests.ran && sim.tests.rows.len() == 1, "{:?}", sim.tests);
    assert!(sim.tests.rows[0].passed(), "green to start with");
    h
}

fn passed(h: &Harness) -> bool {
    h.app.sim.as_ref().unwrap().tests.rows[0].passed()
}

/// The first frame (counting from the typing) in which `done` holds.
fn frames_until(h: &mut Harness, what: &str, done: impl Fn(&Harness) -> bool) -> u32 {
    for n in 1..=240 {
        h.frame(vec![]);
        if done(h) {
            return n;
        }
    }
    panic!("never: {what}");
}

/// Types `text` over the open file as a user does: the editor focused,
/// everything selected, the text typed in one go.
fn type_over(h: &mut Harness, text: &str) {
    let editor = h.editor_id();
    h.ctx.memory_mut(|m| m.request_focus(editor));
    h.frame(vec![]);
    h.key(Modifiers::COMMAND, Key::A);
    h.frame(vec![Event::Text(text.into())]);
    assert_eq!(
        h.app.sim.as_ref().unwrap().proj.files["main.st"],
        text,
        "the text typed is the file"
    );
}

/// Types an edit that changes the verdict (the lamp now follows start) and
/// counts the frames until the verdict is the new one.
fn frames_to_the_verdict() -> u32 {
    let mut h = tested();
    type_over(&mut h, &MAIN.replace("lamp := FALSE;", "lamp := start;"));
    assert!(passed(&h), "typing runs no test");
    frames_until(&mut h, "the verdict follows the edit", |h| !passed(h))
}

/// Types a broken edit and counts the frames until the page tells the error.
fn frames_to_the_error() -> u32 {
    let mut h = tested();
    h.messages();
    let before = h.app.sim.as_ref().unwrap().log.errors();
    type_over(&mut h, &MAIN.replace("lamp := FALSE;", "lamp := ;"));
    frames_until(&mut h, "the error is told", |h| {
        h.app.sim.as_ref().unwrap().log.errors() > before
    })
}

#[test]
fn the_tests_of_an_edit_run_the_frame_after_the_one_that_checked_it() {
    let (check, tests) = (frames_to_the_error(), frames_to_the_verdict());
    // The pause is 0.35 s: a frame in sixty a second, 21 frames and a bit.
    assert!(
        (20..=26).contains(&check),
        "the check comes after the typing pause: frame {check}"
    );
    assert_eq!(
        tests,
        check + 1,
        "the check is frame {check}; the tests are not run in it but in the next, not {tests}"
    );
}

#[test]
fn the_frame_that_shows_an_error_leaves_the_test_results_as_they_were() {
    let mut h = tested();
    h.messages();
    let results = h.app.sim.as_ref().unwrap().tests.clone();
    let before = h.app.sim.as_ref().unwrap().log.errors();
    type_over(&mut h, &MAIN.replace("lamp := FALSE;", "lamp := ;"));
    frames_until(&mut h, "the error is told", |h| {
        h.app.sim.as_ref().unwrap().log.errors() > before
    });
    assert!(h.drew("lamp := ;"), "the error's line is on the page");
    assert_eq!(
        h.app.sim.as_ref().unwrap().tests,
        results,
        "the tests have not been run in the frame that checked the edit"
    );
}

#[test]
fn an_edit_still_pending_defers_the_tests_and_the_last_one_is_the_one_tested() {
    let mut h = tested();
    type_over(&mut h, &MAIN.replace("lamp := FALSE;", "lamp := start;"));
    // More typing every 0.2 s, inside the pause: nothing is checked, so no
    // test runs while it goes on.
    for k in 0..6 {
        h.wait(0.2);
        h.frame(vec![Event::Text(" ".into())]);
        assert!(passed(&h), "keystroke {k}: a pending edit has no test run");
    }
    frames_until(&mut h, "the last edit is tested", |h| !passed(h));
    let text = &h.app.sim.as_ref().unwrap().proj.files["main.st"];
    assert!(
        text.ends_with("END_PROGRAM\n      "),
        "the tested text is the last typed: {text:?}"
    );
}

#[test]
fn a_keystroke_in_the_frame_that_checks_holds_the_tests_back_until_the_next_pause() {
    let check = frames_to_the_error();
    let mut h = tested();
    h.messages();
    let before = h.app.sim.as_ref().unwrap().log.errors();
    type_over(&mut h, &MAIN.replace("lamp := FALSE;", "lamp := start;"));
    // Up to the frame before the check.
    for _ in 0..check - 1 {
        h.frame(vec![]);
    }
    assert!(passed(&h));
    // A keystroke arrives in the frame that checks the edit before it: the
    // tests, due on the next, wait for the edit pending now.
    h.frame(vec![Event::Text(" ".into())]);
    assert!(passed(&h));
    h.frame(vec![]);
    assert!(passed(&h), "an edit is pending: the tests wait for it");
    let more = frames_until(&mut h, "the tests run", |h| !passed(h));
    assert!(more >= 20, "after the new pause, not at once: {more} frames");
    assert_eq!(
        h.app.sim.as_ref().unwrap().log.errors(),
        before,
        "no error was made"
    );
}

// ---- the same tests are not run twice ----

/// Forgets the tests' results, then runs them as the page does after an
/// edit: whether they come back says whether they were run again.
fn reruns(h: &mut Harness) -> bool {
    let sim = h.app.sim.as_mut().unwrap();
    sim.tests = crate::requirements::Results::default();
    sim.run_tests();
    sim.tests.ran
}

#[test]
fn the_same_build_plant_and_scan_period_are_not_tested_again() {
    let mut h = tested();
    assert!(!reruns(&mut h), "nothing changed: no rerun");
    assert!(!reruns(&mut h), "still nothing: no rerun");
    h.wait(0.3);
    assert!(!reruns(&mut h), "frames in between change nothing");
}

type Edit = (&'static str, fn(&mut Harness));

#[test]
fn a_changed_test_file_the_plant_the_scan_period_or_the_build_runs_the_tests_again() {
    // Each change on its own, from a project whose tests are up to date.
    let changes: [Edit; 4] = [
        ("a test file", |h| {
            let sim = h.app.sim.as_mut().unwrap();
            sim.proj
                .files
                .insert("test_lamp.st".into(), TEST_OFF.replace("n > 3", "n > 4"));
        }),
        ("the plant", |h| {
            let sim = h.app.sim.as_mut().unwrap();
            sim.proj
                .files
                .insert(helmsman_project::PLANT.into(), "(* a plant *)\n".into());
        }),
        ("the scan period", |h| {
            h.app.sim.as_mut().unwrap().session.set_period(37);
        }),
        ("the program", |h| {
            let sim = h.app.sim.as_mut().unwrap();
            sim.proj
                .files
                .insert("main.st".into(), MAIN.replace("lamp := FALSE;", "lamp := start;"));
        }),
    ];
    for (what, change) in changes {
        let mut h = tested();
        assert!(!reruns(&mut h), "{what}: up to date to begin with");
        change(&mut h);
        assert!(reruns(&mut h), "{what} changed and the tests did not run again");
        assert!(!reruns(&mut h), "{what}: and then they are up to date");
    }
}

#[test]
fn a_changed_test_file_changes_the_verdict_after_the_pause() {
    let mut h = tested();
    // A test that was green is made to demand the opposite.
    let flipped = TEST_OFF.replace("NOT lamp", "lamp");
    h.app
        .sim
        .as_mut()
        .unwrap()
        .proj
        .files
        .insert("test_lamp.st".into(), flipped);
    h.app.sim.as_mut().unwrap().run_tests();
    assert!(!passed(&h), "the new test is run, not the verdict of the old");
}

#[test]
fn deploy_gets_fresh_test_results_whatever_the_page_remembers() {
    let mut h = tested();
    // The page's own memory of the tests is wrong: a red test, said green.
    let red = TEST_OFF.replace("NOT lamp", "lamp");
    h.app
        .sim
        .as_mut()
        .unwrap()
        .proj
        .files
        .insert("test_lamp.st".into(), red);
    // Not yet run: the page's results are the green ones of before.
    assert!(passed(&h));
    h.key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Enter);
    h.wait(0.3);
    let sim = h.app.sim.as_ref().unwrap();
    let notice = sim.notice.clone().unwrap_or_default();
    assert!(
        notice.contains("Requirement test test_lamp:") && notice.ends_with("is red."),
        "deploy ran the tests it was about to ship with: {notice}"
    );
}

#[test]
fn use_this_code_gets_fresh_test_results_too() {
    let mut h = tested();
    // Deploy with a red test: the page remembers it red.
    let red = TEST_OFF.replace("NOT lamp", "lamp");
    h.app
        .sim
        .as_mut()
        .unwrap()
        .proj
        .files
        .insert("test_lamp.st".into(), red);
    h.app.sim.as_mut().unwrap().run_tests();
    h.key(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Enter);
    h.wait(0.3);
    {
        let sim = h.app.sim.as_mut().unwrap();
        assert!(!sim.tests.rows[0].passed(), "red to begin with");
        // The test is then fixed in the files, and the page not told.
        sim.proj.files.insert("test_lamp.st".into(), TEST_OFF.into());
    }
    h.app.sim.as_mut().unwrap().notice = None;
    h.app.sim.as_mut().unwrap().take_code(
        "FUNCTION_BLOCK helper\nVAR_INPUT x : BOOL; END_VAR\nVAR_OUTPUT y : BOOL; END_VAR\ny := x;\nEND_FUNCTION_BLOCK\n"
            .into(),
    );
    h.wait(0.3);
    let notice = h.app.sim.as_ref().unwrap().notice.clone().unwrap_or_default();
    assert!(
        !notice.contains("is red"),
        "the test is green now; the red of before is not told: {notice}"
    );
}
