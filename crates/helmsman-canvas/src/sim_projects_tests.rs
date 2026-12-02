//! The simulation's projects: kept in the page's storage (and fine
//! without it), the examples as read-only starters, Deploy compiling and
//! running in the page, and Upload and Download in the box's own `.zip`
//! (checked against helmsman-plc's project store, the box's real code).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use eframe::egui::{self, Pos2, RawInput, Rect, Vec2};
use helmsman_project::Files;

use crate::app::App;
use crate::playground_view::PlaygroundView;
use crate::projects::{Act, ProjectRow, Workspace};
use crate::sim_projects::{SimProjects, Storage, example_project};

/// A storage two page loads share (a browser's `localStorage`).
#[derive(Clone, Default)]
pub(crate) struct Shared(Rc<RefCell<Option<String>>>);

impl Storage for Shared {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.borrow().clone())
    }

    fn save(&mut self, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.to_string());
        Ok(())
    }
}

/// A browser whose storage throws on every access (a private window,
/// blocked site data).
struct Broken;

impl Storage for Broken {
    fn load(&self) -> Result<Option<String>, String> {
        Err("SecurityError: The operation is insecure.".into())
    }

    fn save(&mut self, _: &str) -> Result<(), String> {
        Err("QuotaExceededError".into())
    }
}

const BLOCKS: &str = "FUNCTION_BLOCK Latch
VAR_INPUT
  set : BOOL;
  reset : BOOL;
END_VAR
VAR_OUTPUT
  q : BOOL;
END_VAR
q := (q OR set) AND NOT reset;
END_FUNCTION_BLOCK
";

const MAIN: &str = "PROGRAM conveyor
VAR_INPUT
  start : BOOL;
  stop : BOOL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
END_VAR
VAR
  l : Latch;
END_VAR
l(set := start, reset := stop);
lamp := l.q;
END_PROGRAM
";

fn frame(ctx: &egui::Context, app: &mut App, t: f64) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 860.0))),
        time: Some(t),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| app.show(ui));
    out.textures_delta.clear();
}

/// A click at `at`, over three frames from page time `t`.
fn click(ctx: &egui::Context, app: &mut App, at: Pos2, t: f64) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    for (k, events) in [
        vec![egui::Event::PointerMoved(at)],
        vec![button(true)],
        vec![button(false)],
    ]
    .into_iter()
    .enumerate()
    {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1400.0, 860.0))),
            time: Some(t + f64::from(u8::try_from(k).unwrap()) / 60.0),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.show(ui));
        out.textures_delta.clear();
    }
}

/// A project of two files that need each other, made through the
/// sidebar's acts, saved.
fn two_files(v: &mut PlaygroundView) {
    v.files_ui.confirm = None;
    v.proj.create("two", None);
    v.open_project("two");
    v.proj.new_file("blocks.st");
    *v.proj.current_text_mut().unwrap() = BLOCKS.into();
    v.proj.open_file("main.st");
    *v.proj.current_text_mut().unwrap() = MAIN.into();
    v.save();
    assert!(!v.dirty(), "{:?}", v.proj.notice);
}

#[test]
fn examples_are_read_only_starters_and_saving_one_keeps_a_copy() {
    let store = Shared::default();
    let mut v = PlaygroundView::with_storage(Box::new(store.clone()));
    let (first, file) = example_project(crate::playground::EXAMPLES[0].src);
    assert_eq!((first.as_str(), file.as_str()), ("traffic", "traffic.st"));
    assert_eq!(v.title(), "traffic", "opens the first example");
    assert!(v.session.running, "running, as the playground always opened");
    let rows = v.proj.rows();
    assert!(rows.iter().all(ProjectRow::example), "{rows:?}");
    assert_eq!(
        rows.len(),
        crate::playground::EXAMPLES.len() + 1,
        "the textbook examples and the tank"
    );
    assert!(rows.iter().any(|r| r.name == "traffic" && r.running));
    // Edited and saved: a copy under a free name, opened; the example
    // itself is unchanged.
    v.proj.current_text_mut().unwrap().insert_str(0, "(* mine *)\n");
    assert!(v.dirty());
    v.save();
    assert_eq!(v.title(), "traffic-2");
    assert!(!v.dirty());
    assert!(
        v.proj
            .notice
            .as_ref()
            .unwrap()
            .0
            .contains("saved your copy as traffic-2")
    );
    assert!(
        v.proj.examples["traffic"]
            .get("traffic.st")
            .unwrap()
            .starts_with("PROGRAM traffic")
    );
    // The next visit finds it, open.
    let again = PlaygroundView::with_storage(Box::new(store));
    assert_eq!(again.title(), "traffic-2");
    assert!(again.proj.files[&again.proj.current].starts_with("(* mine *)"));
}

#[test]
fn a_project_of_several_files_deploys_in_the_page_and_errors_point_at_their_file() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    two_files(&mut v);
    v.deploy();
    assert!(v.session.diags.is_empty(), "{:?}", v.session.diags);
    assert!(v.session.running);
    assert_eq!(v.proj.running.as_deref(), Some("two"));
    assert!(
        v.notice.as_ref().unwrap().contains("two is running in this page"),
        "{:?}",
        v.notice
    );
    assert!(v.session.src.contains("(* file blocks.st *)"), "the box's build");
    // The latch works across files: start sets the lamp.
    assert!(v.session.set_input("START", helmsman_iec::Value::Bool(true)));
    v.session.step();
    assert_eq!(v.session.value("LAMP"), Some(helmsman_iec::Value::Bool(true)));
    // A mistake in main.st: the error names main.st and its own line.
    v.proj.open_file("main.st");
    *v.proj.current_text_mut().unwrap() = MAIN.replace("lamp := l.q;", "lamp := l.q +;");
    v.deploy();
    let d = v.diags();
    assert_eq!((d[0].file.as_str(), d[0].line), ("main.st", 13), "{d:?}");
    assert!(v.notice.as_ref().unwrap().contains("does not compile"));
    // Clicking it (in the app) opens main.st at line 13.
    v.proj.open_file("blocks.st");
    let mut app = App::sim();
    app.chrome.show_code();
    app.sim = Some(v);
    let ctx = egui::Context::default();
    for k in 0..40 {
        frame(&ctx, &mut app, f64::from(k) / 60.0);
    }
    let at = app
        .chrome
        .rect("diag 0")
        .expect("the error under the editor")
        .center();
    click(&ctx, &mut app, at, 1.0);
    assert_eq!(app.sim.as_ref().unwrap().proj.current, "main.st");
    assert_eq!(app.chrome.line, Some(13));
}

#[test]
fn download_then_upload_round_trips_in_the_simulation_and_with_the_box() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    two_files(&mut v);
    v.proj.new_file("io.map");
    *v.proj.current_text_mut().unwrap() = "in start bool box di:0\n".into();
    v.save();
    v.download();
    let (name, zip) = v.downloads.pop().expect("a download");
    assert_eq!(name, "two.zip");
    // The box reads it as the same project.
    let files = helmsman_plc::project::zip::read(&zip)
        .and_then(helmsman_plc::project::from_zip)
        .expect("the box takes it");
    assert_eq!(files.0, v.proj.files);

    // Uploaded under another name: a new project, the same files, open.
    v.upload("Two (copy).zip", zip.clone());
    assert_eq!(v.title(), "two-copy", "{:?}", v.proj.notice);
    assert_eq!(v.proj.files, v.proj.saved["two"].0);
    v.download();
    let (_, again) = v.downloads.pop().unwrap();
    assert_eq!(again, zip, "download, upload, download is byte for byte");
    // The same name again: it waits for Replace.
    v.upload("two.zip", zip);
    assert!(v.proj.pending.is_some(), "{:?}", v.proj.notice);
    assert_eq!(v.title(), "two-copy");
    v.proj.replace();
    assert_eq!(v.proj.open, "two");

    // A project the box zipped (its store, on disk) uploads here.
    let dir = std::env::temp_dir().join(format!("helmsman-canvas-simzip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let store = helmsman_plc::project::Projects::in_state_dir(&dir).unwrap();
    store.create("from-box").unwrap();
    store.save("from-box", "main.st", MAIN.as_bytes(), None).unwrap();
    store
        .save("from-box", "blocks.st", BLOCKS.as_bytes(), None)
        .unwrap();
    let boxed = store.zip("from-box").unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    v.upload("from-box.zip", boxed);
    assert_eq!(v.title(), "from-box", "{:?}", v.proj.notice);
    v.deploy();
    assert!(v.session.diags.is_empty(), "{:?}", v.session.diags);

    // Single files into the open project; hostile ones refused.
    v.upload(
        "Extra.st",
        b"FUNCTION f : INT\n  f := 1;\nEND_FUNCTION\n".to_vec(),
    );
    assert!(v.proj.files.contains_key("Extra.st"), "{:?}", v.proj.notice);
    for (file, bytes, why) in [
        (
            "plant.L5X",
            b"<RSLogix5000Content/>".to_vec(),
            "plant.L5X is not converted",
        ),
        ("bad.L5X", vec![0xFF, 0xFE], "not UTF-8"),
        ("evil.zip", b"PK\x05\x06garbage".to_vec(), "Upload refused"),
        ("../x.st", b"x".to_vec(), "not a project file name"),
        ("bidi.st", "a\u{202E}b".as_bytes().to_vec(), "not allowed"),
        ("notes.txt", b"hi".to_vec(), "upload takes .zip, .st, .xml"),
    ] {
        let before = v.proj.files.clone();
        v.upload(file, bytes);
        let (msg, err) = v.proj.notice.clone().unwrap();
        assert!(err && msg.contains(why), "{file}: {msg}");
        assert_eq!(v.proj.files, before, "{file} changed nothing");
    }
}

#[test]
fn the_simulation_renders_and_works_when_the_browsers_storage_fails() {
    let mut app = App::sim();
    app.sim = Some(PlaygroundView::with_storage(Box::new(Broken)));
    let ctx = egui::Context::default();
    for k in 0..30 {
        frame(&ctx, &mut app, f64::from(k) / 60.0);
    }
    let v = app.sim.as_mut().unwrap();
    let why = v.proj.storage_problem.clone().expect("said once");
    assert!(why.contains("does not keep projects"), "{why}");
    assert!(v.session.running, "the example runs anyway");
    assert!(app.chrome.rect("storage").is_some(), "the page says so");
    for k in ["mark", "title", "save", "bar menu", "help"] {
        assert!(app.chrome.rect(k).is_some(), "{k} drawn");
    }
    // Projects still work, in memory.
    let v = app.sim.as_mut().unwrap();
    two_files(v);
    v.deploy();
    assert!(v.session.diags.is_empty(), "{:?}", v.session.diags);
    for k in 30..40 {
        frame(&ctx, &mut app, f64::from(k) / 60.0);
    }
    assert_eq!(app.title(), "two");

    // Storage that holds something unreadable, or a project that breaks
    // the rules: started afresh, the bad project dropped.
    let junk = Shared(Rc::new(RefCell::new(Some("{not json".into()))));
    let v = PlaygroundView::with_storage(Box::new(junk));
    assert!(v.proj.storage_problem.is_some());
    assert_eq!(v.title(), "traffic");
    let evil = serde_json::json!({
        "format": "helmsman-projects 1",
        "open": "../etc",
        "projects": {
            "../etc": { "main.st": "x" },
            "ok": { "main.st": "PROGRAM ok\nEND_PROGRAM\n", "../x.st": "y" },
            "fine": { "main.st": "PROGRAM fine\nEND_PROGRAM\n" },
        },
    });
    let v = PlaygroundView::with_storage(Box::new(Shared(Rc::new(RefCell::new(Some(evil.to_string()))))));
    assert_eq!(v.proj.saved.keys().collect::<Vec<_>>(), ["fine"]);
    assert_eq!(v.title(), "traffic", "the open name it held is not a project");
}

#[test]
fn opening_another_project_with_unsaved_edits_asks_first() {
    let mut app = App::sim();
    app.chrome.show_files();
    app.sim = Some(PlaygroundView::with_storage(Box::new(Shared::default())));
    let ctx = egui::Context::default();
    frame(&ctx, &mut app, 0.0);
    frame(&ctx, &mut app, 0.1);
    // A program of the visitor's own to switch to.
    app.sim.as_mut().unwrap().proj.create("mine", Some("latch"));
    app.sim.as_mut().unwrap().open_project("blink");
    frame(&ctx, &mut app, 0.15);
    app.sim
        .as_mut()
        .unwrap()
        .proj
        .current_text_mut()
        .unwrap()
        .push_str("(* edit *)");
    frame(&ctx, &mut app, 0.2);
    let at = app
        .chrome
        .rect("project mine")
        .expect("the visitor's program listed")
        .center();
    click(&ctx, &mut app, at, 0.3);
    let v = app.sim.as_ref().unwrap();
    assert_eq!(
        v.files_ui.confirm,
        Some(Act::OpenProject("mine".into())),
        "asked first"
    );
    assert_eq!(v.title(), "blink", "not opened yet");
    let at = app.chrome.rect("confirm no").unwrap().center();
    click(&ctx, &mut app, at, 0.4);
    assert_eq!(app.title(), "blink");
    assert!(app.sim.as_ref().unwrap().proj.dirty(), "the edits stay");
    let at = app.chrome.rect("project mine").unwrap().center();
    click(&ctx, &mut app, at, 0.5);
    let at = app.chrome.rect("confirm yes").unwrap().center();
    click(&ctx, &mut app, at, 0.6);
    assert_eq!(app.title(), "mine");
    let v = app.sim.as_ref().unwrap();
    assert!(!v.proj.dirty());
    assert!(
        v.session.running,
        "opened running (a program that sits still looks dead)"
    );
    assert_eq!(v.proj.running.as_deref(), Some("mine"));
    // A fresh page with nothing stored starts clean.
    assert!(!SimProjects::load(Box::new(Shared::default())).dirty());
    assert!(Files(BTreeMap::new()).check().is_ok());
}

#[test]
fn two_programs_in_the_simulation_are_refused_at_the_second() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    v.proj.create("pair", None);
    v.open_project("pair");
    v.proj.new_file("other.st");
    *v.proj.current_text_mut().unwrap() =
        "PROGRAM other\nVAR\n  x : INT;\nEND_VAR\nx := 1;\nEND_PROGRAM\n".into();
    v.deploy();
    let d = v.diags();
    assert!(
        d.iter()
            .any(|d| d.message.contains("only one PROGRAM") && d.file == "other.st" && d.line == 1),
        "{d:?}"
    );
}

/// Where the block whose text is `text` sits.
fn block_at(v: &PlaygroundView, text: &str) -> (f32, f32) {
    let n = v
        .viewer
        .as_ref()
        .unwrap()
        .diagram()
        .nodes
        .iter()
        .find(|n| n.text == text)
        .unwrap_or_else(|| panic!("no {text}"));
    (n.rect.x, n.rect.y)
}

fn nudge(v: &mut PlaygroundView, text: &str, by: Vec2) {
    let w = v.viewer.as_mut().unwrap();
    let n = w.diagram().nodes.iter().find(|n| n.text == text).unwrap().id;
    w.move_node(n, by);
    v.arrange();
}

/// Card `arrangement-persist` in the simulation: the open project keeps a
/// shared default layout (in its stored files and its `.zip`), this
/// browser keeps tweaks on top, and both come back on a reload.
#[test]
fn the_simulation_keeps_a_default_layout_and_tweaks_across_a_reload() {
    let (projects, tweaks) = (Shared::default(), Shared::default());
    let ctx = egui::Context::default();
    let mut v = PlaygroundView::with_stores(Box::new(projects.clone()), Box::new(tweaks.clone()));
    // An example is read-only: its layout is not saved.
    assert!(v.proj.can_save_layout().is_err());
    v.save_layout();
    assert!(v.proj.notice.as_ref().unwrap().1, "{:?}", v.proj.notice);
    assert_eq!(v.proj.layout(), "");

    two_files(&mut v);
    v.deploy();
    v.tick(&ctx);
    let (lamp, horn) = ("LAMP := L.Q", "L(SET := START, RESET := STOP)");
    let auto = (block_at(&v, lamp), block_at(&v, horn));
    nudge(&mut v, lamp, Vec2::new(0.0, 90.0));
    v.save_layout();
    assert!(v.proj.layout().contains("LAMP := L.Q"), "{:?}", v.proj.notice);
    assert!(!v.layers.tweaked(), "saved as the default: no tweak");
    let zip = v.proj.saved["two"].to_zip().unwrap();
    assert!(
        helmsman_project::read_zip(&zip)
            .unwrap()
            .get("diagram.layout")
            .is_some_and(|t| t.contains("LAMP := L.Q")),
        "in the project's .zip"
    );
    // A personal tweak on top.
    nudge(&mut v, horn, Vec2::new(70.0, 0.0));
    assert!(v.layers.tweaked());
    let both = (block_at(&v, lamp), block_at(&v, horn));
    assert_eq!(both.0, (auto.0.0, auto.0.1 + 90.0));
    assert_eq!(both.1, (auto.1.0 + 70.0, auto.1.1));

    // Reloaded: the project opens as it was left, laid out as it was.
    let mut v = PlaygroundView::with_stores(Box::new(projects), Box::new(tweaks));
    assert_eq!(v.title(), "two");
    v.tick(&ctx);
    assert_eq!((block_at(&v, lamp), block_at(&v, horn)), both);
    // Reset: the default; again: the automatic layout.
    let w = v.viewer.as_mut().unwrap();
    v.layers.reset(w);
    assert_eq!(block_at(&v, horn), auto.1);
    assert_eq!(block_at(&v, lamp), both.0);
    let w = v.viewer.as_mut().unwrap();
    v.layers.reset(w);
    assert_eq!((block_at(&v, lamp), block_at(&v, horn)), auto);
}

fn l5x_fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../helmsman-iec/tests/fixtures/l5x/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// An L5X upload in the simulation becomes the same `.st` the box makes
/// (the same converter, `helmsman_iec::ladder`), and it compiles and runs
/// in the page; one outside the subset is refused whole, with its
/// reasons, and changes nothing.
#[test]
fn an_l5x_upload_becomes_the_boxs_st_or_is_refused_whole() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    v.files_ui.confirm = None;
    v.proj.create("plant", None);
    v.open_project("plant");
    let bytes = l5x_fixture("ladder.L5X");
    v.upload("Ladder.L5X", bytes.clone());
    let (msg, err) = v.proj.notice.clone().unwrap();
    assert!(!err, "{msg}");
    let box_st = helmsman_iec::ladder::convert(std::str::from_utf8(&bytes).unwrap())
        .expect("the box converts it")
        .st;
    assert_eq!(v.proj.files.get("Ladder.st"), Some(&box_st), "the box's .st");
    assert_eq!(v.proj.current, "Ladder.st");
    // MainTask is periodic every 10 ms: project.settings says so, as the
    // box's import writes it.
    let settings = v.proj.files.get("project.settings").cloned().unwrap_or_default();
    assert!(
        settings.lines().any(|l| l == "program MainTask scan_ms=10"),
        "{settings}"
    );
    assert!(msg.contains("task rates"), "{msg}");
    // It builds and runs in the page (the starter's main.st aside), its
    // inputs the ladder's.
    v.proj.delete_file("main.st");
    v.deploy();
    assert!(v.diags().is_empty(), "{:?}", v.diags());
    let inputs: Vec<String> = v.session.inputs().map(|p| p.name.clone()).collect();
    assert_eq!(inputs, ["START", "STOP", "PART_EYE"], "{inputs:?}");

    // An inventory export (instructions outside the subset): refused
    // whole, with every reason the box gives.
    let before = v.proj.files.clone();
    let inventory = l5x_fixture("line3.L5X");
    v.upload("line3.L5X", inventory.clone());
    let (msg, err) = v.proj.notice.clone().unwrap();
    assert!(err && msg.starts_with("line3.L5X is not converted: "), "{msg}");
    let refused = helmsman_iec::ladder::convert(std::str::from_utf8(&inventory).unwrap()).unwrap_err();
    for p in refused.problems.iter().take(20) {
        assert!(msg.contains(&p.to_string()), "{p} missing from {msg}");
    }
    assert_eq!(v.proj.files, before, "nothing imported");
}

/// Nick, 2026-11-05: the examples are the only built-in list (no
/// Machines, no Templates), and clicking one asks for a name and opens the
/// visitor's own copy, the example unchanged.
#[test]
fn clicking_an_example_names_and_opens_your_own_copy() {
    let ctx = egui::Context::default();
    let mut app = App::sim();
    app.chrome.show_files();
    frame(&ctx, &mut app, 0.1);
    for e in &crate::playground::EXAMPLES {
        let (name, _) = example_project(e.src);
        assert!(app.chrome.rect(&format!("project {name}")).is_some(), "{name}");
    }
    for gone in ["group Machines", "group Templates", "project batch-mixer"] {
        assert!(app.chrome.rect(gone).is_none(), "{gone}");
    }
    let at = app.chrome.rect("project counter").unwrap().center();
    click(&ctx, &mut app, at, 0.2);
    frame(&ctx, &mut app, 0.3);
    let v = app.sim.as_ref().unwrap();
    assert_eq!(
        v.files_ui.naming,
        Some(crate::projects::Naming::FromStarter("counter".into())),
        "a click asks for a name, it opens nothing"
    );
    assert_eq!(v.files_ui.input, "counter-2", "a free name, the example's taken");
    let at = app.chrome.rect("name ok").expect("the name popup").center();
    click(&ctx, &mut app, at, 0.4);
    frame(&ctx, &mut app, 0.5);
    let v = app.sim.as_mut().unwrap();
    assert_eq!(v.title(), "counter-2");
    assert!(!v.proj.is_example(), "the visitor's own");
    let src = crate::playground::EXAMPLES
        .iter()
        .find(|e| e.name == "Counter")
        .unwrap()
        .src;
    assert_eq!(v.proj.files.get("counter.st").map(String::as_str), Some(src));
    let rows = v.proj.rows();
    assert_eq!(rows[0].name, "counter-2");
    assert!(
        rows.iter().any(|r| r.name == "counter" && r.example()),
        "the example stays"
    );
}

/// Nick, 2026-11-01: one program runs in the page; opening or deploying
/// another stops the one before and the running mark moves with it.
#[test]
fn opening_or_deploying_another_program_stops_the_one_running() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    v.open_project("blink");
    assert!(v.session.running);
    assert_eq!(v.proj.running.as_deref(), Some("blink"));
    assert!(v.session.src.contains("PROGRAM blink"));
    v.open_project("latch");
    assert!(v.session.running, "the new one runs");
    assert_eq!(v.proj.running.as_deref(), Some("latch"), "and is the one marked");
    assert!(
        !v.session.src.contains("PROGRAM blink"),
        "blink is gone from the page"
    );
    let rows = v.proj.rows();
    assert_eq!(rows.iter().filter(|r| r.running).count(), 1, "{rows:?}");
    // A deploy that does not compile is refused: what ran keeps running.
    v.proj.create("broken", None);
    v.open_project("broken");
    assert_eq!(
        v.proj.running.as_deref(),
        Some("broken"),
        "a new project compiles and runs"
    );
    *v.proj.current_text_mut().unwrap() = "PROGRAM broken\nx :=;\nEND_PROGRAM\n".into();
    v.deploy();
    assert!(v.session.running, "the last good build still runs");
    assert!(!v.session.diags.is_empty(), "and the error is listed");
}

/// Nick, 2026-11-01: the Messages tab keeps what the page had to say.
#[test]
fn the_log_keeps_refused_deploys_faults_and_state_changes() {
    use crate::messages::Level;
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    v.open_project("blink");
    v.proj.create("broken", None);
    v.open_project("broken");
    *v.proj.current_text_mut().unwrap() = "PROGRAM broken\nx :=;\nEND_PROGRAM\n".into();
    v.deploy();
    let errors: Vec<String> = v
        .log
        .iter()
        .filter(|m| m.level == Level::Error)
        .map(|m| m.text.clone())
        .collect();
    assert!(
        errors.iter().any(|e| e.contains("Deploy of broken refused")),
        "{errors:?}"
    );
    assert!(v.log.errors() > 0, "{}", v.log.text());
    let before = v.log.len();
    let ctx = eframe::egui::Context::default();
    let input = eframe::egui::RawInput {
        time: Some(1.0),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| v.tick(ui.ctx()));
    out.textures_delta.clear();
    assert!(v.log.len() >= before, "watching never loses entries");
    // Stopping is reported once, not every frame.
    v.session.set_running(false);
    for k in 2..6 {
        let input = eframe::egui::RawInput {
            time: Some(f64::from(k)),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| v.tick(ui.ctx()));
        out.textures_delta.clear();
    }
    let stops = v.log.iter().filter(|m| m.text == "Stopped.").count();
    assert_eq!(
        stops,
        1,
        "{:?}",
        v.log.iter().map(|m| &m.text).collect::<Vec<_>>()
    );
}

/// Nick, 2026-11-01: "Use this code" makes a new, named file (a new
/// project for a PROGRAM), opens it, and asks first about unsaved edits.
#[test]
fn the_agents_answer_becomes_a_named_project_or_file_and_asks_about_edits() {
    use crate::playground_view::answer_name;
    assert_eq!(answer_name("PROGRAM Lamp_Test\nEND_PROGRAM"), "lamp_test");
    assert_eq!(
        answer_name("(* x *) FUNCTION_BLOCK Debounce VAR END_VAR END_FUNCTION_BLOCK"),
        "debounce"
    );
    assert_eq!(answer_name("x := 1;"), "agent");
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    v.open_project("blink");
    assert!(!v.proj.dirty());
    let code = "PROGRAM lamp_test\nVAR\n  lamp : BOOL;\nEND_VAR\nlamp := TRUE;\nEND_PROGRAM\n";
    v.take_code(code.into());
    // The conversation's first PROGRAM asks for its name (agent-iterations).
    assert_eq!(v.proj.open, "blink", "nothing lands before the name");
    v.confirm_program_name();
    assert_eq!(v.proj.open, "lamp_test", "a PROGRAM is a project of its own");
    assert_eq!(v.proj.current, "main.st");
    assert!(v.proj.current_text_mut().unwrap().contains("PROGRAM lamp_test"));
    assert!(!v.proj.dirty(), "saved");
    assert!(v.session.diags.is_empty(), "{:?}", v.session.diag_lines());
    // Again: the same project, the earlier one kept as v1.st.
    v.take_code(code.into());
    assert_eq!(v.proj.open, "lamp_test");
    assert!(v.proj.files.contains_key("v1.st"));
    // A block goes into the open project as a file.
    let fb = "FUNCTION_BLOCK debounce\nVAR_INPUT\n  x : BOOL;\nEND_VAR\nVAR_OUTPUT\n  q : BOOL;\nEND_VAR\nq := x;\nEND_FUNCTION_BLOCK\n";
    v.take_code(fb.into());
    assert_eq!(v.proj.open, "lamp_test");
    assert_eq!(v.proj.current, "debounce.st");
    // Unsaved edits ask first; "save, then open" keeps them.
    v.proj.open_file("main.st");
    v.proj.current_text_mut().unwrap().push_str("(* mine *)");
    assert!(v.proj.dirty());
    v.take_code(code.into());
    assert!(
        matches!(v.files_ui.confirm, Some(Act::UseAnswer { ref name, .. }) if name == "lamp_test"),
        "asked"
    );
    assert!(!v.proj.files.contains_key("v2.st"), "nothing landed yet");
}

/// A storage with a backup slot beside the main one, both readable after
/// the projects took them.
#[derive(Clone, Default)]
struct Backed {
    main: Rc<RefCell<Option<String>>>,
    backup: Rc<RefCell<Option<String>>>,
}

impl Storage for Backed {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.main.borrow().clone())
    }

    fn save(&mut self, text: &str) -> Result<(), String> {
        *self.main.borrow_mut() = Some(text.to_string());
        Ok(())
    }

    fn backup(&mut self, text: &str) -> Result<(), String> {
        *self.backup.borrow_mut() = Some(text.to_string());
        Ok(())
    }
}

/// 2026-11-08 review: what the browser stored in a format this page does
/// not read (a newer page's, or one bad top-level field) is not written
/// over by the first project opened. It is kept as a backup and left alone
/// until the person saves, and the same for a store whose projects broke a
/// rule and were left out.
#[test]
fn a_store_this_page_cannot_read_is_backed_up_and_left_alone_until_a_save() {
    let ok = "PROGRAM fine\nEND_PROGRAM\n";
    let newer = serde_json::json!({
        "format": "helmsman-projects 2",
        "open": "mine",
        "projects": { "mine": { "main.st": ok } },
    })
    .to_string();
    let partly = serde_json::json!({
        "format": "helmsman-projects 1",
        "open": "mine",
        "projects": {
            "mine": { "main.st": ok },
            "broken": { "main.st": ok, "../x.st": "y" },
        },
    })
    .to_string();
    for raw in [newer, partly, "{not json".to_string()] {
        let store = Backed::default();
        *store.main.borrow_mut() = Some(raw.clone());
        let mut s = SimProjects::load(Box::new(store.clone()));
        assert!(s.storage_problem.is_some(), "said: {raw}");
        s.open_project(&example_project(crate::playground::EXAMPLES[1].src).0);
        assert_eq!(
            store.main.borrow().as_deref(),
            Some(raw.as_str()),
            "opening a project writes nothing: {raw}"
        );
        assert_eq!(store.backup.borrow().as_deref(), Some(raw.as_str()), "backed up");
        // The person saves: now the store is written, the backup stays.
        s.create("fresh", None);
        let now = store.main.borrow().clone().unwrap();
        assert_ne!(now, raw);
        assert!(now.contains("\"fresh\""), "{now}");
        assert_eq!(
            store.backup.borrow().as_deref(),
            Some(raw.as_str()),
            "backup kept"
        );
    }
}

/// A project's revisions go with its name, and a deleted project's do not
/// come back under a new project of the same name.
#[test]
fn renaming_keeps_a_projects_history_and_deleting_drops_it() {
    let store = Shared::default();
    let mut s = SimProjects::load(Box::new(store.clone()));
    s.create("a", None);
    s.current_text_mut().unwrap().push_str("(* one *)\n");
    s.save();
    s.current_text_mut().unwrap().push_str("(* two *)\n");
    s.save();
    assert_eq!(s.revisions().len(), 2);
    s.rename("a", "b");
    assert_eq!(s.open, "b");
    assert_eq!(s.revisions().len(), 2, "the revisions went with it");
    assert!(!s.history.contains_key("a"));
    let again = SimProjects::load(Box::new(store.clone()));
    assert_eq!(
        again.history["b"].len(),
        2,
        "and survive the next persist and reload"
    );
    s.delete("b");
    assert!(!s.history.contains_key("b"), "gone with the project");
    s.create("b", None);
    s.save();
    assert_eq!(
        s.revisions().iter().map(|r| r.n).collect::<Vec<_>>(),
        [1],
        "a new project of that name starts its own history"
    );
}

/// The box refuses a file name that differs only by case (409) and an
/// import onto a name that is taken, offering Replace; so does the
/// simulation.
#[test]
fn files_follow_the_boxs_rules_for_case_and_for_imports_onto_a_taken_name() {
    let mut s = SimProjects::load(Box::new(Shared::default()));
    s.create("p", None);
    s.add_file("blocks.st", "(* blocks *)\n".into());
    s.rename_file("blocks.st", "MAIN.st");
    assert!(s.files.contains_key("blocks.st") && !s.files.contains_key("MAIN.st"));
    assert!(s.notice.as_ref().unwrap().1, "{:?}", s.notice);

    // The same name: refused and offered, not overwritten.
    let before = s.files.clone();
    s.upload("blocks.st", b"(* imported *)\n");
    assert_eq!(s.files, before, "nothing overwritten");
    let (msg, err) = s.notice.clone().unwrap();
    assert!(err && msg.contains("already has that file"), "{msg}");
    assert!(s.pending_file.is_some());
    s.replace();
    assert_eq!(s.files["blocks.st"], "(* imported *)\n");
    assert!(s.pending_file.is_none());

    // A name that differs only by case is refused and not offered.
    s.upload("BLOCKS.st", b"(* other *)\n");
    assert!(!s.files.contains_key("BLOCKS.st"));
    assert!(s.pending_file.is_none());
    assert!(s.notice.as_ref().unwrap().1);
}

/// 2026-11-10 (card `project-unknown-files`): a stored project whose
/// `diagram.layout` does not read, or that holds a file this page has no use
/// for (a newer release's), is not dropped on load, and neither is a
/// revision with either. Only a save or an upload refuses a bad layout.
#[test]
fn a_stored_project_and_its_history_survive_a_layout_that_does_not_read_and_an_unknown_file() {
    let ok = "PROGRAM fine\nEND_PROGRAM\n";
    let files = serde_json::json!({
        "main.st": ok,
        "diagram.layout": "helmsman-layout 9\nwho knows\n",
        "pump-curves.json": "{\r\n  \"curve\": [0, 1]\r\n}\r\n",
    });
    let rev = |n: u32| {
        serde_json::json!({
            "n": n, "at_ms": 1, "by": "you", "what": "saved", "page": null, "files": files,
        })
    };
    let raw = serde_json::json!({
        "format": "helmsman-projects 1",
        "open": "mine",
        "projects": { "mine": files },
        "history": { "mine": [rev(1), rev(2)] },
    })
    .to_string();
    let store = Backed::default();
    *store.main.borrow_mut() = Some(raw);
    let s = SimProjects::load(Box::new(store.clone()));
    assert!(s.storage_problem.is_none(), "{:?}", s.storage_problem);
    assert!(store.backup.borrow().is_none(), "nothing was left out");
    let kept = s.saved.get("mine").expect("the project is kept");
    assert_eq!(
        kept.get("pump-curves.json"),
        Some("{\r\n  \"curve\": [0, 1]\r\n}\r\n")
    );
    assert_eq!(kept.get("diagram.layout"), Some("helmsman-layout 9\nwho knows\n"));
    assert_eq!(s.history["mine"].len(), 2, "both revisions kept");

    // A name that is not safe is still left out, as before.
    let unsafe_name = serde_json::json!({
        "format": "helmsman-projects 1",
        "projects": { "mine": { "main.st": ok, "../x": "y" } },
    })
    .to_string();
    let store = Backed::default();
    *store.main.borrow_mut() = Some(unsafe_name);
    let s = SimProjects::load(Box::new(store));
    assert!(s.storage_problem.is_some() && !s.saved.contains_key("mine"));
}

// ---- Structured Text is formatted on Save and on Deploy (Nick, 2026-11-11) ----

/// A valid program in no particular layout: lower-case keywords, whole
/// sections on one line, no final line end.
const MESSY: &str = "PROGRAM lamp\nVAR_INPUT start : BOOL; END_VAR\nVAR_OUTPUT lamp : BOOL; END_VAR\nif start then lamp := TRUE; else lamp := FALSE; end_if;\nEND_PROGRAM";

/// A program in a layout of its own, which a save must not touch unless
/// its file was edited.
const OTHER: &str = "PROGRAM other\nVAR x : INT; END_VAR\nx := 1;\nEND_PROGRAM\n";

/// A project `name` saved as it is given, with no formatting (`save_as`
/// does none), so what a test calls untouched is untouched.
fn seeded(name: &str, files: &[(&str, &str)]) -> SimProjects {
    let mut p = SimProjects::load(Box::new(Shared::default()));
    p.create(name, None);
    p.files.clear();
    for (n, t) in files {
        p.files.insert((*n).to_string(), (*t).to_string());
    }
    p.save_as("seeded", None);
    assert!(!p.dirty(), "{:?}", p.notice);
    p
}

/// Nick, 2026-11-11: Save puts an edited `.st` file in the one layout. A
/// `.st` file with no edits and a file that is not Structured Text
/// (io.map, edited or not) are kept byte for byte, and saving again
/// changes nothing.
#[test]
fn save_formats_an_edited_st_file_and_leaves_the_others_byte_for_byte() {
    let map = "in   start   bool   box   di:0\n";
    let mut p = seeded(
        "fmt",
        &[
            ("main.st", OTHER),
            ("other.st", OTHER),
            ("io.map", "in start bool box di:0\n"),
        ],
    );
    // main.st and io.map are edited; other.st is not touched.
    p.files.insert("main.st".into(), MESSY.into());
    p.files.insert("io.map".into(), map.into());
    let tidy = helmsman_iec::tidy::format(MESSY);
    assert_ne!(tidy, MESSY, "the fixture needs formatting");
    assert!(tidy.contains("IF start THEN"), "keywords in capitals: {tidy}");

    p.save();
    assert!(!p.dirty(), "{:?}", p.notice);
    let stored = |p: &SimProjects, f: &str| p.saved["fmt"].0[f].clone();
    assert_eq!(stored(&p, "main.st"), tidy, "the edited file is stored formatted");
    assert_eq!(p.files["main.st"], tidy, "and the editor shows what was stored");
    assert_eq!(
        stored(&p, "io.map"),
        map,
        "an edited io.map is not Structured Text"
    );
    assert_eq!(stored(&p, "other.st"), OTHER, "untouched, so not rewritten");

    // Saving again: nothing is edited, nothing changes.
    let before = p.saved["fmt"].0.clone();
    assert_eq!(p.format(), 0);
    p.save();
    assert_eq!(p.saved["fmt"].0, before);
    assert_eq!(p.files, before);
}

/// Nick, 2026-11-11: a file that does not compile is still saved: laid
/// out as far as it goes, and every character that is not white space
/// (code and comments) survives, keywords apart from their capitals.
#[test]
fn a_file_that_does_not_compile_is_still_saved_with_everything_in_it() {
    let broken = "(* keep me *)\nPROGRAM p\nVAR x : INT; END_VAR\nIF x > 1 THEN x := 2;\n(* and me *) x := x +;\nEND_PROGRAM";
    let mut p = seeded("broken", &[("main.st", OTHER)]);
    p.files.insert("main.st".into(), broken.into());
    p.save();
    assert!(!p.dirty(), "{:?}", p.notice);
    let stored = p.saved["broken"].0["main.st"].clone();
    let bare = |t: &str| {
        t.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_lowercase()
    };
    assert_eq!(bare(&stored), bare(broken), "nothing lost: {stored}");
    assert_ne!(stored, broken, "and its layout was tidied: {stored}");
    assert!(stored.ends_with('\n'), "{stored:?}");
    assert_eq!(p.files["main.st"], stored);
}

/// Nick, 2026-11-11: Deploy in the page formats the edited file first, so
/// the program that runs is the formatted text.
#[test]
fn deploy_in_the_page_formats_the_edited_file_and_runs_the_formatted_text() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    v.proj.create("run", None);
    v.open_project("run");
    v.proj.open_file("main.st");
    *v.proj.current_text_mut().unwrap() = MESSY.into();
    let tidy = helmsman_iec::tidy::format(MESSY);
    v.deploy();
    assert!(v.session.running, "{:?}", v.notice);
    assert_eq!(v.proj.files["main.st"], tidy, "the file is the formatted text");
    assert_eq!(
        v.session.build.as_ref().expect("a program").src,
        tidy,
        "and that is what was built and runs"
    );
    assert_eq!(v.session.src, tidy, "the editor's source follows");
    // The edits stay edits until Save: Deploy does not save.
    assert!(v.proj.dirty());
}

/// A described change of `main.st` to `text`, as the checks hand it over.
fn described(v: &PlaygroundView, text: &str) -> crate::instruct::Apply {
    crate::instruct::Apply {
        project: v.proj.open.clone(),
        scope: crate::scope::Scope::File("main.st".into()),
        file: "main.st".into(),
        text: text.into(),
        tests: Vec::new(),
        warnings: Vec::new(),
        record: String::new(),
        status: String::new(),
        why: None,
        instruction: "add outputs".into(),
    }
}

/// `MAIN` with `more` extra BOOL outputs.
fn main_with(more: &[&str]) -> String {
    let mut text = MAIN.to_string();
    for n in more.iter().rev() {
        text = text.replace("  lamp : BOOL;\n", &format!("  lamp : BOOL;\n  {n} : BOOL;\n"));
    }
    text
}

/// Nick, 2026-11-23: what a described change adds to the program joins the
/// trend at the bottom, popping; a change that adds nothing pins nothing;
/// at the cap the oldest pin nobody chose makes room and the engineer's own
/// stay.
#[test]
fn a_described_change_pins_what_it_added_at_the_bottom_and_the_engineers_pins_stay() {
    let mut v = PlaygroundView::with_storage(Box::new(Shared::default()));
    two_files(&mut v);
    // The first pins, as a program that opens takes them (nobody chose them).
    v.session.trend.signals = vec!["LAMP".into(), "START".into(), "STOP".into()];
    v.session.trend.auto = v.session.trend.signals.clone();
    // The engineer pins STOP herself: it is hers from now on.
    v.session.trend.toggle("STOP");
    v.session.trend.toggle("STOP");
    // A change that adds nothing pins nothing and pops nothing.
    let same = described(&v, MAIN);
    v.write_for_test(same);
    assert_eq!(v.session.trend.signals, ["LAMP", "START", "STOP"]);
    assert!(!v.session.trend.flashes.tick(1.0), "nothing pops");
    // Two outputs: at the bottom, each popping from the first frame.
    let two = described(&v, &main_with(&["fan", "horn"]));
    v.write_for_test(two);
    assert_eq!(v.session.trend.signals, ["LAMP", "START", "STOP", "FAN", "HORN"]);
    assert!(v.session.trend.flashes.tick(10.0));
    assert!(v.session.trend.flashes.strength("FAN", 10.0) > 0.9);
    assert!(!v.session.trend.flashes.tick(11.6), "settled");
    // Three more: the cap is six; LAMP (nobody chose it) makes room,
    // STOP stays.
    let more = described(&v, &main_with(&["fan", "horn", "a", "b", "c"]));
    v.write_for_test(more);
    let s = &v.session.trend.signals;
    assert_eq!(s.len(), crate::playground::TREND_SIGNALS);
    assert!(s.contains(&"STOP".to_string()), "the engineer's pin stays: {s:?}");
    assert!(
        !s.contains(&"LAMP".to_string()),
        "the oldest automatic one went: {s:?}"
    );
    assert_eq!(
        s.last().map(String::as_str),
        Some("C"),
        "the newest at the bottom"
    );
}

// The tank (`crate::front`): once the front door's machine, a built-in
// example since the front door went (Nick, 2026-11-27). Its proofs are
// green and have teeth (in the editor: ui_tests/tank_example.rs).

#[test]
fn the_tank_example_proves_each_requirement_in_words() {
    use crate::front::{MAIN, TESTS, prove};
    use crate::requirements::State;
    let rows = prove(MAIN);
    assert_eq!(rows.len(), TESTS.len());
    for (r, (file, _)) in rows.iter().zip(TESTS) {
        assert_eq!(r.file, file, "in the order shown");
        assert_eq!(r.state, State::Passed, "{}: {}", r.file, r.why);
        assert!(
            !r.requirement.is_empty() && !r.requirement.starts_with("test_"),
            "{}: a requirement in words, not a file name: {:?}",
            r.file,
            r.requirement
        );
    }
}

/// The proofs are not decoration: a program without the fill timer and
/// the cross-check passes the normal run and fails the fault proofs.
#[test]
fn the_tank_proofs_catch_a_program_without_the_safeguards() {
    use crate::front::prove;
    use crate::requirements::State;
    let naive = "PROGRAM tank
VAR_INPUT
  level_low  : BOOL;
  level_high : BOOL;
  level      : REAL;
  reset      : BOOL;
END_VAR
VAR_OUTPUT
  fill      : BOOL;
  alarm     : BOOL;
  level_pct : REAL;
END_VAR
IF level_low THEN
  fill := TRUE;
ELSIF level_high THEN
  fill := FALSE;
END_IF;
END_PROGRAM
";
    let rows = prove(naive);
    let state = |file: &str| {
        rows.iter()
            .find(|r| r.file == file)
            .unwrap_or_else(|| panic!("no proof {file}: {rows:?}"))
            .state
    };
    assert_eq!(state("test_fills_and_stops.st"), State::Passed);
    assert_eq!(state("test_high_switch_fails.st"), State::Failed);
    assert_eq!(state("test_both_switches_on.st"), State::Failed);
    assert_eq!(state("test_alarm_needs_reset.st"), State::Failed);
}

/// The request the tank's program was recorded from (the ignored
/// `front_door_recording`) names every I/O point, and the program uses the
/// names it was given.
#[test]
fn the_tank_program_uses_the_names_its_request_gave() {
    use crate::front::{ASKED, IO, MAIN, instruction};
    let asked = instruction();
    for line in ASKED {
        assert!(asked.contains(line), "{line}");
    }
    for (name, _) in IO {
        assert!(asked.contains(name), "{name}");
        assert!(
            MAIN.to_ascii_lowercase().contains(name),
            "the program uses the name it was given: {name}"
        );
    }
}

// The io.map the page writes for a project that has none (TODO.md card
// `starter-io-map-loads`): an example made on a box, and a project the
// page wires a device into. Every one must load on a box: the box's own
// parser and checks, its startup load, and the build a deploy runs;
// and a project the page makes from a program must run there with
// nothing wired (`a_box_runs`, further down).

/// Why a box would not load `map`, if it would not: it must parse,
/// validate and load as the box loads one at startup.
fn box_refuses(map: &str) -> Option<String> {
    let file = match helmsman_io::text::parse(map) {
        Ok(f) => f,
        Err(e) => return Some(format!("a box cannot parse it: {e:?}\n{map}")),
    };
    if let Err(e) = file.map.validate() {
        return Some(format!("a box refuses it: {e:?}\n{map}"));
    }
    helmsman_plc::layout::Layout::build(Some(map), None)
        .err()
        .map(|e| format!("a box does not load it: {e:?}\n{map}"))
}

/// Why a box would not take the project the page makes of program `src`
/// in `file` (the program and the map the page writes for it), if it
/// would not: the map must load, and the project build as a deploy
/// builds it.
fn box_refuses_project(name: &str, file: &str, src: &str) -> Option<String> {
    use helmsman_plc::project::build::{Shape, build};
    use helmsman_plc::spec::Defaults;
    let map = crate::sim_projects::example_io_map(src);
    if let Some(why) = box_refuses(&map) {
        return Some(why);
    }
    let files = Files(BTreeMap::from([
        (file.to_string(), src.to_string()),
        (helmsman_project::IO_MAP.to_string(), map.clone()),
    ]));
    let shape = Shape {
        defaults: Defaults {
            period: std::time::Duration::from_millis(10),
            i: helmsman_plc::Window::new(0, 0),
            q: helmsman_plc::Window::new(0, 0),
            m: 256,
        },
        i_len: 32,
        q_len: 32,
    };
    build(name, &files, None, &shape)
        .err()
        .map(|d| format!("{name} does not build on a box: {d:?}\n{src}\n{map}"))
}

fn a_box_loads(map: &str) {
    if let Some(why) = box_refuses(map) {
        panic!("{why}");
    }
}

fn a_box_builds(name: &str, file: &str, src: &str) {
    if let Some(why) = box_refuses_project(name, file, src) {
        panic!("{why}");
    }
}

#[test]
fn every_example_io_map_loads_on_a_box() {
    for e in &crate::playground::EXAMPLES {
        let map = crate::sim_projects::example_io_map(e.src);
        a_box_loads(&map);
    }
}

/// "Make on a box" from an example sends its program and this map: the
/// box builds it.
#[test]
fn every_example_made_on_a_box_builds_there() {
    for e in &crate::playground::EXAMPLES {
        let (name, file) = example_project(e.src);
        a_box_builds(&name, &file, e.src);
    }
}

/// The tank (a REAL input) gets the page's map when a device is wired
/// into a copy of it.
#[test]
fn the_tank_gets_an_io_map_a_box_loads_and_builds() {
    a_box_builds(crate::front::PROJECT, "main.st", crate::front::MAIN);
}

#[test]
fn a_program_with_numeric_inputs_gets_an_io_map_a_box_loads() {
    let mixed = "PROGRAM main\nVAR_INPUT\n  Go : BOOL;\n  Count : INT;\n  Level : REAL;\nEND_VAR\nVAR_OUTPUT\n  Lamp : BOOL;\n  Total : INT;\nEND_VAR\nTotal := Count;\nLamp := Go;\nEND_PROGRAM\n";
    a_box_builds("main", "main.st", mixed);
    a_box_runs(&[mixed]);
}

#[test]
fn a_program_with_only_a_numeric_input_gets_an_io_map_a_box_loads() {
    let only = "PROGRAM main\nVAR_INPUT\n  SetPoint : INT;\nEND_VAR\nEND_PROGRAM\n";
    a_box_builds("main", "main.st", only);
    a_box_runs(&[only]);
}

#[test]
fn a_program_with_only_a_real_input_gets_an_io_map_a_box_loads() {
    let only = "PROGRAM main\nVAR_INPUT\n  Temp : REAL;\nEND_VAR\nVAR_OUTPUT\n  Hot : BOOL;\nEND_VAR\nHot := Temp > 50.0;\nEND_PROGRAM\n";
    a_box_builds("main", "main.st", only);
    a_box_runs(&[only]);
}

#[test]
fn the_empty_starter_gets_an_io_map_a_box_loads() {
    a_box_builds("main", "main.st", crate::sim_projects::STARTER);
    a_box_runs(&[crate::sim_projects::STARTER]);
}

/// Long port names, of either kind and either side: a program may give
/// its ports names longer than a screen tile's id.
#[test]
fn a_program_with_long_port_names_gets_an_io_map_a_box_loads() {
    let mut srcs = Vec::new();
    for len in [32, 33, 61] {
        let n = |c: char| format!("{c}{}", "x".repeat(len - 1));
        let (bi, ni, bo, no) = (n('a'), n('b'), n('c'), n('d'));
        let src = format!(
            "PROGRAM main
VAR_INPUT
  {bi} : BOOL;
  {ni} : INT;
END_VAR
VAR_OUTPUT
  {bo} : BOOL;
  {no} : INT;
END_VAR
{bo} := {bi};
{no} := {ni};
END_PROGRAM
"
        );
        a_box_builds("main", "main.st", &src);
        srcs.push(src);
    }
    a_box_runs(&srcs.iter().map(String::as_str).collect::<Vec<_>>());
}

/// Port names a map line also uses as words, and odd names a program may
/// give its ports.
#[test]
fn a_program_whose_port_names_are_map_words_gets_an_io_map_a_box_loads() {
    let long = format!("a{}", "_9".repeat(30));
    let src = format!(
        "PROGRAM main
VAR_INPUT
  box : BOOL;
  screen : INT;
  safe : BOOL;
  _under_ : BOOL;
  {long} : DINT;
  int : BOOL;
END_VAR
VAR_OUTPUT
  out : BOOL;
  device : INT;
  sim : BOOL;
  bool_ : REAL;
END_VAR
out := box AND safe AND _under_ AND int;
device := screen;
sim := {long} > 0;
bool_ := 1.0;
END_PROGRAM
"
    );
    a_box_builds("main", "main.st", &src);
    a_box_runs(&[&src]);
}

/// More BOOL ports than a box has channels of its own, and as many
/// numbers.
#[test]
fn a_program_with_many_inputs_and_outputs_gets_an_io_map_a_box_loads() {
    use std::fmt::Write as _;
    let mut src = String::from("PROGRAM main\nVAR_INPUT\n");
    for i in 0..40 {
        let _ = writeln!(src, "  in{i} : BOOL;\n  n{i} : INT;");
    }
    src.push_str("END_VAR\nVAR_OUTPUT\n");
    for i in 0..40 {
        let _ = writeln!(src, "  q{i} : BOOL;\n  v{i} : INT;");
    }
    src.push_str("END_VAR\n");
    for i in 0..40 {
        let _ = writeln!(src, "q{i} := in{i};\nv{i} := n{i};");
    }
    src.push_str("END_PROGRAM\n");
    a_box_builds("main", "main.st", &src);
    a_box_runs(&[&src]);
}

/// Every elementary type, on either side.
#[test]
fn a_program_with_ports_of_every_type_gets_an_io_map_a_box_loads() {
    use std::fmt::Write as _;
    let tys = [
        "BOOL", "SINT", "INT", "DINT", "LINT", "USINT", "UINT", "UDINT", "ULINT", "BYTE", "WORD", "DWORD",
        "LWORD", "REAL", "LREAL", "TIME",
    ];
    let mut src = String::from("PROGRAM main\nVAR_INPUT\n");
    for (i, t) in tys.iter().enumerate() {
        let _ = writeln!(src, "  i{i} : {t};");
    }
    src.push_str("END_VAR\nVAR_OUTPUT\n");
    for (i, t) in tys.iter().enumerate() {
        let _ = writeln!(src, "  o{i} : {t};");
    }
    src.push_str("END_VAR\n");
    for i in 0..tys.len() {
        let _ = writeln!(src, "o{i} := i{i};");
    }
    src.push_str("END_PROGRAM\n");
    a_box_builds("main", "main.st", &src);
}

/// What is not a program at all still gets a map a box loads.
#[test]
fn text_that_is_no_program_gets_an_io_map_a_box_loads() {
    for src in [
        "",
        "\n\n",
        "PROGRAM",
        "PROGRAM main\nVAR_INPUT\n  x : INT\n",
        "VAR_INPUT\n  x : BOOL;\nEND_VAR\n",
        "PROGRAM main\nVAR_INPUT\n  x : BOOL; # y : INT;\nEND_VAR\nEND_PROGRAM\n",
        "\u{0}\u{1b}[31m in x int screen x",
    ] {
        a_box_loads(&crate::sim_projects::example_io_map(src));
    }
}

/// For any set of ports, BOOL or a number, in or out, short names or long
/// ones that share their first 32 characters (or more): the page's map
/// loads, the project builds on a box, and no two outputs share a screen
/// tile. The same cases every run.
#[test]
fn any_program_gets_an_io_map_a_box_loads_and_builds() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};
    let config = Config {
        cases: 128,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    // Names a program can declare: a short one, or one on a shared long
    // stem cut anywhere around 32 characters, digits at the end included.
    let name = prop_oneof!["[a-d][a-d0-9]{0,8}", "a{29}[a-d0-9]{0,10}", "a{31}[0-9]{1,3}",];
    let port = (
        any::<bool>(),
        prop::sample::select(vec!["BOOL", "INT", "DINT", "REAL", "WORD", "TIME"]),
        name,
    );
    let ran = runner.run(&prop::collection::vec(port, 0..24), |ports| {
        let (mut ins, mut outs) = (String::new(), String::new());
        let mut seen = std::collections::BTreeSet::new();
        for (input, ty, name) in &ports {
            if !seen.insert(name.clone()) {
                continue;
            }
            let line = format!("  {name} : {ty};\n");
            if *input {
                ins.push_str(&line);
            } else {
                outs.push_str(&line);
            }
        }
        let src = format!("PROGRAM main\nVAR_INPUT\n{ins}END_VAR\nVAR_OUTPUT\n{outs}END_VAR\nEND_PROGRAM\n");
        if let Some(why) = box_refuses_project("main", "main.st", &src) {
            return Err(TestCaseError::fail(why));
        }
        let map = crate::sim_projects::example_io_map(&src);
        let tiles = screen_tiles(&map);
        if tiles.iter().collect::<std::collections::BTreeSet<_>>().len() != tiles.len() {
            return Err(TestCaseError::fail(format!(
                "two outputs on one tile:\n{src}\n{map}"
            )));
        }
        Ok(())
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
}

/// The screen tile of each output of `map`, in map order.
fn screen_tiles(map: &str) -> Vec<String> {
    let file = helmsman_io::text::parse(map).unwrap_or_else(|e| panic!("{e:?}\n{map}"));
    file.map
        .signals
        .iter()
        .filter_map(|s| match &s.binding {
            helmsman_io::Binding::Screen { tile } => Some(tile.clone()),
            _ => None,
        })
        .collect()
}

/// A program of INT outputs named `names`, in that order.
fn number_outputs(names: &[String]) -> String {
    use std::fmt::Write as _;
    let mut src = String::from("PROGRAM main\nVAR_OUTPUT\n");
    for n in names {
        let _ = writeln!(src, "  {n} : INT;");
    }
    src.push_str("END_VAR\n");
    for (i, n) in names.iter().enumerate() {
        let _ = writeln!(src, "{n} := {i};");
    }
    src.push_str("END_PROGRAM\n");
    src
}

/// `names`' program builds on a box, and each output has its own tile.
/// A box loads a map with two outputs on one tile without a word (checked
/// 2026-12-02), so a shared tile would not fail the build: the engineer
/// would see one tile showing whichever output wrote last. Hence the
/// tiles are compared here and not left to the box.
fn each_output_gets_its_own_tile(names: &[String]) -> Vec<String> {
    let src = number_outputs(names);
    a_box_builds("main", "main.st", &src);
    let map = crate::sim_projects::example_io_map(&src);
    let tiles = screen_tiles(&map);
    assert_eq!(tiles.len(), names.len(), "a tile per number output:\n{map}");
    let distinct: std::collections::BTreeSet<&String> = tiles.iter().collect();
    assert_eq!(distinct.len(), tiles.len(), "two outputs on one tile:\n{map}");
    tiles
}

/// Two and three number outputs whose names agree in their first 32
/// characters (and past them) each get a tile of their own.
#[test]
fn number_outputs_that_share_their_first_32_characters_each_get_a_tile() {
    let stem = "s".repeat(32);
    for k in [2, 3] {
        let names: Vec<String> = ["a", "b", "c"][..k]
            .iter()
            .map(|t| format!("{stem}{t}"))
            .collect();
        each_output_gets_its_own_tile(&names);
        let names: Vec<String> = ["x1", "x2", "x3"][..k]
            .iter()
            .map(|t| format!("{stem}{}{t}", "y".repeat(20)))
            .collect();
        each_output_gets_its_own_tile(&names);
    }
}

/// A long name beside a short output whose name is the long one's first
/// 32 characters, in either order, and beside the names a clash might be
/// numbered to.
#[test]
fn a_long_output_name_beside_the_name_it_cuts_to_each_get_a_tile() {
    let short = "t".repeat(32);
    let long = format!("{short}z");
    each_output_gets_its_own_tile(&[short.clone(), long.clone()]);
    each_output_gets_its_own_tile(&[long.clone(), short.clone()]);
    let stem31 = "t".repeat(31);
    let mut crowded: Vec<String> = (0..=9).map(|d| format!("{stem31}{d}")).collect();
    crowded.extend([long, format!("{short}zz"), short]);
    each_output_gets_its_own_tile(&crowded);
}

/// 32 characters is a tile id as it is: the screen shows the name. 33
/// still loads, on a tile of its own.
#[test]
fn a_number_output_of_32_characters_keeps_its_name_as_its_tile() {
    let n32 = format!("m{}", "n".repeat(31));
    let tiles = each_output_gets_its_own_tile(std::slice::from_ref(&n32));
    assert_eq!(tiles, std::slice::from_ref(&n32));
    let n33 = format!("{n32}o");
    each_output_gets_its_own_tile(&[n33]);
}

/// Order does not matter: a 32-character output keeps its own name as its
/// tile when a longer name with the same first 32 characters comes first.
#[test]
fn a_32_character_output_keeps_its_name_as_its_tile_after_a_longer_one() {
    let short = "k".repeat(32);
    let long = format!("{short}x");
    for names in [[long.clone(), short.clone()], [short.clone(), long.clone()]] {
        let map = crate::sim_projects::example_io_map(&number_outputs(&names));
        assert_eq!(
            tile_of(&map).get(&short).map(String::as_str),
            Some(short.as_str()),
            "{names:?}:\n{map}"
        );
    }
}

/// Each output of `map` with a screen tile: its name, and its tile.
fn tile_of(map: &str) -> BTreeMap<String, String> {
    let file = helmsman_io::text::parse(map).unwrap_or_else(|e| panic!("{e:?}\n{map}"));
    file.map
        .signals
        .iter()
        .filter_map(|s| match &s.binding {
            helmsman_io::Binding::Screen { tile } => Some((s.name.clone(), tile.clone())),
            _ => None,
        })
        .collect()
}

// A box given the project the page makes runs it with nothing wired, as
// the map's opening comment promises. Building is not enough: a box binds
// the program's ports to the map's signals only when it starts the
// project. So the page makes the project on a box (its program and the
// io.map the page writes for it), deploys it from the page, and the box's
// module must be scanning. What the engineer would read when it does not
// is the failure.
//
// Seen on a box (2026-12-02), deploying hand-written maps: every port of
// the program needs a signal, an output too ("no signal of that name");
// BOOL rides a bool signal, the integer and bit-string kinds an int one,
// REAL and LREAL a real one; TIME rides none, and ULINT and LWORD ride an
// int only as an input. So no map runs a program with a TIME port or a
// ULINT or LWORD output, and those are left out of the run checks here.

/// A page signed in as an engineer, on a box of its own.
struct OnABox {
    b: crate::box_projects_tests::Bench,
    jar: crate::box_projects_tests::Jar,
    v: crate::box_view::BoxView,
    made: usize,
}

impl OnABox {
    fn new() -> Self {
        use crate::box_projects_tests::{ALICE, Bench, Jar, page};
        let b = Bench::build(true);
        let jar = Jar::default();
        let v = page(&b, &jar, Some(("alice", ALICE)));
        Self { b, jar, v, made: 0 }
    }

    /// Makes a project of `src` and the map the page writes for it on the
    /// box, deploys it from the page, and waits until the module of this
    /// deploy is seen scanning. What the engineer sees, if it does not run.
    ///
    /// Several sources on one box share a program name, a swap keeps the
    /// module's scan count (observed 2026-12-02), and the box's view lags
    /// a deploy by a tick, so "a module of that name running with scans"
    /// could be the previous project. The module must carry this deploy's
    /// snapshot (the one the page's answer names, or failing that one not
    /// running before it) and its scan count must move while it does.
    fn runs(&mut self, src: &str) -> Result<(), String> {
        use crate::box_projects::Deploy;
        use crate::box_projects_tests::{make, settle};
        self.made += 1;
        let name = format!("run-{}", self.made);
        let map = crate::sim_projects::example_io_map(src);
        let module = program_name(src);
        let before: Vec<String> = self.modules(&module).into_iter().map(|(o, _)| o).collect();
        let p = &mut self.v.projects;
        make(
            &self.b,
            &self.jar,
            p,
            &name,
            &[("main.st", src), ("io.map", &map)],
        );
        p.deploy();
        settle(&self.b, &self.jar, p);
        let Deploy::Done(said) = &p.deploy else {
            return Err(format!(
                "the box did not run it: {:?} {:?}\n{src}\n{map}",
                p.deploy, p.diags
            ));
        };
        let said = said.clone();
        let snapshot = said
            .split("snapshot ")
            .nth(1)
            .map(|s| s.chars().take_while(char::is_ascii_hexdigit).collect::<String>())
            .filter(|s| !s.is_empty());
        let ours = |origin: &str| match &snapshot {
            Some(id) => origin
                .strip_prefix("snapshot ")
                .is_some_and(|o| o.starts_with(id.as_str())),
            None => !before.iter().any(|b| b == origin),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut first: Option<u64> = None;
        loop {
            for (origin, scans) in self.modules(&module) {
                if !ours(&origin) {
                    continue;
                }
                match first {
                    Some(f) if scans > f => return Ok(()),
                    None => first = Some(scans),
                    _ => {}
                }
            }
            if std::time::Instant::now() > deadline {
                return Err(format!(
                    "timed out: deployed ({said}), but module {module} of this deploy was not \
                     seen scanning (first scan count seen: {first:?})\n{src}\n{map}"
                ));
            }
        }
    }

    /// The running modules named `module` on the box now: each one's
    /// origin and scan count.
    fn modules(&self, module: &str) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for (_, data) in self.b.events("/api/events", 1) {
            let j: serde_json::Value = serde_json::from_str(&data).unwrap_or_default();
            for m in j["modules"].as_array().into_iter().flatten() {
                if m["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(module))
                    && m["status"]["state"] == "running"
                {
                    out.push((
                        m["origin"].as_str().unwrap_or_default().to_string(),
                        m["stats"]["scans"].as_u64().unwrap_or(0),
                    ));
                }
            }
        }
        out
    }
}

/// The PROGRAM's name in `src`: the module a box runs it as.
fn program_name(src: &str) -> String {
    src.split_whitespace()
        .skip_while(|w| !w.eq_ignore_ascii_case("PROGRAM"))
        .nth(1)
        .unwrap_or_else(|| panic!("no PROGRAM in\n{src}"))
        .to_string()
}

/// Each of `srcs` runs on one box, deployed in turn; every one that does
/// not is reported, not just the first.
fn a_box_runs(srcs: &[&str]) {
    let mut on = OnABox::new();
    let refused: Vec<String> = srcs.iter().filter_map(|s| on.runs(s).err()).collect();
    assert!(
        refused.is_empty(),
        "{} of {} do not run:\n\n{}",
        refused.len(),
        srcs.len(),
        refused.join("\n\n")
    );
}

/// The tank: a REAL input (the level) and a REAL output (its percentage).
#[test]
fn the_tank_runs_on_a_box_with_nothing_wired() {
    a_box_runs(&[crate::front::MAIN]);
}

/// The integer and bit-string kinds, and REAL and LREAL.
const NUMBER_KINDS: [&str; 14] = [
    "SINT", "INT", "DINT", "LINT", "USINT", "UINT", "UDINT", "ULINT", "BYTE", "WORD", "DWORD", "LWORD",
    "REAL", "LREAL",
];

/// A number input of each kind, alone in its program.
#[test]
fn a_number_input_of_each_kind_runs_on_a_box_with_nothing_wired() {
    let srcs: Vec<String> = NUMBER_KINDS
        .iter()
        .map(|k| format!("PROGRAM in_{k}\nVAR_INPUT\n  v : {k};\nEND_VAR\nEND_PROGRAM\n"))
        .collect();
    a_box_runs(&srcs.iter().map(String::as_str).collect::<Vec<_>>());
}

/// A number output of each kind a box carries (all but ULINT and LWORD),
/// REAL and LREAL among them: it runs, and is on the screen, a tile of
/// its own.
#[test]
fn a_number_output_of_each_kind_runs_on_a_box_and_has_a_tile() {
    let srcs: Vec<String> = NUMBER_KINDS
        .iter()
        .filter(|k| !matches!(**k, "ULINT" | "LWORD"))
        .map(|k| format!("PROGRAM out_{k}\nVAR_OUTPUT\n  v : {k};\nEND_VAR\nEND_PROGRAM\n"))
        .collect();
    for src in &srcs {
        let map = crate::sim_projects::example_io_map(src);
        assert_eq!(screen_tiles(&map).len(), 1, "on the screen:\n{src}\n{map}");
    }
    a_box_runs(&srcs.iter().map(String::as_str).collect::<Vec<_>>());
}

/// For any set of ports a box can carry, in or out, short names or long
/// ones sharing their first 32 characters: the project the page makes runs
/// on a box with nothing wired, and no two outputs share a tile. One box,
/// one deploy per case; the same cases every run.
#[test]
fn any_program_runs_on_a_box_with_nothing_wired() {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};
    let config = Config {
        cases: 32,
        max_shrink_iters: 32,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let mut kinds = vec!["BOOL"];
    kinds.extend(NUMBER_KINDS);
    let name = prop_oneof!["[a-d][a-d0-9]{0,8}", "a{29}[a-d0-9]{0,10}", "a{31}[0-9]{1,3}",];
    let port = (any::<bool>(), prop::sample::select(kinds), name);
    let on = RefCell::new(OnABox::new());
    let case = std::cell::Cell::new(0);
    let ran = runner.run(&prop::collection::vec(port, 0..16), |ports| {
        let (mut ins, mut outs) = (String::new(), String::new());
        let mut seen = std::collections::BTreeSet::new();
        for (input, ty, name) in &ports {
            // No map carries a ULINT or LWORD output (see above).
            let input = *input || matches!(*ty, "ULINT" | "LWORD");
            if !seen.insert(name.clone()) {
                continue;
            }
            let line = format!("  {name} : {ty};\n");
            if input {
                ins.push_str(&line);
            } else {
                outs.push_str(&line);
            }
        }
        case.set(case.get() + 1);
        let src = format!(
            "PROGRAM r{}\nVAR_INPUT\n{ins}END_VAR\nVAR_OUTPUT\n{outs}END_VAR\nEND_PROGRAM\n",
            case.get()
        );
        on.borrow_mut().runs(&src).map_err(TestCaseError::fail)?;
        let map = crate::sim_projects::example_io_map(&src);
        let tiles = screen_tiles(&map);
        if tiles.iter().collect::<std::collections::BTreeSet<_>>().len() != tiles.len() {
            return Err(TestCaseError::fail(format!(
                "two outputs on one tile:\n{src}\n{map}"
            )));
        }
        Ok(())
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
}

/// The types a program port can be declared with that a box builds, each
/// way round: on/off, every number kind, and the time and text kinds.
const PORT_KINDS: [&str; 20] = [
    "BOOL", "SINT", "INT", "DINT", "LINT", "USINT", "UINT", "UDINT", "ULINT", "BYTE", "WORD", "DWORD",
    "LWORD", "REAL", "LREAL", "TIME", "DATE", "TOD", "DT", "STRING",
];

/// Whether `map` tells the engineer in a comment that the program will
/// not start on a box because of port `port`.
fn says_it_will_not_start(map: &str, port: &str) -> bool {
    map.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with('#')
            && l.to_ascii_lowercase().contains(port)
            && (l.contains("not start") || l.contains("won't start"))
    })
}

// A port no signal on a box can carry (TIME either way, ULINT and LWORD
// as outputs, observed through the page's deploy on 2026-12-02) stops the
// program from starting. The map cannot make it run, so it says so: for
// every kind, each way round, the map warns exactly when the box then
// refuses to run the program, and it still loads.
#[test]
fn the_map_says_the_program_will_not_start_exactly_when_a_box_will_not_run_it() {
    let mut on = OnABox::new();
    let mut wrong = Vec::new();
    let mut warned = 0;
    for kind in PORT_KINDS {
        for (dir, other) in [("VAR_INPUT", "VAR_OUTPUT"), ("VAR_OUTPUT", "VAR_INPUT")] {
            let src = format!(
                "PROGRAM k_{}\n{dir} odd_port : {kind}; END_VAR\n{other} lamp_or_switch : BOOL; END_VAR\nEND_PROGRAM\n",
                kind.to_ascii_lowercase()
            );
            let map = crate::sim_projects::example_io_map(&src);
            if let Some(why) = box_refuses(&map) {
                wrong.push(format!("{kind} {dir}: {why}"));
                continue;
            }
            let warns = says_it_will_not_start(&map, "odd_port");
            let runs = on.runs(&src);
            warned += usize::from(warns);
            match (warns, runs) {
                (true, Ok(())) => wrong.push(format!(
                    "{kind} {dir}: the map says the program will not start, but the box runs it\n{map}"
                )),
                (false, Err(e)) => wrong.push(format!(
                    "{kind} {dir}: the box does not run it and the map does not say so: {e}\n{map}"
                )),
                _ => {}
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} kinds and directions:\n{}",
        wrong.len(),
        PORT_KINDS.len() * 2,
        wrong.join("\n")
    );
    assert!(warned > 0, "no kind made the map warn; the sweep proves nothing");
}
