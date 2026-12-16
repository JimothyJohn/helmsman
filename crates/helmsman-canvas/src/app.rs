//! The app: the always-on header over one screen, as docs/UI.md lays it
//! out. The screen is the Editor or the Monitor (or Proposals, from the ⋯
//! menu); what it watches is the [`Source`], a setting rather than a mode:
//! the box that served the page, or the simulation running in it. A phone
//! (a narrow window) opens on the Monitor, as do `?monitor` and the old
//! `?andon`.

use eframe::egui::{self, CornerRadius, Rect, RichText, Vec2};

use crate::box_view::{BoxView, is_engineer};
use crate::editor::{Body, CHROME_KEY, Chrome, menu_item, menu_item_keyed};
use crate::glyphs;
use crate::hotkeys::{self, Action};
use crate::monitor::{Monitor, NARROW, Transport, Wish};
use crate::playground_view::PlaygroundView;
use crate::projects::Workspace;

/// How far the pointer may drift after a snap and still count as where it
/// was, so the next Space puts the pane back, pt.
const SNAP_PUT_BACK_SLACK: f32 = 4.0;
use crate::review_view::ReviewView;
use crate::st_view::TAP;
use crate::st_view::brand::{BLACK, GRAPHITE, YELLOW};
use crate::stamp;
use crate::theme::{self, theme};
use crate::tips::Tip;

/// The header's height, points: one row, as tall as the two it replaced.
pub const HEADER_H: f32 = 48.0;
/// The least room the header's title is drawn in on a phone, points:
/// about six characters. With less it is left out, not cut to "T…".
const TITLE_ROOM: f32 = 70.0;

/// The product site, and its help page (Help menu, the ? glyph).
pub const SITE_URL: &str = "https://helmsman.advin.io/";
pub const HELP_URL: &str = "https://helmsman.advin.io/help/";
/// The safety notice a first-time visitor reads: on the tour's first card
/// and in Help › About. The licence disclaimer binds whoever takes the
/// licence, so the warning is also said in plain words.
pub const SAFETY_NOTICE: &str = "Do not rely on this software for safety. Helmsman is provided as is, \
without warranty (Apache License 2.0, sections 7 and 8). Machinery must be designed to comply \
with local and national safety codes, and that is the machine builder's job.";

/// Seconds between re-reads of the proposal list for the ⋯ badge.
const PROPOSALS_EVERY: f64 = 30.0;

/// Longest a Run, Stop or Restart sent to a box holds the next one back
/// while the box's list still shows the state it was decided from, s.
const CONTROL_HOLD: f64 = 5.0;

/// A second click before the box shows the first one's effect.
fn held(ctl: Option<&ControlSent>, op: &str, states: &[(String, String)], now: f64) -> bool {
    ctl.is_some_and(|c| now < c.until && c.op == op && c.states == states)
}

/// A Run, Stop or Restart sent to a box, until the box's list shows it.
struct ControlSent {
    /// Page time the hold ends.
    until: f64,
    op: &'static str,
    /// The targets' (name, state) it was decided from.
    states: Vec<(String, String)>,
}

/// What Upload's file picker offers.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub const UPLOAD_ACCEPT: &str = ".zip,.st,.xml,.l5x,.eds";
/// The largest file a picker takes, bytes: read whole into the page, so
/// checked against the file's size before it is.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
pub const MAX_PICK: f64 = helmsman_project::devlib::MAX_BYTES as f64;

/// Why a picked file of `size` bytes is not read, if it is not.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
#[must_use]
pub fn pick_refusal(name: &str, size: f64) -> Option<String> {
    (size > MAX_PICK).then(|| {
        format!(
            "{name} was not read: it is {:.1} MB and upload takes files up to {:.0} MB.",
            size / 1_048_576.0,
            MAX_PICK / 1_048_576.0
        )
    })
}

/// What the Devices tab's "Import device…" picker offers.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub const DEVICE_ACCEPT: &str = ".eds";

/// What the program runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The box that served the page, over its API.
    Box,
    /// The program running in this page against virtual I/O.
    Sim,
}

/// Whether the shortcut `a` applies on `screen` of `source`. What acts on
/// the open project (Save, Deploy, Upload, Force, Undo, the step chords)
/// does so only where that project is on screen: Deploy's key on the Monitor or
/// the Proposals must not deploy a project the engineer cannot see. The
/// simulation's run controls work on the Editor and the Monitor.
#[must_use]
pub fn can_act(a: Action, screen: Screen, source: Source) -> bool {
    match a {
        Action::Save
        | Action::Deploy
        | Action::Upload
        | Action::Download
        | Action::Force
        | Action::ReleaseAll
        | Action::Undo
        | Action::Redo
        | Action::GoToDefinition
        | Action::CrossReferences
        | Action::StepInto
        | Action::StepOut
        | Action::Breakpoint => screen == Screen::Editor,
        Action::RunStop | Action::Stop | Action::Step => source == Source::Sim && screen != Screen::Proposals,
        _ => true,
    }
}

/// Which screen fills the window under the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Screen {
    #[default]
    Editor,
    /// Status tiles, phone to wall TV; watch only.
    Monitor,
    /// The box's proposals: diffs, sim replay, approve with a PIN.
    Proposals,
}

fn has(query: &str, key: &str) -> bool {
    query
        .trim_start_matches('?')
        .split('&')
        .any(|kv| kv.split('=').next() == Some(key))
}

/// Whether a page with this query string (`?a&b=c`) and canvas `data-mode`
/// runs the simulation rather than watching the box that served it:
/// docs/playground/'s page says `data-mode="playground"`, and the old
/// links' `?playground` and `?demo` still lead there.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
#[must_use]
pub fn wants_sim(query: &str, mode: Option<&str>) -> bool {
    mode == Some("playground") || has(query, "playground") || has(query, "demo")
}

/// The box or node this page should watch instead of its own origin:
/// `?box=http://192.168.3.55:8080` (a node on the floor, or another box).
/// Only an origin is taken, `http://` or `https://`, a host of letters,
/// digits, `.` and `-`, an optional port, nothing after it; anything else
/// is ignored, so a link cannot point the canvas's requests at a path.
/// `%3A` and `%2F` are undone, which is how a browser pastes the value.
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
#[must_use]
pub fn box_origin(query: &str) -> Option<String> {
    let raw = query
        .trim_start_matches('?')
        .split('&')
        .find_map(|kv| kv.strip_prefix("box="))?;
    let decoded = raw
        .replace("%3A", ":")
        .replace("%3a", ":")
        .replace("%2F", "/")
        .replace("%2f", "/");
    let decoded = decoded.trim_end_matches('/');
    let rest = decoded
        .strip_prefix("http://")
        .map(|r| ("http://", r))
        .or_else(|| decoded.strip_prefix("https://").map(|r| ("https://", r)))?;
    let (scheme, hostport) = rest;
    let (host, port) = match hostport.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (hostport, None),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return None;
    }
    if let Some(p) = port
        && (p.is_empty()
            || p.len() > 5
            || !p.bytes().all(|b| b.is_ascii_digit())
            || p.parse::<u16>().is_err())
    {
        return None;
    }
    Some(format!("{scheme}{hostport}"))
}

/// Whether a page with this query string opens on the Monitor: `?monitor`
/// (a wall TV's link), and the old floor screen's `?andon`. (`?site` is
/// gone.)
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
#[must_use]
pub fn wants_monitor(query: &str) -> bool {
    has(query, "monitor") || has(query, "andon")
}

/// Whether a page with this query string starts the guided tour:
/// `?tour` (the help pages link `/playground/?tour`).
#[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
#[must_use]
pub fn wants_tour(query: &str) -> bool {
    has(query, "tour")
}

// Independent UI flags (menu open, served by a box, first frame routed,
// …), not a state machine in disguise.
#[allow(clippy::struct_excessive_bools)]
pub struct App {
    pub screen: Screen,
    pub source: Source,
    /// The page came from a box, so it can watch one.
    pub served_by_box: bool,
    /// The Editor's layout, kept per browser.
    pub chrome: Chrome,
    /// The sign-in panel under the header is open.
    pub login: bool,
    /// Who was signed in last frame, so the sign-in panel closes the
    /// frame a sign-in or sign-out lands (the answer comes frames after
    /// the panel's button; Nick, 2026-11-07).
    login_seen: Option<String>,
    /// The box's Editor, built the first time it is shown.
    pub boxv: Option<BoxView>,
    /// The simulation's, likewise.
    pub sim: Option<PlaygroundView>,
    /// The box's proposals, read from the start for the ⋯ badge.
    pub review: Option<ReviewView>,
    /// Which level the Monitor shows.
    pub monitor: Monitor,
    /// The first frame chose the screen (a phone opens the Monitor).
    routed: bool,
    /// Help › About is open.
    pub about: bool,
    /// This browser's named pane layouts and their popup (View › Pane
    /// layouts…).
    pub layouts: crate::pane_layout::Layouts,
    /// The browser's copy of the person's settings (`crate::settings`), as
    /// read at start, until the simulation takes it.
    settings_copy: Option<String>,
    /// The page fell back to the simulation by itself (no box answered);
    /// once, so ⋯ › Back to this box is not undone.
    fell_back: bool,
    /// The box popup that asks something, open (`crate::box_popup`).
    asking: crate::box_popup::Asking,
    /// The found popup was shown (once).
    found_shown: bool,
    /// The Lost popup was hidden; shown again once the box is back.
    pub(crate) lost_hidden: bool,
    /// When the page started watching the box (the Connecting popup waits
    /// a moment before it shows).
    watch_from: Option<f64>,
    /// When the proposal list was last asked for (page time, s).
    listed: Option<f64>,
    /// The last Run, Stop or Restart sent to the box: until when it holds,
    /// which, and the targets' states it was decided from. The box's list lags a
    /// command by a publish, so a second click on the same state would
    /// decide, and send, again.
    ctl: Option<ControlSent>,
    /// Space is down with nothing in the way: `Some(false)` until the
    /// pointer goes down (a pan), `Some(true)` after it did. Space acts on
    /// its release, and only when it never turned into a pan.
    space: Option<bool>,
    /// Whether Run/Stop showed Stop when Space went down: the question it
    /// asks is the one asked then, however long the key is held.
    space_stops: bool,
    /// Enter was seen going down and not yet seen coming up, a blur
    /// between them included: its next key-down is no new press
    /// ([`Self::enter_key`]).
    enter_held: bool,
    /// The side pane (`true`: right) the pointer was over when Space was
    /// pressed: its release snaps that pane's width and does not run.
    space_over: Option<bool>,
    /// Where the pointer was when Space last snapped a pane (`true`: the
    /// right one): while it has not moved, a Space puts that pane back even
    /// when the snap left the pointer over the diagram.
    snap_from: Option<(bool, egui::Pos2)>,
    /// A press went down on the box's Run while it showed Run: its click
    /// is a Run, and only if it still shows Run then.
    run_armed: bool,
    /// Whether the box's Run/Stop showed Stop when the last frame ended.
    shown_stop: bool,
    /// The Start/Stop question on a box (Space): whether it stops, and the
    /// targets it names.
    confirm: Option<(bool, Vec<String>)>,
    /// What the keys did while that question was up ([`ConfirmKeys`]).
    confirm_keys: ConfirmKeys,
    /// The question Run asks when the Skipper runs another program than
    /// the open project: the Skipper's module and the project's name.
    run_ask: Option<(Vec<String>, String, bool)>,
    /// The guided tour, while it runs (`?tour`, Help › Take the tour).
    pub tour: Option<crate::tour::Tour>,
}

/// The keys on the Start/Stop question. Enter or Space answers it only
/// once a person can have seen it: the question has been on screen for
/// [`ConfirmKeys::WAIT`] by the page clock, and the key is pressed anew,
/// with no modifier, after a real key-up (so a second quick tap, or a
/// key held from before, never starts or stops a machine).
#[derive(Default)]
struct ConfirmKeys {
    /// Frames the question has been drawn in (0 while it is not up). The
    /// frame that opens it takes the release that asked, and it is on
    /// screen from the second, where the clock starts.
    frames: u8,
    /// The page time of the second frame, where the clock starts.
    since: f64,
    /// The page time of the frame before this one. A key in a frame's
    /// input was pressed while the frame before it was on screen, at any
    /// time after it was drawn, so the wait is judged at that frame's time
    /// (a slow frame never stretches it).
    last: f64,
    /// Enter, Space: held, or not known to be up. Kept on every frame,
    /// question or not, from the key events in the order they came; only
    /// a real key-up clears it. egui forgets the keys held when the window
    /// loses focus, so a key still held reads as a new press when it comes
    /// back: a focus loss sets it.
    held: [bool; 2],
}

impl ConfirmKeys {
    /// How long the question is up before a key answers it (s).
    const WAIT: f64 = 0.5;
    /// The frame the clock starts at ([`Self::frames`]).
    const SHOWN: u8 = 2;

    /// The question opens this frame: its clock starts over.
    const fn opened(&mut self) {
        self.frames = 0;
    }

    /// Takes this frame's input, in the order it came; whether a key
    /// answered the question (`asking`: whether it is up).
    fn answer(&mut self, events: &[egui::Event], now: f64, asking: bool) -> bool {
        let last = std::mem::replace(&mut self.last, now);
        if !asking {
            self.frames = 0;
        } else if self.frames <= Self::SHOWN {
            self.frames += 1;
            if self.frames == Self::SHOWN {
                self.since = now;
            }
        }
        let ready = self.frames > Self::SHOWN && Self::waited(last - self.since);
        let mut yes = false;
        for e in events {
            match e {
                egui::Event::Key {
                    key: key @ (egui::Key::Enter | egui::Key::Space),
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } => {
                    let k = usize::from(*key == egui::Key::Space);
                    yes |= ready && *pressed && !repeat && modifiers.is_none() && !self.held[k];
                    self.held[k] = *pressed;
                }
                egui::Event::WindowFocused(false) => self.held = [true; 2],
                _ => {}
            }
        }
        yes
    }

    /// While the question is up and no key can answer it yet: how long
    /// until one can (s). The page draws a frame then, so a page left
    /// alone has a frame past the wait to judge the next key by.
    fn left(&self, now: f64) -> Option<f64> {
        if self.frames < Self::SHOWN {
            return Some(0.0);
        }
        // The same test `answer` judges by, so the two cannot disagree at
        // the threshold.
        let up = now - self.since;
        (!Self::waited(up)).then_some(Self::WAIT - up)
    }

    /// Whether a question up for `up` seconds has waited long enough. A
    /// frame drawn at the wake time can land a rounding error short of
    /// it, and the next key would then wait for a frame nobody asked for:
    /// a millisecond of slack takes that frame as the one that was meant.
    fn waited(up: f64) -> bool {
        up >= Self::WAIT - 1e-3
    }
}

/// A click this frame that lets the diagram's selection go (Nick,
/// 2026-11-17): anywhere off the diagram, except the Agent tab and its
/// tab button, where the selection is being used (its chips, the
/// instruction typed about it).
fn clicked_off_the_diagram(ctx: &egui::Context, chrome: &Chrome) -> bool {
    let Some(p) = ctx.input(|i| {
        i.pointer
            .primary_clicked()
            .then(|| i.pointer.interact_pos())
            .flatten()
    }) else {
        return false;
    };
    !chrome.diagram.contains(p)
        && !chrome
            .hits
            .iter()
            .any(|(k, r)| matches!(k.as_str(), "agent tab" | "tab claude" | "pane claude") && r.contains(p))
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // A page the box serves watches that box; docs/playground/ (and
        // the old `?playground` and `?demo` links) run the simulation, as
        // does the native window.
        // `?box=ORIGIN` watches a node or another box from wherever this
        // page is served (the dev server, or a box page with `--site`).
        #[cfg(target_arch = "wasm32")]
        let mut app = if let Some(origin) = crate::web::box_origin() {
            crate::web::set_base(&origin);
            let mut app = Self::boxed();
            // The sign-in panel asks for that origin's token (card
            // canvas-node-token); the one this browser kept for it, if any,
            // makes the page an engineer there from the first frame.
            let review = app.review.get_or_insert_with(ReviewView::new);
            if let Some(token) = crate::web::remembered_token(&origin) {
                crate::web::set_token(Some(&token));
                review.state.session = Some(crate::node_token::session());
                review.token_held = true;
            }
            review.remote = Some(origin);
            app
        } else if crate::web::wants_sim() {
            Self::sim()
        } else {
            Self::boxed()
        };
        #[cfg(not(target_arch = "wasm32"))]
        let mut app = Self::sim();
        if let Some(saved) = cc.storage.and_then(|s| s.get_string(CHROME_KEY)) {
            app.chrome = Chrome::restored(&saved);
        }
        if let Some(saved) = cc
            .storage
            .and_then(|s| s.get_string(crate::pane_layout::LAYOUTS_KEY))
        {
            app.layouts = crate::pane_layout::Layouts::restored(&saved);
        }
        // The settings that follow the person (`crate::settings`): the
        // simulation takes the browser's copy at its first frame.
        app.settings_copy = cc
            .storage
            .and_then(|s| s.get_string(crate::settings::SETTINGS_KEY));
        // Dark by default; the light mode this browser chose, from the
        // first frame.
        theme::apply(&cc.egui_ctx, app.chrome.light);
        #[cfg(target_arch = "wasm32")]
        if crate::web::wants_monitor() {
            app.open_monitor();
        }
        #[cfg(target_arch = "wasm32")]
        if app.source == Source::Sim && crate::web::wants_tour() {
            app.tour = Some(crate::tour::Tour::new());
        }
        app
    }

    /// The simulation, on a page no box serves.
    #[must_use]
    pub fn sim() -> Self {
        // The Agent first (Nick, 2026-11-13): asking for the program is
        // what a visitor does most; the Code tab is one click away.
        let chrome = Chrome::default();
        Self {
            screen: Screen::Editor,
            source: Source::Sim,
            served_by_box: false,
            chrome,
            login: false,
            login_seen: None,
            boxv: None,
            sim: None,
            review: None,
            monitor: Monitor::default(),
            routed: false,
            about: false,
            layouts: crate::pane_layout::Layouts::default(),
            settings_copy: None,
            fell_back: false,
            asking: crate::box_popup::Asking::None,
            found_shown: false,
            lost_hidden: false,
            watch_from: None,
            listed: None,
            ctl: None,
            space: None,
            confirm: None,
            confirm_keys: ConfirmKeys::default(),
            run_ask: None,
            space_stops: false,
            enter_held: false,
            space_over: None,
            snap_from: None,
            run_armed: false,
            shown_stop: true,
            tour: None,
        }
    }

    /// The desk (`crate::desk`) and the App: the screen and the sign-in
    /// name come back once from before a reload, and are handed to the box
    /// view to keep every frame. A password or PIN never is.
    fn desk(&mut self) {
        let Some(b) = &mut self.boxv else { return };
        if let Some(d) = b.restored.take() {
            if self.screen == Screen::Editor && d.screen.as_deref() == Some("monitor") {
                self.screen = Screen::Monitor;
            }
            if !d.user.is_empty() {
                let r = self.review.get_or_insert_with(ReviewView::new);
                if r.user_input.is_empty() {
                    r.user_input = d.user;
                }
            }
        }
        b.desk_screen = match self.screen {
            Screen::Editor => Some("editor".into()),
            Screen::Monitor => Some("monitor".into()),
            Screen::Proposals => b.desk_screen.take(),
        };
        if let Some(r) = &self.review {
            b.desk_user.clone_from(&r.user_input);
            b.decided = r
                .state
                .list
                .iter()
                .filter(|p| p.status != "draft")
                .map(|p| (p.id, p.status.clone()))
                .collect();
        }
    }

    /// Opens on the Monitor, whatever the window's width.
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    pub fn open_monitor(&mut self) {
        self.screen = Screen::Monitor;
        self.routed = true;
    }

    /// The box that served the page.
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    #[must_use]
    pub fn boxed() -> Self {
        Self {
            source: Source::Box,
            served_by_box: true,
            chrome: Chrome::default(),
            ..Self::sim()
        }
    }

    /// Proposals waiting on the box (`None`: not watching a box).
    #[must_use]
    pub fn waiting(&self) -> Option<usize> {
        if self.source != Source::Box {
            return None;
        }
        Some(self.review.as_ref().map_or(0, |r| r.state.waiting()))
    }

    /// The open project's Save, Deploy, Upload and Download, wherever it
    /// lives (`None`: nothing to edit here).
    pub fn workspace(&mut self) -> Option<&mut dyn Workspace> {
        match self.source {
            Source::Box => self
                .boxv
                .as_mut()
                .filter(|b| b.has_projects())
                .map(|b| b as &mut dyn Workspace),
            Source::Sim => self.sim.as_mut().map(|s| s as &mut dyn Workspace),
        }
    }

    /// Who the page is signed in as on the box.
    #[must_use]
    pub fn session(&self) -> Option<crate::review::Session> {
        self.review.as_ref().and_then(|r| r.state.session.clone())
    }

    /// Whether the Monitor's status tiles carry the scan period and
    /// count: this browser chose it, and an engineer is signed in.
    #[cfg_attr(not(test), allow(dead_code))]
    #[must_use]
    pub fn scan_detail(&self) -> bool {
        self.chrome.scan && is_engineer(self.session().as_ref()).is_ok()
    }

    /// Files the browser's picker read since the last frame, uploaded to
    /// whatever is open.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub fn uploaded(&mut self, files: Vec<(String, Vec<u8>)>) {
        for (name, bytes) in files {
            if let Some(w) = self.workspace() {
                w.upload(&name, bytes);
            }
        }
    }

    /// Files the picker could not read, told in Messages (the page used to
    /// drop them without a word).
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    pub fn pick_failed(&mut self, errors: Vec<String>, now: f64) {
        for e in errors {
            match self.source {
                Source::Box => {
                    if let Some(b) = &mut self.boxv {
                        Body::messages(b).error(now, e);
                    }
                }
                Source::Sim => {
                    if let Some(s) = &mut self.sim {
                        Body::messages(s).error(now, e);
                    }
                }
            }
        }
    }

    /// What the header names: the program or module open.
    #[must_use]
    pub fn title(&self) -> String {
        match self.source {
            Source::Box => self
                .boxv
                .as_ref()
                .map_or_else(|| "This box".into(), BoxView::title),
            Source::Sim => self
                .sim
                .as_ref()
                .map_or_else(|| "Simulation".into(), PlaygroundView::title),
        }
    }

    /// One frame of the whole window. Split from [`eframe::App::ui`] so tests
    /// can drive it without a window.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // A field that had the keyboard as the frame began typed this
        // frame's letters, even if it lets go during the frame: Enter in
        // the sign-in's password ends its focus, and on a slow page "…pw"
        // and Enter come in one frame, so the P after it opened Proposals
        // (the tester's find, 2026-11-26).
        let typing = ctx.egui_wants_keyboard_input();
        // A menu, popup or question open as the frame began owns its Enter.
        let covered = egui::Popup::is_any_open(&ctx)
            || ctx.any_popup_open()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || self.sim.as_ref().is_some_and(|s| s.dmenu.is_open());
        hotkeys::swallow_text(&ctx);
        glyphs::set_hotkeys(&ctx, self.chrome.hotkeys);
        let now = ctx.input(|i| i.time);
        // The settings record exists only where an account can keep it;
        // a build without accounts keeps the preference line alone.
        if self.source == Source::Sim
            && let Some(sim) = self.sim.as_mut()
            && sim.accounts.enabled()
        {
            sim.settings_frame(&mut self.chrome, &mut self.settings_copy);
        }
        theme::apply(&ctx, self.chrome.light);
        if self.source == Source::Sim && self.screen == Screen::Proposals {
            self.screen = Screen::Editor;
        }
        // A phone opens on the Monitor; the header switches either way.
        if !self.routed {
            self.routed = true;
            if ctx.content_rect().width() < NARROW {
                self.screen = Screen::Monitor;
            }
        }
        if self.source == Source::Box {
            if let Some(b) = &mut self.boxv {
                b.state.resume();
                b.state.set_monitor(self.screen == Screen::Monitor);
                // Card read-lock: a box answers no read without a session.
                // The first 401 opens the sign-in panel once; a sign-in
                // starts the reads again.
                let signed_in = self
                    .review
                    .as_ref()
                    .is_some_and(|r| r.state.signed_in().is_some());
                if b.state.locked() && signed_in {
                    b.state.unlock();
                } else if b.state.take_prompt() {
                    self.login = true;
                }
            }
        } else if let Some(b) = self.boxv.as_mut().filter(|b| !b.state.paused()) {
            b.park(&ctx);
        }
        // Proposals are read from the start, so the badge knows.
        if self.source == Source::Box {
            let r = self.review.get_or_insert_with(ReviewView::new);
            if self.listed.is_none_or(|t| now - t >= PROPOSALS_EVERY) {
                if self.listed.is_some() {
                    r.state.badge_relist();
                }
                self.listed = Some(now);
            }
            if self.screen == Screen::Proposals {
                // Nothing else draws the box here, and its streams carry
                // on: take what they bring, or it piles up unread.
                self.boxv.get_or_insert_with(BoxView::new).tick(&ctx);
            } else {
                r.tick(&ctx, now);
            }
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(PROPOSALS_EVERY));
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.uploaded(crate::web::take_picked());
            self.pick_failed(crate::web::take_pick_errors(), ctx.input(|i| i.time));
            for (name, bytes) in crate::web::take_layouts_picked() {
                self.layouts.imported(&name, &bytes);
            }
            if let Some(why) = crate::web::take_layouts_errors().pop() {
                self.layouts.note = Some((why, true));
            }
        }
        let session = self.session();
        let engineer = is_engineer(session.as_ref()).is_ok();
        let token = self.review.as_ref().is_some_and(|r| r.token_held);
        let watches = self.review.as_ref().is_some_and(|r| r.remote.is_some());
        if let Some(b) = &mut self.boxv {
            b.session = session;
            b.node_token = token;
            b.watches_node = watches;
        }
        self.desk();
        // No box ever answered this page: it is the simulation then, by
        // itself (Nick, 2026-11-01), on the first failed look (Nick,
        // 2026-11-13: not after three), with a second look in the
        // background once the simulation is up. A box that answered and
        // went away stays the box: its last diagram is worth more than a
        // demo.
        if self.source == Source::Box
            && !self.fell_back
            && let Some(b) = &mut self.boxv
            && matches!(
                b.state.link(),
                crate::remote::Link::Unreachable { .. } | crate::remote::Link::Reconnecting { .. }
            )
            && !b.state.ever_connected()
        {
            b.state.probe_at(now + crate::box_popup::PROBE_AFTER);
            self.fell_back = true;
            self.asking = crate::box_popup::Asking::NoBox;
            self.source = Source::Sim;
            if self.screen == Screen::Proposals {
                self.screen = Screen::Editor;
            }
            let s = self.sim.get_or_insert_with(PlaygroundView::new);
            s.notice = Some(
                "No box answered at this address: simulating in this browser (View › Back to this box)."
                    .into(),
            );
        }
        // The second look, while the simulation runs.
        if self.source == Source::Sim
            && let Some(b) = &mut self.boxv
        {
            match b.state.probe() {
                crate::remote::Probe::Due(at) => {
                    b.probe_tick(&ctx);
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64((at - now).max(0.05)));
                }
                crate::remote::Probe::Asked => {
                    b.probe_tick(&ctx);
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                crate::remote::Probe::Found if !self.found_shown => {
                    self.found_shown = true;
                    self.asking = crate::box_popup::Asking::Found;
                }
                _ => {}
            }
        }
        let mut header = self.header(ui);
        header.extend(self.build_banner(ui));
        self.chrome.hits.clear();
        match (self.screen, self.source) {
            (Screen::Proposals, _) => {
                if let Some(r) = &mut self.review {
                    r.show(ui);
                }
            }
            (Screen::Editor, Source::Box) => {
                let session = self.review.as_ref().and_then(|r| r.state.session.clone());
                let token = self.review.as_ref().is_some_and(|r| r.token_held);
                let watches = self.review.as_ref().is_some_and(|r| r.remote.is_some());
                let b = self.boxv.get_or_insert_with(BoxView::new);
                b.session = session;
                b.node_token = token;
                b.watches_node = watches;
                b.show(ui, &mut self.chrome);
                if clicked_off_the_diagram(&ctx, &self.chrome)
                    && let Some(v) = &mut b.view
                {
                    v.release_selection();
                }
                if std::mem::take(&mut b.wants_sim) {
                    self.source = Source::Sim;
                }
                // The Agent tab's "Review #n": the Proposals screen, on it.
                if let Some(id) = b.wants_review.take() {
                    let r = self.review.get_or_insert_with(ReviewView::new);
                    r.state.open(id);
                    self.screen = Screen::Proposals;
                }
            }
            (Screen::Editor, Source::Sim) => {
                let sim = self.sim.get_or_insert_with(PlaygroundView::new);
                sim.show(ui, &mut self.chrome);
                if clicked_off_the_diagram(&ctx, &self.chrome)
                    && let Some(v) = &mut sim.viewer
                {
                    v.release_selection();
                }
            }
            (Screen::Monitor, Source::Box) => {
                let b = self.boxv.get_or_insert_with(BoxView::new);
                b.state.set_monitor(true);
                b.tick(&ctx);
                // Card monitor-box-run-stop: an engineer's Stop, Run and
                // Restart; anyone else's Monitor stays watch-only.
                let targets = self.monitor.targets(&b.state.modules);
                let t = engineer.then(|| Transport {
                    built: !targets.is_empty(),
                    // Shown as running while the box's Run/Stop is a Stop.
                    state: if b
                        .state
                        .modules
                        .iter()
                        .any(|m| targets.contains(&m.name) && m.state != "stopped")
                        || b.projects.stops.holds_run(now)
                    {
                        crate::playground::RunState::Running
                    } else {
                        crate::playground::RunState::Paused
                    },
                    on_box: true,
                });
                let map = b.map_text().0;
                self.monitor.alarm = b.projects.stops.alarm();
                self.monitor.alarm_gone = b.projects.stops.gone();
                self.monitor.node = b.watches_node;
                // Indented like the Monitor's own text, which sits in a panel of its own.
                let area = ctx.content_rect();
                let k = (area.width() / 1100.0).min(area.height() / 650.0).clamp(1.0, 3.5);
                b.skipper_line(ui, &mut self.chrome, 12.0 * k + 3.0, Rect::NOTHING);
                crate::editor::bottom(ui, &mut self.chrome, b);
                // Lent for the frame: the controls are the box view's,
                // which carries their traffic.
                self.monitor.controls = Some(std::mem::take(&mut b.hmi));
                self.monitor.token = b.node_token;
                self.monitor
                    .show(ui, &b.state, &mut self.chrome, engineer, t, &map);
                b.hmi = self.monitor.controls.take().unwrap_or_default();
            }
            (Screen::Monitor, Source::Sim) => {
                let s = self.sim.get_or_insert_with(PlaygroundView::new);
                s.tick(&ctx);
                self.monitor.alarm = self
                    .boxv
                    .as_ref()
                    .map(|b| b.projects.stops.alarm())
                    .unwrap_or_default();
                self.monitor.alarm_gone = self
                    .boxv
                    .as_ref()
                    .map(|b| b.projects.stops.gone())
                    .unwrap_or_default();
                let t = Transport {
                    built: s.session.build.is_some(),
                    state: s.session.state(),
                    on_box: false,
                };
                crate::editor::bottom(ui, &mut self.chrome, s);
                self.monitor
                    .show(ui, &*s, &mut self.chrome, engineer, Some(t), "");
            }
        }
        // A project call or a control found the session gone: so is the header's.
        if let Some(b) = &mut self.boxv
            && self.source == Source::Box
            && std::mem::take(&mut b.projects.ended)
            && let Some(r) = &mut self.review
        {
            r.state.session_ended();
        }
        if let Some(n) = self.monitor.alarm_checked.take()
            && is_engineer(self.session().as_ref()).is_ok()
            && let Some(b) = &mut self.boxv
        {
            b.projects.stops.checked(&n);
        }
        let pressed = std::mem::take(&mut self.monitor.pressed);
        match self.monitor.wish.take() {
            Some(Wish::Act(a)) if self.source == Source::Box => {
                let targets = self
                    .boxv
                    .as_ref()
                    .map(|b| self.monitor.targets(&b.state.modules))
                    .unwrap_or_default();
                if a == Action::RunStop {
                    self.box_transport(&pressed, true, &targets, &ctx);
                } else {
                    self.box_transport(&pressed, false, &targets, &ctx);
                    self.box_control(a, &targets, now);
                }
            }
            None if self.source == Source::Box && !pressed.is_empty() => {
                let targets = self
                    .boxv
                    .as_ref()
                    .map(|b| self.monitor.targets(&b.state.modules))
                    .unwrap_or_default();
                self.box_transport(&pressed, false, &targets, &ctx);
            }
            Some(Wish::Act(a)) => self.act(a, &ctx),
            None => {}
        }
        self.glyphs(ui);
        self.chrome.hits.extend(header);
        // Last, so a focused text editor has had its own Ctrl+Z first.
        for a in hotkeys::pressed(&ctx) {
            self.act(a, &ctx);
        }
        let over_diagram = self.screen == Screen::Editor
            && ctx
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| self.chrome.diagram.contains(p));
        if !typing {
            for a in hotkeys::pressed_views(&ctx, over_diagram) {
                self.view_key(a, now);
            }
        }
        self.space_key(&ctx);
        self.enter_key(&ctx, typing || covered);
        self.tour_ui(&ctx);
        self.box_popup(&ctx, now);
        self.confirm_ui(&ctx, now);
        self.run_read_ui(&ctx, now);
        self.run_checking_ui(&ctx);
        self.stop_alarm_ui(&ctx);
        self.run_ask_ui(&ctx, now);
        theme::pointer_cursor(&ctx);
        self.shown_stop = self.source != Source::Box
            || self.boxv.as_ref().is_none_or(|b| {
                let targets = self.monitor.targets(&b.state.modules);
                Self::stop_face(b, &targets, now)
            });
    }

    /// A view's plain letter (`hotkeys::pressed_views`): what a click on
    /// its tab or screen glyph does. On the Monitor only the screens' keys
    /// act (it is watch only), and Proposals only where the header has it.
    fn view_key(&mut self, a: Action, now: f64) {
        match a {
            Action::Editor | Action::Monitor => self.flip_screen(),
            Action::Proposals => {
                if self.waiting().is_some() {
                    self.screen = Screen::Proposals;
                }
            }
            _ if self.screen != Screen::Editor => {}
            // A click on a tab shows it and keeps it open when it is the
            // one showing, so the letter does the same.
            Action::Files => self.chrome.show(crate::editor::Pane::Files),
            Action::Devices => self.chrome.show(crate::editor::Pane::Devices),
            Action::St => self.chrome.show(crate::editor::Pane::Code),
            Action::Describe => {
                self.chrome.show(crate::editor::Pane::Claude);
                self.chrome.focus_describe = true;
            }
            Action::History => {
                self.chrome.show(crate::editor::Pane::Claude);
                if let Some(w) = self.workspace() {
                    w.go_history();
                }
            }
            Action::Io => self.chrome.show(crate::editor::Pane::Io),
            Action::HelpTab => {
                self.chrome.show(crate::editor::Pane::Help);
                self.chrome.focus_help = true;
            }
            Action::Messages => self.chrome.toggle_messages(),
            Action::Trend => self.chrome.toggle_trend(),
            Action::Fit => {
                let area = self.chrome.diagram;
                let viewer = match self.source {
                    Source::Box => self.boxv.as_mut().and_then(|b| b.view.as_mut()),
                    Source::Sim => self.sim.as_mut().and_then(|s| s.viewer.as_mut()),
                };
                if let Some(v) = viewer {
                    v.fit(area, now);
                }
            }
            _ => {}
        }
    }

    /// Enter (Nick, 2026-12-12: "Pressing enter should stop the
    /// program"): in the simulation, a new plain Enter is the Stop glyph
    /// (Shift+F8), and it never starts anything. It is not the program's
    /// when something else has it: a field or button that had the keyboard
    /// as the frame began (`taken`, with a menu, popup, question or the
    /// diagram's menu open then), one open now, or the Describe tab, which consumes the Enter
    /// that answers a question or deploys ([`crate::instruct`]) before
    /// this runs. A box is untouched: Space asks there.
    fn enter_key(&mut self, ctx: &egui::Context, taken: bool) {
        // Every frame, taken or not, so the key's state is known: a press
        // is new only when the key was seen coming up since the last one.
        // A key held through a blur stays held (no key-up was seen), so
        // the key-down it sends on the way back is not a press.
        let mut fresh = false;
        ctx.input(|i| {
            for e in &i.events {
                if let egui::Event::Key {
                    key: egui::Key::Enter,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } = e
                {
                    fresh |= *pressed && !repeat && modifiers.is_none() && !self.enter_held;
                    self.enter_held = *pressed;
                }
            }
        });
        if !fresh
            || taken
            || self.source != Source::Sim
            || self.screen == Screen::Proposals
            || ctx.egui_wants_keyboard_input()
            || egui::Popup::is_any_open(ctx)
            || ctx.any_popup_open()
            || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return;
        }
        let Some(s) = self.sim.as_ref() else { return };
        // The diagram's own menu is an area of its own, not an egui popup.
        if s.dmenu.is_open() {
            return;
        }
        if s.session.build.is_some() && s.session.state() != crate::playground::RunState::Stopped {
            self.act(Action::Stop, ctx);
        }
    }

    /// Space (Nick, 2026-11-26): run or stop the program, on its release.
    /// A Space that became a pan (the pointer went down while it was held:
    /// Space and drag moves the diagram) does nothing. Ignored while a
    /// field has the keyboard or the question is up. In the simulation it
    /// is the run glyph; on a box it asks first ([`Self::confirm_ui`]).
    /// Only a plain Space down and a plain Space up act: a modifier at
    /// either end, or a focus loss between them, forgets the press. The
    /// frame's keys are taken in the order they came.
    fn space_key(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input()
            || self.confirm.is_some()
            || self.run_ask.is_some()
            || self.screen == Screen::Proposals
        {
            self.space = None;
            self.space_over = None;
            return;
        }
        // Space's own keys (down, repeat, plain) in order, and `None` for a
        // focus loss, which ends a held key without a key-up.
        let (keys, down, now) = ctx.input(|i| {
            let keys: Vec<_> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key: egui::Key::Space,
                        pressed,
                        repeat,
                        modifiers,
                        ..
                    } => Some(Some((*pressed, *repeat, modifiers.is_none()))),
                    egui::Event::WindowFocused(false) => Some(None),
                    _ => None,
                })
                .collect();
            (keys, i.pointer.any_down(), i.time)
        });
        if down && let Some(panned) = &mut self.space {
            *panned = true;
        }
        for k in keys {
            match k {
                None | Some((true, false, false)) => {
                    self.space = None;
                    self.space_over = None;
                }
                Some((true, true, _)) => {}
                Some((true, false, true)) => {
                    self.space = Some(down);
                    let at = ctx.input(|i| i.pointer.hover_pos());
                    self.space_over = at.and_then(|p| {
                        if self.screen != Screen::Editor {
                            return None;
                        }
                        // A window lying over the pane has the pointer.
                        if ctx.layer_id_at(p).is_some_and(|l| {
                            l.order != egui::Order::Background
                                && ctx.memory(|m| m.area_rect(l.id)).is_some_and(|r| r.contains(p))
                        }) {
                            return None;
                        }
                        let [l, r] = self.chrome.panes;
                        if l.is_some_and(|l| l.contains(p)) {
                            Some(false)
                        } else if r.is_some_and(|r| r.contains(p)) {
                            Some(true)
                        } else {
                            // Not moved since a snap: the Space that puts back.
                            self.snap_from
                                .filter(|&(side, q)| {
                                    q.distance(p) <= SNAP_PUT_BACK_SLACK
                                        && self.chrome.snapped[usize::from(side)].is_some()
                                })
                                .map(|(side, _)| side)
                        }
                    });
                    self.space_stops = self.shown_stop
                        || self.boxv.as_ref().is_some_and(|b| {
                            let targets = self.monitor.targets(&b.state.modules);
                            Self::stop_face(b, &targets, now)
                        });
                }
                Some((false, _, plain)) => {
                    let over = self.space_over.take();
                    if self.space.take() != Some(false) || !plain {
                        continue;
                    }
                    // Over a side pane Space sets its width, and runs nothing.
                    if let Some(right) = over {
                        // A Space let go on another screen resizes nothing.
                        if self.screen != Screen::Editor {
                            continue;
                        }
                        self.snap_from = ctx.input(|i| i.pointer.hover_pos()).map(|p| (right, p));
                        self.chrome.snap_ask = Some(right);
                        self.chrome.snap_pass = 0;
                        ctx.request_repaint();
                        continue;
                    }
                    match self.source {
                        Source::Sim => self.act(Action::RunStop, ctx),
                        Source::Box => {
                            let Some(b) = &self.boxv else { return };
                            let targets = self.monitor.targets(&b.state.modules);
                            if targets.is_empty() {
                                return;
                            }
                            self.confirm = Some((self.space_stops, targets));
                            self.confirm_keys.opened();
                            // The rest of the frame's keys came before the
                            // question was on screen: none of them answers.
                            return;
                        }
                    }
                }
            }
        }
    }

    /// The question Space asks on a box: Enter or Space answers it once it
    /// has been up half a second ([`ConfirmKeys`]), also with its button
    /// focused; its buttons' clicks, Esc and a click outside act at once. Only a yes does what the run glyph does.
    fn confirm_ui(&mut self, ctx: &egui::Context, now: f64) {
        // Every frame, so the keys' state is known when it asks.
        let asking = self.confirm.is_some();
        let keys = &mut self.confirm_keys;
        let mut yes = ctx.input(|i| keys.answer(&i.events, now, asking));
        let Some((stopping, targets)) = self.confirm.clone() else {
            return;
        };
        if let Some(left) = self.confirm_keys.left(now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        // egui clicks a focused button on Enter or Space (Tab reaches it):
        // in a frame with either key down, the Start/Stop button takes
        // only the pointer's click, and the key answers by the rule above.
        let keyed = ctx.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space));
        let (verb, title) = if stopping {
            ("Stop", "Stop the machine?")
        } else {
            ("Start", "Start the machine?")
        };
        let mut no = false;
        let m = egui::Modal::new(egui::Id::unique("confirm run stop")).show(ctx, |ui| {
            let t = theme(ui);
            ui.set_max_width(460.0);
            ui.label(RichText::new(title).strong().size(22.0).color(t.fg))
                .tip("Space asks before it starts or stops a machine.");
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("Programs: {}", targets.join(", ")))
                    .size(18.0)
                    .color(t.fg),
            )
            .tip("The programs on the box this acts on, the same ones the Run and Stop button takes.");
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let b = ui
                    .button(RichText::new(verb).size(18.0))
                    .tip(format!(
                        "{verb}s the programs above. Enter or Space does the same once the question has been up half a second."
                    ));
                yes |= b.clicked_by(egui::PointerButton::Primary) || (b.clicked() && !keyed);
                no |= ui
                    .button(RichText::new("Cancel").size(18.0))
                    .tip("Leaves the machine as it is. Esc does the same.")
                    .clicked();
            });
        });
        if no || m.should_close() {
            self.confirm = None;
        } else if yes {
            self.confirm = None;
            if stopping {
                self.stop_press(&targets, now);
            } else {
                self.run_now(&targets, now);
            }
        }
    }

    /// The question Run asks when the Skipper runs another program than
    /// the open project. Only its buttons answer it (Esc cancels); Enter
    /// does nothing, so a habit never runs the old program.
    fn run_ask_ui(&mut self, ctx: &egui::Context, now: f64) {
        let Some((modules, project, known)) = self.run_ask.clone() else {
            return;
        };
        let (mut deploy, mut anyway, mut cancel) = (false, false, false);
        let m = egui::Modal::new(egui::Id::unique("skipper run ask")).show(ctx, |ui| {
            let t = theme(ui);
            ui.set_max_width(460.0);
            let r = ui.add(
                egui::Label::new(
                    RichText::new(if known {
                        format!(
                            "The program on the Skipper is not {project}'s. Run anyway starts {} as it is.",
                            modules.join(", ")
                        )
                    } else {
                        format!(
                            "The page could not confirm that the program on the Skipper is {project}'s. Run anyway starts {} as it is.",
                            modules.join(", ")
                        )
                    })
                    .size(18.0)
                    .color(t.fg),
                )
                .wrap(),
            );
            self.chrome.hit("skipper run ask", r.rect);
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let r = ui
                    .add(egui::Button::new(RichText::new("Deploy").size(18.0)).min_size(egui::vec2(0.0, 28.0)))
                    .tip("Opens the deploy sheet for the project. Nothing is run.");
                self.chrome.hit("skipper run ask deploy", r.rect);
                deploy = r.clicked();
                let r = ui
                    .add(egui::Button::new(RichText::new("Run anyway").size(18.0)).min_size(egui::vec2(0.0, 28.0)))
                    .tip("Runs the program the Skipper has now, not the project's.");
                self.chrome.hit("skipper run ask anyway", r.rect);
                anyway = r.clicked();
                let r = ui
                    .add(egui::Button::new(RichText::new("Cancel").size(18.0)).min_size(egui::vec2(0.0, 28.0)))
                    .tip("Sends nothing. Esc does the same.");
                self.chrome.hit("skipper run ask cancel", r.rect);
                cancel = r.clicked();
            });
        });
        if deploy {
            self.run_ask = None;
            if let Some(b) = self.boxv.as_mut() {
                // As the Deploy button does: the sheet's Deploy goes to
                // the Skipper this page watches, with every check.
                b.projects.to_node = b.watches_node;
                b.projects.open_sheet();
            }
        } else if anyway {
            self.run_ask = None;
            if let Some(b) = self.boxv.as_mut().filter(|b| !b.projects.stops.holds_run(now)) {
                let states = b
                    .state
                    .modules
                    .iter()
                    .filter(|x| modules.contains(&x.name))
                    .map(|x| (x.name.clone(), x.state.clone()))
                    .collect();
                self.ctl = Some(ControlSent {
                    until: now + CONTROL_HOLD,
                    op: "run",
                    states,
                });
                b.projects.stops.ran();
                for module in &modules {
                    b.projects.control(module, "run");
                }
            }
        } else if cancel || m.should_close() {
            self.run_ask = None;
        }
    }

    /// A click on either side of the screen switch: the Editor goes to the
    /// Monitor, anything else to the Editor.
    fn flip_screen(&mut self) {
        self.screen = match self.screen {
            Screen::Editor => Screen::Monitor,
            Screen::Monitor | Screen::Proposals => Screen::Editor,
        };
    }

    /// What the page is doing about the box, as a popup
    /// (`crate::box_popup`), and what the person pressed in it.
    fn box_popup(&mut self, ctx: &egui::Context, now: f64) {
        use crate::box_popup::{Act, Seen, show, which};
        self.monitor.notice = None;
        // What was pressed in the Monitor's notice this frame: taken
        // whatever happens next, so a press never waits for a later one.
        let inline_act = self.monitor.notice_act.take();
        let drawn = std::mem::take(&mut self.monitor.notice_drawn);
        let Some(b) = &self.boxv else { return };
        if self.source == Source::Box {
            self.watch_from.get_or_insert(now);
        }
        let link = b.state.link();
        if link == crate::remote::Link::Connected {
            self.lost_hidden = false;
        }
        let seen = Seen {
            on_box: self.source == Source::Box,
            link,
            ever_connected: b.state.ever_connected(),
            waited: now - self.watch_from.unwrap_or(now),
            asking: self.asking,
            probe: b.state.probe(),
            lost_hidden: self.lost_hidden,
        };
        let Some(p) = which(&seen) else { return };
        #[cfg(target_arch = "wasm32")]
        let here = crate::web::box_address();
        #[cfg(not(target_arch = "wasm32"))]
        let here = "this address".to_string();
        // The Monitor says it in its own layout, a row of the page, not a
        // window floating over it.
        let on_monitor = self.screen == Screen::Monitor
            && matches!(
                p,
                crate::box_popup::Popup::Connecting | crate::box_popup::Popup::Lost { .. }
            );
        // Exactly one of the two in every frame: a switch to the Monitor
        // made before it drew (it drew no notice) still gets the window
        // this frame, and a switch away after it drew gets none.
        let pressed = if on_monitor {
            self.monitor.notice = Some((p, here.clone()));
            if drawn {
                inline_act
            } else {
                show(ctx, &mut self.chrome, p, &here)
            }
        } else if drawn {
            inline_act
        } else {
            show(ctx, &mut self.chrome, p, &here)
        };
        match pressed {
            Some(Act::Ok | Act::Keep) => self.asking = crate::box_popup::Asking::None,
            Some(Act::Connect) => {
                self.asking = crate::box_popup::Asking::None;
                self.source = Source::Box;
                self.screen = Screen::Editor;
            }
            Some(Act::Hide) => self.lost_hidden = true,
            Some(Act::Simulate) => {
                self.lost_hidden = true;
                self.source = Source::Sim;
                self.screen = Screen::Editor;
            }
            None => {}
        }
    }

    /// The workspace whose diagram is on screen: `workspace`, and a box
    /// page with no projects too, which draws the diagram all the same.
    fn diagram_workspace(&mut self) -> Option<&mut dyn Workspace> {
        match self.source {
            Source::Box => self.boxv.as_mut().map(|b| b as &mut dyn Workspace),
            Source::Sim => self.sim.as_mut().map(|s| s as &mut dyn Workspace),
        }
    }

    /// Whether Ctrl F is the diagram's: the diagram's find box has the
    /// keyboard, or no field has it and the pointer is over the diagram.
    /// Anything else (the code's editor, the instruction field, the
    /// pointer over the code or off the diagram) is the code's find.
    fn find_goes_to_diagram(&mut self, ctx: &egui::Context) -> bool {
        if self.screen != Screen::Editor || self.chrome.diagram == Rect::NOTHING {
            return false;
        }
        if ctx.egui_wants_keyboard_input() {
            return self
                .diagram_workspace()
                .is_some_and(|w| w.diagram_find_focused(ctx));
        }
        ctx.input(|i| i.pointer.hover_pos())
            .is_some_and(|p| self.chrome.diagram.contains(p))
    }

    /// Does what a shortcut (or its menu item) asks; nothing where it
    /// does not apply (Run in a box's page, Sign in in the simulation).
    pub fn act(&mut self, a: Action, ctx: &egui::Context) {
        if !can_act(a, self.screen, self.source) {
            return;
        }
        match a {
            Action::Save => {
                if let Some(w) = self.workspace()
                    && w.dirty()
                    && w.writable().is_ok()
                    && !w.busy()
                {
                    w.save();
                }
            }
            Action::Deploy => {
                if let Some(w) = self.workspace()
                    && w.writable().is_ok()
                    && !w.busy()
                {
                    w.deploy();
                }
            }
            Action::RunStop | Action::Stop | Action::Step => {
                // On the Editor and the Monitor alike (Nick, 2026-11-01).
                let Some(s) = self.sim.as_mut() else { return };
                if s.session.build.is_none() {
                    return;
                }
                match a {
                    Action::RunStop => {
                        let on = !s.session.running;
                        s.session.set_running(on);
                    }
                    Action::Stop => s.session.stop(),
                    _ => {
                        if !s.session.running && !s.session.step_to_change() {
                            let at = ctx.input(|i| i.time);
                            s.log.info(
                                at,
                                format!(
                                    "Step: nothing changed in {} s of program time.",
                                    crate::playground::STEP_MS / 1000
                                ),
                            );
                        }
                    }
                }
            }
            Action::SignIn => {
                if self.source == Source::Box {
                    self.login = true;
                }
            }
            Action::SignOut => {
                if self.source == Source::Box
                    && let Some(r) = &mut self.review
                {
                    r.state.logout();
                    self.login = false;
                }
            }
            Action::Undo | Action::Redo => {
                if let Some(w) = self.workspace() {
                    w.undo(ctx, a == Action::Redo);
                }
            }
            Action::GoToDefinition => {
                let mut chrome = std::mem::take(&mut self.chrome);
                if let Some(w) = self.workspace() {
                    w.go_to_definition(&mut chrome);
                }
                self.chrome = chrome;
            }
            Action::CrossReferences => {
                if let Some(w) = self.workspace() {
                    w.cross_references();
                }
            }
            Action::Force => {
                if let Some(w) = self.workspace() {
                    w.force_picked(ctx);
                }
            }
            Action::Find => {
                // The diagram's own find when the diagram has the keyboard
                // or the pointer, else the code's.
                let on_diagram = self.find_goes_to_diagram(ctx)
                    && self
                        .diagram_workspace()
                        .is_some_and(super::projects::Workspace::find_on_diagram);
                if !on_diagram {
                    self.chrome.show_code();
                    crate::find::Find::open(&mut self.chrome.find);
                }
            }
            Action::FindNext | Action::FindPrevious => {
                // The diagram's find box holding the keyboard steps its
                // own matches.
                let by = if a == Action::FindNext { 1 } else { -1 };
                if self.screen == Screen::Editor
                    && ctx.egui_wants_keyboard_input()
                    && let Some(w) = self.diagram_workspace()
                    && w.diagram_find_focused(ctx)
                {
                    w.step_diagram_find(by);
                    return;
                }
                self.chrome.show_code();
                crate::find::Find::step(&mut self.chrome.find, if a == Action::FindNext { 1 } else { -1 });
            }
            Action::StepInto | Action::StepOut => {
                if let Some(w) = self.workspace() {
                    if a == Action::StepInto {
                        w.step_into();
                    } else {
                        w.step_out();
                    }
                }
            }
            Action::ReleaseAll => {
                if let Some(w) = self.workspace() {
                    w.release_all();
                }
            }
            Action::Breakpoint => {
                if self.source == Source::Sim
                    && let Some(w) = self.workspace()
                {
                    w.toggle_breakpoint();
                }
            }
            Action::Restart => {
                if self.source == Source::Sim
                    && let Some(s) = self.sim.as_mut()
                    && s.session.build.is_some()
                {
                    s.session.restart();
                }
            }
            Action::Upload => {
                if self.workspace().is_some_and(|w| w.writable().is_ok()) {
                    #[cfg(target_arch = "wasm32")]
                    crate::web::pick_file(UPLOAD_ACCEPT, ctx);
                }
            }
            Action::Download => {
                if let Some(w) = self.workspace() {
                    w.download();
                }
            }
            Action::Files => self.chrome.toggle_files(),
            Action::Devices => self.chrome.toggle_devices(),
            Action::St => self.chrome.toggle_code(),
            Action::Panel => self.chrome.right = !self.chrome.right,
            Action::DockRight => self.chrome.send_right(),
            Action::Trend => self.chrome.toggle_trend(),
            // Space has its own handler ([`Self::space_key`]).
            Action::SnapPane => {}
            Action::Describe
            | Action::HelpTab
            | Action::Io
            | Action::Messages
            | Action::Editor
            | Action::Monitor
            | Action::Proposals
            | Action::History
            | Action::Fit => self.view_key(a, ctx.input(|i| i.time)),
        }
    }

    /// The box's Restart, from the Monitor or the Editor: restarts each of
    /// `targets`. A second click before the box shows the first one's
    /// effect (or [`CONTROL_HOLD`] seconds) is ignored. The box checks the
    /// session and audits. Run and Stop are [`Self::box_transport`].
    fn box_control(&mut self, a: Action, targets: &[String], now: f64) {
        let Some(b) = self.boxv.as_mut() else {
            return;
        };
        // On a Skipper the machine's program keeps running: Reset puts
        // the simulated inputs back to off or 0, and nothing else.
        if a != Action::Restart {
            return;
        }
        if b.watches_node {
            b.reset_sims();
            return;
        }
        // Held like Run: a Restart is dropped, never sent later.
        if b.projects.stops.holds_run(now) {
            return;
        }
        let states = Self::states_of(b, targets);
        if held(self.ctl.as_ref(), "restart", &states, now) {
            return;
        }
        self.ctl = Some(ControlSent {
            until: now + CONTROL_HOLD,
            op: "restart",
            states,
        });
        for n in targets {
            b.projects.control(n, "restart");
        }
    }

    /// The (name, state) of `targets` as the box's list shows them.
    fn states_of(b: &BoxView, targets: &[String]) -> Vec<(String, String)> {
        b.state
            .modules
            .iter()
            .filter(|m| targets.contains(&m.name))
            .map(|m| (m.name.clone(), m.state.clone()))
            .collect()
    }

    /// Whether the box's Run/Stop control is a Stop now: a program of
    /// `targets` is listed as not stopped, a Stop was pressed less than
    /// two seconds ago, or a Stop has not been confirmed by the machine.
    /// Only after all of that, and a new press, is it a Run.
    fn stop_face(b: &BoxView, targets: &[String], now: f64) -> bool {
        b.state
            .modules
            .iter()
            .any(|m| targets.contains(&m.name) && m.state != "stopped")
            || b.projects.stops.holds_run(now)
    }

    /// A Stop press: sent at once to every one of `targets`, also those
    /// listed as stopped, however many came before and whatever became of
    /// them. It ends a Run's check or question; nothing queues or drops it.
    fn stop_press(&mut self, targets: &[String], now: f64) {
        self.confirm = None;
        self.run_ask = None;
        self.run_armed = false;
        self.ctl = None;
        let Some(b) = self.boxv.as_mut() else {
            return;
        };
        b.cancel_run_read();
        for n in targets {
            b.projects.stop(n, now);
        }
    }

    /// A Run: on a Skipper's page it starts with a read of what the
    /// Skipper runs now, and the answer decides ([`Self::run_read_ui`]);
    /// nothing is sent before it, and a second press while it is out does
    /// nothing. Never while a Stop is still being waited for.
    fn run_now(&mut self, targets: &[String], now: f64) {
        let Some(b) = self.boxv.as_mut() else {
            return;
        };
        if b.projects.stops.holds_run(now) {
            return;
        }
        if !matches!(b.skipper_program(), crate::box_view::SkipperProgram::None) {
            if self.run_ask.is_none() {
                b.start_run_read(targets.to_vec(), now);
            }
            return;
        }
        let states = Self::states_of(b, targets);
        if held(self.ctl.as_ref(), "run", &states, now) {
            return;
        }
        self.ctl = Some(ControlSent {
            until: now + CONTROL_HOLD,
            op: "run",
            states,
        });
        b.projects.stops.ran();
        for n in targets {
            b.projects.control(n, "run");
        }
    }

    /// What a press on the box's `run` or `stop` control comes to. A Stop
    /// goes as the press goes down; the action of `run` is the one it
    /// showed when the press began, and a Run is only its click after a
    /// press that began on Run, while it still shows Run.
    fn box_transport(&mut self, pressed: &[&str], run_click: bool, targets: &[String], ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let Some(b) = self.boxv.as_ref() else {
            return;
        };
        let stop_face = Self::stop_face(b, targets, now);
        // What the person saw when the press began: the face at the end of
        // the last frame, not one the news of this frame has changed.
        let seen_stop = self.shown_stop;
        for key in pressed {
            if *key == "stop" || seen_stop {
                self.stop_press(targets, now);
            } else if !stop_face {
                self.run_armed = true;
            }
        }
        if run_click && std::mem::take(&mut self.run_armed) && !stop_face && !seen_stop {
            self.run_now(targets, now);
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            self.run_armed = false;
        }
    }

    /// While a Run's read is out, the page says it is checking what the
    /// Skipper runs, beside the diagram's top left (the controls stay put).
    fn run_checking_ui(&mut self, ctx: &egui::Context) {
        if !self.boxv.as_ref().is_some_and(BoxView::run_read_pending) {
            return;
        }
        // Below the run controls, right-aligned with them and as narrow as
        // they are (the Editor's strip, the Monitor's Run and Restart), so
        // it covers no note and no control and never takes a click.
        let keys = ["run", "stop", "restart", "save", "upload", "download"];
        let mut strip = Rect::NOTHING;
        for (k, r) in &self.chrome.hits {
            if keys.contains(&k.as_str()) {
                strip = if strip == Rect::NOTHING {
                    *r
                } else {
                    strip.union(*r)
                };
            }
        }
        let width = strip.width().max(150.0);
        let at = if strip == Rect::NOTHING {
            ctx.content_rect().right_top() + Vec2::new(-width - 8.0, 80.0)
        } else {
            egui::pos2(strip.right() - width, strip.bottom() + 6.0)
        };
        let r = egui::Area::new(egui::Id::unique("skipper run checking"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(width - 16.0);
                    ui.add(egui::Label::new("Checking what the Skipper runs…").wrap());
                });
            });
        self.chrome.hit("skipper run checking", r.response.rect);
    }

    /// While a Stop is not confirmed, the page says so in red below the
    /// run controls, on the Editor and the Monitor, and keeps saying it
    /// until a read shows the machine stopped. It takes no click and sits
    /// under the controls and the Run check, so it hides none of them.
    fn stop_alarm_ui(&mut self, ctx: &egui::Context) {
        // The Monitor draws it in its own column (`Monitor::alarm`). It is
        // drawn whatever the page shows (the box or the simulation).
        if self.screen != Screen::Editor {
            return;
        }
        let Some((lines, gone)) = self
            .boxv
            .as_ref()
            .map(|b| (b.projects.stops.alarm(), b.projects.stops.gone()))
        else {
            return;
        };
        if lines.is_empty() {
            return;
        }
        let engineer = is_engineer(self.session().as_ref()).is_ok();
        let mut checked = Vec::new();
        let mut pressed = None;
        let keys = [
            "run",
            "stop",
            "restart",
            "save",
            "upload",
            "download",
            "skipper run checking",
        ];
        let mut strip = Rect::NOTHING;
        let mut bottom = f32::MIN;
        for (k, r) in &self.chrome.hits {
            if keys.contains(&k.as_str()) {
                strip = if strip == Rect::NOTHING {
                    *r
                } else {
                    strip.union(*r)
                };
                bottom = bottom.max(r.bottom());
            }
        }
        let screen = ctx.content_rect();
        let width = strip.width().max(320.0).min(screen.width() - 16.0);
        let at = if strip == Rect::NOTHING {
            egui::pos2(screen.right() - 8.0, screen.top() + 80.0)
        } else {
            egui::pos2(strip.right().min(screen.right() - 8.0), bottom + 6.0)
        };
        let r = egui::Area::new(egui::Id::unique("stop alarm"))
            .order(egui::Order::Foreground)
            .interactable(engineer && !gone.is_empty())
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(at)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(crate::monitor::RED)
                    .show(ui, |ui| {
                        ui.set_max_width(width - 16.0);
                        for (i, l) in lines.iter().enumerate() {
                            let t = RichText::new(l).size(16.0).color(egui::Color32::WHITE);
                            ui.add(egui::Label::new(if i == 0 { t.strong() } else { t }).wrap());
                            if let Some(n) = gone.iter().find(|n| crate::stop_watch::gone_line(n) == *l)
                                && engineer
                            {
                                let b = ui.button("Checked at the machine").tip(
                                    "You looked at the machine and know how it stands. This line goes away; nothing is sent.",
                                );
                                checked.push((format!("stop alarm checked {n}"), b.rect));
                                if b.clicked() {
                                    pressed = Some(n.clone());
                                }
                            }
                        }
                    });
            });
        for (id, rect) in checked {
            self.chrome.hit(&id, rect);
        }
        if let Some(n) = pressed
            && let Some(b) = &mut self.boxv
        {
            b.projects.stops.checked(&n);
        }
        self.chrome.hit("stop alarm", r.response.rect);
    }

    /// The answer to a Run's read of the Skipper: the run goes out when the
    /// Skipper runs the project's program, the question otherwise.
    fn run_read_ui(&mut self, ctx: &egui::Context, now: f64) {
        let Some(b) = self.boxv.as_mut() else { return };
        // The wait ends on its own time, whatever else moves.
        if let Some(d) = b.run_read_due_in(now) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(d + 0.05));
        }
        match b.run_read_poll(now) {
            Some(crate::box_view::RunVerdict::Run(names)) => {
                let states: Vec<(String, String)> = b
                    .state
                    .modules
                    .iter()
                    .filter(|m| names.contains(&m.name))
                    .map(|m| (m.name.clone(), m.state.clone()))
                    .collect();
                if held(self.ctl.as_ref(), "run", &states, now) || b.projects.stops.holds_run(now) {
                    return;
                }
                self.ctl = Some(ControlSent {
                    until: now + CONTROL_HOLD,
                    op: "run",
                    states,
                });
                b.projects.stops.ran();
                for n in names {
                    b.projects.control(&n, "run");
                }
            }
            Some(crate::box_view::RunVerdict::Ask(m, p, known)) => {
                self.run_ask.get_or_insert((m, p, known));
            }
            None => {}
        }
    }

    /// The brand's wordmark: the encoder mark and the name, a link to the site.
    /// The name is set in the canvas's own text face; the brand's stencil face
    /// is not bundled (the board's `brand-wordmark-font` question).
    fn wordmark(ui: &mut egui::Ui, color: egui::Color32) -> egui::Response {
        let side = 30.0;
        let gap = 8.0;
        let galley =
            ui.painter()
                .layout_no_wrap("Helmsman".to_string(), egui::FontId::proportional(22.0), color);
        let size = Vec2::new(side + gap + galley.size().x, side);
        let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
        let color = if r.hovered() { theme(ui).fg } else { color };
        let p = ui.painter();
        glyphs::paint_mark(p, Rect::from_min_size(rect.min, Vec2::splat(side)), color);
        // The name has no descender, so the galley's box sits low on its ink:
        // put the middle of the name's ink on the row's centre, from the
        // face's own ink at this size: the midpoint of the capital band and
        // the x-height band, leaning most of the way to the capitals
        // (the name opens with one, and the other header glyphs are centred
        // on a capital-high line, so the two must stay within half a point).
        let band = |s: &str| {
            let g = p.layout_no_wrap(s.to_string(), egui::FontId::proportional(22.0), color);
            g.rows
                .first()
                .map_or(g.size().y / 2.0, |r| r.visuals.mesh_bounds.center().y)
        };
        let (cap, x) = (band("H"), band("x"));
        let ink_mid = 0.4 * f32::midpoint(cap, x) + 0.6 * cap;
        let at = egui::pos2(rect.min.x + side + gap, rect.center().y - ink_mid);
        p.galley(at, galley, color);
        r
    }

    /// The header, one row as tall as two: the mark and the File / Edit /
    /// View menus on the left, the open view's actions after them, and on
    /// the right what is open (its name, Save, Deploy), the screens, the
    /// ⋯ menu and Sign in. Returns what it drew where.
    fn header(&mut self, ui: &mut egui::Ui) -> Vec<(String, Rect)> {
        let mut hits = Vec::new();
        let waiting = self.waiting();
        let title = self.title();
        let engineer = is_engineer(self.session().as_ref()).is_ok();
        // A phone's width: the wordmark, the open view's status and the
        // "simulation" tag give way, so the mark's group and the screens'
        // never overlap; the title takes what is left and elides.
        let narrow = ui.ctx().content_rect().width() < NARROW;
        let panel = egui::Panel::top("header")
            // No list scrolls under the header, so no room for a corner's
            // curve below the row: the margin is the same on both sides.
            .frame(crate::theme::float_frame(ui).inner_margin(egui::Margin::same(8)))
            .show(ui, |ui| {
                let size = Vec2::new(ui.available_width(), HEADER_H);
                let t = theme(ui);
                ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // The wordmark is the way to the site (the About window links
                    // it, on a phone).
                    if !narrow {
                        let mark =
                            Self::wordmark(ui, t.accent).tip(format!("Opens {SITE_URL} in a new tab."));
                        hits.push(("mark".to_string(), mark.rect));
                        if mark.clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(SITE_URL));
                        }
                    }
                    self.menus(ui, engineer, waiting, &mut hits);
                    if !narrow {
                        ui.separator();
                        self.actions(ui, &mut hits);
                    }
                    // The right-hand group, laid out from the window's edge
                    // leftwards (the order below is right to left).
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // ? keeps the very corner (Nick, 2026-11-01: in place
                        // of the ⋯, whose items are the View menu's and About's).
                        let m = glyphs::button(ui, glyphs::Icon::Help, true, false, "Help (opens the site)");
                        hits.push(("help".to_string(), m.rect));
                        if m.clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(HELP_URL));
                        }
                        self.login_button(ui, &mut hits);
                        self.screen_toggle(ui, &mut hits);
                        if let Some(n) = waiting.filter(|n| *n > 0) {
                            let b = egui::Button::new(
                                RichText::new(format!("{n} waiting")).strong().color(BLACK),
                            )
                            .fill(YELLOW);
                            let r = ui
                                .add(b)
                                .tip("Proposals waiting for an approver. Click to review them.");
                            hits.push(("proposals waiting".to_string(), r.rect));
                            if r.clicked() {
                                self.screen = Screen::Proposals;
                            }
                        }
                        ui.separator();
                        self.dirty_mark(ui, &mut hits);
                        if self.source == Source::Sim && !narrow {
                            ui.label(RichText::new("simulation").color(t.muted))
                                .tip("The program runs in this page. Nothing reaches a controller.");
                        }
                        // A phone signed out has a letter's room left here:
                        // "T…" says nothing, so the title waits for room.
                        if narrow && self.screen == Screen::Monitor {
                            // Where the title would be: the programs' lamps and
                            // names, elided to what is left of the row.
                            self.monitor_status(ui, &mut hits, true);
                        } else if ui.available_width() >= TITLE_ROOM {
                            let r = ui
                                .add(egui::Label::new(RichText::new(&title).strong().color(t.fg)).truncate())
                                .tip("The open project.");
                            hits.push(("title".to_string(), r.rect));
                        }
                        m.rect
                    })
                    .inner
                })
                .inner
            });
        hits.push(("header".to_string(), panel.response.rect));
        let menu_at = panel.inner;
        if let Some(r) = &mut self.review
            && std::mem::take(&mut r.open_login)
        {
            self.login = true;
        }
        if self.login {
            self.login_ui(ui.ctx(), menu_at, &mut hits);
        } else {
            #[cfg(target_arch = "wasm32")]
            crate::web::hide_login_form();
        }
        if self.about {
            self.about_ui(ui.ctx(), &mut hits);
        }
        if self.layouts.open && self.screen == Screen::Editor {
            self.layouts_ui(ui.ctx(), &mut hits);
        }
        hits
    }

    /// Card build-match: a strip under the header, on every screen, when
    /// the box answers as a different build from this page (a page left
    /// open over an update, or a `--ui` built from another release).
    /// Nothing to compare ([`stamp::differs`]) shows nothing.
    fn build_banner(&self, ui: &mut egui::Ui) -> Vec<(String, Rect)> {
        let mut hits = Vec::new();
        let theirs = match (&self.source, &self.boxv) {
            (Source::Box, Some(b)) => b.state.build.as_deref(),
            _ => None,
        };
        let Some(theirs) = theirs.filter(|t| stamp::differs(stamp::CANVAS, Some(t))) else {
            return hits;
        };
        let frame = egui::Frame::new()
            .fill(YELLOW)
            .inner_margin(egui::Margin::symmetric(8, 4));
        let panel = egui::Panel::top("build-match").frame(frame).show(ui, |ui| {
            // Wrapped, so a narrow window grows the strip's height and
            // never a panel's width.
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(
                        "This editor is from a different release than the controller. \
                         Reload the page to get the controller's own.",
                    )
                    .color(BLACK),
                )
                .tip(format!(
                    "Page build {}, controller build {theirs}.\nReload to get the new editor.",
                    stamp::CANVAS
                ));
                let r = ui
                    .add(egui::Button::new(RichText::new("Reload").strong()))
                    .tip("Reloads this page from the controller.");
                hits.push(("reload".to_string(), r.rect));
                if r.clicked() {
                    #[cfg(target_arch = "wasm32")]
                    crate::web::reload();
                }
            });
        });
        hits.push(("build banner".to_string(), panel.response.rect));
        hits
    }

    /// Editor | Monitor as one two-way toggle: the active side filled.
    fn screen_toggle(&mut self, ui: &mut egui::Ui, hits: &mut Vec<(String, Rect)>) {
        let t = theme(ui);
        // Each side a glyph (Nick, 2026-11-12: the app should speak in
        // pictures): the code brackets for the Editor, a screen for the
        // Monitor; the tooltip names them.
        let half = Vec2::new(TAP * 1.3, TAP * 0.62);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(half.x * 2.0, half.y), egui::Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(6), t.rule);
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(6),
            egui::Stroke::new(1.0, t.muted.gamma_multiply(0.6)),
            egui::StrokeKind::Inside,
        );
        let sides = [
            (Screen::Editor, crate::glyphs::Icon::Code, "editor"),
            (Screen::Monitor, crate::glyphs::Icon::Monitor, "monitor"),
        ];
        for (k, (screen, icon, key)) in sides.into_iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let r = Rect::from_min_size(rect.min + Vec2::new(half.x * k as f32, 0.0), half);
            let id = ui.scope_id().with(key);
            let resp = ui.interact(r, id, egui::Sense::click()).tip(match screen {
                Screen::Editor => "Editor: the program, its live diagram and its files.",
                _ => "Monitor: the machine's state at a glance, for any screen from a phone to a wall TV.",
            });
            let on = self.screen == screen;
            if on {
                ui.painter()
                    .rect_filled(r.shrink(2.0), CornerRadius::same(5), YELLOW);
            }
            let side = r.height() * 0.62;
            crate::glyphs::paint(
                ui.painter(),
                Rect::from_center_size(r.center(), Vec2::splat(side)),
                icon,
                if on { BLACK } else { t.fg },
            );
            hits.push((key.to_string(), r));
            crate::glyphs::badge(
                ui,
                r,
                Some(match screen {
                    Screen::Editor => Action::Editor,
                    _ => Action::Monitor,
                }),
            );
            // A click on either side flips (Nick, 2026-11-01), so from the
            // active side too; from Proposals either side goes to the Editor.
            if resp.clicked() {
                self.flip_screen();
            }
        }
    }

    /// The glyph buttons over the diagram's top-right corner: run/stop,
    /// step and restart in the simulation (on a box, an engineer's stop or
    /// run and restart of what it runs, card monitor-box-run-stop; no key
    /// does it there, so a stray Ctrl+Enter never stops a machine), then
    /// save, upload, download and help. Drawn after the screen, so they
    /// sit on top.
    fn glyphs(&mut self, ui: &mut egui::Ui) {
        if self.screen != Screen::Editor || self.chrome.diagram == Rect::NOTHING {
            return;
        }
        let at = self.chrome.diagram.right_top() + Vec2::new(-8.0, 8.0);
        let mut hits = Vec::new();
        let mut act: Vec<Action> = Vec::new();
        let (dirty, write, busy) = self.workspace().map_or_else(
            || (false, Err("No project is open.".to_string()), false),
            |w| (w.dirty(), w.writable(), w.busy()),
        );
        let can_write = write.is_ok() && !busy;
        // A disabled glyph says why on hover.
        let blocked = |what: &str| match &write {
            Err(why) if !why.is_empty() => format!("{what}: {why}"),
            Err(_) => format!("{what}: no project is open."),
            Ok(()) if busy => format!("{what}: wait for the save or deploy under way."),
            Ok(()) => what.to_string(),
        };
        let save_tip = if can_write && !dirty {
            "Save (Ctrl+S): nothing changed since the last save.".to_string()
        } else {
            blocked("Save (Ctrl+S)")
        };
        let upload_tip = blocked("Upload a .zip, .st, .xml or .l5x file into the project");
        let has_ws = self.workspace().is_some();
        // Signed out of a box with no project open, none of these glyphs
        // has anything to act on: the strip is not drawn.
        if self.source == Source::Box && !has_ws && self.session().is_none() {
            return;
        }
        let sim = (self.source == Source::Sim).then(|| {
            self.sim
                .as_ref()
                .map(|s| (s.session.build.is_some(), s.session.running))
                .unwrap_or_default()
        });
        // The simulation's state and clock sit with the glyphs that change
        // them (Nick, 2026-11-11), not in the header.
        let stopped = self
            .sim
            .as_ref()
            .is_none_or(|s| s.session.state() == crate::playground::RunState::Stopped);
        let status = self
            .sim
            .as_ref()
            .filter(|s| self.source == Source::Sim && s.session.build.is_some())
            .map(|s| {
                let (text, good) = s.run_status();
                let t = theme(ui);
                let color = t.ink(if good {
                    crate::st_view::brand::GREEN
                } else {
                    crate::st_view::brand::RED
                });
                let tip = format!(
                    "The simulation's state and clock, after {} scans.",
                    s.session.scans
                );
                (text, color, tip)
            });
        let engineer = is_engineer(self.session().as_ref()).is_ok();
        // What the glyphs act on is what the Monitor's do.
        let targets = self
            .boxv
            .as_ref()
            .map(|b| self.monitor.targets(&b.state.modules))
            .unwrap_or_default();
        // On a Skipper's page: how many simulated inputs Reset would set.
        let skipper_sims = self
            .boxv
            .as_ref()
            .filter(|b| b.watches_node)
            .map(crate::box_view::BoxView::sim_inputs);
        let on_box = self
            .boxv
            .as_ref()
            .filter(|_| self.source == Source::Box && engineer)
            .map(|b| {
                let m = b.state.modules.iter().filter(|m| targets.contains(&m.name));
                let (any, running) = m.fold((false, false), |(_, r), m| (true, r || m.state != "stopped"));
                (any, running)
            });

        let now = ui.ctx().input(|i| i.time);
        // The box's Run/Stop shows Stop while a Stop is not settled
        // (`stop_face`), whatever the list says.
        let stop_face = on_box.is_some_and(|(_, running)| running)
            || (on_box.is_some()
                && self
                    .boxv
                    .as_ref()
                    .is_some_and(|b| b.projects.stops.holds_run(now)));
        let mut pressed: Vec<&'static str> = Vec::new();
        let mut run_click = false;
        let mut save_at = None;
        let strip = egui::Area::new(egui::Id::unique("glyphs"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(theme(ui).veil)
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(4.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if let Some((text, color, tip)) = &status {
                                // The state in words is Inter; its clock is a
                                // live value, mono at a fixed width.
                                let (word, clock) = text.split_once(" · ").unwrap_or((text.as_str(), ""));
                                let w = ui.label(RichText::new(word).strong().color(*color));
                                let mut rect = w.rect;
                                if !clock.is_empty() {
                                    let c = crate::theme::live(ui, clock, *color, 8);
                                    rect = rect.union(c.rect);
                                    c.tip(tip);
                                }
                                w.tip(tip);
                                hits.push(("state".to_string(), rect));
                            }
                            let mut g =
                                |ui: &mut egui::Ui, key: &str, icon: glyphs::Icon, enabled, on, tip, a| {
                                    // A box takes no key for its run or restart.
                                    let shown = (!(on_box.is_some()
                                        && matches!(a, Action::RunStop | Action::Restart | Action::Stop)))
                                    .then_some(a);
                                    let r = glyphs::button_keyed(ui, icon, enabled, on, tip, shown);
                                    hits.push((key.to_string(), r.rect));
                                    if on_box.is_some() && matches!(a, Action::RunStop | Action::Stop) {
                                        // A Stop goes as the press goes down.
                                        if enabled && glyphs::pressed(ui, &r) {
                                            pressed.push(if matches!(a, Action::Stop) { "stop" } else { "run" });
                                        }
                                        run_click |= r.clicked() && matches!(a, Action::RunStop);
                                    } else if r.clicked() {
                                        act.push(a);
                                    }
                                    r.rect
                                };
                            if let Some((built, running)) = sim {
                                let (icon, tip) = if !built {
                                    (
                                        glyphs::Icon::Run,
                                        "Run (Ctrl+Enter): the program does not compile yet.",
                                    )
                                } else if running {
                                    (
                                        glyphs::Icon::Pause,
                                        "Pause (Ctrl+Enter): the program holds where it is, every value kept.",
                                    )
                                } else {
                                    (glyphs::Icon::Run, "Run (Ctrl+Enter)")
                                };
                                g(ui, "run", icon, built, false, tip, Action::RunStop);
                                g(
                                    ui,
                                    "stop",
                                    glyphs::Icon::Stop,
                                    built && !stopped,
                                    false,
                                    if stopped {
                                        "Stop (Shift+F8): the program is stopped."
                                    } else {
                                        "Stop (Shift+F8): ends the run. Every value goes back to its initial one, the outputs go off and the clock to zero."
                                    },
                                    Action::Stop,
                                );
                                g(
                                    ui,
                                    "step",
                                    glyphs::Icon::Step,
                                    built && !running,
                                    false,
                                    if running {
                                        "Step to the next change (F8): pause the program first."
                                    } else {
                                        "Step to the next change (F8): scans until a value changes or the program takes another path."
                                    },
                                    Action::Step,
                                );
                                g(
                                    ui,
                                    "restart",
                                    glyphs::Icon::Restart,
                                    built,
                                    false,
                                    "Restart: initial values, clock to zero",
                                    Action::Restart,
                                );
                                ui.separator();
                            }
                            if let Some((any, _)) = on_box {
                                let (stop_tip, stop_tip_face, run_tip_face, restart_tip_face) =
                                    crate::monitor::face_tips(skipper_sims.is_some());
                                let (icon, tip) = if stop_face {
                                    (glyphs::Icon::Stop, stop_tip_face)
                                } else {
                                    (glyphs::Icon::Run, run_tip_face)
                                };
                                g(ui, "run", icon, any, false, tip, Action::RunStop);
                                g(
                                    ui,
                                    "stop",
                                    glyphs::Icon::Stop,
                                    any,
                                    false,
                                    stop_tip,
                                    Action::Stop,
                                );
                                // Nick 2026-11-25: on a real device the reset
                                // is for the simulated I/O only.
                                let (enabled, tip) = match skipper_sims {
                                    Some(n) => (n > 0, restart_tip_face),
                                    None => (any, restart_tip_face),
                                };
                                g(ui, "restart", glyphs::Icon::Restart, enabled, false, tip, Action::Restart);
                                ui.separator();
                            }
                            save_at = Some(g(
                                ui,
                                "save",
                                glyphs::Icon::Save,
                                can_write && dirty,
                                false,
                                &save_tip,
                                Action::Save,
                            ));
                            g(
                                ui,
                                "upload",
                                glyphs::Icon::Upload,
                                can_write,
                                false,
                                &upload_tip,
                                Action::Upload,
                            );
                            g(
                                ui,
                                "download",
                                glyphs::Icon::Download,
                                has_ws,
                                false,
                                "Download the project as .zip",
                                Action::Download,
                            );
                        });
                    });
            });
        self.chrome.glyph_strip = strip.response.rect;
        let ctx = ui.ctx().clone();
        if let Some(at) = save_at {
            self.save_flash(&ctx, at, &mut hits);
        }
        if on_box.is_some() {
            self.box_transport(&pressed, run_click, &targets, &ctx);
        }
        for a in act {
            // On a box the restart glyph is the box's (the simulation's
            // are not drawn there): every module it runs.
            if on_box.is_some() && matches!(a, Action::Restart) {
                self.box_control(a, &targets, now);
            } else {
                self.act(a, &ctx);
            }
        }
        self.chrome.hits.extend(hits);
    }

    /// "Saved" or "Deployed" in a small popup under the save glyph for
    /// [`crate::box_projects::FLASH_S`] after one went through (Nick,
    /// 2026-11-26: not a note in the Messages). The hit is `save flash`.
    fn save_flash(&self, ctx: &egui::Context, save: Rect, hits: &mut Vec<(String, Rect)>) {
        let Some(f) = self
            .boxv
            .as_ref()
            .filter(|_| self.source == Source::Box)
            .and_then(|b| {
                b.projects
                    .flash
                    .as_ref()
                    .filter(|_| b.projects.stops.alarm().is_empty())
            })
        else {
            return;
        };
        let now = ctx.input(|i| i.time);
        let age = now - f.at;
        if !(0.0..crate::box_projects::FLASH_S).contains(&age) {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(
            crate::box_projects::FLASH_S - age,
        ));
        let r = egui::Area::new(egui::Id::unique("save flash"))
            .order(egui::Order::Tooltip)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(save.center_bottom() + Vec2::new(0.0, 6.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.label(RichText::new(f.word).color(theme(ui).accent));
                });
            });
        hits.push(("save flash".to_string(), r.response.rect));
    }

    /// View › Pane layouts…: the popup, and the browser's side of its
    /// Export and Import.
    fn layouts_ui(&mut self, ctx: &egui::Context, hits: &mut Vec<(String, Rect)>) {
        use crate::pane_layout::{Act, BoxSide};
        // On a box's page the popup also lists what the box keeps.
        let boxv = match self.source {
            Source::Box => self.boxv.as_mut(),
            Source::Sim => None,
        };
        let side = boxv.map(|b| {
            b.pane_layouts.want();
            BoxSide {
                list: &b.pane_layouts.list,
                note: b.pane_layouts.note.as_ref(),
                can: is_engineer(b.session.as_ref()),
            }
        });
        let act = self.layouts.popup(ctx, &mut self.chrome, hits, side.as_ref());
        let boxv = self.boxv.as_mut();
        match act {
            Some(Act::Keep(name)) => {
                if let (Some(b), Some(l)) = (boxv, self.layouts.get(&name)) {
                    b.pane_layouts.keep(&name, l);
                }
            }
            Some(Act::Forget(name)) => {
                if let Some(b) = boxv {
                    b.pane_layouts.forget(&name);
                }
            }
            #[cfg(target_arch = "wasm32")]
            Some(Act::Export) => crate::web::download_bytes(
                crate::pane_layout::FILE,
                &self.layouts.export(),
                "application/json",
            ),
            #[cfg(target_arch = "wasm32")]
            Some(Act::Import) => crate::web::pick_layouts_file(ctx),
            #[cfg(not(target_arch = "wasm32"))]
            Some(Act::Export | Act::Import) => {}
            None => {}
        }
        if !self.layouts.open
            && let Some(b) = self.boxv.as_mut()
        {
            b.pane_layouts.shut();
        }
    }

    /// Help › About: the product, its version and build, the licence, the site.
    fn about_ui(&mut self, ctx: &egui::Context, hits: &mut Vec<(String, Rect)>) {
        let mut open = self.about;
        let shown = egui::Window::new("About Helmsman")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                let t = theme(ui);
                ui.label(RichText::new("HELMSMAN").strong().size(22.0).color(t.accent));
                ui.label(RichText::new("FACTORY AUTOMATION").strong().color(t.muted));
                ui.add_space(8.0);
                ui.label(format!(
                    "Version {} (build {})",
                    env!("CARGO_PKG_VERSION"),
                    stamp::CANVAS
                ));
                ui.label("Licensed under the Apache License, Version 2.0.");
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(SAFETY_NOTICE).color(t.muted)).wrap());
                // The box's HTTPS certificate, to compare with the
                // browser's and the box's startup line (`box-https`).
                let policy = self.review.as_ref().and_then(|r| r.state.policy.as_ref());
                if let Some(fp) = policy.and_then(|p| p["transport"]["fingerprint"].as_str()) {
                    ui.add_space(6.0);
                    let (a, b) = fp.split_at(if fp.is_char_boundary(48) { 48 } else { fp.len() });
                    let l = ui
                        .label(
                            RichText::new(format!("HTTPS certificate SHA-256\n{a}\n{b}"))
                                .small()
                                .monospace()
                                .color(t.muted),
                        )
                        .on_hover_text(
                            "the browser shows this page's certificate fingerprint too: they must match",
                        );
                    hits.push(("tls fingerprint".to_string(), l.rect));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.link(SITE_URL).tip("Opens the site in a new tab.").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(SITE_URL));
                    }
                });
            });
        // The X in its corner, a click anywhere outside it or Escape shuts
        // it (Nick, 2026-11-11: no Close button under the text).
        let rect = shown.map(|s| s.response.rect);
        if let Some(r) = rect {
            hits.push(("about".to_string(), r));
        }
        if !open || rect.is_none_or(|r| theme::dismissed(ctx, "about", &[r])) {
            self.about = false;
        }
    }

    /// The one menu (Nick, 2026-11-23: a hamburger in place of File / Edit /
    /// View / Help): a three-line glyph button that opens File, Edit, View
    /// and Help as its four submenus, on a phone as on a desk. What exists
    /// today, nothing greyed for later.
    fn menus(
        &mut self,
        ui: &mut egui::Ui,
        engineer: bool,
        waiting: Option<usize>,
        hits: &mut Vec<(String, Rect)>,
    ) {
        let mut button = None;
        ui.scope(|ui| {
            egui::containers::menu::menu_style(ui.style_mut());
            let side = glyphs::SIZE;
            let b = egui::Button::new("").min_size(Vec2::splat(side)).frame(false);
            let r = egui::containers::menu::MenuButton::from_button(b)
                .ui(ui, |ui| self.menu_buttons(ui, engineer, waiting, hits))
                .0
                .tip("Menu: File, Edit, View and Help.");
            let t = theme(ui);
            let hot = r.hovered() || r.is_pointer_button_down_on();
            if hot {
                ui.painter()
                    .rect_filled(r.rect, CornerRadius::same(5), ui.style().interact(&r).bg_fill);
            }
            let ink = if hot { t.accent } else { t.fg };
            glyphs::paint(ui.painter(), r.rect.shrink(side * 0.26), glyphs::Icon::List, ink);
            button = Some(r);
        });
        if let Some(r) = button {
            hits.push(("bar menu".to_string(), r.rect));
        }
    }

    /// File, Edit, View and Help, the submenus of the one menu.
    fn menu_buttons(
        &mut self,
        ui: &mut egui::Ui,
        engineer: bool,
        waiting: Option<usize>,
        hits: &mut Vec<(String, Rect)>,
    ) {
        let ctx = ui.ctx().clone();
        let mut chrome = std::mem::take(&mut self.chrome);
        let before = chrome.hits.len();
        // Plain menu buttons in the row, in a menu bar's frameless style
        // (a MenuBar itself would take the whole width).
        ui.scope(|ui| {
            egui::containers::menu::menu_style(ui.style_mut());
            let f = ui.menu_button("File", |ui| {
                let (dirty, write) = self
                    .workspace()
                    .map_or((false, Err(String::new())), |w| (w.dirty(), w.writable()));
                let can = write.is_ok();
                let k = |a| hotkeys::label(&ctx, a);
                // Why the writes are off goes in each item's tooltip (it
                // was a note under Deploy).
                let or_why = |tip: &str| match &write {
                    Err(why) if !why.is_empty() => why.clone(),
                    Err(_) => "No project is open.".to_string(),
                    Ok(()) => tip.to_string(),
                };
                // New project and Copy project moved here from the Files
                // tab's buttons (Nick, 2026-11-01).
                ui.add_enabled_ui(can, |ui| {
                    if menu_item(
                        ui,
                        &mut chrome,
                        "file new",
                        "New project…",
                        false,
                        &or_why("Starts an empty project."),
                    ) && let Some(w) = self.workspace()
                    {
                        w.new_project(&mut chrome);
                    }
                    if menu_item(
                        ui,
                        &mut chrome,
                        "file copy",
                        "Copy project…",
                        false,
                        &or_why("Copies the open project under a new name."),
                    ) && let Some(w) = self.workspace()
                    {
                        w.copy_project(&mut chrome);
                    }
                });
                ui.separator();
                let save_tip = if can && !dirty {
                    "Nothing changed since the last save.".to_string()
                } else {
                    or_why("Keeps the edits in the project. Nothing runs until Deploy.")
                };
                ui.add_enabled_ui(can && dirty, |ui| {
                    if menu_item_keyed(
                        ui,
                        &mut chrome,
                        "file save",
                        "Save",
                        false,
                        &k(Action::Save),
                        &save_tip,
                    ) && let Some(w) = self.workspace()
                    {
                        w.save();
                    }
                });
                ui.add_enabled_ui(can, |ui| {
                    if menu_item_keyed(
                        ui,
                        &mut chrome,
                        "file deploy",
                        "Deploy",
                        false,
                        &k(Action::Deploy),
                        &or_why("Saves, checks the program and its requirement tests, then runs it."),
                    ) && let Some(w) = self.workspace()
                    {
                        w.deploy();
                    }
                });
                ui.separator();
                ui.add_enabled_ui(can, |ui| {
                    if menu_item(
                        ui,
                        &mut chrome,
                        "file upload",
                        "Upload…",
                        false,
                        &or_why("Adds a .zip, .st, .xml or .l5x file to the project."),
                    ) {
                        #[cfg(target_arch = "wasm32")]
                        crate::web::pick_file(UPLOAD_ACCEPT, &ctx);
                    }
                });
                let has_ws = self.workspace().is_some();
                ui.add_enabled_ui(has_ws, |ui| {
                    if menu_item(
                        ui,
                        &mut chrome,
                        "file download",
                        "Download .zip",
                        false,
                        if has_ws {
                            "Downloads the open project as a .zip file."
                        } else {
                            "No project is open."
                        },
                    ) && let Some(w) = self.workspace()
                    {
                        w.download();
                    }
                });
            });
            hits.push(("bar file".to_string(), f.response.rect));
            let e = ui.menu_button("Edit", |ui| {
                let k = |a| hotkeys::label(&ctx, a);
                if menu_item_keyed(
                    ui,
                    &mut chrome,
                    "edit undo",
                    "Undo",
                    false,
                    &k(Action::Undo),
                    "Takes back the last edit to the open file.",
                ) && let Some(w) = self.workspace()
                {
                    w.undo(&ctx, false);
                }
                if menu_item_keyed(
                    ui,
                    &mut chrome,
                    "edit redo",
                    "Redo",
                    false,
                    &k(Action::Redo),
                    "Puts back the edit Undo took back.",
                ) && let Some(w) = self.workspace()
                {
                    w.undo(&ctx, true);
                }
                // The box's, projects or not (a Skipper's page may have none).
                let map = self.source == Source::Box
                    && self.boxv.as_ref().is_some_and(crate::box_view::BoxView::can_edit_map);
                if map {
                    ui.separator();
                    if menu_item_keyed(
                        ui,
                        &mut chrome,
                        "edit map",
                        "Edit map…",
                        false,
                        "",
                        "Opens the I/O map this Skipper runs in a window: edit it, check its devices, download it.",
                    ) && let Some(b) = self.boxv.as_mut()
                    {
                        b.edit_map();
                    }
                }
                ui.separator();
                if menu_item_keyed(
                    ui,
                    &mut chrome,
                    "edit definition",
                    "Go to definition",
                    false,
                    &k(Action::GoToDefinition),
                    "Opens the code where the picked block's variable is declared.",
                ) && let Some(w) = self.workspace()
                {
                    w.go_to_definition(&mut chrome);
                }
                if menu_item_keyed(
                    ui,
                    &mut chrome,
                    "edit xref",
                    "Cross references",
                    false,
                    &k(Action::CrossReferences),
                    "Lights every block that reads or writes the picked block's variable.",
                ) && let Some(w) = self.workspace()
                {
                    w.cross_references();
                }
                if menu_item_keyed(
                    ui,
                    &mut chrome,
                    "edit force",
                    "Force input",
                    false,
                    &k(Action::Force),
                    "Forces the input the picked block reads.\nOn a box only an engineer forces; each force is recorded.",
                ) && let Some(w) = self.workspace()
                {
                    w.force_picked(&ctx);
                }
                if self.source == Source::Box
                    && menu_item_keyed(
                        ui,
                        &mut chrome,
                        "edit release",
                        "Release all forces",
                        false,
                        &k(Action::ReleaseAll),
                        "Releases every force on the box: each input reads its module again.",
                    )
                    && let Some(w) = self.workspace()
                {
                    w.release_all();
                }
                if self.source == Source::Sim
                    && menu_item_keyed(
                        ui,
                        &mut chrome,
                        "edit breakpoint",
                        "Breakpoint",
                        false,
                        &k(Action::Breakpoint),
                        "Sets or clears a breakpoint on the picked block: the simulation's scan stops just before it.",
                    )
                    && let Some(w) = self.workspace()
                {
                    w.toggle_breakpoint();
                }
            });
            hits.push(("bar edit".to_string(), e.response.rect));
            let v = ui.menu_button("View", |ui| {
                if menu_item(
                    ui,
                    &mut chrome,
                    "view editor",
                    "Editor",
                    self.screen == Screen::Editor,
                    "The program, its live diagram and its files.",
                ) {
                    self.screen = Screen::Editor;
                }
                if menu_item(
                    ui,
                    &mut chrome,
                    "view monitor",
                    "Monitor",
                    self.screen == Screen::Monitor,
                    "The machine's state at a glance, for any screen from a phone to a wall TV.",
                ) {
                    self.screen = Screen::Monitor;
                }
                if let Some(n) = waiting {
                    let text = if n > 0 {
                        format!("Proposals ({n} waiting)")
                    } else {
                        "Proposals".into()
                    };
                    if menu_item(
                        ui,
                        &mut chrome,
                        "view proposals",
                        text,
                        self.screen == Screen::Proposals,
                        "Changes waiting for review and approval before they reach the box.",
                    ) {
                        self.screen = Screen::Proposals;
                    }
                }
                if self.served_by_box {
                    let (key, text, to, tip) = match self.source {
                        Source::Box => (
                            "view sim",
                            "Simulate in this browser",
                            Source::Sim,
                            "Runs the program in this page. The box keeps running its own.",
                        ),
                        Source::Sim => (
                            "view box",
                            "Back to this box",
                            Source::Box,
                            "Leaves the simulation and shows the box again.",
                        ),
                    };
                    if menu_item(ui, &mut chrome, key, text, false, tip) {
                        self.source = to;
                        self.screen = Screen::Editor;
                    }
                }
                ui.separator();
                let tabs: &[crate::editor::Tab] = match self.source {
                    Source::Box => self.boxv.as_ref().map_or(&[], |b| b.tabs()),
                    Source::Sim => self.sim.as_ref().map_or(&[], |s| s.tabs()),
                };
                crate::editor::view_menu(ui, &mut chrome, tabs);
                if menu_item(
                    ui,
                    &mut chrome,
                    "view layouts",
                    "Pane layouts…",
                    false,
                    "Ready-made pane arrangements and your own:\nsave, export and import them.",
                ) {
                    self.screen = Screen::Editor;
                    self.layouts.open = true;
                }
                ui.separator();
                if menu_item(
                    ui,
                    &mut chrome,
                    "view fit",
                    "Zoom to fit",
                    false,
                    "Fits the whole diagram in view.",
                ) && let Some(w) = self.workspace()
                {
                    w.zoom_to_fit();
                }
                if let Some(w) = self.workspace() {
                    w.layout_menu(ui, &mut chrome);
                }
                ui.separator();
                if engineer {
                    let on = chrome.scan;
                    if menu_item(
                        ui,
                        &mut chrome,
                        "view scan",
                        "Scan detail",
                        on,
                        "Shows each program's scan period and counts on the Monitor.",
                    ) {
                        chrome.scan = !on;
                    }
                }
                // Dark by default; the choice is kept per browser with the
                // layout, and `show` applies it to egui each frame.
                let light = chrome.light;
                if menu_item(
                    ui,
                    &mut chrome,
                    "view light",
                    "Light mode",
                    light,
                    "Light colours for a bright room. Kept in this browser.",
                ) {
                    chrome.light = !light;
                }
            });
            hits.push(("bar view".to_string(), v.response.rect));
            let h = ui.menu_button("Help", |ui| {
                if menu_item(
                    ui,
                    &mut chrome,
                    "help docs",
                    "Help",
                    false,
                    "Opens the help pages in a new tab.",
                ) {
                    ctx.open_url(egui::OpenUrl::new_tab(HELP_URL));
                }
                if menu_item(
                    ui,
                    &mut chrome,
                    "help keys",
                    "Keyboard shortcuts",
                    false,
                    "Opens the list of keys in a new tab.",
                ) {
                    ctx.open_url(egui::OpenUrl::new_tab(format!("{HELP_URL}#keyboard")));
                }
                if self.source == Source::Sim
                    && menu_item(
                        ui,
                        &mut chrome,
                        "help tour",
                        "Take the tour",
                        self.tour.is_some(),
                        "A guided tour of the playground: each step points at a control and moves on when you use it.",
                    )
                {
                    self.tour = Some(crate::tour::Tour::new());
                    self.screen = Screen::Editor;
                }
                ui.separator();
                let shown = chrome.hotkeys;
                if menu_item(
                    ui,
                    &mut chrome,
                    "help hotkeys",
                    "Show hotkeys",
                    shown,
                    "Writes each shortcut over its button, small, to learn them. Kept in this browser.",
                ) {
                    chrome.hotkeys = !shown;
                }
                if menu_item(
                    ui,
                    &mut chrome,
                    "help about",
                    "About Helmsman…",
                    self.about,
                    "The version, the build and the licence.",
                ) {
                    self.about = true;
                }
            });
            hits.push(("bar help".to_string(), h.response.rect));
        });
        hits.extend(chrome.hits.drain(before..));
        self.chrome = chrome;
    }

    /// The guided tour over the window, while it runs: reads the
    /// simulation's state, moves the tour on, and draws its card.
    fn tour_ui(&mut self, ctx: &egui::Context) {
        let Some(tour) = &mut self.tour else { return };
        let seen = match (self.screen, self.source, &self.sim) {
            (Screen::Editor, Source::Sim, Some(s)) => s.tour_seen(&self.chrome),
            _ => crate::tour::Seen::default(),
        };
        tour.observe(&seen);
        let deploy = hotkeys::label(ctx, Action::Deploy);
        let effect = crate::tour::ui(ctx, tour, &seen, &mut self.chrome, &deploy);
        if tour.ended {
            self.tour = None;
        }
        match effect {
            Some(crate::tour::Effect::CloseNaming) => {
                if let Some(s) = &mut self.sim {
                    s.files_ui.naming = None;
                }
            }
            Some(crate::tour::Effect::Help) => ctx.open_url(egui::OpenUrl::new_tab(HELP_URL)),
            None => {}
        }
    }

    /// The open view's actions in the header: the simulation's run
    /// controls, scan period and status; a box's status and notices.
    fn actions(&mut self, ui: &mut egui::Ui, hits: &mut Vec<(String, Rect)>) {
        if self.screen == Screen::Monitor {
            self.monitor_status(ui, hits, false);
            return;
        }
        if self.screen != Screen::Editor {
            return;
        }
        let mut chrome = std::mem::take(&mut self.chrome);
        let before = chrome.hits.len();
        ui.horizontal(|ui| match self.source {
            Source::Box => {
                if let Some(b) = &mut self.boxv {
                    Body::toolbar(b, ui, &mut chrome);
                }
            }
            Source::Sim => {
                if let Some(s) = &mut self.sim {
                    Body::toolbar(s, ui, &mut chrome);
                }
            }
        });
        hits.extend(chrome.hits.drain(before..));
        self.chrome = chrome;
    }

    /// The Monitor's part of the header (Nick, 2026-11-26): each program
    /// shown, its state's lamp (green running, red faulted, yellow held,
    /// grey stopped, and grey whatever it was while the data is stale) and
    /// its state in a word. The tooltip has the rest: the fault, who
    /// stopped it, the scan detail.
    fn monitor_status(&mut self, ui: &mut egui::Ui, hits: &mut Vec<(String, Rect)>, compact: bool) {
        use crate::monitor::Run;
        let t = theme(ui);
        let now = ui.ctx().input(|i| i.time);
        let engineer = is_engineer(self.session().as_ref()).is_ok();
        let detail = engineer && self.chrome.scan;
        self.monitor.unconfirmed = match (&self.source, &self.boxv) {
            (Source::Box, Some(b)) => b.projects.stops.unconfirmed(),
            _ => Vec::new(),
        };
        let banners = match self.source {
            Source::Box => self
                .boxv
                .as_ref()
                .map(|b| self.monitor.banner(&b.state, now, detail)),
            Source::Sim => self.sim.as_ref().map(|s| self.monitor.banner(s, now, detail)),
        }
        .unwrap_or_default();
        let lamp = |b: &crate::monitor::Banner| {
            if b.stale {
                t.muted
            } else {
                match b.run {
                    Run::Running => t.ink(crate::monitor::GREEN),
                    Run::Faulted(_) => t.ink(crate::monitor::RED),
                    Run::Held => t.ink(YELLOW),
                    Run::Stopped(_) | Run::Starting => t.muted,
                }
            }
        };
        if compact {
            // A phone: the lamp and the name, the word in the tooltip.
            // Inter: a name and a state are not code or a live value.
            let font = egui::FontId::proportional(crate::theme::BODY);
            let mut job = egui::text::LayoutJob::default();
            for (i, b) in banners.iter().enumerate() {
                let dot = egui::TextFormat::simple(font.clone(), lamp(b));
                let name = egui::TextFormat::simple(font.clone(), t.fg);
                job.append(if i == 0 { "● " } else { "  ● " }, 0.0, dot);
                job.append(&b.name, 0.0, name);
            }
            if !banners.is_empty() {
                let tip: Vec<&str> = banners.iter().map(|b| b.tip.as_str()).collect();
                let r = ui.add(egui::Label::new(job).truncate()).tip(tip.join("\n\n"));
                hits.push(("monitor program 0".to_string(), r.rect));
            }
            return;
        }
        ui.horizontal(|ui| {
            for (i, b) in banners.iter().enumerate() {
                let color = lamp(b);
                ui.label(RichText::new("●").color(color)).tip(&b.tip);
                let r = ui.label(RichText::new(&b.name).strong().color(t.fg)).tip(&b.tip);
                hits.push((format!("monitor program {i}"), r.rect));
                let w = ui.label(RichText::new(b.word).color(color)).tip(&b.tip);
                hits.push((format!("monitor state {i}"), w.rect));
            }
        });
    }

    /// The edited-not-saved mark (Save and Deploy are the File menu's and
    /// the glyphs'). Not on a phone's width.
    fn dirty_mark(&mut self, ui: &mut egui::Ui, hits: &mut Vec<(String, Rect)>) {
        if ui.ctx().content_rect().width() < NARROW {
            return;
        }
        if self.workspace().is_some_and(|w| w.dirty()) {
            let d = ui
                .label(RichText::new("●").strong().color(YELLOW))
                .tip("Edited, not saved. Save keeps it (Ctrl+S).");
            hits.push(("dirty".to_string(), d.rect));
        }
    }

    /// Sign in, or who is signed in: on a box only. Signed in, the role's
    /// user glyph leads the name, the same for every role (Nick,
    /// 2026-11-25; the role is in the tip).
    fn login_button(&mut self, ui: &mut egui::Ui, hits: &mut Vec<(String, Rect)>) {
        if self.source == Source::Sim {
            self.account_spot(ui, hits);
        }
        if self.source != Source::Box {
            return;
        }
        let session = self.review.as_ref().and_then(|r| r.state.session.clone());
        let who = session.as_ref().map(crate::review::Session::label);
        if who != self.login_seen {
            self.login = false;
            self.login_seen.clone_from(&who);
        }
        // The name alone (Nick, 2026-11-25: "The (engineer) portion should
        // also be excluded"): a call the role does not allow says so.
        let name = session
            .as_ref()
            .map(|s| s.user.clone().unwrap_or_else(|| s.role.clone()));
        let text = name.clone().unwrap_or_else(|| "Sign in".to_string());
        let tip = match &who {
            Some(w) => format!("Signed in as {w}. Click to sign out or change who is signed in."),
            None => "Sign in to edit, deploy, force inputs and approve proposals.".to_string(),
        };
        let mut clicked = false;
        if name.is_some() {
            let side = ui.spacing().interact_size.y;
            let (at, r) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::click());
            glyphs::paint(
                ui.painter(),
                at.shrink(side * 0.12),
                glyphs::Icon::User,
                theme(ui).fg,
            );
            hits.push(("user glyph".to_string(), at));
            clicked |= r.tip(&tip).clicked();
        }
        let b = ui
            .add(egui::Button::selectable(self.login, RichText::new(text).strong()))
            .tip(&tip);
        hits.push(("sign in".to_string(), b.rect));
        if clicked || b.clicked() {
            self.login = !self.login;
        }
    }

    /// The simulation's account (`crate::accounts`), in a build that has
    /// accounts: Sign in (the site's account page), or who is signed in and
    /// their organization, with Account and Sign out under it.
    fn account_spot(&mut self, ui: &mut egui::Ui, hits: &mut Vec<(String, Rect)>) {
        use crate::accounts::Who;
        let Some(view) = self.sim.as_mut() else { return };
        let narrow = ui.ctx().content_rect().width() < NARROW;
        match &view.accounts.who {
            Who::Off | Who::Unknown => {}
            Who::SignedOut | Who::Unreachable(_) => {
                let tip = match &view.accounts.who {
                    Who::Unreachable(why) => format!("{why} Click to open the sign-in page."),
                    _ => "Sign in with your email address to use Describe and keep your programs \
                          and settings with you on any computer."
                        .to_string(),
                };
                let b = ui.button(RichText::new("Sign in").strong()).tip(tip);
                hits.push(("account sign in".to_string(), b.rect));
                if b.clicked() {
                    ui.ctx()
                        .open_url(egui::OpenUrl::same_tab(crate::accounts::ACCOUNT_PAGE));
                }
            }
            Who::SignedIn(_) if view.signing_out() => {
                let r = ui
                    .add_enabled(false, egui::Button::new(RichText::new("Signing out…").strong()))
                    .tip("Your last changes are being saved to your account first, then you are signed out.");
                hits.push(("account signing out".to_string(), r.rect));
            }
            Who::SignedIn(me) => {
                let cut = |s: &str, n: usize| {
                    if s.chars().count() > n {
                        format!("{}…", s.chars().take(n - 1).collect::<String>())
                    } else {
                        s.to_string()
                    }
                };
                let org = me.home_org().map(|m| m.name.clone());
                let text = match (&org, narrow) {
                    (_, true) => cut(me.shown(), 10),
                    (Some(o), false) => format!("{} · {}", cut(me.shown(), 20), cut(o, 16)),
                    (None, false) => cut(me.shown(), 24),
                };
                let tip = match &org {
                    Some(o) => format!(
                        "Signed in as {} ({}). Programs are kept in {o}. Click for your account or to sign out.",
                        me.shown(),
                        me.email
                    ),
                    None => format!(
                        "Signed in as {}. Programs are kept in your account. Click for your account or to sign out.",
                        me.email
                    ),
                };
                let mut sign_out = false;
                let m = ui.menu_button(RichText::new(text).strong(), |ui| {
                    let a = ui.button("Account").tip("Opens your account page.");
                    if a.clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::same_tab(crate::accounts::ACCOUNT_PAGE));
                        ui.close();
                    }
                    let o = ui.button("Sign out").tip(
                        "Signs you out here. Programs saved to your account leave this browser; one not saved stays, kept for you.",
                    );
                    if o.clicked() {
                        sign_out = true;
                        ui.close();
                    }
                    (a.rect, o.rect)
                });
                hits.push(("account menu".to_string(), m.response.rect));
                m.response.clone().tip(tip);
                if let Some((a, o)) = m.inner {
                    hits.push(("account page".to_string(), a));
                    hits.push(("account sign out".to_string(), o));
                }
                let side = ui.spacing().interact_size.y;
                let (at, _) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
                glyphs::paint(
                    ui.painter(),
                    at.shrink(side * 0.12),
                    glyphs::Icon::User,
                    theme(ui).fg,
                );
                hits.push(("account glyph".to_string(), at));
                if sign_out {
                    view.account_sign_out();
                }
            }
        }
    }

    /// The sign-in panel: the box's own (a user and password, or a role
    /// and its PIN), or who is signed in with Sign out.
    fn login_ui(&mut self, ctx: &egui::Context, at: Rect, hits: &mut Vec<(String, Rect)>) {
        let Some(r) = &mut self.review else { return };
        let was = r.state.session.is_some();
        r.rects.clear();
        // In the browser a box with accounts signs in through a real HTML
        // form, so the browser's password manager can save and fill it.
        // Signed in, the egui panel (Sign out) is drawn as before.
        #[cfg(target_arch = "wasm32")]
        {
            if r.state.accounts() && !was {
                if let Some((user, password)) = crate::web::take_login() {
                    r.state.login(&user, password);
                }
                let t = crate::theme::Theme::for_mode(ctx.global_style().visuals.dark_mode);
                crate::web::show_login_form(ctx, &t, r.state.login_problem.as_deref(), r.state.logging_in);
                if crate::web::take_login_closed() {
                    self.login = false;
                    crate::web::hide_login_form();
                }
                return;
            }
            crate::web::hide_login_form();
        }
        let panel = egui::Area::new(egui::Id::unique("header-login"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(at.right_bottom() + Vec2::new(0.0, 4.0))
            .show(ctx, |ui| {
                // Lifted off the dark header on graphite; a white card on
                // the light page.
                let t = theme(ui);
                let fill = if t.dark { GRAPHITE } else { t.panel };
                egui::Frame::popup(ui.style()).fill(fill).show(ui, |ui| {
                    ui.set_max_width(300.0);
                    r.login_ui(ui);
                });
            })
            .response
            .rect;
        hits.extend(r.rects.iter().map(|(k, rect)| (format!("login {k}"), *rect)));
        // A click outside the panel shuts it; one on the button that
        // opened it is that button's to handle.
        if theme::dismissed(ctx, "header-login", &[panel, at]) {
            self.login = false;
        }
        // Signed in or out: the panel has done its job.
        let now = r.state.session.is_some();
        if was != now {
            self.login = false;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
        #[cfg(target_arch = "wasm32")]
        crate::web::take_copies(ui.ctx());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(CHROME_KEY, self.chrome.saved());
        storage.set_string(crate::pane_layout::LAYOUTS_KEY, self.layouts.saved());
        // The browser's settings copy is written only while it is what is
        // on screen (the simulation, with accounts); otherwise it is
        // emptied, so a stale copy never lands over newer preferences.
        if let Some(sim) = self.sim.as_ref().filter(|s| s.accounts.enabled()) {
            let copy = if self.source == Source::Sim {
                sim.settings_copy()
            } else {
                None
            };
            storage.set_string(crate::settings::SETTINGS_KEY, copy.unwrap_or_default());
        }
    }

    /// The layout string above is all that is kept per browser. egui's
    /// own memory (panel widths among it) is not: a width a pane once
    /// grew to would come back on every load for good, long after the
    /// row that pushed it was fixed (Nick, 2026-11-02: the side panes
    /// still too wide in a browser that had seen the old builds).
    fn persist_egui_memory(&self) -> bool {
        false
    }

    /// What shows where nothing is painted (the frameless centre behind
    /// the diagram's crumbs): the page, in either theme, rather than
    /// eframe's near-black.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        theme::Theme::for_mode(visuals.dark_mode)
            .bg
            .to_normalized_gamma_f32()
    }
}

#[cfg(test)]
mod box_origin_tests {
    use super::box_origin;

    #[test]
    fn takes_an_origin_and_nothing_more() {
        assert_eq!(
            box_origin("?box=http://192.168.3.55:8080"),
            Some("http://192.168.3.55:8080".into())
        );
        assert_eq!(
            box_origin("?monitor&box=https://press-4.local"),
            Some("https://press-4.local".into())
        );
        assert_eq!(
            box_origin("?box=http%3A%2F%2F192.168.3.55%3A8080%2F"),
            Some("http://192.168.3.55:8080".into())
        );
        assert_eq!(
            box_origin("?box=http://192.168.3.55:8080/"),
            Some("http://192.168.3.55:8080".into())
        );
    }

    #[test]
    fn refuses_paths_schemes_and_junk() {
        assert_eq!(box_origin("?box=http://192.168.3.55:8080/api"), None);
        assert_eq!(box_origin("?box=ftp://x"), None);
        assert_eq!(box_origin("?box=192.168.3.55:8080"), None);
        assert_eq!(box_origin("?box=http://"), None);
        assert_eq!(box_origin("?box=http://a:99999"), None);
        assert_eq!(box_origin("?box=http://a b"), None);
        assert_eq!(box_origin("?box=javascript://alert(1)"), None);
        assert_eq!(box_origin("?playground"), None);
        assert_eq!(box_origin(""), None);
    }
}
