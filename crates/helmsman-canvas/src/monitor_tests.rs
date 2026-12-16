//! The Monitor, headless: its tiles against the simulation and against a
//! real box API scanning `programs/line.st`, tapping in and back, stale
//! data going grey, phone routing, the URL, and that it never writes.

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use helmsman_diagram::Scan;
use helmsman_iec::Value;

use crate::app::{App, Screen, Source, wants_monitor, wants_sim};
use crate::box_tests::{Bench, DEMO};
use crate::editor::Chrome;
use crate::monitor::{
    Feed, Fresh, Group, Lamp, Line, Load, Monitor, NARROW, Program, Run, STALE_AFTER, Shape, Tile, TileKind,
    micros_text,
};
use crate::remote::{Cmd, Fetch, Msg, ScanTiming, SpreadUs, Stream};
use crate::review::{Method, Session};
use crate::review_view::ReviewView;
use crate::st_view::TAP;
use crate::test_programs::PROGRAMS as EXAMPLES;

/// The box's demo line: two feeders, two stations of two motors each.
const LINE: &str = include_str!("../../helmsman-plc/programs/line.st");

struct Harness {
    ctx: egui::Context,
    app: App,
    time: f64,
    size: Vec2,
    /// What the last frame drew.
    shapes: Vec<egui::epaint::ClippedShape>,
    /// The passes egui ran for the last frame, and why it threw any away.
    passes: usize,
    discards: Vec<String>,
}

impl Harness {
    fn new(app: App, size: Vec2) -> Self {
        let mut h = Self {
            ctx: egui::Context::default(),
            app,
            time: 0.0,
            size,
            shapes: Vec::new(),
            passes: 0,
            discards: Vec::new(),
        };
        h.frame(vec![]);
        h.frame(vec![]);
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.time += 1.0 / 60.0;
        let Self { ctx, app, .. } = self;
        let mut out = ctx.run_ui(input, |ui| app.show(ui));
        out.textures_delta.clear();
        self.shapes = out.shapes;
        self.passes = out.platform_output.num_completed_passes;
        self.discards = out
            .platform_output
            .request_discard_reasons
            .iter()
            .map(ToString::to_string)
            .collect();
    }

    /// Whether the last frame drew text containing `needle`.
    fn drew(&self, needle: &str) -> bool {
        fn walk(shape: &egui::Shape, needle: &str) -> bool {
            match shape {
                egui::Shape::Vec(v) => v.iter().any(|s| walk(s, needle)),
                egui::Shape::Text(t) => t.galley.job.text.contains(needle),
                _ => false,
            }
        }
        self.shapes.iter().any(|c| walk(&c.shape, needle))
    }

    /// The pointer rested on hit `key` long enough for its tooltip.
    fn hover(&mut self, key: &str) {
        let at = self.rect(key).center();
        self.frame(vec![Event::PointerMoved(at)]);
        for _ in 0..90 {
            self.frame(vec![]);
        }
    }

    /// The colours of the lamps (a "●") the header draws just left of
    /// program `k`'s name.
    fn header_lamps(&self, k: usize) -> Vec<egui::Color32> {
        fn walk(s: &egui::Shape, near: Rect, out: &mut Vec<egui::Color32>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, near, out)),
                egui::Shape::Text(t) if t.galley.job.text.trim() == "\u{25CF}" && near.contains(t.pos) => {
                    let c = t
                        .override_text_color
                        .or_else(|| t.galley.job.sections.first().map(|s| s.format.color))
                        .unwrap_or(t.fallback_color);
                    out.push(c);
                }
                _ => {}
            }
        }
        let name = self.rect(&format!("monitor program {k}"));
        let near = Rect::from_min_max(
            name.min - Vec2::new(36.0, 4.0),
            Pos2::new(name.left(), name.bottom() + 4.0),
        );
        let mut out = Vec::new();
        for c in &self.shapes {
            walk(&c.shape, near, &mut out);
        }
        out
    }

    fn click(&mut self, at: Pos2) {
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
    }

    fn rect(&self, key: &str) -> Rect {
        self.app.chrome.rect(key).unwrap_or_else(|| {
            let keys: Vec<&String> = self.app.chrome.hits.iter().map(|(k, _)| k).collect();
            panic!("no {key} on screen: {keys:?}")
        })
    }

    fn press(&mut self, key: &str) {
        let at = if key.starts_with("popup ") {
            // The notice sits under the Controls: scroll to it, and wait
            // for the scroll to come to rest before pressing.
            let mut at = self.reveal(key);
            for _ in 0..120 {
                let was = self.rect(key);
                self.frame(vec![]);
                if self.rect(key) == was {
                    break;
                }
                at = self.reveal(key);
            }
            at
        } else if key.starts_with("tile ") || key.starts_with("outputs ") {
            self.reveal(key)
        } else {
            self.rect(key).center()
        };
        self.click(at);
    }

    /// A wheel turn over `at`.
    fn scroll(&mut self, at: Pos2, dy: f32) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, dy),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
        }]);
        self.frame(vec![]);
    }

    /// The clip a text drawn inside `r` is cut to: the part of the page
    /// a user can see and tap there (`r` is a tile's title strip).
    fn clip_of_text_in(&self, r: Rect) -> Option<Rect> {
        // Texts of the bottom Log and Trend panel, which can sit over a
        // tile's rect, are not the page's.
        let panel = self
            .app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("trend ") || k.starts_with("bottom ") || k == "notice")
            .map(|(_, r)| r.top())
            .fold(f32::INFINITY, f32::min);
        self.shapes
            .iter()
            .filter(|c| c.clip_rect.top() < panel - 1.0)
            .filter(|c| {
                fn has(s: &egui::Shape, r: Rect) -> bool {
                    match s {
                        egui::Shape::Vec(v) => v.iter().any(|s| has(s, r)),
                        egui::Shape::Text(t) => r.contains(t.pos),
                        _ => false,
                    }
                }
                has(&c.shape, r)
            })
            .map(|c| c.clip_rect)
            // The page's own scroll area, not one inside it.
            .max_by(|a, b| a.area().total_cmp(&b.area()))
    }

    /// Scrolls the page, as a user would, until the middle of `key`'s
    /// tile is on screen, or as far as the page goes; returns where to
    /// tap: the middle, or the middle of what shows of it.
    fn reveal(&mut self, key: &str) -> Pos2 {
        // The page after a tap lays itself out again (and may set its
        // scroll back) on the next frames: read the rect once it has.
        self.frame(vec![]);
        self.frame(vec![]);
        let top = self.rect("monitor crumb 0").bottom() + 40.0;
        let panel = self
            .app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("trend ") || k.starts_with("bottom ") || k == "notice")
            .map(|(_, r)| r.top())
            .fold(self.size.y, f32::min);
        for _ in 0..80 {
            let r = self.rect(key);
            let title = Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + 40.0));
            let verdict = self.app.chrome.rect("monitor health");
            // The page's scrolling window; the clip of the tile's title or
            // of the verdict where the page draws none of its own.
            let Some(clip) = self
                .page_clip()
                .or_else(|| self.clip_of_text_in(title))
                .filter(Rect::is_positive)
                .or_else(|| {
                    verdict
                        .and_then(|v| self.clip_of_text_in(v))
                        .filter(Rect::is_positive)
                })
            else {
                return r.center();
            };
            if clip.contains(r.center()) {
                return r.center();
            }
            // The wheel turns over the part of the page that scrolls, not
            // over a line pinned above it.
            let lo = top.max(clip.top() + 8.0);
            let hi = (panel - 20.0).min(clip.bottom() - 8.0).max(lo);
            let at = Pos2::new(r.center().x, r.top().clamp(lo, hi));
            self.scroll(
                at,
                if r.center().y > clip.bottom() {
                    -120.0
                } else {
                    120.0
                },
            );
            if self.rect(key) == r {
                // The page goes no further: what shows of the tile is
                // what a user can tap.
                let shown = r.intersect(clip);
                return if shown.is_positive() {
                    shown.center()
                } else {
                    r.center()
                };
            }
        }
        panic!("could not scroll {key} into view: {:?}", self.rect(key));
    }

    /// The page's scrolling window as the last frame cut it: the biggest
    /// clip below the breadcrumb (and any line pinned under it) and above
    /// the bottom panel.
    fn page_clip(&self) -> Option<Rect> {
        let floor = self
            .app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("monitor crumb") || k == "monitor no data")
            .map(|(_, r)| r.bottom())
            .fold(f32::NEG_INFINITY, f32::max);
        let panel = self
            .app
            .chrome
            .hits
            .iter()
            .filter(|(k, _)| k.starts_with("trend ") || k.starts_with("bottom ") || k == "notice")
            .map(|(_, r)| r.top())
            .fold(self.size.y, f32::min);
        self.shapes
            .iter()
            .map(|c| c.clip_rect)
            .filter(|c| c.is_positive() && c.top() >= floor - 1.0 && c.bottom() <= panel + 1.0)
            .max_by(|a, b| a.area().total_cmp(&b.area()))
    }

    fn groups(&mut self) -> Vec<Group> {
        let now = self.time;
        let detail = self.app.scan_detail();
        let App {
            monitor,
            boxv,
            sim,
            source,
            ..
        } = &mut self.app;
        let feed: &dyn Feed = match source {
            Source::Box => &boxv.as_ref().unwrap().state,
            Source::Sim => sim.as_ref().unwrap(),
        };
        monitor.groups(feed, now, detail)
    }

    /// Signed in on the box as `role` (`None`: signed out), as the
    /// header's session check would leave it.
    fn sign_in(&mut self, role: Option<&str>) {
        self.app.review.get_or_insert_with(ReviewView::new).state.session = role.map(|r| Session {
            user: None,
            role: r.into(),
        });
        self.frame(vec![]);
    }
}

/// The status tile's second line, which carries the scan period and
/// count only for an engineer who asked.
fn status_sub(h: &mut Harness, program: &str) -> String {
    let groups = h.groups();
    let g = groups
        .iter()
        .find(|g| g.program == program)
        .unwrap_or_else(|| panic!("no {program} in {groups:?}"));
    tile(g, &format!("status {program}")).sub.clone()
}

fn keys(g: &Group) -> Vec<&str> {
    g.tiles.iter().map(|t| t.key.as_str()).collect()
}

fn tile<'a>(g: &'a Group, key: &str) -> &'a Tile {
    g.tiles
        .iter()
        .find(|t| t.key == key)
        .unwrap_or_else(|| panic!("no {key} in {:?}", keys(g)))
}

fn names(t: &Tile) -> Vec<&str> {
    t.lamps.iter().map(|l| l.name.as_str()).collect()
}

/// The simulation running the "Line of stations" example, on the Monitor.
fn sim_line() -> Harness {
    sim_line_at(Vec2::new(1400.0, 860.0))
}

fn sim_line_at(size: Vec2) -> Harness {
    let mut app = App::sim();
    app.open_monitor();
    let mut h = Harness::new(app, size);
    let k = EXAMPLES
        .iter()
        .position(|e| e.name.starts_with("Line of stations"))
        .unwrap();
    let s = h.app.sim.as_mut().unwrap();
    s.load(EXAMPLES[k].src, "the line");
    s.session.set_running(true);
    for _ in 0..30 {
        h.frame(vec![]);
    }
    h
}

#[test]
fn the_shape_is_read_in_declaration_order() {
    let s = Shape::of(LINE);
    let top = &s.scopes[0];
    assert_eq!(top.name, "line");
    let kids: Vec<&str> = top.kids.iter().map(|&k| s.scopes[k].name.as_str()).collect();
    assert_eq!(
        kids,
        ["feed1", "feed2", "s1", "s2"],
        "standard blocks (TON) are not tiles"
    );
    let outs: Vec<&str> = top.outs.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        outs,
        ["station1_busy", "station2_busy", "alarm"],
        "located %Q outputs; not the %I input"
    );
    let s1 = &s.scopes[s.find("S1.").unwrap()];
    assert_eq!(s1.fb, "station");
    assert_eq!(
        s1.outs,
        [
            ("busy".into(), "S1.BUSY".into()),
            ("alarm".into(), "S1.ALARM".into())
        ]
    );
    let infeed: Vec<&str> = s1.kids.iter().map(|&k| s.scopes[k].prefix.as_str()).collect();
    assert_eq!(infeed, ["S1.INFEED.", "S1.OUTFEED."]);
    assert_eq!(
        Shape::of("PROGRAM"),
        Shape::default(),
        "a broken source has no shape"
    );
}

#[test]
fn the_simulations_line_has_a_tile_per_station_with_the_scans_values() {
    let mut h = sim_line();
    let groups = h.groups();
    assert_eq!(groups.len(), 1);
    let g = &groups[0];
    assert_eq!(
        keys(g),
        ["status line", "outputs line/", "tile line/S1.", "tile line/S2."]
    );
    assert_eq!(
        tile(g, "status line").kind,
        TileKind::Status(crate::monitor::Run::Running)
    );
    assert_eq!(
        names(tile(g, "outputs line/")),
        ["station1_busy", "station2_busy", "alarm"]
    );
    let trace = h.app.sim.as_ref().unwrap().session.trace.clone().unwrap();
    for t in &g.tiles {
        assert_eq!(t.stale, None, "{t:?}");
        for l in &t.lamps {
            assert!(l.value.is_some(), "{l:?}");
            assert_eq!(l.value, Scan::get(&trace, &l.path), "{l:?}");
        }
    }
    assert_eq!(names(tile(g, "tile line/S1.")), ["busy", "alarm"]);
    // Stopping the program greys it: a held value is not a live one.
    h.app.sim.as_mut().unwrap().session.set_running(false);
    let g = &h.groups()[0];
    assert!(g.tiles[1..].iter().all(|t| t.stale.is_some()), "{g:?}");
}

#[test]
fn a_tap_goes_into_an_instance_and_back_and_crumbs_go_up() {
    let mut h = sim_line();
    h.press("tile line/S1.");
    assert_eq!(h.app.monitor.at, Some(("line".into(), "S1.".into())));
    let g = &h.groups()[0];
    assert_eq!(
        keys(g),
        [
            "status line",
            "outputs line/S1.",
            "tile line/S1.INFEED.",
            "tile line/S1.OUTFEED."
        ]
    );
    assert_eq!(names(tile(g, "tile line/S1.INFEED.")), ["running", "tripped"]);
    h.frame(vec![]);
    h.press("tile line/S1.INFEED.");
    assert_eq!(h.app.monitor.at, Some(("line".into(), "S1.INFEED.".into())));
    let crumbs: Vec<String> = h.app.monitor.crumbs().into_iter().map(|(t, _)| t).collect();
    assert_eq!(crumbs, ["All programs", "line", "s1", "infeed"]);
    h.frame(vec![]);
    // No Back button and no "Open diagram" (Nick, 2026-11-26): the crumbs
    // go back up.
    assert!(h.app.chrome.rect("monitor back").is_none(), "no Back");
    assert!(h.app.chrome.rect("monitor diagram").is_none(), "no Open diagram");
    assert!(!h.drew("Open diagram"));
    h.press("monitor crumb 2");
    assert_eq!(h.app.monitor.at, Some(("line".into(), "S1.".into())), "up one");
    h.frame(vec![]);
    h.press("monitor crumb 0");
    assert_eq!(h.app.monitor.at, None);
    // The header's switch is the way out to the Editor.
    h.frame(vec![]);
    h.press("editor");
    assert_eq!(h.app.screen, Screen::Editor);
    h.frame(vec![]);
    h.press("monitor");
    assert_eq!(h.app.screen, Screen::Monitor);
}

#[test]
fn tiles_are_big_enough_to_tap_and_scale_from_a_phone_to_a_tv() {
    let mut heights = Vec::new();
    for size in [
        Vec2::new(360.0, 740.0),
        Vec2::new(1920.0, 1080.0),
        Vec2::new(3840.0, 2160.0),
    ] {
        let h = sim_line_at(size);
        for key in ["outputs line/", "tile line/S1.", "tile line/S2."] {
            let r = h.rect(key);
            assert!(r.height() >= TAP && r.width() >= TAP, "{key} at {size:?}: {r:?}");
            assert!(
                r.min.x >= 0.0 && r.max.x <= size.x,
                "{key} off screen at {size:?}: {r:?}"
            );
        }
        // The program and its state are in the header, on screen; no
        // status card among the tiles.
        let p = h.rect("monitor program 0");
        assert!(
            p.min.x >= 0.0 && p.max.x <= size.x,
            "the header's program at {size:?}: {p:?}"
        );
        assert!(
            h.app.chrome.rect("status line").is_none(),
            "no status card at {size:?}"
        );
        let s1 = h.rect("tile line/S1.");
        if size.x < NARROW {
            // One column on a phone, the full width.
            assert!(s1.width() > size.x * 0.8, "{s1:?}");
            assert!(h.rect("tile line/S2.").min.y > s1.max.y, "stacked");
        } else {
            assert!(
                (h.rect("tile line/S2.").min.y - s1.min.y).abs() < 1.0,
                "side by side at {size:?}"
            );
        }
        heights.push(s1.height());
    }
    assert!(heights[2] > heights[1] * 1.5, "bigger on a 4K TV: {heights:?}");
}

/// Carries out what the app asked the box for, against `b`: fetches,
/// and a stream's next `n` events.
fn serve(h: &mut Harness, b: &Bench, sent: &mut Vec<Cmd>) {
    let now = h.time;
    let cmds = std::mem::take(&mut h.app.boxv.as_mut().unwrap().sent);
    sent.extend(cmds.iter().cloned());
    let state = &mut h.app.boxv.as_mut().unwrap().state;
    for c in cmds {
        match c {
            Cmd::Get(what, url) => {
                let (status, body) = b.get(&url);
                let r = if status == 200 {
                    Ok(body)
                } else {
                    Err(format!("HTTP {status}"))
                };
                state.apply(Msg::Got(what, r), now);
            }
            Cmd::Listen(stream, url) => {
                state.apply(Msg::Opened(stream), now);
                let n = if stream == Stream::Traces { 4 } else { 1 };
                for (name, data) in b.events(&url, n) {
                    state.apply(Msg::Event(stream, name, data), now);
                }
            }
            Cmd::Close(_) => {}
        }
    }
}

/// A box running the cell and the line, its page on the Monitor, fed
/// until the line's tiles have values. Returns what the app sent.
fn box_line() -> (Bench, Harness, Vec<Cmd>) {
    let b = Bench::with(&[("cell", DEMO), ("line", LINE)]);
    let mut app = App::boxed();
    app.open_monitor();
    let mut h = Harness::new(app, Vec2::new(1920.0, 1080.0));
    let mut sent = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        serve(&mut h, &b, &mut sent);
        // The streams' next events, as an open EventSource delivers them.
        let now = h.time;
        let state = &mut h.app.boxv.as_mut().unwrap().state;
        for (name, data) in b.events("/api/events", 1) {
            state.apply(Msg::Event(Stream::Values, name, data), now);
        }
        for (name, data) in b.events(crate::remote::TRACES_URL, 2) {
            state.apply(Msg::Event(Stream::Traces, name, data), now);
        }
        h.frame(vec![]);
        let ready = h
            .groups()
            .iter()
            .any(|g| g.program == "line" && g.tiles.len() > 2);
        if ready {
            serve(&mut h, &b, &mut sent);
            h.frame(vec![]);
            return (b, h, sent);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no line tiles: {:?}",
            h.groups()
        );
    }
}

#[test]
fn the_box_line_has_a_group_per_program_with_the_scans_values() {
    let (_b, mut h, sent) = box_line();
    assert!(
        sent.contains(&Cmd::Listen(Stream::Traces, crate::remote::TRACES_URL.into())),
        "one stream for every module: {sent:?}"
    );
    assert!(
        !sent.iter().any(|c| matches!(c, Cmd::Listen(Stream::Trace, _))),
        "no per-module stream while the Monitor shows: {sent:?}"
    );
    let groups = h.groups();
    let programs: Vec<&str> = groups.iter().map(|g| g.program.as_str()).collect();
    assert_eq!(programs, ["cell", "line"], "one group per program, in scan order");
    let g = &groups[1];
    assert_eq!(
        keys(g),
        [
            "status line",
            "outputs line/",
            "tile line/FEED1.",
            "tile line/FEED2.",
            "tile line/S1.",
            "tile line/S2."
        ]
    );
    assert_eq!(
        tile(g, "status line").kind,
        TileKind::Status(crate::monitor::Run::Running)
    );
    assert_eq!(
        tile(g, "status line").sub,
        "",
        "the scan period and count are an engineer's choice: {:?}",
        tile(g, "status line")
    );
    let scan = h.app.boxv.as_ref().unwrap().state.programs["line"]
        .scan
        .clone()
        .unwrap();
    for t in &g.tiles {
        assert_eq!(t.stale, None, "{t:?}");
        for l in &t.lamps {
            assert!(matches!(l.value, Some(Value::Bool(_))), "{l:?}");
            assert_eq!(l.value, scan.get(&l.path), "{l:?}");
        }
    }
    assert_eq!(names(tile(g, "tile line/FEED1.")), ["part"]);
    // The cell's motor is a user block too.
    assert_eq!(keys(&groups[0]), ["status cell", "outputs cell/", "tile cell/M."]);
}

/// Card `monitor-scan-time`: the period and counts are too low level for
/// the wall. Signed out, nobody sees them or a way to turn them on.
#[test]
fn the_status_tile_hides_the_scan_period_and_counts_by_default() {
    let (_b, mut h, _) = box_line();
    for program in ["cell", "line"] {
        assert_eq!(status_sub(&mut h, program), "");
    }
    assert!(!h.app.chrome.scan, "off until an engineer turns it on");
    assert_eq!(
        h.app.chrome.rect("monitor scan"),
        None,
        "no toggle while signed out"
    );
    // The simulation's program likewise.
    let mut s = sim_line();
    assert_eq!(status_sub(&mut s, "line"), "");
    assert_eq!(s.app.chrome.rect("monitor scan"), None);
}

/// An engineer turns "Scan detail" on, sees the period and count as
/// before, and this browser remembers the choice with the layout.
#[test]
fn an_engineer_turns_scan_detail_on_and_the_browser_keeps_it() {
    let (_b, mut h, _) = box_line();
    h.sign_in(Some("engineer"));
    assert_eq!(status_sub(&mut h, "line"), "", "a choice, not a default");
    h.press("monitor scan");
    assert!(h.app.chrome.scan);
    let sub = status_sub(&mut h, "line");
    assert!(sub.starts_with("scan 2 ms · "), "{sub:?}");
    assert!(sub.ends_with(" scans"), "{sub:?}");
    let scans: u64 = h
        .app
        .boxv
        .as_ref()
        .unwrap()
        .state
        .modules
        .iter()
        .find(|m| m.name == "line")
        .unwrap()
        .scans;
    assert_eq!(sub, format!("scan 2 ms · {scans} scans"));
    // The header's tooltip for the line says it (the status card is gone).
    let k = header_index(&h, "line");
    h.hover(&format!("monitor program {k}"));
    assert!(h.drew("scan 2 ms · "), "the period in the header's tooltip");
    // Kept per browser, as the Editor's layout is.
    assert!(Chrome::restored(&h.app.chrome.saved()).scan);
    assert!(
        !Chrome::restored("left=1").scan,
        "the default when nothing was kept"
    );
    // An integrator is an engineer too; the toggle turns it off again.
    h.sign_in(Some("integrator"));
    assert!(status_sub(&mut h, "line").starts_with("scan 2 ms"));
    h.press("monitor scan");
    assert!(!h.app.chrome.scan);
    assert_eq!(status_sub(&mut h, "line"), "");
}

/// The choice is an engineer's: an operator, or a signed-out wall TV,
/// on a browser that kept it still sees nothing but the program's state.
#[test]
fn an_operator_with_scan_detail_kept_does_not_see_it() {
    let (_b, mut h, _) = box_line();
    h.app.chrome = Chrome::restored("scan=1");
    assert!(h.app.chrome.scan);
    for role in [Some("operator"), Some("viewer"), None] {
        h.sign_in(role);
        assert_eq!(status_sub(&mut h, "line"), "", "{role:?}");
        assert_eq!(h.app.chrome.rect("monitor scan"), None, "{role:?}: no toggle");
    }
    assert!(h.app.chrome.scan, "the choice waits for an engineer");
    h.sign_in(Some("engineer"));
    assert!(status_sub(&mut h, "line").starts_with("scan 2 ms"));
}

#[test]
fn stale_data_greys_out_after_the_stream_stops() {
    let (_b, mut h, _) = box_line();
    assert!(h.groups()[1].tiles.iter().all(|t| t.stale.is_none()));
    // Nothing arrives for longer than the limit: grey, with the age.
    let end = h.time + STALE_AFTER + 1.0;
    while h.time < end {
        h.frame(vec![]);
    }
    let g = &h.groups()[1];
    for t in &g.tiles {
        let s = t
            .stale
            .as_deref()
            .unwrap_or_else(|| panic!("{t:?} still coloured"));
        assert!(s.starts_with("stale"), "{s}");
    }
    assert!(
        tile(g, "tile line/S1.").stale.as_deref().unwrap().contains(" s"),
        "the age"
    );
    assert_eq!(
        tile(g, "tile line/S1.").stale.as_deref().unwrap(),
        "stale \u{b7} no data from the controller for 4 s",
        "the controller, not the box"
    );
    assert!(
        h.app.chrome.rect("monitor banner").is_some(),
        "the red NO DATA banner"
    );
    // The values stream fails: still grey, and it says so.
    let now = h.time;
    let state = &mut h.app.boxv.as_mut().unwrap().state;
    state.apply(Msg::Failed(Stream::Values), now);
    h.frame(vec![]);
    let g = &h.groups()[1];
    assert!(
        g.tiles
            .iter()
            .all(|t| t.stale.as_deref().is_some_and(|s| s.contains("controller"))),
        "{g:?}"
    );
}

#[test]
fn the_monitor_never_writes() {
    let (b, mut h, mut sent) = box_line();
    // Every tile, crumb and button the Monitor draws, tapped.
    for _ in 0..3 {
        let keys: Vec<String> = h
            .app
            .chrome
            .hits
            .iter()
            .map(|(k, _)| k.clone())
            .filter(|k| {
                k.starts_with("tile ")
                    || k.starts_with("monitor ")
                    || k.starts_with("outputs ")
                    || k.starts_with("status ")
            })
            .collect();
        for k in keys {
            if h.app.chrome.rect(&k).is_some() {
                h.press(&k);
                serve(&mut h, &b, &mut sent);
                h.frame(vec![]);
            }
        }
    }
    assert_ne!(sent.len(), 0);
    for c in &sent {
        assert!(
            matches!(
                c,
                Cmd::Get(
                    Fetch::Modules | Fetch::Source(_) | Fetch::Module(_) | Fetch::Devices | Fetch::IoMap | Fetch::Adapter,
                    u
                ) if u.starts_with("/api/")
            ) || matches!(c, Cmd::Listen(..) | Cmd::Close(_)),
            "a write from the Monitor: {c:?}"
        );
    }
    // Projects and forces: reads at most, never a save, deploy or force.
    let psent = &h.app.boxv.as_ref().unwrap().psent;
    assert!(
        psent.iter().all(|r| r.method == "GET" && r.body.is_none()),
        "{psent:?}"
    );
    let review = &h.app.review.as_ref().unwrap().sent;
    assert!(review.iter().all(|r| r.method == Method::Get), "{review:?}");
    // In the simulation: no input moved, nothing sent to Claude.
    let mut h = sim_line();
    let before: Vec<_> = h
        .app
        .sim
        .as_ref()
        .unwrap()
        .session
        .inputs()
        .map(|p| p.value)
        .collect();
    for k in [
        "tile line/S1.",
        "outputs line/S1.",
        "monitor crumb 0",
        "tile line/S2.",
        "monitor crumb 0",
        "monitor program 0",
        "monitor state 0",
    ] {
        h.press(k);
        h.frame(vec![]);
    }
    let s = h.app.sim.as_ref().unwrap();
    let after: Vec<_> = s.session.inputs().map(|p| p.value).collect();
    assert_eq!(before, after);
    assert_eq!(s.link.sent.len(), 0, "nothing to Claude");
}

#[test]
fn a_phone_opens_on_the_monitor_and_a_desk_on_the_editor() {
    let h = Harness::new(App::sim(), Vec2::new(390.0, 844.0));
    assert_eq!(h.app.screen, Screen::Monitor);
    let h = Harness::new(App::boxed(), Vec2::new(360.0, 640.0));
    assert_eq!(h.app.screen, Screen::Monitor);
    let mut h = Harness::new(App::sim(), Vec2::new(1400.0, 860.0));
    assert_eq!(h.app.screen, Screen::Editor);
    // The header switches either way, and a resize does not undo it.
    h.press("monitor");
    assert_eq!(h.app.screen, Screen::Monitor);
    let mut p = Harness::new(App::sim(), Vec2::new(390.0, 844.0));
    p.press("editor");
    assert_eq!(p.app.screen, Screen::Editor);
    p.frame(vec![]);
    assert_eq!(p.app.screen, Screen::Editor);
}

#[test]
fn monitor_and_andon_in_the_url_open_the_monitor() {
    for q in [
        "?monitor",
        "?andon",
        "monitor",
        "?x=1&monitor",
        "?andon=1",
        "?playground&monitor",
    ] {
        assert!(wants_monitor(q), "{q}");
    }
    for q in ["", "?", "?monitors", "?editor", "?demo", "?andonx"] {
        assert!(!wants_monitor(q), "{q}");
    }
    // `?andon` watches the box, as the old floor screen did; `?monitor`
    // with the playground watches the simulation.
    assert!(!wants_sim("?andon", None));
    assert!(wants_sim("?playground&monitor", None));
    let mut app = App::boxed();
    app.open_monitor();
    let h = Harness::new(app, Vec2::new(1920.0, 1080.0));
    assert_eq!(h.app.screen, Screen::Monitor, "a wide wall TV too");
}

/// The index of `program` in the header (its "monitor program k").
fn header_index(h: &Harness, program: &str) -> usize {
    (0..8)
        .find(|k| {
            h.app.chrome.rect(&format!("monitor program {k}")).is_some() && {
                // The name drawn in that hit.
                let r = h.rect(&format!("monitor program {k}"));
                text_in(h, r).iter().any(|t| t == program)
            }
        })
        .unwrap_or_else(|| panic!("no {program} in the header: {:?}", h.app.chrome.hits))
}

/// The texts the last frame drew starting inside `r`.
fn text_in(h: &Harness, r: Rect) -> Vec<String> {
    fn walk(s: &egui::Shape, r: Rect, out: &mut Vec<String>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, r, out)),
            egui::Shape::Text(t) if r.expand(2.0).contains(t.pos) => {
                out.push(t.galley.job.text.trim().to_string());
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, r, &mut out);
    }
    out
}

/// Nick, 2026-11-26: the Monitor has no Back button, no "Open diagram"
/// and no status card, on a box as in the simulation; the device picker
/// is the first thing under the header, above every tile.
#[test]
fn the_monitor_has_no_back_no_open_diagram_and_no_status_card_and_the_picker_leads() {
    let (_b, mut h, _) = box_line();
    h.press("tile line/S1.");
    h.frame(vec![]);
    for gone in ["monitor back", "monitor diagram", "status line", "status cell"] {
        assert!(h.app.chrome.rect(gone).is_none(), "{gone} on a box's Monitor");
    }
    assert!(!h.drew("Open diagram") && !h.drew("Back"));
    h.press("monitor crumb 0");
    h.frame(vec![]);
    let picker = h.rect("monitor pick hint");
    for (k, r) in &h.app.chrome.hits {
        if k.starts_with("tile ") || k.starts_with("outputs ") {
            assert!(picker.top() < r.top(), "the picker {picker:?} is above {k} {r:?}");
        }
    }
    let mut s = sim_line();
    s.press("tile line/S1.");
    s.frame(vec![]);
    for gone in ["monitor back", "monitor diagram", "status line"] {
        assert!(
            s.app.chrome.rect(gone).is_none(),
            "{gone} in the simulation's Monitor"
        );
    }
}

/// What a lamp's colour reads as: "green", "red", "yellow" or "grey".
fn hue(c: egui::Color32) -> &'static str {
    let (r, g, b) = (i32::from(c.r()), i32::from(c.g()), i32::from(c.b()));
    if (r - g).abs() < 24 && (g - b).abs() < 24 {
        "grey"
    } else if r > 160 && g > 140 && b < 100 {
        "yellow"
    } else if g > r + 60 && g > b + 60 {
        "green"
    } else if r > g + 60 && r > b + 30 {
        "red"
    } else {
        "other"
    }
}

/// The header names each program with its state's lamp (Nick, 2026-11-26):
/// green running, red faulted, yellow held, grey stopped or stale; the
/// tooltip keeps the fault and who stopped it.
#[test]
fn the_headers_lamp_is_green_running_red_faulted_yellow_held_grey_stopped_or_stale() {
    let (_b, mut h, _) = box_line();
    let k = header_index(&h, "line");
    let lamp = |h: &Harness| {
        let l = h.header_lamps(k);
        assert_eq!(l.len(), 1, "one lamp beside the line's name: {l:?}");
        (hue(l[0]), l[0])
    };
    assert_eq!(lamp(&h).0, "green", "running: {:?}", lamp(&h));
    let set = |h: &mut Harness, state: &str, fault: Option<&str>, by: Option<&str>| {
        let m = h
            .app
            .boxv
            .as_mut()
            .unwrap()
            .state
            .modules
            .iter_mut()
            .find(|m| m.name == "line")
            .unwrap();
        m.state = state.into();
        m.fault = fault.map(Into::into);
        m.stopped_by = by.map(Into::into);
        h.frame(vec![]);
        h.frame(vec![]);
    };
    set(&mut h, "faulted", Some("division by zero in S1"), None);
    assert_eq!(lamp(&h).0, "red", "faulted: {:?}", lamp(&h));
    assert!(h.drew("FAULTED"), "its word on a wide screen");
    h.hover(&format!("monitor program {k}"));
    assert!(h.drew("division by zero in S1"), "the fault in the tooltip");
    set(&mut h, "held", None, None);
    assert_eq!(lamp(&h).0, "yellow", "held: {:?}", lamp(&h));
    set(&mut h, "stopped", None, Some("alice (engineer)"));
    assert_eq!(lamp(&h).0, "grey", "stopped: {:?}", lamp(&h));
    h.hover(&format!("monitor program {k}"));
    assert!(h.drew("alice (engineer)"), "who stopped it in the tooltip");
    // Running, but no new scan for longer than the limit: grey.
    let (_b, mut h, _) = box_line();
    let k = header_index(&h, "line");
    let lamp = |h: &Harness| hue(h.header_lamps(k)[0]);
    assert_eq!(lamp(&h), "green");
    let end = h.time + STALE_AFTER + 1.0;
    while h.time < end {
        h.frame(vec![]);
    }
    assert_eq!(lamp(&h), "grey", "stale, whatever it was");
}

/// Card `scan-stats`: a feed of hand-made programs, to put exact numbers
/// on a status tile.
struct Loads(Vec<(&'static str, Option<Load>)>);

impl Feed for Loads {
    fn programs(&self, _now: f64) -> Vec<Program<'_>> {
        self.0
            .iter()
            .map(|(name, load)| Program {
                name: (*name).into(),
                run: Run::Running,
                period_ms: Some(10.0),
                scans: 5,
                src: None,
                values: None,
                fresh: Fresh::Live,
                note: None,
                load: *load,
            })
            .collect()
    }

    fn trouble(&self, _now: f64) -> Option<String> {
        None
    }
}

fn load_lines(feed: &Loads, program: &str, detail: bool) -> Vec<Line> {
    let groups = Monitor::default().groups(feed, 0.0, detail);
    let g = groups.iter().find(|g| g.program == program).unwrap();
    tile(g, &format!("status {program}")).lines.clone()
}

fn timing(exec: [f64; 4], late: [f64; 4]) -> ScanTiming {
    let s = |[min, mean, max, p99]: [f64; 4]| SpreadUs { min, mean, max, p99 };
    ScanTiming {
        window: 1000,
        exec: s(exec),
        late: s(late),
    }
}

#[test]
fn scan_detail_shows_scan_time_jitter_and_overruns_with_a_tooltip_each() {
    let feed = Loads(vec![(
        "line",
        Some(Load {
            timing: Some(timing([8.0, 12.4, 41.0, 30.0], [20.0, 85.0, 1250.0, 900.0])),
            overruns: 3,
            overrun_ago: Some(12.5),
        }),
    )]);
    let lines = load_lines(&feed, "line", true);
    let keys: Vec<&str> = lines.iter().map(|l| l.key.as_str()).collect();
    assert_eq!(keys, ["load line/exec", "load line/late", "load line/overruns"]);
    assert_eq!(lines[0].text, "scan 12 µs · peak 41 µs");
    assert_eq!(lines[1].text, "jitter 85 µs · peak 1.25 ms");
    assert_eq!(lines[2].text, "overruns 3 · 12 s ago");
    for l in &lines {
        assert!(!l.tip.is_empty(), "{l:?}");
    }
    assert!(
        lines[0].tip.contains("over its last 1000 scans"),
        "{}",
        lines[0].tip
    );
    assert!(lines[0].tip.contains("99 in 100 under 30 µs"), "{}", lines[0].tip);
    assert!(
        lines[0].tip.contains("the scan period is 10 ms"),
        "{}",
        lines[0].tip
    );
    assert!(
        lines[1].tip.contains("99 in 100 under 900 µs"),
        "{}",
        lines[1].tip
    );
    let warn: Vec<bool> = lines.iter().map(|l| l.warn).collect();
    assert_eq!(warn, [false, false, true], "a recent overrun draws the eye");
}

#[test]
fn a_recent_overrun_shows_for_everyone_and_an_old_one_only_in_scan_detail() {
    let at = |ago: Option<f64>, overruns| {
        Loads(vec![(
            "line",
            Some(Load {
                timing: Some(timing([1.0; 4], [1.0; 4])),
                overruns,
                overrun_ago: ago,
            }),
        )])
    };
    let recent = load_lines(&at(Some(5.0), 1), "line", false);
    assert_eq!(recent.len(), 1, "{recent:?}");
    assert_eq!(
        (recent[0].text.as_str(), recent[0].warn),
        ("overruns 1 · 5 s ago", true)
    );
    assert_eq!(
        load_lines(&at(Some(600.0), 1), "line", false),
        [],
        "old news is off the wall"
    );
    let old = load_lines(&at(Some(600.0), 1), "line", true);
    assert_eq!(
        (old[2].text.as_str(), old[2].warn),
        ("overruns 1 · 10 min ago", false)
    );
    let none = load_lines(&at(None, 0), "line", true);
    assert_eq!((none[2].text.as_str(), none[2].warn), ("no overruns", false));
    assert_eq!(load_lines(&at(None, 0), "line", false), []);
}

#[test]
fn no_measurements_show_nothing_made_up() {
    // An older box: counts but no timing. The simulation: no load at all.
    let feed = Loads(vec![
        (
            "old",
            Some(Load {
                timing: None,
                overruns: 0,
                overrun_ago: None,
            }),
        ),
        ("sim", None),
    ]);
    let old: Vec<String> = load_lines(&feed, "old", true)
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert_eq!(old, ["no overruns"]);
    assert_eq!(load_lines(&feed, "sim", true), []);
    let mut s = sim_line();
    s.app.chrome.scan = true;
    for g in s.groups() {
        for t in &g.tiles {
            assert_eq!(t.lines, [], "the simulation has no real clock: {t:?}");
        }
    }
}

#[test]
fn times_read_in_the_unit_that_fits() {
    assert_eq!(micros_text(0.0), "0.0 µs");
    assert_eq!(micros_text(8.46), "8.5 µs");
    assert_eq!(micros_text(120.4), "120 µs");
    assert_eq!(micros_text(1250.0), "1.25 ms");
    assert_eq!(micros_text(35_000.0), "35 ms");
    assert_eq!(micros_text(-3.0), "0.0 µs");
}

/// Against a real box API: an engineer with "Scan detail" on sees the
/// box's measured numbers, in the tooltip of the program's header (the
/// status card that held them is gone, 2026-11-26).
#[test]
fn an_engineer_sees_the_boxs_scan_load() {
    let (b, mut h, mut sent) = box_line();
    h.sign_in(Some("engineer"));
    h.press("monitor scan");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let lines = loop {
        serve(&mut h, &b, &mut sent);
        let now = h.time;
        let state = &mut h.app.boxv.as_mut().unwrap().state;
        for (name, data) in b.events("/api/events", 1) {
            state.apply(Msg::Event(Stream::Values, name, data), now);
        }
        h.frame(vec![]);
        let groups = h.groups();
        let g = groups.iter().find(|g| g.program == "line").unwrap();
        let lines = tile(g, "status line").lines.clone();
        if lines.len() == 3 {
            break lines;
        }
        assert!(std::time::Instant::now() < deadline, "no scan load: {lines:?}");
    };
    assert!(lines[0].text.starts_with("scan "), "{lines:?}");
    assert!(lines[1].text.starts_with("jitter "), "{lines:?}");
    h.frame(vec![]);
    let k = header_index(&h, "line");
    h.hover(&format!("monitor program {k}"));
    for l in &lines {
        let head = l.text.split_whitespace().next().unwrap();
        assert!(h.drew(head), "{:?} not in the header's tooltip", l.text);
    }
    let state = &h.app.boxv.as_ref().unwrap().state;
    let t = state
        .modules
        .iter()
        .find(|m| m.name == "line")
        .and_then(|m| m.timing)
        .unwrap();
    assert!(t.window > 0 && t.window <= 1000, "{t:?}");
    for s in [t.exec, t.late] {
        assert!(s.min <= s.mean && s.mean <= s.max && s.p99 <= s.max, "{t:?}");
    }
}

/// `t` laid out in a tile `w` wide at scale 1.
fn laid(t: &Tile, w: f32) -> crate::monitor::Laid {
    let ctx = egui::Context::default();
    let mut out = None;
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(w, 800.0))),
        ..Default::default()
    };
    let mut full = ctx.run_ui(input, |ui| out = Some(crate::monitor::layout_tile(ui, t, 1.0, w)));
    full.textures_delta.clear();
    out.unwrap()
}

fn plain(kind: TileKind) -> Tile {
    Tile {
        key: "t".into(),
        title: "Station".into(),
        sub: "S1".into(),
        kind,
        lamps: Vec::new(),
        stale: None,
        into: None,
        lines: Vec::new(),
    }
}

/// Texts overlap, or leave the tile.
fn assert_apart(l: &crate::monitor::Laid, w: f32) {
    let boxes = l.text_boxes();
    for (i, a) in boxes.iter().enumerate() {
        assert!(a.min.x >= 0.0 && a.max.x <= w + 0.5, "{a:?} leaves a {w} pt tile");
        assert!(
            a.max.y <= l.height + 0.5,
            "{a:?} leaves the tile, {} high",
            l.height
        );
        for b in &boxes[i + 1..] {
            assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "{a:?} overlaps {b:?}");
        }
    }
}

/// A phone's tile (card monitor-tile-wrap): a long name and a value on one
/// row used to be painted over each other and out of the tile.
#[test]
fn a_lamps_long_name_is_elided_so_it_never_covers_its_value() {
    let mut t = plain(TileKind::Outputs);
    t.lamps = vec![
        Lamp {
            name: "an output with a very long name that no tile is wide enough for".into(),
            path: "x".into(),
            value: Some(Value::Real(f64::from(23.7f32))),
        },
        Lamp {
            name: "lamp".into(),
            path: "y".into(),
            value: Some(Value::Bool(true)),
        },
    ];
    for w in [260.0, 340.0, 520.0] {
        assert_apart(&laid(&t, w), w);
    }
}

/// A fault's message is wrapped to the tile and the tile grows with it,
/// instead of being cut mid-sentence at the tile's edge.
#[test]
fn a_fault_message_wraps_and_the_tile_grows_with_it() {
    let short = laid(
        &plain(TileKind::Status(Run::Faulted("division by zero".into()))),
        300.0,
    );
    let mut t = plain(TileKind::Status(Run::Faulted(
        "Fault: division by zero in station S1 at line 42, in the assignment to the flow rate, \
         after the divisor read zero from the level transmitter"
            .into(),
    )));
    t.stale = Some("no data for 12 s, the box stopped answering and this is the last it said".into());
    let long = laid(&t, 300.0);
    assert!(
        long.height > short.height + 40.0,
        "{} against {}",
        long.height,
        short.height
    );
    assert_apart(&long, 300.0);
}
// ---- the redesigned Monitor (docs/UI.md, "Monitor (phone to wall TV)") ----
//
// The owner's brief (2026-12-05): "professional, well-organized ... for
// the layman that just wants to know if everything is ok and if not why".
// These read the screen, not the code: what was drawn, where, how big,
// and what hovering or tapping did.

/// One text the last frame drew, where, how big, and the clip it is cut to.
#[derive(Clone, Debug)]
struct Seen {
    text: String,
    rect: Rect,
    clip: Rect,
    size: f32,
}

fn seen(h: &Harness) -> Vec<Seen> {
    fn walk(s: &egui::Shape, clip: Rect, out: &mut Vec<Seen>) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
            egui::Shape::Text(t) if !t.galley.job.text.trim().is_empty() => {
                let size = t
                    .galley
                    .job
                    .sections
                    .iter()
                    .map(|s| s.format.font_id.size)
                    .fold(0.0, f32::max);
                out.push(Seen {
                    text: t.galley.job.text.clone(),
                    rect: t.galley.rect.translate(t.pos.to_vec2()),
                    clip,
                    size,
                });
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for c in &h.shapes {
        walk(&c.shape, c.clip_rect, &mut out);
    }
    out
}

/// Everything the last frame drew as text, one line each.
fn visible(h: &Harness) -> String {
    seen(h).into_iter().map(|s| s.text).collect::<Vec<_>>().join("\n")
}

/// The top of the first text containing `needle`.
fn top_of(h: &Harness, needle: &str) -> f32 {
    seen(h)
        .iter()
        .filter(|s| s.text.contains(needle))
        .map(|s| s.rect.top())
        .fold(f32::INFINITY, f32::min)
}

/// Nothing is clipped sideways or off the screen, nothing overlaps, and
/// every text is at least 16 pt (docs/UI.md: body 18, never under 16).
fn misfits(h: &Harness, what: &str) -> Vec<String> {
    misfits_below(h, what, f32::NEG_INFINITY)
}

/// `misfits` of what is drawn below `top` alone.
fn misfits_below(h: &Harness, what: &str, top: f32) -> Vec<String> {
    let all: Vec<Seen> = seen(h)
        .into_iter()
        .filter(|s| s.clip.top() >= top - 1.0)
        .collect();
    let w = h.size.x;
    let mut bad = Vec::new();
    // The Editor's own Log and Trend panel under the page is not the
    // Monitor's.
    let panel = h
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k.starts_with("trend ") || k.starts_with("bottom ") || k == "notice")
        .map(|(_, r)| r.top())
        .fold(f32::INFINITY, f32::min);
    let all: Vec<Seen> = all.into_iter().filter(|s| s.clip.top() < panel - 1.0).collect();
    for s in &all {
        let shown = s.rect.intersect(s.clip);
        if !shown.is_positive() {
            continue; // scrolled out of sight
        }
        if s.rect.left() < s.clip.left() - 1.0
            || s.rect.right() > s.clip.right() + 1.0
            || s.rect.left() < -1.0
            || s.rect.right() > w + 1.0
        {
            bad.push(format!(
                "cut off sideways: {:?} at {:?} (clip {:?}, screen {w})",
                s.text, s.rect, s.clip
            ));
        }
        if s.size < 15.99 {
            bad.push(format!("only {} pt: {:?}", s.size, s.text));
        }
    }
    let vis: Vec<(&Seen, Rect)> = all
        .iter()
        .map(|s| (s, s.rect.intersect(s.clip)))
        .filter(|(_, r)| r.is_positive())
        .collect();
    for (i, (a, ra)) in vis.iter().enumerate() {
        for (b, rb) in &vis[i + 1..] {
            let o = ra.intersect(*rb);
            if o.width() > 2.0 && o.height() > 2.0 {
                bad.push(format!("overlap: {:?} {ra:?} and {:?} {rb:?}", a.text, b.text));
            }
        }
    }
    bad.into_iter()
        .map(|b| format!("{what} at {w} pt: {b}"))
        .collect()
}

fn assert_fits(h: &Harness, what: &str) {
    let bad = misfits(h, what);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Whether the verdict card itself says `word` (the cards below it say
/// "Problem" and "No data" too).
fn verdict_says(h: &Harness, word: &str) -> bool {
    text_in(h, h.rect("monitor health")).iter().any(|t| t == word)
}

fn device_row(name: &str, state: &str, error: Option<&str>) -> crate::remote::DeviceRow {
    crate::remote::DeviceRow {
        name: name.into(),
        state: state.into(),
        error: error.map(str::to_string),
        address: None,
        transport: None,
        health: None,
    }
}

/// The box's device list as `rows`, drawn.
fn set_devices(h: &mut Harness, b: &Bench, rows: Vec<crate::remote::DeviceRow>) {
    h.app.boxv.as_mut().unwrap().state.devices = rows;
    settle(h, b);
}

thread_local! {
    /// Whether this test's controller reports a scan that ran late a
    /// moment ago. The bench's own first scans can run late on a busy
    /// machine, which would make the healthy state unreproducible.
    static RAN_LATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The box's next values arrive, with its late-scan report as the test
/// says it is (the bench's own timing is not under test).
fn arrive(h: &mut Harness, b: &Bench) {
    let now = h.time;
    let state = &mut h.app.boxv.as_mut().unwrap().state;
    for (name, data) in b.events("/api/events", 1) {
        state.apply(Msg::Event(Stream::Values, name, data), now);
    }
    let late = RAN_LATE.with(std::cell::Cell::get);
    for m in &mut state.modules {
        m.overruns = u64::from(late);
        m.overrun_ago = late.then_some(5.0);
    }
}

/// A few frames with the box's values still arriving, so the data stays
/// current (a Monitor that stops hearing goes grey after `STALE_AFTER`).
fn settle(h: &mut Harness, b: &Bench) {
    for _ in 0..3 {
        arrive(h, b);
        h.frame(vec![]);
    }
}

/// The pointer rests on `key` for a tooltip, the data kept current.
fn hover_fresh(h: &mut Harness, b: &Bench, key: &str) {
    let at = h.rect(key).center();
    h.frame(vec![Event::PointerMoved(at)]);
    for _ in 0..4 {
        for _ in 0..10 {
            h.frame(vec![]);
        }
        arrive(h, b);
    }
    h.frame(vec![]);
}

/// The pointer away from everything.
fn unhover(h: &mut Harness) {
    h.frame(vec![Event::PointerMoved(Pos2::new(-5.0, -5.0))]);
    h.frame(vec![]);
}

/// Pieces of a driver's or the OS's own error text. None may be on the
/// Monitor in plain sight: its reader is a plant engineer.
const INTERNALS: &[&str] = &[
    "io:",
    "os error",
    "connection refused",
    "connectionrefused",
    "std::",
    "error {",
    "errno",
    "os {",
    "kind:",
    "timedout",
    "broken pipe",
    "econnrefused",
    "econnreset",
    "panicked",
    "unwrap",
    "some(",
];

fn assert_no_internals(text: &str, what: &str) {
    let low = text.to_lowercase();
    for bit in INTERNALS {
        assert!(
            !low.contains(bit),
            "{what}: driver or OS text {bit:?} on screen:\n{text}"
        );
    }
}

/// A cause as a driver or the OS words it, one per hostile shape.
fn hostile_causes() -> Vec<String> {
    vec![
        "io: Connection refused (os error 61)".into(),
        "ConnectionRefused { kind: ConnectionRefused, error: Os { code: 61, kind: ConnectionRefused, message: \"Connection refused\" } } at std::io::Error".into(),
        format!("io: os error 110 {}", "timed out waiting for the adapter ".repeat(120)),
        "io: os error 61 \u{63a5}\u{7d9a}\u{3067}\u{304d}\u{307e}\u{305b}\u{3093} \u{fe0f}\u{26a0} \u{fc}n\u{ef}c\u{f8}d\u{e9}".into(),
        String::new(),
    ]
}

/// A box that is up, whose only trouble is what a test adds.
fn box_all_well() -> (Bench, Harness) {
    let (b, mut h, _) = box_line();
    set_devices(&mut h, &b, vec![device_row("mdrive", "up", None)]);
    (b, h)
}

#[test]
fn a_healthy_monitor_says_all_good_in_words_before_the_cards_and_the_outputs() {
    let (_b, h) = box_all_well();
    let mut s = sim_line();
    s.frame(vec![]);
    for (what, h) in [("the box", &h), ("the simulation", &s)] {
        let vis = visible(h);
        assert!(verdict_says(h, "All good"), "{what}: no plain verdict:\n{vis}");
        for worse in ["Problem", "Needs attention", "No data"] {
            // The "No data" card words of a quiet card are not the verdict.
            assert!(
                !h.drew(&format!("{worse}\n")) || worse == "No data",
                "{what} says {worse} while healthy:\n{vis}"
            );
        }
        assert!(
            h.app.chrome.rect("monitor issue 0").is_none(),
            "{what}: an issue when all is well"
        );
        let verdict = h.rect("monitor health");
        let cards = h.rect("monitor card programs");
        let outputs = h.rect("outputs line/");
        assert!(
            verdict.bottom() <= cards.top() + 1.0 && cards.bottom() <= outputs.top() + 1.0,
            "{what}: reading order is verdict {verdict:?}, cards {cards:?}, outputs {outputs:?}"
        );
        // And the drawn words agree with the hit boxes.
        let (said, card, out) = (top_of(h, "All good"), top_of(h, "Programs"), top_of(h, "Outputs"));
        assert!(said < card && card < out, "{what}: {said} {card} {out}");
        // The toolbar (the crumbs) is above the verdict.
        assert!(
            h.rect("monitor crumb 0").top() < verdict.top(),
            "{what}: toolbar first"
        );
    }
}

#[test]
fn a_device_that_does_not_answer_is_a_problem_named_in_plain_words_with_the_cause_on_hover() {
    let (b, mut h) = box_all_well();
    for raw in hostile_causes() {
        set_devices(&mut h, &b, vec![device_row("mdrive", "down", Some(&raw))]);
        unhover(&mut h);
        let vis = visible(&h);
        let what = format!("cause {:?}", raw.chars().take(40).collect::<String>());
        assert!(
            verdict_says(&h, "Problem"),
            "{what}: the verdict is not a Problem:\n{vis}"
        );
        assert!(!h.drew("All good"), "{what}: says All good:\n{vis}");
        assert!(h.drew("mdrive"), "{what}: the device is not named:\n{vis}");
        let issue = h.rect("monitor issue 0");
        // The row says what happened (naming the device) and, in a line
        // of its own, one sentence on what to do about it.
        let in_issue = text_in(&h, issue);
        assert!(
            in_issue.iter().any(|t| t.contains("mdrive")),
            "{what}: the issue does not name the device: {in_issue:?}"
        );
        assert!(
            in_issue
                .iter()
                .any(|t| !t.contains("mdrive") && t.ends_with('.') && t.contains(' ')),
            "{what}: no sentence on what to check in {in_issue:?}"
        );
        assert_fits(&h, &what);
        // The raw text is for whoever hovers: the issue, or the device's
        // row. It counts when hovering adds it to what was drawn already.
        if !raw.is_empty() {
            let head: String = raw.chars().take(24).collect();
            let before = visible(&h).matches(&head).count();
            hover_fresh(&mut h, &b, "monitor issue 0");
            let mut after = visible(&h).matches(&head).count();
            if after <= before {
                unhover(&mut h);
                hover_fresh(&mut h, &b, "monitor device mdrive");
                after = visible(&h).matches(&head).count();
            }
            assert!(
                after > before,
                "{what}: hovering the issue or the device adds no cause ({before} -> {after}):\n{}",
                visible(&h)
            );
            unhover(&mut h);
        }
    }
}

#[test]
fn no_driver_or_os_text_is_on_screen_for_a_device_that_does_not_answer() {
    let (b, mut h) = box_all_well();
    let mut leaks = Vec::new();
    for raw in hostile_causes() {
        set_devices(&mut h, &b, vec![device_row("mdrive", "down", Some(&raw))]);
        unhover(&mut h);
        let vis = visible(&h);
        let what = format!("cause {:?}", raw.chars().take(40).collect::<String>());
        let low = vis.to_lowercase();
        for bit in INTERNALS {
            if low.contains(bit) {
                leaks.push(format!("{what}: {bit:?} is on screen"));
            }
        }
        if raw.len() > 8 {
            let head: String = raw.chars().take(24).collect();
            if vis.contains(&head) {
                leaks.push(format!("{what}: the raw cause is on screen"));
            }
        }
    }
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

#[test]
fn only_three_issues_are_listed_and_more_says_how_many_and_opens_the_rest() {
    let down = |n: usize| -> Vec<_> {
        (0..n)
            .map(|i| {
                device_row(
                    &format!("dev{i}"),
                    "down",
                    Some("io: Connection refused (os error 61)"),
                )
            })
            .collect()
    };
    let (b, mut h) = box_all_well();
    set_devices(&mut h, &b, down(3));
    for i in 0..3 {
        assert!(
            h.app.chrome.rect(&format!("monitor issue {i}")).is_some(),
            "issue {i}"
        );
    }
    assert!(
        !h.drew(" more"),
        "a +N more with only three issues:\n{}",
        visible(&h)
    );
    for n in [4_usize, 7] {
        let (b, mut h) = box_all_well();
        set_devices(&mut h, &b, down(n));
        let vis = visible(&h);
        let want = format!("+{} more", n - 3);
        assert!(h.drew(&want), "{n} issues: no {want:?} in\n{vis}");
        for i in 0..3 {
            assert!(
                h.app.chrome.rect(&format!("monitor issue {i}")).is_some(),
                "issue {i}"
            );
        }
        assert!(
            h.app.chrome.rect("monitor issue 3").is_none(),
            "{n} issues: a fourth is listed before +N more is opened"
        );
        // Following it reveals the rest.
        let more = seen(&h)
            .into_iter()
            .find(|s| s.text.contains(&want))
            .unwrap()
            .rect
            .center();
        h.click(more);
        h.frame(vec![]);
        for i in 0..n {
            assert!(
                h.app.chrome.rect(&format!("monitor issue {i}")).is_some(),
                "{n} issues: issue {i} not shown after +N more: {:?}",
                h.app.chrome.hits.iter().map(|(k, _)| k).collect::<Vec<_>>()
            );
        }
        assert!(!h.drew(&want), "{want:?} still offered once opened");
    }
}

#[test]
fn a_monitor_that_hears_nothing_says_no_data_and_never_all_good() {
    // Heard, then silent for longer than the limit.
    let (_b, mut h, _) = box_line();
    assert!(
        verdict_says(&h, "All good") || !verdict_says(&h, "No data"),
        "setup: {}",
        visible(&h)
    );
    let end = h.time + STALE_AFTER + 2.0;
    while h.time < end {
        h.frame(vec![]);
    }
    let vis = visible(&h);
    assert!(
        verdict_says(&h, "No data"),
        "silent for {STALE_AFTER} s and more, yet:\n{vis}"
    );
    assert!(!h.drew("All good"), "silence reads as All good:\n{vis}");
    assert!(!h.drew("Everything is running normally"), "{vis}");
    assert_no_internals(&vis, "silent box");
    // Never heard at all: a box page that has been given nothing.
    let mut app = App::boxed();
    app.open_monitor();
    let mut fresh = Harness::new(app, Vec2::new(1400.0, 860.0));
    for _ in 0..30 {
        fresh.frame(vec![]);
    }
    let vis = visible(&fresh);
    assert!(!fresh.drew("All good"), "nothing received, yet All good:\n{vis}");
    assert!(
        verdict_says(&fresh, "No data"),
        "nothing received, and no word on it:\n{vis}"
    );
    assert_no_internals(&vis, "box never heard");
}

/// The words the reader would not use: "box" and "agent" (docs/UI.md,
/// Voice: a plant engineer says controller).
fn box_or_agent_lines(text: &str, what: &str) -> Vec<String> {
    let mut seen_lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let said = line.split(|c: char| !c.is_alphanumeric()).any(|w| {
            matches!(
                w.to_lowercase().as_str(),
                "box" | "boxes" | "agent" | "agents" | "agentic"
            )
        });
        let line = format!("{what}: {line}");
        if said && !seen_lines.contains(&line) {
            seen_lines.push(line);
        }
    }
    seen_lines
}

/// All the text on the page and in the tooltip of every Monitor control
/// and card.
fn everything_said(h: &mut Harness, b: Option<&Bench>) -> String {
    let mut all = visible(h);
    let keys: Vec<String> = h
        .app
        .chrome
        .hits
        .iter()
        .map(|(k, _)| k.clone())
        .filter(|k| {
            k.starts_with("monitor ")
                || k.starts_with("tile ")
                || k.starts_with("outputs ")
                || k.starts_with("status ")
                || ["run", "stop", "step", "restart"].contains(&k.as_str())
        })
        .collect();
    for k in keys {
        if h.app.chrome.rect(&k).is_none() {
            continue;
        }
        if k.starts_with("tile ") || k.starts_with("outputs ") {
            h.reveal(&k);
        }
        match b {
            Some(b) => hover_fresh(h, b, &k),
            None => h.hover(&k),
        }
        all.push('\n');
        all.push_str(&visible(h));
        unhover(h);
    }
    all
}

#[test]
fn no_text_on_the_monitor_says_box_or_agent() {
    let mut leaks: Vec<String> = Vec::new();
    // The simulation, healthy.
    let mut s = sim_line();
    let said = everything_said(&mut s, None);
    leaks.extend(box_or_agent_lines(&said, "the simulation"));
    // A controller with no devices set up (its Devices card says so).
    let (b, mut h, _) = box_line();
    set_devices(&mut h, &b, vec![]);
    let said = everything_said(&mut h, Some(&b));
    leaks.extend(box_or_agent_lines(&said, "a controller with no devices"));
    // One that overran a moment ago.
    RAN_LATE.with(|c| c.set(true));
    settle(&mut h, &b);
    let said = everything_said(&mut h, Some(&b));
    leaks.extend(box_or_agent_lines(&said, "a controller that overran"));
    // An engineer signed in: the transport's Stop, Run and Restart tips.
    h.sign_in(Some("engineer"));
    settle(&mut h, &b);
    let mut said = everything_said(&mut h, Some(&b));
    for k in ["stop", "run", "restart"] {
        if h.app.chrome.rect(k).is_some() {
            hover_fresh(&mut h, &b, k);
            said.push('\n');
            said.push_str(&visible(&h));
            unhover(&mut h);
        }
    }
    said.push('\n');
    said.push_str(crate::monitor::STOP_TIP);
    let (stop, run, restart) = {
        let t = crate::monitor::face_tips(false);
        (t.1, t.2, t.3)
    };
    for tip in [stop, run, restart] {
        said.push('\n');
        said.push_str(tip);
    }
    leaks.extend(box_or_agent_lines(&said, "an engineer's transport"));
    // One with a device down, a device slow and a signal held.
    let mut slow = device_row("slowone", "up", None);
    slow.health = Some("slow".into());
    set_devices(
        &mut h,
        &b,
        vec![
            device_row("mdrive", "down", Some("io: Connection refused (os error 61)")),
            slow,
        ],
    );
    let said = everything_said(&mut h, Some(&b));
    leaks.extend(box_or_agent_lines(&said, "a controller with trouble"));
    // One that has gone silent.
    let end = h.time + STALE_AFTER + 2.0;
    while h.time < end {
        h.frame(vec![]);
    }
    let mut said = everything_said(&mut h, None);
    // The grey tiles' own stale line, whether or not the page draws it.
    let groups = h.groups();
    let stale: Vec<String> = groups
        .iter()
        .flat_map(|g| g.tiles.iter().filter_map(|t| t.stale.clone()))
        .collect();
    assert!(!stale.is_empty(), "a silent controller has stale tiles");
    said.push('\n');
    said.push_str(&stale.join("\n"));
    leaks.extend(box_or_agent_lines(&said, "a silent controller"));
    assert!(
        leaks.is_empty(),
        "the words box or agent on the Monitor:\n{}",
        leaks.join("\n")
    );
}

#[test]
fn nothing_overlaps_or_is_cut_off_and_text_stays_16_pt_from_a_phone_to_a_tv() {
    let mut bad: Vec<String> = Vec::new();
    for (w, hh) in [(390.0, 844.0), (1400.0, 860.0), (1920.0, 1080.0)] {
        let size = Vec2::new(w, hh);
        // The simulation.
        let s = sim_line_at(size);
        bad.extend(misfits(&s, "the simulation, healthy"));
        // A controller, healthy, then with trouble and a very long cause.
        let (b, mut h) = box_all_well();
        h.size = size;
        settle(&mut h, &b);
        bad.extend(misfits(&h, "a controller, healthy"));
        let panels = ["left", "right"].map(|k| h.app.chrome.rect(k));
        let long = format!("io: os error 61 {}", "a-very-long-unbroken-cause".repeat(80));
        set_devices(
            &mut h,
            &b,
            (0..5)
                .map(|i| {
                    device_row(
                        &format!("a-device-with-a-rather-long-name-{i}"),
                        "down",
                        Some(&long),
                    )
                })
                .collect(),
        );
        bad.extend(misfits(
            &h,
            "a controller with five devices down and a long cause",
        ));
        let after = ["left", "right"].map(|k| h.app.chrome.rect(k));
        for (before, now) in panels.iter().zip(&after) {
            if let (Some(a), Some(b)) = (before, now) {
                assert!(
                    (a.width() - b.width()).abs() <= 8.0,
                    "a side panel changed width {a:?} -> {b:?} at {w} pt"
                );
            }
        }
        // Opened, the rest of the issues fit as well.
        if let Some(more) = seen(&h).into_iter().find(|s| s.text.contains(" more")) {
            h.click(more.rect.center());
            h.frame(vec![]);
            bad.extend(misfits(&h, "a controller with every issue open"));
        }
        // Silent.
        let end = h.time + STALE_AFTER + 2.0;
        while h.time < end {
            h.frame(vec![]);
        }
        bad.extend(misfits(&h, "a silent controller"));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn the_new_cards_and_issues_cannot_change_the_machine() {
    let (b, mut h, mut sent) = box_line();
    set_devices(
        &mut h,
        &b,
        (0..6)
            .map(|i| {
                device_row(
                    &format!("dev{i}"),
                    "down",
                    Some("io: Connection refused (os error 61)"),
                )
            })
            .collect(),
    );
    sent.clear();
    h.app.boxv.as_mut().unwrap().sent.clear();
    let mut tapped = 0;
    for _ in 0..3 {
        let keys: Vec<String> = h
            .app
            .chrome
            .hits
            .iter()
            .map(|(k, _)| k.clone())
            .filter(|k| {
                k.starts_with("monitor card")
                    || k.starts_with("monitor issue")
                    || k.starts_with("monitor device")
                    || k == "monitor health"
                    || k == "monitor banner"
            })
            .collect();
        for k in keys {
            if h.app.chrome.rect(&k).is_some() {
                h.press(&k);
                tapped += 1;
                serve(&mut h, &b, &mut sent);
                h.frame(vec![]);
            }
        }
        // And the "+N more" link.
        if let Some(more) = seen(&h).into_iter().find(|s| s.text.contains(" more")) {
            h.click(more.rect.center());
            serve(&mut h, &b, &mut sent);
            h.frame(vec![]);
        }
    }
    assert!(
        tapped >= 4,
        "only {tapped} of the new cards and issues were on screen"
    );
    for c in &sent {
        assert!(
            matches!(
                c,
                Cmd::Get(
                    Fetch::Modules | Fetch::Source(_) | Fetch::Module(_) | Fetch::Devices | Fetch::IoMap | Fetch::Adapter,
                    u
                ) if u.starts_with("/api/")
            ) || matches!(c, Cmd::Listen(..) | Cmd::Close(_)),
            "a write from a Monitor card: {c:?}"
        );
    }
    let psent = &h.app.boxv.as_ref().unwrap().psent;
    assert!(
        psent.iter().all(|r| r.method == "GET" && r.body.is_none()),
        "{psent:?}"
    );
    let review = &h.app.review.as_ref().unwrap().sent;
    assert!(review.iter().all(|r| r.method == Method::Get), "{review:?}");
}

// ---- the reviewer's round: what the redesign must still say or hold ----

/// A box with `programs`, its page on the Monitor at `size`, fed until
/// every program in `want` has tiles.
fn box_of(programs: &[(&str, &str)], want: &[&str], size: Vec2) -> (Bench, Harness) {
    let b = Bench::with(programs);
    let mut app = App::boxed();
    app.open_monitor();
    let mut h = Harness::new(app, size);
    let mut sent = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        serve(&mut h, &b, &mut sent);
        let now = h.time;
        let state = &mut h.app.boxv.as_mut().unwrap().state;
        for (name, data) in b.events("/api/events", 1) {
            state.apply(Msg::Event(Stream::Values, name, data), now);
        }
        for (name, data) in b.events(crate::remote::TRACES_URL, 2) {
            state.apply(Msg::Event(Stream::Traces, name, data), now);
        }
        h.frame(vec![]);
        let groups = h.groups();
        if want
            .iter()
            .all(|w| groups.iter().any(|g| g.program == *w && g.tiles.len() > 2))
        {
            serve(&mut h, &b, &mut sent);
            settle(&mut h, &b);
            return (b, h);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no tiles for {want:?}: {groups:?}"
        );
    }
}

/// The values stream fails `n` times in a row after delivering: the first
/// failure is the controller ending it and is retried at once.
fn lose_link(h: &mut Harness, n: u32) {
    let now = h.time;
    let state = &mut h.app.boxv.as_mut().unwrap().state;
    for _ in 0..=n {
        state.apply(Msg::Failed(Stream::Values), now);
    }
    for _ in 0..3 {
        h.frame(vec![]);
    }
}

/// The controller answers again.
fn regain_link(h: &mut Harness, b: &Bench) {
    let now = h.time;
    h.app
        .boxv
        .as_mut()
        .unwrap()
        .state
        .apply(Msg::Opened(Stream::Values), now);
    settle(h, b);
}

/// `/api/devices` as the controller wrote it.
fn post_devices(h: &mut Harness, b: &Bench, json: &str) {
    let now = h.time;
    h.app
        .boxv
        .as_mut()
        .unwrap()
        .state
        .apply(Msg::Got(Fetch::Devices, Ok(json.into())), now);
    settle(h, b);
}

/// The lines of text drawn inside `key`'s hit box.
fn said_in(h: &Harness, key: &str) -> Vec<String> {
    text_in(h, h.rect(key))
}

fn lower(lines: &[String]) -> String {
    lines.join("\n").to_lowercase()
}

#[test]
fn a_device_that_has_not_reported_yet_is_never_all_good() {
    let (b, mut h) = box_all_well();
    post_devices(&mut h, &b, r#"[{"name":"mdrive","state":"unknown"}]"#);
    let vis = visible(&h);
    assert!(
        !verdict_says(&h, "All good"),
        "All good beside a device that has not reported:\n{vis}"
    );
    assert!(
        verdict_says(&h, "Needs attention") || verdict_says(&h, "Problem"),
        "the verdict is neither Needs attention nor Problem:\n{vis}"
    );
    let issue = lower(&said_in(&h, "monitor issue 0"));
    assert!(
        issue.contains("mdrive") && issue.contains("yet"),
        "no plain issue that mdrive has not connected yet: {issue:?}\n{vis}"
    );
}

#[test]
fn a_device_the_controller_restarts_on_purpose_is_attention_and_no_wiring_advice() {
    let (b, mut h) = box_all_well();
    post_devices(
        &mut h,
        &b,
        r#"[{"name":"mdrive","state":"down","health":"lost","restarting":true,"error":"restarting for its configuration"}]"#,
    );
    let vis = visible(&h);
    assert!(
        verdict_says(&h, "Needs attention"),
        "a deliberate restart is not Needs attention:\n{vis}"
    );
    assert!(
        !verdict_says(&h, "Problem"),
        "a deliberate restart is a Problem:\n{vis}"
    );
    let issue = lower(&said_in(&h, "monitor issue 0"));
    assert!(
        issue.contains("restarting") && issue.contains("configuration") && issue.contains("by itself"),
        "the issue does not say it restarts for its configuration and returns by itself: {issue:?}"
    );
    let row = lower(&said_in(&h, "monitor device mdrive"));
    for (what, text) in [("the issue", &issue), ("the Devices row", &row)] {
        for advice in ["wiring", "power", "cable", "address", "network", "make sure"] {
            assert!(
                !text.contains(advice),
                "{what} gives wiring advice ({advice:?}): {text:?}"
            );
        }
    }
}

/// A feed with the programs and the trouble a test hands it.
struct Hand {
    runs: Vec<Fresh>,
    trouble: Option<&'static str>,
}

impl Feed for Hand {
    fn programs(&self, _now: f64) -> Vec<Program<'_>> {
        self.runs
            .iter()
            .enumerate()
            .map(|(i, f)| Program {
                name: format!("p{i}"),
                run: Run::Running,
                period_ms: Some(10.0),
                scans: 5,
                src: None,
                values: None,
                fresh: f.clone(),
                note: None,
                load: None,
            })
            .collect()
    }

    fn trouble(&self, _now: f64) -> Option<String> {
        self.trouble.map(str::to_string)
    }
}

fn claims_fewer_than_all(text: &str) -> bool {
    // "1 of 2 running": a count that puts programs among those not running.
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).collect();
    words
        .windows(3)
        .any(|w| matches!((w[0].parse::<u32>(), w[1], w[2].parse::<u32>()), (Ok(n), "of", Ok(m)) if n < m))
}

#[test]
fn under_no_data_the_line_states_nothing_the_page_does_not_know() {
    // Pure: the controller cannot be reached, though the last reads said running.
    let feed = Hand {
        runs: vec![Fresh::Live, Fresh::Live],
        trouble: Some("no data"),
    };
    let h = crate::monitor_health::health(&feed, 10.0, &[], &[], false);
    assert_eq!(h.level, crate::monitor_health::Level::NoData);
    let sub = h.sub.to_lowercase();
    assert!(
        !sub.contains("running") && !sub.contains("connected"),
        "No data, yet the line says {:?}",
        h.sub
    );
    // On screen: silent, and the controller lost.
    let (b, mut h, _) = box_line();
    let end = h.time + STALE_AFTER + 2.0;
    while h.time < end {
        h.frame(vec![]);
    }
    assert!(verdict_says(&h, "No data"));
    let said = lower(&said_in(&h, "monitor health"));
    assert!(
        !said.contains("running") && !said.contains("connected"),
        "silent controller, and the verdict says: {said:?}"
    );
    assert!(
        said.contains("ago"),
        "no word on how old the last data is: {said:?}"
    );
    settle(&mut h, &b);
    lose_link(&mut h, 2);
    let end = h.time + STALE_AFTER + 2.0;
    while h.time < end {
        h.frame(vec![]);
    }
    assert!(verdict_says(&h, "No data"), "{}", visible(&h));
    let said = lower(&said_in(&h, "monitor health"));
    assert!(
        !said.contains("running") && !said.contains("connected"),
        "lost controller, and the verdict says: {said:?}"
    );
}

#[test]
fn a_merely_stale_program_is_not_counted_as_not_running() {
    let feed = Hand {
        runs: vec![
            Fresh::Live,
            Fresh::Stale {
                age: Some(5.0),
                why: "no new data".into(),
            },
        ],
        trouble: None,
    };
    let h = crate::monitor_health::health(&feed, 10.0, &[], &[], false);
    assert_ne!(h.level, crate::monitor_health::Level::Good, "stale reads as good");
    let mut texts = vec![h.sub.clone()];
    for c in &h.cards {
        texts.push(format!("{} {} {}", c.word, c.value, c.detail));
    }
    for t in &texts {
        assert!(
            !claims_fewer_than_all(t),
            "a program that is only stale is counted as not running: {t:?}"
        );
    }
}

#[test]
fn an_operator_does_not_see_scan_detail_in_the_scan_cards_tooltip() {
    let (b, mut h, _) = box_line();
    h.app.chrome = Chrome::restored("scan=1");
    h.sign_in(Some("engineer"));
    settle(&mut h, &b);
    hover_fresh(&mut h, &b, "monitor card scan");
    let engineer = visible(&h).to_lowercase();
    assert!(
        engineer.contains("jitter"),
        "the engineer's Scan card shows no jitter, so this test sees nothing:\n{engineer}"
    );
    unhover(&mut h);
    for role in [Some("operator"), Some("viewer"), None] {
        h.sign_in(role);
        settle(&mut h, &b);
        hover_fresh(&mut h, &b, "monitor card scan");
        let said = visible(&h).to_lowercase();
        for detail in ["jitter", "scan time"] {
            assert!(
                !said.contains(detail),
                "{role:?} sees {detail:?} in or under the Scan card:\n{said}"
            );
        }
        unhover(&mut h);
    }
}

/// Frames until the page stops moving: a long wheel turn scrolls on for
/// a while after the event, as it does for a user.
fn still(h: &mut Harness) {
    let at = |h: &Harness| h.app.chrome.hits.clone();
    let mut same = 0;
    for _ in 0..600 {
        let before = at(h);
        h.frame(vec![]);
        let wheel = h.ctx.input(egui::InputState::is_scrolling);
        same = if at(h) == before && !wheel { same + 1 } else { 0 };
        if same == 3 {
            return;
        }
    }
    panic!("the page never stopped moving");
}

/// The page-level word that there is no data (the verdict's, or the line
/// pinned above the page), whole and readable in the last frame: not a
/// device row's or a tile's, and not cut by its clip or the bottom panel.
fn no_data_in_view(h: &Harness) -> bool {
    let panel = h
        .app
        .chrome
        .hits
        .iter()
        .filter(|(k, _)| k.starts_with("trend ") || k.starts_with("bottom ") || k == "notice")
        .map(|(_, r)| r.top())
        .fold(h.size.y, f32::min);
    let window = Rect::from_min_max(Pos2::ZERO, Pos2::new(h.size.x, panel));
    let at: Vec<Rect> = ["monitor no data", "monitor health"]
        .iter()
        .filter_map(|k| h.app.chrome.rect(k))
        .collect();
    seen(h).iter().any(|s| {
        let low = s.text.to_lowercase();
        let whole = s.rect.shrink(1.0);
        (low.contains("no data") || low.contains("no current data"))
            && s.clip.intersect(window).contains_rect(whole)
            && at.iter().any(|r| r.expand(1.0).contains_rect(whole))
    })
}

/// Walks the page from its top to its bottom a wheel notch at a time and
/// says where the page-level no-data word was not readable.
fn no_data_at_every_scroll(h: &mut Harness) -> Result<(), String> {
    let p = h
        .page_clip()
        .map_or(Pos2::new(h.size.x / 2.0, 300.0), |c| c.center());
    h.scroll(p, 5000.0);
    still(h);
    let mut missing = Vec::new();
    let mut positions = 0;
    for _ in 0..200 {
        positions += 1;
        if !no_data_in_view(h) {
            missing.push(format!(
                "position {positions}:\n{}",
                seen(h)
                    .iter()
                    .filter(|s| s.rect.intersect(s.clip).is_positive())
                    .map(|s| format!("  {}", s.text))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        let before = h.app.chrome.hits.clone();
        let p = h.page_clip().map_or(p, |c| c.center());
        h.scroll(p, -40.0);
        still(h);
        if h.app.chrome.hits == before {
            break;
        }
    }
    if positions < 3 {
        return Err(format!("the page did not scroll ({positions} positions)"));
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "no data is not said in view at {} of {positions} scroll positions; first:\n{}",
            missing.len(),
            missing[0]
        ))
    }
}

#[test]
fn no_data_stays_in_view_at_every_drill_level_and_scroll() {
    let (b, mut h, _) = box_line();
    settle(&mut h, &b);
    lose_link(&mut h, 2);
    h.press("popup hide");
    for _ in 0..10 {
        h.frame(vec![]);
    }
    assert!(
        !h.drew("Its programs keep running on the"),
        "the notice is still up"
    );
    // A short window, so the page has to scroll.
    h.size = Vec2::new(1400.0, 600.0);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    let mut bad = Vec::new();
    let path = [
        None,
        Some(("tile line/S1.", "S1.")),
        Some(("tile line/S1.INFEED.", "S1.INFEED.")),
    ];
    for (level, next) in path.into_iter().enumerate() {
        if let Some((tile, at)) = next {
            h.press(tile);
            for _ in 0..3 {
                h.frame(vec![]);
            }
            assert_eq!(
                h.app.monitor.at,
                Some(("line".into(), at.into())),
                "tapping {tile} did not open it"
            );
        }
        if let Err(e) = no_data_at_every_scroll(&mut h) {
            bad.push(format!("level {level} ({:?}): {e}", h.app.monitor.at));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// How many times the lost-link notice's second sentence is drawn.
fn notices(h: &Harness) -> usize {
    seen(h)
        .iter()
        .filter(|s| s.text.contains("Its programs keep running on the"))
        .count()
}

/// Layers above the page: a floating popup is one.
fn floating(h: &Harness) -> usize {
    h.ctx.memory(|m| {
        m.areas()
            .visible_layer_ids()
            .into_iter()
            .filter(|l| matches!(l.order, egui::Order::Foreground | egui::Order::Middle))
            .count()
    })
}

#[test]
fn the_lost_link_notice_is_inline_on_the_monitor_and_floating_on_the_editor_in_the_controllers_words() {
    let (_b, mut h, _) = box_line();
    lose_link(&mut h, 2);
    assert_eq!(notices(&h), 1, "on the Monitor:\n{}", visible(&h));
    assert_eq!(floating(&h), 0, "a floating popup over the Monitor");
    let all = visible(&h);
    assert_no_box_or_agent_words(&all);
    assert!(
        seen(&h)
            .iter()
            .any(|s| s.text.contains("controller") && s.text.contains("dropped")),
        "the notice does not say the controller connection dropped:\n{all}"
    );
    h.press("editor");
    h.frame(vec![]);
    assert_eq!(notices(&h), 1, "on the Editor:\n{}", visible(&h));
    assert!(floating(&h) >= 1, "the Editor draws no floating popup");
    h.press("monitor");
    h.frame(vec![]);
    assert_eq!(notices(&h), 1);
    assert_eq!(floating(&h), 0, "a floating popup came back over the Monitor");
}

fn assert_no_box_or_agent_words(text: &str) {
    let leaks = box_or_agent_lines(text, "notice");
    assert!(leaks.is_empty(), "{}", leaks.join("\n"));
}

#[test]
fn hide_hides_the_notice_and_once_pressed_never_fires_again_by_itself() {
    let (b, mut h, _) = box_line();
    lose_link(&mut h, 2);
    assert_eq!(notices(&h), 1);
    h.press("popup hide");
    for _ in 0..30 {
        h.frame(vec![]);
    }
    assert_eq!(notices(&h), 0, "Hide did not hide:\n{}", visible(&h));
    // Back, then gone again: nobody pressed Hide this time.
    regain_link(&mut h, &b);
    assert_eq!(notices(&h), 0);
    lose_link(&mut h, 2);
    for _ in 0..30 {
        h.frame(vec![]);
    }
    assert_eq!(
        notices(&h),
        1,
        "the second loss is hidden by the old press:\n{}",
        visible(&h)
    );
}

#[test]
fn simulate_switches_only_when_pressed_and_never_again_by_itself() {
    let (b, mut h, _) = box_line();
    lose_link(&mut h, 4);
    for _ in 0..60 {
        h.frame(vec![]);
    }
    assert_eq!(h.app.source, Source::Box, "switched to the simulation unasked");
    assert_eq!(notices(&h), 1);
    assert!(
        h.app.chrome.rect("popup simulate").is_some(),
        "no Simulate offered"
    );
    h.press("popup simulate");
    h.frame(vec![]);
    assert_eq!(h.app.source, Source::Sim, "Simulate did not switch");
    // The person goes back to the controller; it is lost again, unasked.
    h.app.source = Source::Box;
    h.app.screen = Screen::Monitor;
    regain_link(&mut h, &b);
    lose_link(&mut h, 4);
    for _ in 0..60 {
        h.frame(vec![]);
    }
    assert_eq!(
        h.app.source,
        Source::Box,
        "the old Simulate press fired again by itself"
    );
    assert_eq!(notices(&h), 1, "no notice the second time:\n{}", visible(&h));
}

#[test]
fn a_page_switch_draws_the_notice_exactly_once_in_every_frame() {
    let (_b, mut h, _) = box_line();
    lose_link(&mut h, 2);
    for key in ["editor", "monitor", "editor", "monitor"] {
        let at = h.rect(key).center();
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for (i, ev) in [Event::PointerMoved(at), button(true), button(false)]
            .into_iter()
            .enumerate()
        {
            h.frame(vec![ev]);
            assert_eq!(
                notices(&h),
                1,
                "switching to {key}, frame {i}: the notice is drawn {} times",
                notices(&h)
            );
        }
        for i in 0..3 {
            h.frame(vec![]);
            assert_eq!(notices(&h), 1, "after switching to {key}, frame {i}");
        }
    }
}

#[test]
fn output_tiles_of_two_programs_with_the_same_instance_name_say_which_program_they_are_of() {
    let (_b, mut h) = box_of(
        &[("alpha", LINE), ("beta", LINE)],
        &["alpha", "beta"],
        Vec2::new(1920.0, 1080.0),
    );
    h.frame(vec![]);
    let mut bad = Vec::new();
    for (key, own, other) in [
        ("tile alpha/S1.", "alpha", "beta"),
        ("tile beta/S1.", "beta", "alpha"),
    ] {
        let said = lower(&said_in(&h, key));
        if !said.contains(own) || said.contains(other) {
            bad.push(format!("{key} says {said:?}: not clearly {own}'s"));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A line whose instances have long names, so the crumbs run deep and wide.
fn long_line() -> String {
    LINE.replace("s1", "station_number_one_with_a_long_name")
        .replace("infeed", "infeed_motor_with_an_extremely_long_instance_name")
}

/// The controls of the toolbar and the crumbs never share a pixel.
fn toolbar_clashes(h: &Harness, what: &str) -> Vec<String> {
    let hits = &h.app.chrome.hits;
    let crumbs: Vec<&(String, Rect)> = hits
        .iter()
        .filter(|(k, _)| k.starts_with("monitor crumb"))
        .collect();
    let controls: Vec<&(String, Rect)> = hits
        .iter()
        .filter(|(k, _)| ["run", "stop", "step", "restart", "monitor scan"].contains(&k.as_str()))
        .collect();
    let w = h.size.x;
    let mut bad = Vec::new();
    for (ck, cr) in &crumbs {
        if cr.right() > w + 1.0 || cr.left() < -1.0 {
            bad.push(format!("{what} at {w} pt: {ck} {cr:?} is off the screen"));
        }
        for (k, r) in &controls {
            let o = cr.intersect(*r);
            if o.width() > 1.0 && o.height() > 1.0 {
                bad.push(format!("{what} at {w} pt: {ck} {cr:?} overlaps {k} {r:?}"));
            }
        }
    }
    bad
}

#[test]
fn the_transport_and_scan_detail_never_overlap_the_crumbs_from_a_phone_to_a_tv() {
    let long = long_line();
    let mut bad = Vec::new();
    for w in [390.0, 480.0, 600.0, 900.0, 1400.0, 1920.0] {
        let size = Vec2::new(w, 900.0);
        // A controller, an engineer: Stop, Run, Restart and Scan detail.
        let (b, mut h) = box_of(&[("line", long.as_str())], &["line"], size);
        h.sign_in(Some("engineer"));
        settle(&mut h, &b);
        for depth in 0..3 {
            bad.extend(toolbar_clashes(&h, &format!("the controller, depth {depth}")));
            let next = h
                .app
                .chrome
                .hits
                .iter()
                .map(|(k, _)| k.clone())
                .find(|k| k.starts_with("tile line/"));
            let Some(next) = next else { break };
            h.press(&next);
            settle(&mut h, &b);
        }
        // The simulation: run or stop, step, restart.
        let mut s = App::sim();
        s.open_monitor();
        let mut s = Harness::new(s, size);
        s.app.sim.as_mut().unwrap().load(&long, "long");
        s.app.sim.as_mut().unwrap().session.set_running(true);
        for _ in 0..30 {
            s.frame(vec![]);
        }
        for depth in 0..3 {
            bad.extend(toolbar_clashes(&s, &format!("the simulation, depth {depth}")));
            let next = s
                .app
                .chrome
                .hits
                .iter()
                .map(|(k, _)| k.clone())
                .find(|k| k.starts_with("tile line/") || k.starts_with("tile long/"));
            let Some(next) = next else { break };
            s.press(&next);
            s.frame(vec![]);
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The controller drops off in the next frame (no frames drawn after).
fn drop_link(h: &mut Harness, n: u32) {
    let now = h.time;
    let state = &mut h.app.boxv.as_mut().unwrap().state;
    for _ in 0..=n {
        state.apply(Msg::Failed(Stream::Values), now);
    }
}

#[test]
fn the_notice_is_drawn_from_the_first_frame_of_a_loss_on_either_page() {
    for page in ["monitor", "editor"] {
        let (_b, mut h, _) = box_line();
        if page == "editor" {
            h.press("editor");
            h.frame(vec![]);
            assert_eq!(h.app.screen, Screen::Editor, "the Editor did not open");
        }
        drop_link(&mut h, 2);
        for i in 0..5 {
            h.frame(vec![]);
            assert_eq!(
                notices(&h),
                1,
                "on the {page}, frame {i} of the loss: the notice is drawn {} times",
                notices(&h)
            );
            if page == "monitor" {
                assert_eq!(
                    floating(&h),
                    0,
                    "on the Monitor, frame {i} of the loss: a window over the page"
                );
            } else {
                assert!(
                    floating(&h) >= 1,
                    "on the Editor, frame {i} of the loss: no window"
                );
            }
        }
    }
}

/// A click on hit `key` whose button comes up in the frame `between`
/// has changed the world, as it does when the controller answers again
/// while the finger is on the button.
fn click_as(h: &mut Harness, key: &str, between: impl FnOnce(&mut Harness)) {
    let at = h.rect(key).center();
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![Event::PointerMoved(at)]);
    h.frame(vec![button(true)]);
    between(h);
    h.frame(vec![button(false)]);
}

#[test]
fn a_press_on_the_notice_as_the_controller_returns_never_acts_on_a_later_loss() {
    for key in ["popup simulate", "popup hide"] {
        let (b, mut h, _) = box_line();
        lose_link(&mut h, 4);
        for _ in 0..10 {
            h.frame(vec![]);
        }
        assert_eq!(notices(&h), 1, "{key}: no notice to press");
        click_as(&mut h, key, |h| {
            let now = h.time;
            h.app
                .boxv
                .as_mut()
                .unwrap()
                .state
                .apply(Msg::Opened(Stream::Values), now);
            arrive(h, &b);
            assert_eq!(
                h.app.boxv.as_ref().unwrap().state.link(),
                crate::remote::Link::Connected,
                "the controller is not back for the release frame"
            );
        });
        // Whatever that press did then, the controller is back: the user
        // is on the controller's Monitor with no notice.
        h.app.source = Source::Box;
        h.app.screen = Screen::Monitor;
        settle(&mut h, &b);
        for _ in 0..30 {
            h.frame(vec![]);
        }
        assert_eq!(
            notices(&h),
            0,
            "{key}: the notice stayed up with the controller back"
        );
        // Lost again, and nobody touches anything.
        lose_link(&mut h, 4);
        for _ in 0..60 {
            h.frame(vec![]);
        }
        assert_eq!(
            h.app.source,
            Source::Box,
            "{key}: the old press switched to the simulation by itself"
        );
        assert_eq!(
            h.app.screen,
            Screen::Monitor,
            "{key}: the old press changed the page"
        );
        assert_eq!(
            notices(&h),
            1,
            "{key}: the second loss shows no notice (the old press hid it):\n{}",
            visible(&h)
        );
    }
}

#[test]
fn the_status_window_runs_one_pass_a_frame_once_it_is_up() {
    let (_b, mut h, _) = box_line();
    let mut bad = Vec::new();
    let mut steady = |h: &mut Harness, what: &str| {
        for i in 0..10 {
            h.frame(vec![]);
            if h.passes != 1 || !h.discards.is_empty() {
                bad.push(format!(
                    "{what}, frame {i}: {} passes, discarded for {:?}",
                    h.passes, h.discards
                ));
            }
        }
    };
    steady(&mut h, "connected, on the Monitor");
    lose_link(&mut h, 2);
    for _ in 0..10 {
        h.frame(vec![]);
    }
    steady(&mut h, "lost, on the Monitor");
    h.press("editor");
    for _ in 0..10 {
        h.frame(vec![]);
    }
    assert_eq!(h.app.screen, Screen::Editor);
    assert!(floating(&h) >= 1, "no window on the Editor");
    steady(&mut h, "lost, on the Editor");
    h.press("monitor");
    for _ in 0..10 {
        h.frame(vec![]);
    }
    steady(&mut h, "lost, back on the Monitor");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_device_restarting_as_the_controller_lists_it_is_attention_with_no_wiring_advice() {
    // Every field the controller's /api/devices writes for a device it
    // restarts for its configuration.
    let restarting = r#"{"name":"mdrive","state":"down","error":"restarting to apply its configuration","configurator":"mdrive-config","address":"192.168.33.1:502","transport":"modbus","health":"lost","poll_ms":20,"measured_ms":21.5,"restarting":true}"#;
    let up = r#"{"name":"e1213","state":"up","configurator":null,"address":"192.168.33.60:44818","transport":"enip","health":"ok","poll_ms":20,"measured_ms":19.8}"#;
    let (b, mut h) = box_all_well();
    post_devices(&mut h, &b, &format!("[{up},{restarting}]"));
    let vis = visible(&h);
    assert!(
        verdict_says(&h, "Needs attention"),
        "a restart for the configuration is not Needs attention:\n{vis}"
    );
    for worse in ["Problem", "No data", "All good"] {
        assert!(!verdict_says(&h, worse), "the verdict says {worse}:\n{vis}");
    }
    let issues: Vec<String> = (0..3)
        .filter_map(|i| h.app.chrome.rect(&format!("monitor issue {i}")).map(|_| i))
        .map(|i| lower(&said_in(&h, &format!("monitor issue {i}"))))
        .collect();
    let issue = issues
        .iter()
        .find(|t| t.contains("mdrive"))
        .unwrap_or_else(|| panic!("no issue names mdrive: {issues:?}\n{vis}"));
    assert!(
        issue.contains("restarting"),
        "the issue does not say mdrive is restarting: {issue:?}"
    );
    assert!(
        issues.iter().all(|t| !t.contains("e1213")),
        "the connected device is an issue: {issues:?}"
    );
    let row = lower(&said_in(&h, "monitor device mdrive"));
    assert!(
        row.contains("restarting"),
        "the Devices row does not say Restarting: {row:?}"
    );
    for (what, text) in [("the issue", issue), ("the Devices row", &row)] {
        for advice in [
            "wiring",
            "power",
            "cable",
            "address",
            "network",
            "make sure",
            "not answering",
        ] {
            assert!(
                !text.contains(advice),
                "{what} gives wiring advice ({advice:?}): {text:?}"
            );
        }
    }
    // The same row once the restart is over and it still does not
    // answer: then it is a Problem with what to check.
    let down = restarting.replace(r#","restarting":true"#, "").replace(
        "restarting to apply its configuration",
        "io: Connection refused (os error 61)",
    );
    post_devices(&mut h, &b, &format!("[{up},{down}]"));
    let vis = visible(&h);
    assert!(
        verdict_says(&h, "Problem"),
        "a device that does not answer, not restarting, is no Problem:\n{vis}"
    );
    let row = lower(&said_in(&h, "monitor device mdrive"));
    assert!(
        !row.contains("restarting"),
        "a device no longer restarting still says so: {row:?}"
    );
}

/// The texts drawn inside `r` that show at all, each with where it is
/// and its clip (the page scrolled under a pinned line is not its).
fn seen_in(h: &Harness, r: Rect) -> Vec<Seen> {
    seen(h)
        .into_iter()
        .filter(|s| r.expand(2.0).contains(s.rect.left_top()) && s.rect.intersect(s.clip).is_positive())
        .collect()
}

/// `misfits` of the page under the app's header, less the breadcrumb's
/// "›": in a wrapped row egui lays it out from the row's start, so its box
/// spans the crumb before it while the glyph sits clear of it.
fn misfits_but_crumbs(h: &Harness, what: &str) -> Vec<String> {
    let header = h.app.chrome.rect("header").map_or(0.0, |r| r.bottom());
    misfits_below(h, what, header)
        .into_iter()
        .filter(|b| !(b.contains("overlap") && b.contains("\"\u{203A}\"")))
        .collect()
}

/// Every text in `key`'s hit box lies whole inside the box and inside
/// what its clip shows.
fn whole_in(h: &Harness, key: &str, what: &str) -> Vec<String> {
    let Some(r) = h.app.chrome.rect(key) else {
        return vec![format!("{what}: no {key} on screen")];
    };
    let mut bad = Vec::new();
    if r.left() < -1.0 || r.right() > h.size.x + 1.0 {
        bad.push(format!("{what}: {key} {r:?} runs off a {} pt window", h.size.x));
    }
    // Text of the page scrolled under a pinned line is cut to the page's
    // window, which does not reach into the line's box.
    for s in seen_in(h, r)
        .into_iter()
        .filter(|s| s.clip.intersect(r).is_positive())
    {
        let inner = s.rect.shrink(1.0);
        if !r.expand(1.0).contains_rect(inner) || !s.clip.contains_rect(inner) {
            bad.push(format!(
                "{what}: {:?} at {:?} is cut (box {r:?}, clip {:?})",
                s.text, s.rect, s.clip
            ));
        }
        if s.text.contains('\u{2026}') {
            bad.push(format!("{what}: {:?} is shortened", s.text));
        }
    }
    bad
}

#[test]
fn the_no_data_line_and_a_tiles_program_line_fit_from_a_phone_to_the_default_width() {
    let long = "east_wing_packaging_line_two";
    let mut bad = Vec::new();
    for (w, hh) in [
        (390.0, 844.0),
        (599.0, 900.0),
        (601.0, 900.0),
        (1400.0, 860.0),
        (1920.0, 1080.0),
    ] {
        let size = Vec2::new(w, hh);
        let (_b, mut h) = box_of(&[("cell", DEMO), (long, LINE)], &["cell", long], size);
        h.frame(vec![]);
        let tile = format!("tile {long}/S1.");
        // The tile's second line names its type and its program, whole.
        h.reveal(&tile);
        for _ in 0..3 {
            h.frame(vec![]);
        }
        let r = h.rect(&tile);
        let said = seen_in(&h, r);
        if !said
            .iter()
            .any(|s| s.text.contains(&format!("station in {long}")))
        {
            bad.push(format!(
                "at {w} pt the tile does not say \"station in {long}\": {:?}",
                said.iter().map(|s| s.text.clone()).collect::<Vec<_>>()
            ));
        }
        bad.extend(whole_in(&h, &tile, &format!("the tile at {w} pt")));
        bad.extend(misfits_but_crumbs(&h, "two programs, a long name"));
        let page = h.page_clip().map(|c| c.width());
        let bottom = h.app.chrome.rect("bottom trend").map(|r| r.width());
        // The controller drops off; one level down, the no-data line.
        lose_link(&mut h, 2);
        h.press("popup hide");
        for _ in 0..5 {
            h.frame(vec![]);
        }
        h.press(&tile);
        for _ in 0..5 {
            h.frame(vec![]);
        }
        if h.app.monitor.at != Some((long.to_string(), "S1.".into())) {
            bad.push(format!(
                "at {w} pt the tap did not open S1: {:?}",
                h.app.monitor.at
            ));
            continue;
        }
        bad.extend(whole_in(
            &h,
            "monitor no data",
            &format!("the no-data line at {w} pt"),
        ));
        let line = h
            .app
            .chrome
            .rect("monitor no data")
            .map(|r| {
                seen_in(&h, r)
                    .into_iter()
                    .map(|s| s.text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        if !(line.contains("No data") && line.contains("connection to the controller")) {
            bad.push(format!(
                "at {w} pt the no-data line does not say No data and why: {line:?}"
            ));
        }
        bad.extend(misfits_but_crumbs(&h, "one level down, no data"));
        let page_after = h.page_clip().map(|c| c.width());
        let bottom_after = h.app.chrome.rect("bottom trend").map(|r| r.width());
        for (what, a, b) in [
            ("the page", page, page_after),
            ("the bottom panel", bottom, bottom_after),
        ] {
            if let (Some(a), Some(b)) = (a, b)
                && ((a - b).abs() > 1.0 || b > w + 1.0)
            {
                bad.push(format!("at {w} pt {what} changed width {a} -> {b}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// With no Controls on the page nothing jumps when the link returns, so
/// the notice keeps the first place: its buttons are on screen on a phone
/// with the page unscrolled.
#[test]
fn with_no_controls_the_reconnect_notices_buttons_are_in_view_on_a_phone() {
    let mut bad = Vec::new();
    for size in [Vec2::new(320.0, 844.0), Vec2::new(390.0, 844.0)] {
        // Four failures make the controller unreachable, which also
        // offers Simulate; one is Reconnecting, with Hide alone.
        for (failures, keys) in [
            (1, &["popup hide"][..]),
            (4, &["popup hide", "popup simulate"][..]),
        ] {
            let (_b, mut h, _) = box_line();
            h.size = size;
            for _ in 0..5 {
                h.frame(vec![]);
            }
            lose_link(&mut h, failures);
            for _ in 0..10 {
                h.frame(vec![]);
            }
            let how = format!("{}x{}, {failures} failures", size.x, size.y);
            let Some(clip) = h.page_clip() else {
                bad.push(format!("{how}: no scrolling page found"));
                continue;
            };
            // A tap lands on the button's centre. At 320 pt Simulate hangs
            // 2.5 pt below the page (516.5 to 546.5 against 544), as on
            // origin/dev, where the notice was the first row too.
            for key in keys {
                match h.app.chrome.rect(key) {
                    None => bad.push(format!("{how}: no {key} on screen")),
                    Some(r) if !clip.contains(r.center()) => {
                        bad.push(format!(
                            "{how}: {key} at {r:?} has its centre outside the visible page {clip:?}"
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
