//! The header's menu glyph sits on the header's centre line (Nick,
//! 2026-12-01: "the hamburger menu isn't centered quite vertically next to
//! the Helmsman word mark, it looks too high"). Measured on what is
//! painted: the three lines of the menu glyph, the wordmark's mark and
//! name, and the Help glyph, not the rects the layout hands out.

use eframe::egui::{Pos2, Rect, Shape};

use super::{App, Harness};
use crate::theme::FLOAT_INSET;

/// How far apart two centre lines may be, points (the card and the name's
/// optical middle are judged more loosely, see their tests).
const TOL: f32 = 0.5;

/// The window widths the header is checked at: a desk, a tablet and a
/// phone (below [`crate::monitor::NARROW`] the wordmark is hidden).
const WIDTHS: [f32; 3] = [1400.0, 900.0, 420.0];

/// Every straight line painted with both ends inside `area`: its y values.
fn lines_in(h: &Harness, area: Rect) -> Vec<f32> {
    fn walk(s: &Shape, area: Rect, out: &mut Vec<f32>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, out)),
            Shape::LineSegment { points, .. }
                if points.iter().all(|p| area.contains(*p)) && (points[0].y - points[1].y).abs() < 1e-3 =>
            {
                out.push(points[0].y);
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, area, &mut out);
    }
    out.sort_by(f32::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    out
}

/// The vertical span of every shape painted (not a text) inside `area`
/// that is smaller than it: a glyph's ink.
fn shape_span(h: &Harness, area: Rect) -> Option<(f32, f32)> {
    fn walk(s: &Shape, area: Rect, out: &mut Option<(f32, f32)>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, out)),
            Shape::Text(_) | Shape::Noop => {}
            other => {
                let b = other.visual_bounding_rect();
                if b.is_positive() && area.contains_rect(b) && b.height() < area.height() * 0.99 {
                    let (lo, hi) = out.unwrap_or((f32::MAX, f32::MIN));
                    *out = Some((lo.min(b.min.y), hi.max(b.max.y)));
                }
            }
        }
    }
    let mut out = None;
    for c in &h.shapes {
        walk(&c.shape, area, &mut out);
    }
    out
}

/// The cap band and the x-height band of the 22 pt face, from where the
/// name's galley is painted: (cap top, baseline, x top).
fn bands(h: &Harness, area: Rect) -> Option<((f32, f32), (f32, f32))> {
    fn find(s: &Shape, area: Rect, out: &mut Option<Pos2>) {
        match s {
            Shape::Vec(v) => v.iter().for_each(|s| find(s, area, out)),
            Shape::Text(t) if t.galley.job.text == "Helmsman" && area.contains(t.pos) => *out = Some(t.pos),
            _ => {}
        }
    }
    let mut at = None;
    for c in &h.shapes {
        find(&c.shape, area, &mut at);
    }
    let at = at?;
    let span = |text: &str| {
        let g = h.ctx.fonts_mut(|f| {
            f.layout_no_wrap(
                text.to_string(),
                eframe::egui::FontId::proportional(22.0),
                eframe::egui::Color32::WHITE,
            )
        });
        let b = g.rows[0].visuals.mesh_bounds;
        (at.y + g.rows[0].pos.y + b.min.y, at.y + g.rows[0].pos.y + b.max.y)
    };
    Some((span("H"), span("x")))
}

fn mid((a, b): (f32, f32)) -> f32 {
    f32::midpoint(a, b)
}

/// The page as `light`, `width` wide, `hotkeys` shown or not, settled.
fn header_at(light: bool, width: f32, hotkeys: bool) -> Harness {
    let mut h = Harness::new(App::sim());
    h.size.x = width;
    h.app.chrome.light = light;
    h.app.chrome.hotkeys = hotkeys;
    h.wait(0.3);
    h
}

/// The vertical centre of the menu glyph's three painted lines.
fn glyph_centre(h: &Harness) -> f32 {
    let lines = lines_in(h, h.rect("bar menu"));
    assert_eq!(lines.len(), 3, "the menu glyph paints three lines: {lines:?}");
    mid((lines[0], lines[2]))
}

/// Every page this is checked on: (label, harness).
fn pages() -> Vec<(String, Harness)> {
    let mut out = Vec::new();
    for light in [false, true] {
        for width in WIDTHS {
            for hotkeys in [false, true] {
                out.push((
                    format!("light={light} width={width} hotkeys={hotkeys}"),
                    header_at(light, width, hotkeys),
                ));
            }
        }
    }
    out
}

/// The menu glyph's lines are on the same horizontal line as the wordmark's
/// encoder mark and name (a desk), and as the Help glyph at the other end
/// of the row (every width), within half a point, as painted.
#[test]
fn the_menu_glyph_is_on_the_line_of_the_wordmark_and_the_other_header_glyphs() {
    let mut problems = Vec::new();
    for (label, h) in pages() {
        let g = glyph_centre(&h);
        let help = shape_span(&h, h.rect("help"))
            .map(mid)
            .expect("the Help glyph is painted");
        if (g - help).abs() > TOL {
            problems.push(format!("{label}: menu glyph {g:.2} vs Help glyph {help:.2}"));
        }
        if h.has("mark") {
            let mark = h.rect("mark");
            let cell = Rect::from_min_size(mark.min, eframe::egui::vec2(30.0, 30.0));
            let encoder = shape_span(&h, cell)
                .map(mid)
                .expect("the encoder mark is painted");
            if (g - encoder).abs() > TOL {
                problems.push(format!("{label}: menu glyph {g:.2} vs encoder mark {encoder:.2}"));
            }
            let name = bands(&h, mark)
                .map(|(cap, _)| mid(cap))
                .expect("the name is painted");
            if (g - name).abs() > TOL {
                problems.push(format!(
                    "{label}: menu glyph {g:.2} vs the name's capital band {name:.2}"
                ));
            }
        } else {
            assert!(
                h.rect("bar menu").center().x < 80.0,
                "{label}: the glyph leads the row on a phone"
            );
        }
    }
    assert!(problems.is_empty(), "off the shared line: {problems:#?}");
}

/// The header is a card with room above its row and more below (the card's
/// corner), so a row centred on its own 48 pt sits high in the card. Every
/// painted thing in it, the menu glyph first, is centred in what the
/// reader sees: the card's top edge to its bottom edge, within a point.
#[test]
fn the_menu_glyph_is_centred_in_the_header_card_not_only_in_its_row() {
    let mut problems = Vec::new();
    for (label, h) in pages() {
        let card = h.rect("header").shrink(f32::from(FLOAT_INSET));
        let g = glyph_centre(&h);
        if (g - card.center().y).abs() > 1.0 {
            problems.push(format!(
                "{label}: menu glyph centre {g:.2}, card {:.2}..{:.2} centre {:.2}",
                card.top(),
                card.bottom(),
                card.center().y
            ));
        }
    }
    assert!(problems.is_empty(), "high in the card: {problems:#?}");
}

/// Nick, 2026-12-01: next to "Helmsman" the glyph reads as too high. The
/// name is mostly lowercase, so its visual middle is between the middle of
/// its capital band and the middle of its x-height band. The glyph's lines
/// are within a point of that, at the harness's 1x and at 2x (a Retina
/// screen).
#[test]
fn the_menu_glyph_is_level_with_the_visual_middle_of_the_name() {
    let mut problems = Vec::new();
    for ppp in [1.0, 2.0] {
        for light in [false, true] {
            let mut h = header_at(light, 1400.0, false);
            h.ctx.set_pixels_per_point(ppp);
            h.wait(0.3);
            let (cap, x) = bands(&h, h.rect("mark")).expect("the name is painted");
            let name = f32::midpoint(mid(cap), mid(x));
            let g = glyph_centre(&h);
            if (g - name).abs() > 1.0 {
                problems.push(format!(
                    "ppp {ppp} light {light}: menu glyph {g:.2}, name capital band {:.2}, x band {:.2}, middle {name:.2}",
                    mid(cap),
                    mid(x)
                ));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "the glyph sits high next to the name: {problems:#?}"
    );
}
