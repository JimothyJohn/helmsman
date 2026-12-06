//! Simulated is one entry in the Devices tab (Nick, 2026-12-05: "All of
//! the simulated variables should be under their own Simulated device so
//! that they can be organized easier"; docs/UI.md "Simulated is one entry
//! in the Devices tab", docs/FEATURES.md "Simulated is one entry in the
//! Devices tab"). In the simulation: the map's points on `box`, `screen`
//! and `sim`, then the program's inputs and outputs io.map has no line
//! for, under one entry shown as "Simulated" (`device sim`), after every
//! other device; `module` and an undeclared id stay their own entries. It
//! has no Edit, Delete, + Add I/O or settings. A right-click on one of its
//! points offers Assign to device I/O…; a point with a line keeps Remove,
//! Rename and What is wired here, one without offers only the assignment.
//! The agent's text of the devices keeps the map's own ids. The box
//! page's half is `box_projects_tests/simulated_device_tests.rs`.

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, Rect};

use super::{App, Harness};

const PROGRAM: &str = "\
PROGRAM line
VAR_INPUT
  start : BOOL;
  stop : BOOL;
  level : INT;
  spare : BOOL;
  jog : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
  speed : INT;
  answer : INT;
END_VAR
motor := start AND NOT stop;
speed := level;
answer := 42;
END_PROGRAM
";

/// The profile of the device the map names, as the project holds it.
const PROFILE: &str = include_str!("../../../../docs/devices/moxa-iologik-e1213.device");

/// A device with four lines, the box's and the screen's own, one on `sim`,
/// another module's output and an id no `device` line declares. `level`,
/// `jog` and `answer` are ports of the program with no line at all.
const MAP: &str = "\
# the line's wiring
device rio device:moxa-iologik-e1213 cip=991:515:0x00e12130
in  rio_di_04 bool rio ch:DI-04 poll_ms=20  # the E-stop contact
in  rio_di_05 bool rio ch:DI-05
out rio_do_00 bool rio ch:DO-00 safe=true
in  rio_cnt   int  rio ch:DI-00-count unit=mm

in  start bool box di:0  # the button
in  stop bool box di:1
in  spare bool box di:2
out motor bool box do:0 safe=false
out speed int screen speed safe=0
out beacon bool sim
in  rate real module conveyor-2 unit=m/s
in  part bool rioo di:4
";

/// The simulation with project `line` holding `program` and `map`, saved
/// and running, the I/O tab docked right and the Devices tab shown left.
fn project_with(program: &str, map: &str) -> Harness {
    let mut h = Harness::code();
    h.size.y = 1500.0;
    {
        let v = h.app.sim.as_mut().unwrap();
        v.proj.create("line", None);
        v.proj.files.insert("main.st".into(), program.into());
        v.proj.add_file("moxa-iologik-e1213.device", PROFILE.into());
        if !map.is_empty() {
            v.proj.add_file(helmsman_project::IO_MAP, map.into());
        }
        v.proj.save();
        v.open_project("line");
    }
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.4);
    h.press("pane devices");
    h.wait(0.4);
    assert!(h.app.chrome.devices_open(), "setup: the Devices tab is shown");
    h
}

fn project(map: &str) -> Harness {
    project_with(PROGRAM, map)
}

fn map(h: &Harness) -> String {
    h.app.sim.as_ref().unwrap().proj.files[helmsman_project::IO_MAP].clone()
}

fn dirty(h: &Harness) -> bool {
    h.app.sim.as_ref().unwrap().proj.dirty()
}

/// The top of the row `key`.
fn top(h: &Harness, key: &str) -> f32 {
    h.rect(key).top()
}

/// Every device entry listed, top to bottom, by its hit id's name.
fn entries(h: &Harness) -> Vec<String> {
    let mut rows: Vec<(f32, String)> = h
        .app
        .chrome
        .hits
        .iter()
        .filter_map(|(k, r)| Some((r.top(), k.strip_prefix("device ")?.to_string())))
        .filter(|(_, n)| !n.contains(' '))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.dedup_by(|a, b| a.1 == b.1);
    rows.into_iter().map(|(_, n)| n).collect()
}

/// The text the last frame drew inside `area`.
fn text_in(h: &Harness, area: Rect) -> String {
    fn walk(s: &egui::Shape, area: Rect, out: &mut String) {
        match s {
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, area, out)),
            egui::Shape::Text(t) if area.contains(t.visual_bounding_rect().center()) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for c in &h.shapes {
        walk(&c.shape, area, &mut out);
    }
    out
}

/// The text drawn on the row `key`.
fn row_text(h: &Harness, key: &str) -> String {
    text_in(h, h.rect(key))
}

/// `text` without the line naming the undeclared id `rioo`, which no
/// loader takes: the rest is what the box would load.
fn loadable(text: &str) -> String {
    text.replace("in  part bool rioo di:4\n", "")
}

/// The tooltip text under the pointer at `key` is drawn.
fn says(h: &mut Harness, key: &str, text: &str) -> bool {
    h.frame(vec![Event::PointerMoved(h.rect(key).center())]);
    h.wait(1.5);
    h.drew(text)
}

fn double_click(h: &mut Harness, at: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![Event::PointerMoved(at)]);
    for _ in 0..2 {
        h.frame(vec![button(true)]);
        h.frame(vec![button(false)]);
    }
    h.frame(vec![]);
}

/// The words of `text`'s lines, the column padding left out.
fn words(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn every_simulated_point_is_under_one_simulated_entry_after_every_other_device() {
    let h = project(MAP);
    assert!(h.has("device sim"), "the Simulated entry");
    assert!(
        text_in(&h, h.rect("device sim")).contains("Simulated"),
        "shown as Simulated: {:?}",
        text_in(&h, h.rect("device sim"))
    );
    assert!(
        !h.has("device box") && !h.has("device screen"),
        "no separate box or screen entry"
    );
    assert!(h.has("device rio"), "the declared device");
    assert!(
        h.has("device module"),
        "other modules' outputs stay their own entry"
    );
    assert!(
        h.has("device rioo"),
        "an undeclared id (a typo) stays its own entry"
    );
    let listed = entries(&h);
    assert_eq!(
        listed.last().map(String::as_str),
        Some("sim"),
        "Simulated is last: {listed:?}"
    );
    assert_eq!(
        listed.iter().filter(|n| *n == "sim").count(),
        1,
        "one Simulated entry: {listed:?}"
    );
    let sim = top(&h, "device sim");
    // The map's points on box, screen and sim, under it.
    let mapped = ["start", "stop", "spare", "motor", "speed", "beacon"];
    for p in mapped {
        assert!(top(&h, &format!("point {p}")) > sim, "{p} is under Simulated");
    }
    // The program's ports with no line, under it too, after the map's.
    let unmapped = ["level", "jog", "answer"];
    let last_mapped = mapped
        .iter()
        .map(|p| top(&h, &format!("point {p}")))
        .fold(f32::MIN, f32::max);
    for p in unmapped {
        assert!(
            top(&h, &format!("point {p}")) > last_mapped,
            "{p}, a port with no line, is under Simulated after the map's points"
        );
    }
    // Every other device's points stay with it, above Simulated.
    for p in ["rio_di_04", "rio_di_05", "rio_do_00", "rio_cnt", "rate", "part"] {
        assert!(top(&h, &format!("point {p}")) < sim, "{p} is not under Simulated");
    }
    assert!(
        top(&h, "point rio_di_04") > top(&h, "device rio")
            && top(&h, "point rate") > top(&h, "device module")
            && top(&h, "point part") > top(&h, "device rioo"),
        "each under its own entry"
    );
    // A port that is no map signal shows the simulation's live value.
    let answer = row_text(&h, "point answer");
    assert!(answer.contains("42"), "the live value of answer: {answer:?}");
}

#[test]
fn the_simulated_entry_has_no_edit_delete_add_io_or_settings_and_folds_like_a_device() {
    let mut h = project(MAP);
    for gone in [
        "edit device sim",
        "delete device sim",
        "add io sim",
        "config actions sim",
    ] {
        assert!(!h.has(gone), "{gone}: Simulated is no device to set up");
    }
    assert!(
        h.has("edit device rio") && h.has("delete device rio") && h.has("add io rio"),
        "a real device keeps them"
    );
    // Its own right-click offers no Delete either.
    h.right_click(h.rect("device sim").center());
    assert!(!h.has("menu delete device"), "no Delete on Simulated");
    h.key(Modifiers::NONE, egui::Key::Escape);
    h.wait(0.2);
    // A click folds it, another unfolds it.
    assert!(h.has("point level") && h.has("point start"));
    h.press("device sim");
    h.wait(0.2);
    assert!(
        !h.has("point level") && !h.has("point start"),
        "folded: its points are hidden"
    );
    assert!(h.has("point rio_di_04"), "the other devices stay open");
    h.press("device sim");
    h.wait(0.2);
    assert!(h.has("point level") && h.has("point start"), "unfolded");
    assert_eq!(map(&h), MAP, "folding writes nothing");
    assert!(!dirty(&h));
}

#[test]
fn no_simulated_entry_when_nothing_is_simulated() {
    const ALL_WIRED: &str = "\
PROGRAM line
VAR_INPUT
  start : BOOL;
END_VAR
VAR_OUTPUT
  motor : BOOL;
END_VAR
motor := start;
END_PROGRAM
";
    // The motor on the box's own channel: Simulated holds it alone.
    let mut h = project_with(
        ALL_WIRED,
        "device rio device:moxa-iologik-e1213 cip=991:515:0x00e12130\n\
         in  start bool rio ch:DI-04\n\
         out motor bool box do:0 safe=false\n",
    );
    assert!(h.has("device sim"), "the motor is simulated");
    assert!(top(&h, "point motor") > top(&h, "device sim"));
    // Assigned to the device, nothing is simulated: the entry goes.
    h.right_click(h.rect("point motor").center());
    h.press("menu assign port");
    h.wait(0.2);
    h.press("assign channel rio ch:DO-00");
    h.wait(0.3);
    assert!(
        words(&map(&h))
            .iter()
            .any(|l| l.starts_with("out motor bool rio ch:DO-00")),
        "{}",
        map(&h)
    );
    assert!(h.has("device rio") && h.has("point start") && h.has("point motor"));
    assert!(!h.has("device sim"), "nothing is simulated: no Simulated entry");
    assert!(!h.has("device box") && !h.has("device screen"));
}

#[test]
fn a_mapped_simulated_point_keeps_remove_rename_and_wired_and_gains_assign() {
    let mut h = project(MAP);
    h.right_click(h.rect("point spare").center());
    for item in [
        "menu assign port",
        "menu remove point",
        "menu rename point",
        "menu wired point",
    ] {
        assert!(h.has(item), "{item} on a Simulated point with a line");
    }
    h.press("menu assign port");
    h.wait(0.2);
    assert!(h.has("assign form"), "the I/O tab's question opens");
    assert!(
        h.has("assign channel rio ch:DI-05") && h.has("assign channel rio ch:DI-06"),
        "the free bool input channels, with a line and without"
    );
    assert!(
        !h.has("assign channel rio ch:DO-00"),
        "an input is not offered an output channel"
    );
    assert!(
        !h.has("assign channel rio ch:DI-00-count"),
        "a bool is not offered an int channel"
    );
    h.press("assign channel rio ch:DI-05");
    h.wait(0.3);
    assert!(!h.has("assign form"));
    let want = MAP
        .replace(
            "in  rio_di_05 bool rio ch:DI-05\n",
            "in  spare bool rio ch:DI-05\n",
        )
        .replace("in  spare bool box di:2\n", "");
    assert_eq!(map(&h), want, "the same io.map the I/O tab writes");
    crate::assign::testing::loads_with(&loadable(&map(&h)), PROFILE);
    assert!(dirty(&h), "unsaved, as from the I/O tab");
    // On the device now: listed under rio, no longer under Simulated.
    assert!(
        top(&h, "point spare") > top(&h, "device rio") && top(&h, "point spare") < top(&h, "device sim"),
        "spare moved under rio"
    );
}

#[test]
fn a_port_with_no_line_offers_only_the_assignment_and_assigning_it_writes_its_line() {
    let mut h = project(MAP);
    h.right_click(h.rect("point jog").center());
    assert!(
        h.has("menu assign port"),
        "Assign to device I/O… on a port with no line"
    );
    for gone in ["menu remove point", "menu rename point", "menu wired point"] {
        assert!(!h.has(gone), "{gone}: there is no line to act on");
    }
    h.press("menu assign port");
    h.wait(0.2);
    assert!(h.has("assign form"), "the question opens");
    assert!(!h.has("assign channel rio ch:DO-00"), "wrong direction");
    h.press("assign channel rio ch:DI-06");
    h.wait(0.3);
    let got = map(&h);
    let line = got
        .lines()
        .find(|l| l.contains("ch:DI-06"))
        .unwrap_or_else(|| panic!("a new line for jog: {got}"));
    assert_eq!(
        words(line),
        ["in jog bool rio ch:DI-06"],
        "the channel's line, named for the port: {got}"
    );
    // Nothing else in the map moved.
    let without: String = got
        .split_inclusive('\n')
        .filter(|l| !l.contains("ch:DI-06"))
        .collect();
    assert_eq!(without, MAP, "every other line as typed");
    crate::assign::testing::loads_with(&loadable(&got), PROFILE);
    assert!(dirty(&h));
    assert!(
        top(&h, "point jog") > top(&h, "device rio") && top(&h, "point jog") < top(&h, "device sim"),
        "jog is listed under rio now"
    );
}

#[test]
fn a_double_click_on_a_port_with_no_line_renames_nothing() {
    let mut h = project(MAP);
    let at = h.rect("point level").center();
    double_click(&mut h, at);
    h.wait(0.3);
    assert!(!h.has("rename form"), "no line: nothing to rename");
    assert_eq!(map(&h), MAP);
    assert!(!dirty(&h));
    // A Simulated point with a line still renames on a double click.
    h.wait(1.0);
    let at = h.rect("point spare").center();
    double_click(&mut h, at);
    h.wait(0.3);
    assert!(
        h.has("rename form"),
        "spare has a line: the rename question opens"
    );
    assert_eq!(map(&h), MAP, "nothing written until Rename is pressed");
}

#[test]
fn assign_from_a_simulated_point_is_off_with_its_reason_when_no_channel_is_free() {
    let mut h =
        project("in  start bool box di:0\nout motor bool box do:0 safe=false\nin spare bool box di:1\n");
    for key in ["point spare", "point level"] {
        let before = map(&h);
        h.right_click(h.rect(key).center());
        assert!(h.has("menu assign port"), "{key}: shown");
        assert!(
            says(
                &mut h,
                "menu assign port",
                "Add a device in the Devices tab first."
            ),
            "{key}: the reason is in its tooltip"
        );
        h.press("menu assign port");
        h.wait(0.2);
        assert!(!h.has("assign form"), "{key}: nothing opens");
        assert_eq!(map(&h), before);
        assert!(!dirty(&h));
        h.key(Modifiers::NONE, egui::Key::Escape);
        h.wait(0.2);
    }
}

#[test]
fn the_agents_text_of_the_devices_keeps_the_maps_own_ids() {
    let h = project(MAP);
    // The tab lists them under Simulated, the text by the map's ids.
    assert!(h.has("device sim") && !h.has("device box"));
    let text = h.app.sim.as_ref().unwrap().devices_text();
    assert!(!text.contains("Simulated"), "no Simulated group: {text}");
    let lines = words(&text);
    let has = |l: &str| lines.iter().any(|x| x.starts_with(l));
    assert!(has("box "), "the box's own channels by their id: {text}");
    assert!(has("screen "), "the screen by its id: {text}");
    assert!(has("rio "), "{text}");
    for (id, point) in [("box", "start"), ("screen", "speed")] {
        let at = lines
            .iter()
            .position(|x| x.starts_with(&format!("{id} ")))
            .unwrap();
        let next = lines[at + 1..]
            .iter()
            .position(|x| !x.starts_with("in ") && !x.starts_with("out "))
            .map_or(lines.len(), |k| at + 1 + k);
        assert!(
            lines[at + 1..next]
                .iter()
                .any(|x| x.split_whitespace().nth(1) == Some(point)),
            "{point} is listed under {id}: {text}"
        );
    }
    for port in ["level", "jog", "answer"] {
        assert!(
            !lines.iter().any(|x| x.split_whitespace().nth(1) == Some(port)),
            "{port} has no map line and is not in the agent's text: {text}"
        );
    }
}

#[test]
fn the_left_pane_keeps_its_default_width_with_the_simulated_entry() {
    let long = "conveyor_infeed_photo_eye_blocked_too_long_x";
    let program = PROGRAM.replace("  jog : BOOL;\n", &format!("  jog : BOOL;\n  {long} : BOOL;\n"));
    let mut h = Harness::code();
    h.size.y = 1500.0;
    h.app.chrome.dock(crate::editor::Pane::Io, true);
    h.wait(0.4);
    let left = h.rect("left");
    let right = h.rect("right");
    {
        let v = h.app.sim.as_mut().unwrap();
        v.proj.create("line", None);
        v.proj.files.insert("main.st".into(), program);
        v.proj.add_file("moxa-iologik-e1213.device", PROFILE.into());
        v.proj.add_file(helmsman_project::IO_MAP, MAP.into());
        v.proj.save();
        v.open_project("line");
    }
    h.press("pane devices");
    h.wait(0.4);
    assert!(h.has("device sim") && h.has(&format!("point {long}")));
    let grew = |h: &Harness| {
        (
            h.rect("left").right() - left.right(),
            right.left() - h.rect("right").left(),
        )
    };
    let (l, r) = grew(&h);
    assert!((0.0..=8.0).contains(&l), "the left pane grew {l} pt");
    assert!((0.0..=8.0).contains(&r), "the right panel grew {r} pt");
    assert!(
        (h.app.chrome.sizes.left.unwrap() - crate::editor::LEFT_W).abs() <= 8.0,
        "the left pane is at its {} pt default: {:?}",
        crate::editor::LEFT_W,
        h.app.chrome.sizes.left
    );
    for key in ["device sim", "point level", &format!("point {long}")] {
        let row = h.rect(key);
        assert!(
            row.right() <= crate::editor::LEFT_W,
            "{key} {row:?} stays inside the pane's {} pt default width",
            crate::editor::LEFT_W
        );
    }
    // The menu on a Simulated point, and its question cancelled.
    h.right_click(h.rect("point level").center());
    h.press("menu assign port");
    h.wait(0.2);
    if h.has("assign cancel") {
        h.press("assign cancel");
        h.wait(0.2);
    }
    let (l, r) = grew(&h);
    assert!(
        (0.0..=8.0).contains(&l),
        "after the menu the left pane grew {l} pt"
    );
    assert!(
        (0.0..=8.0).contains(&r),
        "after the menu the right panel grew {r} pt"
    );
}

/// A built-in example has no map: its ports are all simulated, so the
/// example's Devices tab lists them under Simulated, and assigning is off
/// because an example is read-only.
#[test]
fn an_examples_ports_are_under_simulated_and_assigning_says_it_is_read_only() {
    let mut h = Harness::new(App::sim());
    h.press("pane devices");
    h.wait(0.3);
    assert!(h.has("device sim"), "the example's ports are simulated");
    assert!(!h.has("device box") && !h.has("device screen"));
    let key = h
        .app
        .chrome
        .hits
        .iter()
        .map(|(k, _)| k.clone())
        .find(|k| k.starts_with("point "))
        .expect("a port under Simulated");
    h.right_click(h.rect(&key).center());
    assert!(h.has("menu assign port"), "{key}");
    assert!(says(&mut h, "menu assign port", "The examples are read-only"));
    h.press("menu assign port");
    h.wait(0.2);
    assert!(!h.has("assign form"));
}

/// A point whose io.map line is itself a `sim` line (`out beacon bool sim`)
/// has a line: it keeps Remove, Rename and What is wired here (docs/FEATURES.md,
/// "A point with an io.map line also keeps Remove…, Rename… and What is
/// wired here…"). A port with no line at all (`jog`) does not.
#[test]
fn a_point_declared_as_a_sim_line_keeps_remove_rename_and_wired() {
    let mut h = project(MAP);
    assert!(
        top(&h, "point beacon") > top(&h, "device sim"),
        "setup: under Simulated"
    );
    h.right_click(h.rect("point beacon").center());
    for item in ["menu remove point", "menu rename point", "menu wired point"] {
        assert!(h.has(item), "{item} on beacon, a point declared as a sim line");
    }
    h.key(Modifiers::NONE, egui::Key::Escape);
    h.wait(0.2);
    // The contrast: a port with no line at all keeps only the assignment.
    h.right_click(h.rect("point jog").center());
    assert!(h.has("menu assign port"));
    for gone in ["menu remove point", "menu rename point", "menu wired point"] {
        assert!(!h.has(gone), "{gone} on jog, which has no line");
    }
}

#[test]
fn a_double_click_on_a_point_declared_as_a_sim_line_starts_a_rename() {
    let mut h = project(MAP);
    let at = h.rect("point beacon").center();
    double_click(&mut h, at);
    h.wait(0.3);
    assert!(
        h.has("rename form"),
        "beacon has a line: the rename question opens"
    );
    assert_eq!(map(&h), MAP, "nothing written until Rename is pressed");
}

#[test]
fn the_tooltip_of_a_sim_line_point_does_not_say_it_has_no_line() {
    let mut h = project(MAP);
    assert!(
        says(&mut h, "point jog", "with no line in io.map"),
        "jog, a port with no line, says so"
    );
    h.frame(vec![Event::PointerMoved(Pos2::new(5.0, 5.0))]);
    h.wait(0.5);
    assert!(
        !says(&mut h, "point beacon", "with no line in io.map"),
        "beacon is declared in io.map: its tooltip must not claim otherwise"
    );
}

#[test]
fn removing_a_point_under_simulated_names_the_device_as_the_user_sees_it() {
    let mut h = project(MAP);
    h.right_click(h.rect("point spare").center());
    h.press("menu remove point");
    h.wait(0.2);
    assert!(h.has("remove io form"), "the question opens");
    assert!(h.drew("Remove spare from Simulated?"), "names Simulated");
    assert!(!h.drew("from sim?"), "not the internal id");
}
