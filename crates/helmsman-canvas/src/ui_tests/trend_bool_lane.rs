//! A BOOL lane on the Trend takes its lane's colour (Nick, 2026-12-01:
//! "the true is always green guidance was a bad call ... they should be
//! thought of on the trend chart as more than 0 and 1 where they all
//! inherit the color chosen from their palette, not the true/false global
//! color"). Both trends (the simulation's and a box's) paint a lane with
//! `ekg::paint_lane`, so these tests paint lanes straight into an egui
//! frame and read back the shapes, as the other painted-colour tests do.

use eframe::egui::epaint::ColorMode;
use eframe::egui::{self, Color32, Pos2, Rect, Shape};

use crate::editor::Chrome;
use crate::ekg::{Kind, Lane, Sweep, paint_lane};
use crate::playground_view::{TREND, lane_color, palette_color};
use crate::st_view::brand::GREEN;
use crate::theme::{INK_CONTRAST, Theme, contrast};

/// A saturated blue no brand or lamp colour is near, so "its own hue" can
/// be told from the grey FALSE used to be.
const BLUE: Color32 = Color32::from_rgb(0x20, 0x70, 0xE0);
const ORANGE: Color32 = Color32::from_rgb(0xE0, 0x80, 0x10);

#[derive(Default)]
struct Drawn {
    /// Every stroke of a line: (colour, width), alpha kept.
    lines: Vec<(Color32, f32)>,
    /// Every mesh vertex colour (the fill under a TRUE step).
    fills: Vec<Color32>,
    /// Every circle's fill.
    dots: Vec<Color32>,
    /// Every text: (string, colour of its first section).
    texts: Vec<(String, Color32)>,
}

fn walk(s: &Shape, out: &mut Drawn) {
    match s {
        Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
        Shape::Path(p) => {
            if let ColorMode::Solid(c) = p.stroke.color {
                out.lines.push((c, p.stroke.width));
            }
        }
        Shape::LineSegment { stroke, .. } => out.lines.push((stroke.color, stroke.width)),
        Shape::Mesh(m) => out.fills.extend(m.vertices.iter().map(|v| v.color)),
        Shape::Circle(c) => out.dots.push(c.fill),
        Shape::Text(t) => {
            let c = t
                .override_text_color
                .or_else(|| t.galley.job.sections.first().map(|s| s.format.color))
                .unwrap_or(Color32::PLACEHOLDER);
            out.texts.push((t.galley.job.text.clone(), c));
        }
        _ => {}
    }
}

/// One lane painted on `theme`'s page: `samples` are (share across, value).
fn paint(
    theme: &Theme,
    name: &str,
    color: Color32,
    kind: Kind,
    value: Option<f64>,
    samples: &[(f64, f64)],
) -> Drawn {
    let ctx = egui::Context::default();
    let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 90.0));
    let mut out = Drawn::default();
    let frame = |first: bool| {
        let mut o = ctx.run_ui(egui::RawInput::default(), |ui| {
            if first {
                return;
            }
            let painter = ui.painter().clone();
            // The head halfway across, so the newest run is the left half.
            let sweep = Sweep::new(1000, 500);
            let runs = [Vec::new(), samples.to_vec()];
            paint_lane(
                &painter,
                theme,
                rect,
                (0.0, 90.0),
                &Lane {
                    name,
                    color,
                    value,
                    kind,
                    unit: None,
                    label_w: 100.0,
                    pop: 0.0,
                },
                &sweep,
                &runs,
                (0.0, 1.0, 0.5),
            );
        });
        // No renderer here to upload textures to.
        o.textures_delta.clear();
        o.shapes
    };
    let _ = frame(true);
    for c in frame(false) {
        walk(&c.shape, &mut out);
    }
    out
}

const TRUE_RUN: [(f64, f64); 3] = [(0.0, 1.0), (0.25, 1.0), (0.5, 1.0)];
const FALSE_RUN: [(f64, f64); 3] = [(0.0, 0.0), (0.25, 0.0), (0.5, 0.0)];

fn rgb(c: Color32) -> [u8; 3] {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    [r, g, b]
}

/// `c` is `of` at some alpha (any dimming of the lane's own colour).
fn is_shade_of(c: Color32, of: Color32) -> bool {
    let (a, b) = (rgb(c), rgb(of));
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 6)
}

/// How far `c` (drawn over the lane's ground) stands from that ground.
fn prominence(c: Color32, ground: Color32) -> f32 {
    let a = f32::from(c.a()) / 255.0;
    let over = |top: u8, under: u8| f32::from(top) + f32::from(under) * (1.0 - a);
    let [r, g, b, _] = c.to_array();
    let [gr, gg, gb, _] = ground.to_array();
    (over(r, gr) - f32::from(gr))
        .abs()
        .max((over(g, gg) - f32::from(gg)).abs())
        .max((over(b, gb) - f32::from(gb)).abs())
}

fn pages() -> [Theme; 2] {
    [Theme::dark(), Theme::light()]
}

fn near_green(c: Color32, t: &Theme) -> bool {
    c.a() > 0 && (is_shade_of(c, GREEN) || is_shade_of(c, t.ink(GREEN)))
}

/// TRUE: the filled step, its line and its glow are the lane's colour,
/// and nothing of the lane is the global green.
#[test]
fn a_true_bool_lane_is_drawn_in_its_lane_colour_not_green() {
    for t in pages() {
        let d = paint(&t, "run", BLUE, Kind::Bool, Some(1.0), &TRUE_RUN);
        assert!(
            d.lines.iter().any(|(c, w)| *w >= 1.5 && is_shade_of(*c, BLUE)),
            "dark={}: the TRUE line is the lane colour: {:?}",
            t.dark,
            d.lines
        );
        assert!(
            d.fills.iter().any(|c| c.a() > 0 && is_shade_of(*c, BLUE)),
            "dark={}: the filled step is the lane colour: {:?}",
            t.dark,
            d.fills
        );
        for c in d
            .lines
            .iter()
            .map(|l| l.0)
            .chain(d.fills.clone())
            .chain(d.dots.clone())
        {
            assert!(!near_green(c, &t), "dark={}: green {c:?} on a blue lane", t.dark);
        }
        for (s, c) in &d.texts {
            assert!(!near_green(*c, &t), "dark={}: green text {s:?}", t.dark);
        }
    }
}

/// The head: the point's halo and the value text ("TRUE") are the lane's.
#[test]
fn the_head_and_its_value_are_in_the_lane_colour() {
    for t in pages() {
        let d = paint(&t, "run", BLUE, Kind::Bool, Some(1.0), &TRUE_RUN);
        assert!(
            d.dots.iter().any(|c| c.a() > 0 && is_shade_of(*c, BLUE)),
            "dark={}: the head's halo is the lane colour: {:?}",
            t.dark,
            d.dots
        );
        // The scale also says TRUE (muted), so take the one at the head.
        let c = d
            .texts
            .iter()
            .filter(|(s, _)| s == "TRUE")
            .map(|(_, c)| *c)
            .find(|c| is_shade_of(*c, BLUE))
            .unwrap_or_else(|| panic!("dark={}: no TRUE text in the lane colour: {:?}", t.dark, d.texts));
        assert!(is_shade_of(c, BLUE), "dark={}: value text {c:?}", t.dark);
    }
}

/// The name of a BOOL lane is the lane's colour, as a number lane's is
/// (it was plain ink while the trace was green or grey).
#[test]
fn a_bool_lanes_name_is_in_the_lane_colour_as_a_number_lanes_is() {
    for t in pages() {
        for kind in [Kind::Bool, Kind::Real] {
            let d = paint(&t, "pump", BLUE, kind, None, &TRUE_RUN);
            let (_, c) = d
                .texts
                .iter()
                .find(|(s, _)| s == "pump")
                .unwrap_or_else(|| panic!("{kind:?}: no name drawn: {:?}", d.texts));
            assert!(is_shade_of(*c, BLUE), "dark={} {kind:?}: name {c:?}", t.dark);
        }
    }
}

/// FALSE: still a flat thin line with no fill and no glow, in a muted
/// shade of the lane's colour (its hue, not the global grey), and less
/// prominent than TRUE in the same lane colour.
#[test]
fn a_false_bool_lane_is_a_flat_muted_line_in_its_lane_hue() {
    for t in pages() {
        let on = paint(&t, "run", BLUE, Kind::Bool, Some(1.0), &TRUE_RUN);
        let off = paint(&t, "run", BLUE, Kind::Bool, Some(0.0), &FALSE_RUN);
        assert!(
            off.fills.iter().all(|c| c.a() == 0),
            "dark={}: FALSE has no fill: {:?}",
            t.dark,
            off.fills
        );
        // The trace is the lines wider than a hairline's grid and head bar
        // (0.5): the lane's own line, one thin stroke, no glow beside it.
        let trace: Vec<_> = off.lines.iter().filter(|(_, w)| *w > 0.9).collect();
        assert!(
            !trace.is_empty(),
            "dark={}: FALSE draws a line: {:?}",
            t.dark,
            off.lines
        );
        assert!(
            off.lines.iter().all(|(_, w)| *w <= 1.25),
            "dark={}: FALSE has no glow or heavy stroke: {:?}",
            t.dark,
            off.lines
        );
        for (c, w) in &trace {
            assert!(*w <= 1.25, "dark={}: FALSE is thin, not {w}", t.dark);
            let [r, _, b] = rgb(*c);
            assert!(
                b > r.saturating_add(15),
                "dark={}: FALSE keeps the lane's blue hue, not grey: {c:?}",
                t.dark
            );
            assert!(!near_green(*c, &t), "dark={}: FALSE is not green", t.dark);
        }
        let strongest = |d: &Drawn, pick: &dyn Fn(f32) -> bool| {
            d.lines
                .iter()
                .filter(|(_, w)| pick(*w))
                .map(|(c, _)| prominence(*c, t.chart))
                .fold(0.0, f32::max)
        };
        let false_p = strongest(&off, &|w| w > 0.9);
        let true_p = strongest(&on, &|w| w >= 1.5);
        assert!(
            false_p < true_p,
            "dark={}: FALSE ({false_p}) is less prominent than TRUE ({true_p})",
            t.dark
        );
    }
}

/// FALSE's value text still says FALSE, in the lane's hue, and is not
/// the global green.
#[test]
fn the_false_value_text_keeps_the_lane_hue() {
    for t in pages() {
        let d = paint(&t, "run", BLUE, Kind::Bool, Some(0.0), &FALSE_RUN);
        let hued = d.texts.iter().any(|(s, c)| {
            let [r, _, b] = rgb(*c);
            // The scale's own FALSE is the muted ink: not the head's.
            s == "FALSE" && *c != t.muted && b > r.saturating_add(15)
        });
        assert!(
            hued,
            "dark={}: a FALSE text in the lane's hue: {:?}",
            t.dark, d.texts
        );
        assert!(!d.texts.iter().any(|(_, c)| near_green(*c, &t)));
    }
}
/// Two BOOL lanes with different colours are drawn in different colours.
#[test]
fn two_bool_lanes_with_different_colours_draw_differently() {
    for t in pages() {
        let a = paint(&t, "a", BLUE, Kind::Bool, Some(1.0), &TRUE_RUN);
        let b = paint(&t, "b", ORANGE, Kind::Bool, Some(1.0), &TRUE_RUN);
        assert!(a.lines.iter().any(|(c, _)| is_shade_of(*c, BLUE)));
        assert!(b.lines.iter().any(|(c, _)| is_shade_of(*c, ORANGE)));
        assert!(
            !b.lines.iter().any(|(c, w)| *w >= 1.5 && is_shade_of(*c, BLUE)),
            "dark={}: the orange lane has no blue trace",
            t.dark
        );
        assert!(
            !a.lines.iter().any(|(c, w)| *w >= 1.5 && is_shade_of(*c, ORANGE)),
            "dark={}: the blue lane has no orange trace",
            t.dark
        );
    }
}

/// A BOOL lane's axis still reads TRUE and FALSE, never 1.0 and 0.0.
#[test]
fn a_bool_lanes_axis_still_reads_true_and_false() {
    for t in pages() {
        let d = paint(&t, "run", BLUE, Kind::Bool, None, &TRUE_RUN);
        let said: Vec<&str> = d.texts.iter().map(|(s, _)| s.as_str()).collect();
        assert!(said.contains(&"TRUE") && said.contains(&"FALSE"), "{said:?}");
        assert!(
            !said.iter().any(|s| s.contains("1.0") || s.contains("0.0")),
            "{said:?}"
        );
    }
}

/// A number lane is as it was: its line, fill and head in its colour, and
/// its scale text in the muted ink.
#[test]
fn a_number_lane_is_untouched() {
    for t in pages() {
        let d = paint(
            &t,
            "level",
            BLUE,
            Kind::Real,
            Some(0.5),
            &[(0.0, 0.2), (0.25, 0.8), (0.5, 0.5)],
        );
        assert!(d.lines.iter().any(|(c, w)| *w >= 1.5 && is_shade_of(*c, BLUE)));
        assert!(d.fills.iter().any(|c| c.a() > 0 && is_shade_of(*c, BLUE)));
        assert!(d.dots.iter().any(|c| c.a() > 0 && is_shade_of(*c, BLUE)));
        assert!(
            d.lines.iter().chain(&[]).all(|(c, _)| !near_green(*c, &t)),
            "no green on a number lane"
        );
    }
}

/// The lane's colour comes from the palette pick, else the lamp colour
/// its name gives (docs/UI.md, "Lamps"), else its place; a BOOL lane's
/// trace follows it, and picking a palette colour changes the trace.
#[test]
fn a_bool_lanes_trace_follows_its_pick_and_its_name() {
    for t in pages() {
        let mut chrome = Chrome::default();
        // A lane named for a colour keeps that colour until one is picked.
        for (name, want) in [
            ("red", crate::lamps::colour("red")),
            ("lamp_green", crate::lamps::colour("lamp_green")),
        ] {
            let want = t.ink(want.expect("a lamp colour"));
            let c = lane_color(&t, &chrome, name, 3);
            assert!(is_shade_of(c, want), "{name}: lane colour {c:?}, want {want:?}");
            let d = paint(&t, name, c, Kind::Bool, Some(1.0), &TRUE_RUN);
            assert!(
                d.lines.iter().any(|(l, w)| *w >= 1.5 && is_shade_of(*l, want)),
                "dark={} {name}: trace in the name's colour: {:?}",
                t.dark,
                d.lines
            );
        }
        // Picking each palette colour changes a BOOL lane's trace to it.
        for i in 0..TREND.len() {
            chrome.set_color("lamp_green", i);
            let c = lane_color(&t, &chrome, "lamp_green", 0);
            assert!(is_shade_of(c, palette_color(&t, i)), "pick {i}");
            let d = paint(&t, "lamp_green", c, Kind::Bool, Some(1.0), &TRUE_RUN);
            assert!(
                d.lines
                    .iter()
                    .any(|(l, w)| *w >= 1.5 && is_shade_of(*l, palette_color(&t, i))),
                "dark={} pick {i}: trace follows the pick: {:?}",
                t.dark,
                d.lines
            );
        }
    }
}

/// Text in a lane colour (the name, the value) meets the contrast rule on
/// both pages for every colour a lane can have: each palette place, and
/// each colour a lamp's name asks for.
#[test]
fn bool_lane_text_meets_the_contrast_rule_for_every_lane_colour() {
    for t in pages() {
        let mut colours: Vec<(String, Color32)> = (0..TREND.len())
            .map(|i| (format!("palette {i}"), palette_color(&t, i)))
            .collect();
        for n in ["red", "yellow", "green", "blue", "white"] {
            colours.push((n.into(), lane_color(&t, &Chrome::default(), n, 0)));
        }
        for (what, c) in colours {
            for (value, v, run) in [("TRUE", 1.0, &TRUE_RUN), ("FALSE", 0.0, &FALSE_RUN)] {
                let d = paint(&t, "pump", c, Kind::Bool, Some(v), run);
                let ground = t.chart;
                for (s, ink) in d
                    .texts
                    .iter()
                    .filter(|(s, c)| s == "pump" || (s == value && *c != t.muted))
                {
                    // Blend the text over its ground (the value sits on the
                    // chart at 88%).
                    let a = f32::from(ink.a()) / 255.0;
                    let mix = |x: u8, g: u8| (f32::from(x) * a + f32::from(g) * (1.0 - a)).round() as u8;
                    let [r, g, b, _] = ink.to_srgba_unmultiplied();
                    let [gr, gg, gb, _] = ground.to_array();
                    let ratio = contrast([mix(r, gr), mix(g, gg), mix(b, gb)], [gr, gg, gb]);
                    assert!(
                        ratio >= INK_CONTRAST,
                        "dark={} {what} {value}: {s:?} stands {ratio:.2} to 1 (< {INK_CONTRAST})",
                        t.dark
                    );
                }
            }
        }
    }
}
