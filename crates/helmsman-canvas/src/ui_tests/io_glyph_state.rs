//! The I/O tab's glyphs say a BOOL's state in their shape (Nick,
//! 2026-12-02): an input drawn as a switch or a selector is thrown to one
//! side when on and to the other when off, and an output lamp has rays
//! only when on. Read from what the page paints: the texture and the
//! mirroring of the mesh at the card's left edge. Both views of the tab.

use eframe::egui::{Pos2, Rect, Shape, TextureId};

use super::io_one_line::{disc_under, point_glyph};
use super::{App, Harness};
use crate::editor::Pane;

/// A switch, a selector and a push button in, a number in; a lamp per
/// BOOL in the lamp's own follow, a plain BOOL output, a number out.
const PLANT: &str = "\
PROGRAM p
VAR_INPUT feed_sw : BOOL; mode_sel : BOOL; jog_button : BOOL; level : INT; END_VAR
VAR_OUTPUT feed_lamp : BOOL; sel_lamp : BOOL; always_lamp : BOOL; speed : INT; END_VAR
feed_lamp := feed_sw;
sel_lamp := mode_sel;
always_lamp := TRUE;
speed := level + 1;
END_PROGRAM
";

/// What one painted glyph is: its texture, and whether it is drawn
/// mirrored (the left side of the picture on the right of its rect).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    texture: TextureId,
    mirrored: bool,
}

/// The looks of every textured mesh inside `area`.
fn looks(h: &Harness, area: Rect) -> Vec<Look> {
    fn walk(s: &Shape, area: Rect, out: &mut Vec<Look>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, out)),
            Shape::Mesh(m) if m.texture_id != TextureId::default() => {
                let mut r = Rect::NOTHING;
                for v in &m.vertices {
                    r.extend_with(v.pos);
                }
                if !area.contains_rect(r) {
                    return;
                }
                let left = m
                    .vertices
                    .iter()
                    .min_by(|a, b| a.pos.x.total_cmp(&b.pos.x))
                    .unwrap();
                out.push(Look {
                    texture: m.texture_id,
                    mirrored: left.uv.x > 0.5,
                });
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, area, &mut out);
    }
    out
}

/// The look of `name`'s glyph as painted now; every mesh in its place
/// must agree (a glyph painted twice must not paint two shapes).
fn look(h: &Harness, name: &str) -> Look {
    let (r, _) = point_glyph(h, name);
    let all = looks(h, r.expand(0.5));
    assert!(!all.is_empty(), "{name}: a glyph is painted");
    assert!(
        all.iter().all(|l| *l == all[0]),
        "{name}: every paint of its glyph agrees, got {all:?}"
    );
    all[0]
}

fn tab(grid: bool) -> Harness {
    let mut h = Harness::new(App::sim());
    h.size.y = 1500.0;
    h.app.chrome.dock(Pane::Io, true);
    h.app.sim.as_mut().unwrap().load(PLANT, "test");
    for _ in 0..3 {
        h.app.sim.as_mut().unwrap().session.step();
    }
    h.wait(0.3);
    h.press("tab io");
    if grid {
        h.press("io grid");
    }
    h.wait(0.5);
    h
}

fn park(h: &mut Harness) {
    h.frame(vec![eframe::egui::Event::PointerMoved(Pos2::new(700.0, 600.0))]);
    h.wait(0.5);
}

/// Flip input `name` with a click of its glyph and let the scan follow.
fn flip(h: &mut Harness, name: &str) {
    let at = super::io_cards::icon(h, name).center();
    h.click(at);
    h.wait(0.3);
    for _ in 0..3 {
        h.app.sim.as_mut().unwrap().session.step();
    }
    park(h);
}

fn is_on(h: &Harness, name: &str) -> bool {
    h.app.sim.as_ref().unwrap().session.value(name) == Some(helmsman_iec::Value::Bool(true))
}

fn switches_and_lamps(grid: bool) {
    let mut h = tab(grid);
    park(&mut h);
    let view = if grid { "grid" } else { "list" };
    let plain = look(&h, "jog_button");
    let number = look(&h, "level");
    let lamp_on_art = look(&h, "always_lamp");
    let s = &h.app.sim.as_ref().unwrap().session;
    assert!(
        is_on(&h, "always_lamp") && !is_on(&h, "feed_sw"),
        "{:?} {:?}",
        s.value("always_lamp"),
        s.value("feed_sw")
    );

    // Off: both inputs mirrored; the lamps that follow them are bare.
    let (sw_off, sel_off, lamp_off) = (look(&h, "feed_sw"), look(&h, "mode_sel"), look(&h, "feed_lamp"));
    assert!(
        sw_off.mirrored,
        "{view}: a switch that is off is thrown to the other side"
    );
    assert!(
        sel_off.mirrored,
        "{view}: a selector that is off is thrown to the other side"
    );
    assert!(!lamp_on_art.mirrored, "{view}: a lamp is never mirrored");
    assert_ne!(
        lamp_off.texture, lamp_on_art.texture,
        "{view}: a lamp that is off is another picture (no rays) than one that is on"
    );
    assert!(!lamp_off.mirrored);

    // On: the art as drawn.
    flip(&mut h, "feed_sw");
    flip(&mut h, "mode_sel");
    assert!(is_on(&h, "feed_sw") && is_on(&h, "mode_sel") && is_on(&h, "feed_lamp"));
    let (sw_on, sel_on, lamp_now) = (look(&h, "feed_sw"), look(&h, "mode_sel"), look(&h, "feed_lamp"));
    assert!(!sw_on.mirrored, "{view}: a switch that is on is thrown as drawn");
    assert!(
        !sel_on.mirrored,
        "{view}: a selector that is on is thrown as drawn"
    );
    assert_eq!(
        sw_on.texture, sw_off.texture,
        "{view}: the same switch art, only mirrored"
    );
    assert_eq!(
        lamp_now, lamp_on_art,
        "{view}: a lamp that is on has its rays, like any other on"
    );

    // And back off.
    flip(&mut h, "feed_sw");
    assert!(!is_on(&h, "feed_sw"));
    assert_eq!(look(&h, "feed_sw"), sw_off, "{view}: off again, mirrored again");
    assert_eq!(
        look(&h, "feed_lamp"),
        lamp_off,
        "{view}: the lamp loses its rays again"
    );

    // Nothing else changes with state: a push button and a number keep
    // their art.
    assert_eq!(look(&h, "jog_button"), plain);
    assert_eq!(look(&h, "level"), number);
    assert!(!plain.mirrored && !number.mirrored);
}

#[test]
fn in_the_list_a_switch_and_a_selector_throw_sides_and_a_lamp_loses_its_rays_when_off() {
    switches_and_lamps(false);
}

#[test]
fn in_the_grid_a_switch_and_a_selector_throw_sides_and_a_lamp_loses_its_rays_when_off() {
    switches_and_lamps(true);
}

/// The colours of the states (lit on a soft disc when on, dimmed with
/// none when off) stay with the new shapes.
#[test]
fn the_state_colours_and_the_disc_stay_with_the_new_shapes() {
    let mut h = tab(false);
    park(&mut h);
    let (r, c) = point_glyph(&h, "feed_sw");
    assert!(!disc_under(&h, r), "off: no disc");
    assert!(c.a() < 255, "off: dimmed, alpha {}", c.a());
    flip(&mut h, "feed_sw");
    let (r, c) = point_glyph(&h, "feed_sw");
    assert!(disc_under(&h, r), "on: on a soft disc");
    assert_eq!(c.a(), 255, "on: full colour");
    let (r, c) = point_glyph(&h, "feed_lamp");
    assert!(
        disc_under(&h, r) && c.a() == 255,
        "the lamp that follows is lit too"
    );
}

/// The lamp alone, so a failing switch cannot hide it: a lamp that is
/// off is another picture than the same lamp on, in either view, and
/// the lamp that is on is the one every on lamp shows.
#[test]
fn a_lamp_that_goes_off_loses_its_rays_in_the_list_and_the_grid() {
    for grid in [false, true] {
        let mut h = tab(grid);
        park(&mut h);
        let lit = look(&h, "always_lamp");
        let off = look(&h, "feed_lamp");
        assert_ne!(off.texture, lit.texture, "grid {grid}: off is bare, on has rays");
        flip(&mut h, "feed_sw");
        assert_eq!(look(&h, "feed_lamp"), lit, "grid {grid}: on again has its rays");
    }
}
