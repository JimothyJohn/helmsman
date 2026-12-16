//! What the Monitor draws for its health ([`crate::monitor_health`]): the
//! verdict card, the summary cards and the device list. Painted, not
//! glyphs from a font, so a mark never turns into a missing-character
//! box in the browser build. Nothing here writes anything.

use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Galley, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
};

use crate::editor::Chrome;
use crate::monitor::{GREEN, RED};
use crate::monitor_health::{Card, Device, DeviceState, Health, Issue, Level};
use crate::theme::{MIN_TEXT, Theme, mix, theme};
use crate::tips::Tip;

/// The fill of a level's lamp, mark and stripe.
fn fill(t: Theme, level: Level) -> Color32 {
    match level {
        Level::Good => GREEN,
        Level::Problem => RED,
        Level::Attention => t.accent,
        Level::NoData => t.muted,
    }
}

/// The level as text: a colour that reads on the page.
fn ink(t: Theme, level: Level) -> Color32 {
    match level {
        Level::Good => t.ink(GREEN),
        Level::Problem => t.ink(RED),
        Level::Attention => t.accent,
        Level::NoData => t.muted,
    }
}

/// A status mark in a circle: a tick, an exclamation mark, a cross or a
/// question mark, drawn from strokes.
fn mark(p: &egui::Painter, c: Pos2, r: f32, level: Level, t: Theme) {
    p.circle_filled(c, r, fill(t, level));
    let glyph = if level == Level::Attention && t.dark {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    let w = (r * 0.17).max(1.5);
    let s = Stroke::new(w, glyph);
    let at = |x: f32, y: f32| Pos2::new(c.x + x * r, c.y + y * r);
    match level {
        Level::Good => {
            p.add(Shape::line(
                vec![at(-0.42, 0.02), at(-0.1, 0.34), at(0.46, -0.32)],
                s,
            ));
        }
        Level::Problem => {
            p.line_segment([at(-0.34, -0.34), at(0.34, 0.34)], s);
            p.line_segment([at(-0.34, 0.34), at(0.34, -0.34)], s);
        }
        Level::Attention => {
            p.line_segment([at(0.0, -0.46), at(0.0, 0.1)], s);
            p.circle_filled(at(0.0, 0.43), w * 0.62, glyph);
        }
        Level::NoData => {
            // A hook from the left over the top and down to the centre,
            // a short stem and a dot.
            let arc: Vec<Pos2> = (0..=14)
                .map(|i| {
                    let a = std::f32::consts::PI * (1.05 + 1.45 * i as f32 / 14.0);
                    at(0.3 * a.cos(), -0.2 + 0.3 * a.sin())
                })
                .collect();
            p.add(Shape::line(arc, s));
            p.line_segment([at(0.0, 0.1), at(0.0, 0.17)], s);
            p.circle_filled(at(0.0, 0.5), w * 0.62, glyph);
        }
    }
}

fn galley(ui: &egui::Ui, text: &str, size: f32, color: Color32, wrap: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_string(), FontId::proportional(size), color, wrap.max(1.0));
    job.wrap.break_anywhere = false;
    ui.fonts_mut(|f| f.layout_job(job))
}

fn text_size(k: f32, base: f32) -> f32 {
    (base * k).max(MIN_TEXT)
}

/// A section's heading.
pub fn heading(ui: &mut egui::Ui, text: &str, k: f32) {
    let t = theme(ui);
    ui.add_space(8.0 * k);
    ui.label(egui::RichText::new(text).size(text_size(k, 20.0)).color(t.fg));
    ui.add_space(4.0 * k);
}

/// The verdict: a full-width card with a coloured stripe, the status mark,
/// the level word and the headline, and up to three issues (the rest
/// behind "+N more"). `link_down`: the box cannot be reached, which also
/// answers to the `monitor banner` hit. Hits: `monitor health`,
/// `monitor issue {i}`.
///
/// `room`: the issues that come and go (see `kept_room`), or empty. When
/// given, one slot after the list holds the page's no-data issue and a
/// late scan, whichever there are, and is as tall as all of `room` at
/// this width, drawn or not: what is under the card never moves when
/// they come or go, however many other issues are listed.
pub fn verdict(
    ui: &mut egui::Ui,
    h: &Health,
    room: &[Issue],
    link_down: bool,
    open: &mut bool,
    k: f32,
    chrome: &mut Chrome,
) {
    let t = theme(ui);
    let width = ui.available_width();
    let (pad, stripe, r_mark) = (12.0 * k, 5.0 * k, 18.0 * k);
    let text_x = stripe + pad + 2.0 * r_mark + pad;
    let inner = (width - text_x - pad).max(60.0);
    let color = ink(t, h.level);
    let word = galley(ui, h.level.word(), text_size(k, 24.0), color, inner);
    let head = galley(ui, &h.headline, text_size(k, 19.0), t.fg, inner);
    // The sub line, and for a simulation the words that no machine is
    // connected after it, on one muted line.
    let sub_text = match (h.sub.is_empty(), h.simulated) {
        (_, false) => h.sub.clone(),
        (true, true) => "Simulation in this browser, no machine connected".to_string(),
        (false, true) => format!("{} · simulation in this browser, no machine connected", h.sub),
    };
    let sub = (!sub_text.is_empty()).then(|| galley(ui, &sub_text, text_size(k, 15.0), t.muted, inner));
    let mut y = pad;
    let word_at = Pos2::new(text_x, y);
    // The level and its headline share a line when both fit.
    let one_line = word.size().x + 16.0 * k + head.size().x <= inner;
    let head_at = if one_line {
        Pos2::new(
            text_x + word.size().x + 16.0 * k,
            y + (word.size().y - head.size().y).max(0.0) / 2.0,
        )
    } else {
        Pos2::new(text_x, y + word.size().y)
    };
    y += if one_line {
        word.size().y.max(head.size().y)
    } else {
        word.size().y + head.size().y
    };
    let sub_at = Pos2::new(text_x, y + 2.0 * k);
    // The line is there before it has words ("updated just now" comes
    // with the first values): under a `room`, its row is as tall as the
    // longest it will read.
    let mut sub_h = sub.as_ref().map_or(0.0, |s| s.size().y);
    if !room.is_empty() {
        sub_h = sub_h.max(
            galley(ui, &h.sub_room, text_size(k, 15.0), t.muted, inner)
                .size()
                .y,
        );
    }
    if sub.is_some() || sub_h > 0.0 {
        y += sub_h + 2.0 * k;
    }
    y = y.max(pad + 2.0 * r_mark);

    // The issues, under a hairline, indented under the text. With a
    // `room`, the slot's issue is drawn after the list, in the slot.
    let icon_w = 30.0 * k;
    let slot: Vec<usize> = if room.is_empty() {
        Vec::new()
    } else {
        let no_data = h.issues.iter().position(|i| i.level == Level::NoData);
        let late = h.issues.iter().position(|i| i.what.contains(" ran late "));
        no_data
            .into_iter()
            .chain(late.filter(|l| Some(*l) != no_data))
            .collect()
    };
    let listed: Vec<usize> = (0..h.issues.len()).filter(|i| !slot.contains(i)).collect();
    let shown = if *open { listed.len() } else { listed.len().min(3) };
    let mut rows: Vec<(usize, f32, Arc<Galley>, Arc<Galley>)> = Vec::new();
    if shown > 0 || !room.is_empty() {
        y += 12.0 * k;
    }
    let rule_y = y - 6.0 * k;
    let row_of = |ui: &egui::Ui, is: &Issue| {
        let what = galley(ui, &is.what, text_size(k, 18.0), t.fg, inner - icon_w);
        let check = galley(ui, &is.check, text_size(k, 16.0), t.muted, inner - icon_w);
        (what, check)
    };
    for &i in listed.iter().take(shown) {
        let (what, check) = row_of(ui, &h.issues[i]);
        rows.push((i, y, what.clone(), check.clone()));
        y += what.size().y + 2.0 * k + check.size().y + 12.0 * k;
    }
    let more_rect = (listed.len() > 3).then(|| {
        let label = if *open {
            "Show fewer".to_string()
        } else {
            format!("+{} more", listed.len() - 3)
        };
        let g = galley(ui, &label, text_size(k, 17.0), t.accent, inner);
        let r = Rect::from_min_size(
            Pos2::new(text_x + icon_w, y - 4.0 * k),
            Vec2::new(g.size().x + 8.0 * k, crate::st_view::TAP.min(36.0 * k)),
        );
        y = r.max.y + 4.0 * k;
        (r, g)
    });
    // The slot: as tall as every row it can hold together, or its
    // issues if that is taller.
    if !room.is_empty() {
        let tall = |ui: &egui::Ui, is: &Issue| {
            let (what, check) = row_of(ui, is);
            what.size().y + 2.0 * k + check.size().y + 12.0 * k
        };
        let want: f32 = room.iter().map(|r| tall(ui, r)).sum();
        let mut have = 0.0;
        for &i in &slot {
            let (what, check) = row_of(ui, &h.issues[i]);
            let row_h = what.size().y + 2.0 * k + check.size().y + 12.0 * k;
            rows.push((i, y + have, what, check));
            have += row_h;
        }
        y += want.max(have);
    }
    let height = y + pad
        - if (shown > 0 || !room.is_empty()) && more_rect.is_none() {
            8.0 * k
        } else {
            0.0
        };

    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    chrome.hit("monitor health", rect);
    if link_down {
        chrome.hit("monitor banner", rect);
    }
    let p = ui.painter_at(rect);
    let o = rect.min.to_vec2();
    p.rect(
        rect,
        CornerRadius::same(10),
        mix(t.panel, fill(t, h.level), 0.07),
        Stroke::new(1.5 * k.min(2.0), t.rule),
        StrokeKind::Inside,
    );
    let band = Rect::from_min_size(rect.min, Vec2::new(stripe, rect.height()));
    p.rect_filled(
        band,
        CornerRadius {
            nw: 10,
            sw: 10,
            ne: 0,
            se: 0,
        },
        fill(t, h.level),
    );
    mark(
        &p,
        Pos2::new(stripe + pad + r_mark, pad + r_mark) + o,
        r_mark,
        h.level,
        t,
    );
    p.galley(word_at + o, word, color);
    p.galley(head_at + o, head, t.fg);
    if let Some(s) = sub {
        p.galley(sub_at + o, s, t.muted);
    }
    if !rows.is_empty() {
        let x0 = text_x + o.x;
        p.line_segment(
            [
                Pos2::new(x0, rule_y + o.y),
                Pos2::new(rect.max.x - pad, rule_y + o.y),
            ],
            Stroke::new(1.0, t.rule),
        );
    }
    for (i, ry, what, check) in rows {
        let Issue { level, .. } = h.issues[i];
        mark(
            &p,
            Pos2::new(text_x + 10.0 * k, ry + 11.0 * k) + o,
            10.0 * k,
            level,
            t,
        );
        let at = Pos2::new(text_x + icon_w, ry) + o;
        let wh = what.size().y;
        let r = Rect::from_min_size(at, Vec2::new(inner - icon_w, wh + 2.0 * k + check.size().y));
        p.galley(at, what, t.fg);
        p.galley(at + Vec2::new(0.0, wh + 2.0 * k), check, t.muted);
        chrome.hit(format!("monitor issue {i}"), r);
        if let Some((_, cause)) = h.causes.iter().find(|(w, _)| *w == h.issues[i].what) {
            let _ = ui
                .interact(r, ui.scope_id().with(("monitor-issue-tip", i)), Sense::hover())
                .on_hover_text(format!("What the controller reported: {cause}"));
        }
    }
    if let Some((r, g)) = more_rect {
        let r = r.translate(o);
        let resp = ui
            .interact(r, ui.scope_id().with("monitor-more"), Sense::click())
            .tip(if *open {
                "Shows the first three issues only."
            } else {
                "Shows every issue."
            });
        p.galley(r.min + Vec2::new(4.0 * k, 4.0 * k), g, t.accent);
        chrome.hit("monitor more", r);
        if resp.clicked() {
            *open = !*open;
        }
    }
}

/// One line held over the scroll while the page has no current data and
/// the verdict is not in view: the grey mark, "No data" and why, wrapped
/// to the width there is. Hit `monitor no data`.
pub fn no_data_line(ui: &mut egui::Ui, why: &str, k: f32, chrome: &mut Chrome) {
    let t = theme(ui);
    let width = ui.available_width();
    let (pad, r_mark) = (8.0 * k, 10.0 * k);
    let text_x = pad + 2.0 * r_mark + pad;
    let size = text_size(k, 17.0);
    let mut job = LayoutJob::default();
    job.wrap.max_width = (width - text_x - pad).max(60.0);
    job.wrap.break_anywhere = false;
    job.append(
        Level::NoData.word(),
        0.0,
        TextFormat::simple(FontId::proportional(size), ink(t, Level::NoData)),
    );
    job.append(
        why,
        10.0 * k,
        TextFormat::simple(FontId::proportional(size), t.fg),
    );
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let height = (g.size().y).max(2.0 * r_mark) + 2.0 * pad;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect(
        rect,
        CornerRadius::same(8),
        mix(t.panel, fill(t, Level::NoData), 0.07),
        Stroke::new(1.5, t.rule),
        StrokeKind::Inside,
    );
    mark(
        &p,
        rect.min + Vec2::new(pad + r_mark, height / 2.0),
        r_mark,
        Level::NoData,
        t,
    );
    p.galley(rect.min + Vec2::new(text_x, (height - g.size().y) / 2.0), g, t.fg);
    chrome.hit("monitor no data", rect);
}

/// The summary cards, equal, in as many columns as fit. `keep_room`: each
/// is as tall as with the values it will have. Hits
/// `monitor card {programs|devices|signals|scan}`.
pub fn cards(ui: &mut egui::Ui, cards: &[Card], keep_room: bool, k: f32, chrome: &mut Chrome) {
    let t = theme(ui);
    let gap = 12.0 * k;
    let width = ui.available_width();
    let min = 170.0 * k;
    let cols = (((width + gap) / (min + gap)).floor() as usize).clamp(1, cards.len().max(1));
    let w = (width - gap * (cols - 1) as f32) / cols as f32;
    let pad = 12.0 * k;
    for row in cards.chunks(cols) {
        struct Laid {
            title: Arc<Galley>,
            word: Arc<Galley>,
            value: Arc<Galley>,
            value_h: f32,
            detail: Option<Arc<Galley>>,
            top: f32,
            stack: bool,
            height: f32,
        }
        let laid: Vec<Laid> = row
            .iter()
            .map(|c| {
                let lvl = c.level;
                let color = lvl.map_or(t.muted, |l| ink(t, l));
                let inner = w - 2.0 * pad;
                let title = galley(ui, c.kind.title(), text_size(k, 15.0), t.muted, inner);
                let word = galley(ui, &c.word, text_size(k, 15.0), color, inner * 0.6);
                let value = galley(
                    ui,
                    &c.value,
                    text_size(k, 20.0),
                    if lvl == Some(Level::NoData) { t.muted } else { t.fg },
                    inner,
                );
                // What the card will say once values come, as tall as
                // that already: "No current data" is shorter than it.
                let value_h = if keep_room {
                    value.size().y.max(
                        galley(ui, c.kind.value_room(), text_size(k, 20.0), t.fg, inner)
                            .size()
                            .y,
                    )
                } else {
                    value.size().y
                };
                let detail =
                    (!c.detail.is_empty()).then(|| galley(ui, &c.detail, text_size(k, 15.0), t.muted, inner));
                // The word and its lamp go under the title when both
                // cannot share a line at this width.
                let stack = title.size().x + word.size().x + 8.0 * k + 12.0 * k + 8.0 * k > inner;
                let top = if stack {
                    title.size().y + 2.0 * k + word.size().y
                } else {
                    title.size().y.max(word.size().y)
                };
                let height = pad
                    + top
                    + 6.0 * k
                    + value_h
                    + detail.as_ref().map_or(0.0, |d| 4.0 * k + d.size().y)
                    + pad;
                Laid {
                    title,
                    word,
                    value,
                    value_h,
                    detail,
                    top,
                    stack,
                    height,
                }
            })
            .collect();
        let h = laid.iter().map(|l| l.height).fold(0.0, f32::max);
        let (strip, _) = ui.allocate_exact_size(Vec2::new(width, h), Sense::hover());
        for (i, (c, l)) in row.iter().zip(laid).enumerate() {
            let r = Rect::from_min_size(
                Pos2::new(strip.min.x + i as f32 * (w + gap), strip.min.y),
                Vec2::new(w, h),
            );
            let p = ui.painter_at(r);
            p.rect(
                r,
                CornerRadius::same(8),
                t.panel,
                Stroke::new(1.5, t.rule),
                StrokeKind::Inside,
            );
            p.galley(r.min + Vec2::new(pad, pad), l.title.clone(), t.muted);
            let lamp_r = 6.0 * k;
            let word_w = l.word.size().x;
            let (wx, mid) = if l.stack {
                let y = r.min.y + pad + l.title.size().y + 2.0 * k + l.word.size().y / 2.0;
                (r.min.x + pad + 2.0 * lamp_r + 8.0 * k, y)
            } else {
                (r.max.x - pad - word_w, r.min.y + pad + l.top / 2.0)
            };
            p.galley(Pos2::new(wx, mid - l.word.size().y / 2.0), l.word.clone(), t.fg);
            let lamp = Pos2::new(wx - 8.0 * k - lamp_r, mid);
            match c.level {
                Some(lv) => {
                    p.circle_filled(lamp, lamp_r, fill(t, lv));
                }
                None => {
                    p.circle_stroke(lamp, lamp_r, Stroke::new(1.5, t.muted));
                }
            }
            let vy = r.min.y + pad + l.top + 6.0 * k;
            p.galley(Pos2::new(r.min.x + pad, vy), l.value.clone(), t.fg);
            if let Some(d) = &l.detail {
                p.galley(
                    Pos2::new(r.min.x + pad, vy + l.value_h + 4.0 * k),
                    d.clone(),
                    t.muted,
                );
            }
            let _ = ui
                .interact(
                    r,
                    ui.scope_id().with(("monitor-card", c.kind.key())),
                    Sense::hover(),
                )
                .tip(&c.tip);
            chrome.hit(format!("monitor card {}", c.kind.key()), r);
        }
        ui.add_space(gap);
    }
}

/// One device row, laid out.
struct Row {
    head: Arc<Galley>,
    note: Option<Arc<Galley>>,
    state: DeviceState,
    height: f32,
}

/// The devices as one framed list: lamp, name, how the link stands, and
/// under it the error or where the box found it. Hit `monitor device {name}`.
pub fn devices(ui: &mut egui::Ui, list: &[Device], link_down: bool, k: f32, chrome: &mut Chrome) {
    let t = theme(ui);
    let width = ui.available_width();
    let pad = 14.0 * k;
    let dot = 8.0 * k;
    let x = pad + 2.0 * dot + 12.0 * k;
    let inner = (width - x - pad).max(60.0);
    let rows: Vec<Row> = list
        .iter()
        .map(|d| {
            let lvl = match d.state {
                DeviceState::Connected => Level::Good,
                DeviceState::Slow | DeviceState::Restarting => Level::Attention,
                DeviceState::NotAnswering => Level::Problem,
                DeviceState::Checking => Level::NoData,
            };
            let size = text_size(k, 18.0);
            let mut job = LayoutJob::default();
            job.wrap.max_width = inner;
            job.wrap.break_anywhere = false;
            job.append(&d.name, 0.0, TextFormat::simple(FontId::proportional(size), t.fg));
            let (word, color) = if link_down {
                ("No current data", t.muted)
            } else {
                (d.state.word(), ink(t, lvl))
            };
            job.append(
                word,
                14.0 * k,
                TextFormat::simple(FontId::proportional(size), color),
            );
            let head = ui.fonts_mut(|f| f.layout_job(job));
            // Plain words on the row; what the controller reported is on
            // hover (below).
            let note = match (d.state, &d.address) {
                (DeviceState::NotAnswering, Some(a)) => Some(format!(
                    "It does not answer. Check its wiring, its power and that its address is {a}."
                )),
                (DeviceState::NotAnswering, None) => {
                    Some("It does not answer. Check its wiring, its power and its address.".to_string())
                }
                (_, Some(a)) => Some(format!("at {a}")),
                _ => None,
            }
            .map(|n| galley(ui, &n, text_size(k, 16.0), t.muted, inner));
            let height =
                10.0 * k + head.size().y + note.as_ref().map_or(0.0, |n| 2.0 * k + n.size().y) + 10.0 * k;
            Row {
                head,
                note,
                state: d.state,
                height,
            }
        })
        .collect();
    let total: f32 = rows.iter().map(|r| r.height).sum();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, total.max(1.0)), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect(
        rect,
        CornerRadius::same(8),
        t.panel,
        Stroke::new(1.5, t.rule),
        StrokeKind::Inside,
    );
    let mut y = rect.min.y;
    for (i, (d, row)) in list.iter().zip(rows).enumerate() {
        if i > 0 {
            p.line_segment(
                [Pos2::new(rect.min.x + pad, y), Pos2::new(rect.max.x - pad, y)],
                Stroke::new(1.0, t.rule),
            );
        }
        let r = Rect::from_min_size(Pos2::new(rect.min.x, y), Vec2::new(width, row.height));
        let mid = y + 10.0 * k + row.head.size().y.min(26.0 * k) / 2.0;
        let c = Pos2::new(rect.min.x + pad + dot, mid);
        if link_down || row.state == DeviceState::Checking {
            p.circle_stroke(c, dot, Stroke::new(1.5, t.muted));
        } else {
            let lv = match row.state {
                DeviceState::Connected => Level::Good,
                DeviceState::Slow | DeviceState::Restarting => Level::Attention,
                _ => Level::Problem,
            };
            p.circle_filled(c, dot, fill(t, lv));
        }
        let hy = y + 10.0 * k;
        let hh = row.head.size().y;
        p.galley(Pos2::new(rect.min.x + x, hy), row.head, t.fg);
        if let Some(n) = row.note {
            p.galley(Pos2::new(rect.min.x + x, hy + hh + 2.0 * k), n, t.muted);
        }
        chrome.hit(format!("monitor device {}", d.name), r);
        if let Some(e) = d.error.as_ref().filter(|e| !e.is_empty()) {
            let _ = ui
                .interact(r, ui.scope_id().with(("monitor-device-tip", i)), Sense::hover())
                .on_hover_text(format!("What the controller reported: {e}"));
        }
        y += row.height;
    }
}
