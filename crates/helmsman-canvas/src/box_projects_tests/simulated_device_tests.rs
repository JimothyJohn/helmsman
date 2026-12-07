//! Simulated is one entry in the Devices tab, on a box (Nick, 2026-12-05:
//! "All of the simulated variables should be under their own Simulated
//! device so that they can be organized easier"; docs/UI.md "Simulated is
//! one entry in the Devices tab"). The open project's map points on the
//! box's own channels, then the program's ports its io.map has no line
//! for, under one entry, Simulated (`device sim`), last. A right-click on
//! one assigns it to a device channel with the I/O tab's question; the
//! edit goes to the box with Save and binds with Deploy, against the real
//! box API. The simulation's half is `ui_tests/simulated_device.rs`.

use super::*;

/// The conveyor with one more input, `jog`, that the map has no line for.
const PORTS: &str = "PROGRAM conveyor
VAR_INPUT
  start : BOOL;
  jog : BOOL;
END_VAR
VAR_OUTPUT
  lamp : BOOL;
END_VAR
lamp := start OR jog;
END_PROGRAM
";

/// Alice's page with project `line` (`PORTS`, `map`) made and open.
fn opened(b: &Bench, jar: &Jar, map: &str) -> Harness {
    let mut v = drawn(b, jar);
    make(
        b,
        jar,
        &mut v.projects,
        "line",
        &[("main.st", PORTS), ("io.map", map)],
    );
    values(b, &mut v, 0.0);
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.press("pane devices");
    h.wait(0.4);
    assert!(h.app.chrome.devices_open(), "setup: the Devices tab is shown");
    h
}

fn has(h: &Harness, key: &str) -> bool {
    h.app.chrome.rect(key).is_some()
}

fn top(h: &Harness, key: &str) -> f32 {
    h.rect(key).top()
}

#[test]
fn on_a_box_the_simulated_points_are_under_one_entry_last_at_the_default_width() {
    let b = Bench::new();
    let jar = Jar::default();
    let h = opened(&b, &jar, ASSIGN_MAP);
    assert!(has(&h, "device rio"), "the declared device");
    assert!(has(&h, "device sim"), "the Simulated entry");
    assert!(!has(&h, "device box"), "no box entry of its own");
    let sim = top(&h, "device sim");
    for p in ["rio_di_04", "rio_di_05", "rio_do_00"] {
        assert!(
            top(&h, &format!("point {p}")) > top(&h, "device rio") && top(&h, &format!("point {p}")) < sim,
            "{p} under rio, above Simulated"
        );
    }
    let mapped = ["start", "lamp", "horn"];
    for p in mapped {
        assert!(top(&h, &format!("point {p}")) > sim, "{p} under Simulated");
    }
    let last_mapped = mapped
        .iter()
        .map(|p| top(&h, &format!("point {p}")))
        .fold(f32::MIN, f32::max);
    assert!(
        top(&h, "point jog") > last_mapped,
        "jog, a port with no line, under Simulated after the map's points"
    );
    for gone in ["edit device sim", "delete device sim", "add io sim"] {
        assert!(!has(&h, gone), "{gone}: Simulated is no device to set up");
    }
    let left = h.app.chrome.sizes.left.expect("the left pane is open");
    assert!(
        (left - crate::editor::LEFT_W).abs() <= 8.0,
        "the left pane is at its {} pt default: {left}",
        crate::editor::LEFT_W
    );
    for key in ["device sim", "point jog", "point start"] {
        let r = h.rect(key);
        assert!(
            r.right() <= crate::editor::LEFT_W,
            "{key} {r:?} stays inside the pane's default width"
        );
    }
}

#[test]
fn on_a_box_nothing_simulated_means_no_simulated_entry() {
    let b = Bench::new();
    let jar = Jar::default();
    // The lamp on the box's own channel: Simulated holds it alone.
    let one = "\
device rio modbus-tcp 127.0.0.1:9 unit=1 timeout_ms=200
in  start bool rio di:4
in  jog bool rio di:5
out rio_do_00 bool rio coil:0 safe=false
out lamp bool box do:0 safe=false
";
    let mut h = opened(&b, &jar, one);
    assert!(has(&h, "device sim"), "the lamp is simulated");
    assert!(top(&h, "point lamp") > top(&h, "device sim"));
    // Assigned to the device, nothing is simulated: the entry goes.
    h.right_click(h.rect("point lamp").center());
    h.press("menu assign port");
    h.wait(0.2);
    h.press("assign channel rio coil:0");
    h.wait(0.3);
    let got = buffer(&mut h);
    assert!(got.contains("out lamp bool rio coil:0 safe=false"), "{got}");
    assert!(!got.contains("bool box"), "{got}");
    assert!(has(&h, "device rio") && has(&h, "point start") && has(&h, "point jog"));
    assert!(!has(&h, "device sim"), "nothing is simulated: no Simulated entry");
    assert!(!has(&h, "device box"));
}

#[test]
fn on_a_box_a_port_with_no_line_is_assigned_from_simulated_saved_deployed_and_bound() {
    let b = Bench::build(true);
    let jar = Jar::default();
    let mut h = opened(&b, &jar, ASSIGN_MAP);
    h.right_click(h.rect("point jog").center());
    assert!(
        h.app.chrome.rect("menu assign port").is_some(),
        "Assign to device I/O…"
    );
    for gone in ["menu remove point", "menu rename point", "menu wired point"] {
        assert!(
            h.app.chrome.rect(gone).is_none(),
            "{gone}: jog has no line to act on"
        );
    }
    h.press("menu assign port");
    h.wait(0.2);
    assert!(h.app.chrome.rect("assign form").is_some(), "the question opens");
    assert!(
        h.app.chrome.rect("assign channel rio coil:0").is_none(),
        "an input is not offered an output channel"
    );
    h.press("assign channel rio di:5");
    h.wait(0.3);
    let want = ASSIGN_MAP.replace("in  rio_di_05 bool rio di:5", "in  jog bool rio di:5");
    assert_eq!(buffer(&mut h), want);
    assert!(h.bv().projects.dirty(), "an unsaved edit: it goes with Save");
    assert_eq!(
        b.json("/api/projects/line/files/io.map")["text"],
        ASSIGN_MAP,
        "the box still has the old map"
    );
    assert!(
        top(&h, "point jog") > top(&h, "device rio") && top(&h, "point jog") < top(&h, "device sim"),
        "jog is listed under rio now"
    );
    h.bv().projects.save();
    settle(&b, &jar, &mut h.bv().projects);
    assert!(!h.bv().projects.dirty());
    assert_eq!(b.json("/api/projects/line/files/io.map")["text"], want.as_str());
    h.bv().projects.deploy();
    settle(&b, &jar, &mut h.bv().projects);
    let deployed = h.bv().projects.deploy.clone();
    assert!(matches!(deployed, Deploy::Done(_)), "{deployed:?}");
    wait("jog bound to rio on the box", || {
        binding_of(&b, "jog") == Some(("device".into(), "rio".into(), "di:5".into()))
    });
}

#[test]
fn on_a_box_a_mapped_simulated_point_keeps_its_items_and_assigns_as_the_io_tab_does() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = opened(&b, &jar, ASSIGN_MAP);
    h.right_click(h.rect("point start").center());
    for item in [
        "menu assign port",
        "menu remove point",
        "menu rename point",
        "menu wired point",
    ] {
        assert!(
            h.app.chrome.rect(item).is_some(),
            "{item} on a Simulated point with a line"
        );
    }
    h.press("menu assign port");
    h.wait(0.2);
    h.press("assign channel rio di:4");
    h.wait(0.3);
    let want = ASSIGN_MAP
        .replace(
            "in  rio_di_04 bool rio di:4  # the button",
            "in  start bool rio di:4  # the button",
        )
        .replace("in  start bool box di:0\n", "");
    assert_eq!(buffer(&mut h), want, "the io.map the I/O tab writes");
    assert!(h.bv().projects.dirty());
}

#[test]
fn on_a_box_an_operator_sees_assign_off_on_a_simulated_point_and_nothing_is_written() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut eng = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut eng.projects,
        "line",
        &[("main.st", PORTS), ("io.map", ASSIGN_MAP)],
    );
    let jar2 = Jar::default();
    let v = page(&b, &jar2, Some(("bob", BOB)));
    let session = v.session.clone();
    let mut h = Harness::new(v, session);
    h.wait(0.3);
    h.press("pane devices");
    h.wait(0.4);
    assert!(has(&h, "device sim"));
    for key in ["point jog", "point start"] {
        h.right_click(h.rect(key).center());
        assert!(
            h.app.chrome.rect("menu assign port").is_some(),
            "{key}: shown, but off"
        );
        h.press("menu assign port");
        h.wait(0.2);
        assert!(h.app.chrome.rect("assign form").is_none(), "{key}: nothing opens");
        assert_eq!(buffer(&mut h), ASSIGN_MAP);
        assert!(!h.bv().projects.dirty());
        h.key(egui::Key::Escape);
        h.wait(0.2);
    }
}

/// `ASSIGN_MAP` with `beacon`, an output declared as a `sim` line.
fn with_beacon() -> String {
    format!("{ASSIGN_MAP}out beacon bool sim\n")
}

#[test]
fn on_a_box_a_point_declared_as_a_sim_line_keeps_remove_rename_and_wired() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = opened(&b, &jar, &with_beacon());
    assert!(
        top(&h, "point beacon") > top(&h, "device sim"),
        "setup: under Simulated"
    );
    h.right_click(h.rect("point beacon").center());
    for item in ["menu remove point", "menu rename point", "menu wired point"] {
        assert!(has(&h, item), "{item} on beacon, a point declared as a sim line");
    }
    h.key(egui::Key::Escape);
    h.wait(0.2);
    h.right_click(h.rect("point jog").center());
    for gone in ["menu remove point", "menu rename point", "menu wired point"] {
        assert!(!has(&h, gone), "{gone} on jog, which has no line");
    }
}

#[test]
fn on_a_box_a_double_click_on_a_sim_line_point_starts_a_rename() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = opened(&b, &jar, &with_beacon());
    let at = h.rect("point beacon").center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.frame(vec![egui::Event::PointerMoved(at)]);
    for _ in 0..2 {
        h.frame(vec![button(true)]);
        h.frame(vec![button(false)]);
    }
    h.frame(vec![]);
    h.wait(0.3);
    assert!(
        has(&h, "rename form"),
        "beacon has a line: the rename question opens"
    );
}

#[test]
fn on_a_box_removing_a_point_under_simulated_names_the_device_as_the_user_sees_it() {
    let b = Bench::new();
    let jar = Jar::default();
    let mut h = opened(&b, &jar, ASSIGN_MAP);
    h.right_click(h.rect("point start").center());
    h.press("menu remove point");
    h.wait(0.2);
    assert!(has(&h, "remove io form"), "the question opens");
    assert!(h.drew("Remove start from Simulated?"), "names Simulated");
    assert!(!h.drew("from sim?"), "not the internal id");
}
