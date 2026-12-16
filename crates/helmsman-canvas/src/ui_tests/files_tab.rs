//! The Files tab's header and its two sections (card fb-files-tab): which
//! file system it shows, Examples and My Files folding with a click and
//! staying folded across a restart of the view, at the panel's default
//! width.

use eframe::egui;

use super::{App, Harness};
use crate::editor::Chrome;
use crate::projects::Place;

fn files() -> Harness {
    let mut h = Harness::new(App::sim());
    h.app.chrome.show_files();
    h.wait(0.3);
    h
}

#[test]
fn the_header_names_this_browser_on_the_page() {
    let h = files();
    assert!(h.has("files place"));
    assert!(h.drew(Place::Browser.title()));
    assert_eq!(Place::Browser.title(), "Files in this browser");
}

#[test]
fn examples_and_own_projects_land_in_their_sections() {
    let mut h = files();
    assert!(h.has("files head examples") && h.has("files head mine"));
    assert!(h.has("project blink"), "an example under Examples");
    assert!(!h.has("project mine"));
    h.app.sim.as_mut().unwrap().proj.create("mine", None);
    h.wait(0.3);
    assert!(h.has("project mine"), "the visitor's own under My Files");
    // My Files comes first, then the Examples under their own heading.
    let mine = h.rect("files head mine").top();
    let own = h.rect("project mine").top();
    let ex = h.rect("files head examples").top();
    let example = h.rect("project blink").top();
    assert!(mine < own && own < ex && ex < example);
    assert!(h.drew("My Files") && h.drew("Examples"));
}

#[test]
fn a_click_folds_a_section_and_the_fold_is_remembered() {
    let mut h = files();
    h.app.sim.as_mut().unwrap().proj.create("mine", None);
    h.wait(0.3);
    h.press("files head examples");
    h.wait(0.3);
    assert!(!h.has("project blink"), "the examples are folded away");
    assert!(h.has("project mine"), "My Files stays open");
    assert!(h.has("files head examples"), "the heading stays to unfold it");
    assert!(h.app.chrome.files_fold_examples && !h.app.chrome.files_fold_mine);

    // A restart of the view: what was kept is read back.
    let kept = h.app.chrome.saved();
    let mut again = Harness::new(App::sim());
    again.app.chrome = Chrome::restored(&kept);
    again.app.chrome.show_files();
    again.app.sim.as_mut().unwrap().proj.create("mine", None);
    again.wait(0.3);
    assert!(!again.has("project blink"), "still folded");
    assert!(again.has("project mine"));

    again.press("files head examples");
    again.wait(0.3);
    assert!(again.has("project blink"), "unfolded by a click");
    again.press("files head mine");
    again.wait(0.3);
    assert!(!again.has("project mine"));
    let back = Chrome::restored(&again.app.chrome.saved());
    assert!(back.files_fold_mine && !back.files_fold_examples);
    // Nonsense kept: read as far as it makes sense. Nothing kept: both open.
    let odd = Chrome::restored("filefold=111 iofold=00");
    assert!(odd.files_fold_mine && !odd.files_fold_examples);
    let none = Chrome::restored("");
    assert!(!none.files_fold_mine && !none.files_fold_examples);
}

#[test]
fn long_names_leave_the_panel_its_default_width() {
    let mut h = files();
    let left = h.rect("left");
    for i in 0..3 {
        let name = format!("a-very-long-project-name-that-keeps-going-and-going-for-a-line-or-two-{i}");
        h.app.sim.as_mut().unwrap().proj.create(&name, None);
        h.wait(0.3);
        let grew = h.rect("left").right() - left.right();
        assert!(
            (0.0..=8.0).contains(&grew),
            "after {name} the pane grew {grew} pt"
        );
    }
    for key in [
        "files head mine",
        "files head examples",
        "files head mine",
        "files head examples",
    ] {
        h.press(key);
        h.wait(0.3);
        let grew = h.rect("left").right() - left.right();
        assert!((0.0..=8.0).contains(&grew), "after {key} the pane grew {grew} pt");
    }
}

/// Nick, 2026-11-26: on a box with projects the Files tab is the
/// project's, with no Running section; a box without projects still lists
/// the modules it runs, since that is all the tab holds there.
#[test]
fn a_box_with_projects_lists_no_running_modules_and_one_without_still_does() {
    use crate::remote::{Fetch, Msg};
    for projects in [true, false] {
        let mut h = Harness::new(App::boxed());
        {
            let b = h.app.boxv.as_mut().unwrap();
            b.projects.available = Some(projects);
            b.state.apply(
                Msg::Got(
                    Fetch::Modules,
                    Ok(
                        r#"[{"name":"conveyor","origin":"box","scan_ms":10.0,"status":{"state":"running"}}]"#
                            .into(),
                    ),
                ),
                1.0,
            );
        }
        h.app.chrome.show_files();
        h.wait(0.3);
        assert_eq!(
            h.has("module conveyor"),
            !projects,
            "projects={projects}: the running module is listed only without projects"
        );
        if projects {
            assert!(!h.drew("Running"), "no Running section on a box with projects");
        }
    }
}

/// A zip of `files` handed to the playground page by the browser's file
/// picker, as `name`.zip; the Files tab shown afterwards.
fn upload(h: &mut Harness, name: &str, files: &[(&str, &str)]) {
    let zip = helmsman_project::Files(
        files
            .iter()
            .map(|(f, t)| ((*f).to_string(), (*t).to_string()))
            .collect(),
    )
    .to_zip()
    .unwrap();
    h.app.uploaded(vec![(format!("{name}.zip"), zip)]);
    h.wait(0.3);
    h.app.chrome.show_files();
    h.wait(0.3);
    let sim = h.app.sim.as_ref().unwrap();
    assert_eq!(sim.proj.open, name, "{:?}", sim.proj.notice);
}

const README: (&str, &str) = ("README.md", "KEPT-README-BODY\n");
const MAP: (&str, &str) = ("io.map", "in start bool box di:0\n");
const MAIN: (&str, &str) = (
    "main.st",
    "PROGRAM main\nVAR\n  lamp : BOOL;\nEND_VAR\nlamp := TRUE;\nEND_PROGRAM\n",
);
const EXTRA: (&str, &str) = ("extra.st", "FUNCTION f : INT\n  f := 1;\nEND_FUNCTION\n");

/// The file the playground shows now.
fn shown(h: &Harness) -> String {
    h.app.sim.as_ref().unwrap().proj.current.clone()
}

/// Delete `file` on screen by its right-click menu, confirmed.
fn delete(h: &mut Harness, file: &str) {
    let row = h.rect(&format!("file {file}"));
    h.right_click(row.center());
    h.press("menu delete");
    h.frame(vec![]);
    assert_eq!(
        h.app.sim.as_ref().unwrap().files_ui.confirm,
        Some(crate::projects::Act::DeleteFile(file.into())),
        "asked to delete {file}"
    );
    h.press("confirm yes");
    h.wait(0.3);
    let sim = h.app.sim.as_ref().unwrap();
    assert!(
        !sim.proj.files.contains_key(file),
        "{file} deleted: {:?}",
        sim.proj.notice
    );
}

/// The playground's Files tab shares the box's kept row (reviewer, round
/// 2): a zip holding only `io.map` and `README.md` lists the kept file
/// and puts none of it in the editor, and deleting the file shown never
/// lands on it.
#[test]
fn a_playground_zip_of_only_a_map_and_a_kept_file_never_shows_the_kept_one() {
    let mut h = Harness::new(App::sim());
    upload(&mut h, "only", &[MAP, README]);
    assert!(
        h.app.sim.as_ref().unwrap().proj.files.contains_key(README.0),
        "the playground keeps the kept file with the project"
    );
    assert!(h.has(&format!("file {}", README.0)), "listed");
    assert_ne!(shown(&h), README.0, "the kept file opened");
    assert!(!h.drew(README.1.trim()), "its text is on the page");
    h.press(&format!("file {}", README.0));
    h.press(&format!("file {}", README.0));
    h.wait(0.3);
    assert_ne!(shown(&h), README.0, "a double click opened it");

    delete(&mut h, MAP.0);
    assert_ne!(
        shown(&h),
        README.0,
        "deleting io.map put the kept file in the editor"
    );
    h.app.chrome.show_code();
    h.wait(0.5);
    assert!(!h.drew(README.1.trim()), "its text is on the page");
    assert_eq!(h.app.sim.as_ref().unwrap().proj.files[README.0], README.1);
}

/// In the playground, deleting the program on screen shows `main.st`
/// next, never the kept `README.md` that sorts before it; typing then
/// changes no kept file.
#[test]
fn a_playground_delete_of_the_shown_program_never_lands_on_a_kept_file() {
    let mut h = Harness::new(App::sim());
    upload(&mut h, "line", &[README, MAP, MAIN, EXTRA]);
    h.press(&format!("file {}", EXTRA.0));
    h.wait(0.3);
    assert_eq!(shown(&h), EXTRA.0);
    delete(&mut h, EXTRA.0);
    assert_eq!(shown(&h), MAIN.0, "the program left is shown");

    h.app.chrome.show_code();
    h.wait(0.5);
    let ed = h.rect("st editor");
    h.click(ed.left_top() + egui::Vec2::new(60.0, 6.0));
    h.frame(vec![egui::Event::Text("x".into())]);
    h.wait(0.2);
    assert_eq!(
        h.app.sim.as_ref().unwrap().proj.files[README.0],
        README.1,
        "typing reached the kept file"
    );
}
