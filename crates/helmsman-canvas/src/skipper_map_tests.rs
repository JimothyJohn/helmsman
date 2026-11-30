//! The map a deploy sends a Skipper ([`crate::skipper_map`]). Every map
//! made here is read back by the Skipper's own parser
//! (`helmsman_nodecore::iomap::parse`) and the box's (`helmsman_io::text`).

use crate::skipper_map::for_skipper;

/// The bench Skipper's list as it ran on 2026-11-24.
const NODE: &str = "# bench 2026-11-24: the Novanta MDrive on EtherNet/IP\ndevice drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  enabled  bool drive in:0.0\nin  moving   bool drive in:0.1\nin  position int  drive in:4:i32\nin  fault    int  drive in:8:i32\nout vmax     int  drive out:8:u32\nout enable   int  drive out:17:u8\nout current  int  drive out:18:u8\nout slew     int  drive out:20:i32\n";

/// Nick's project `ass` as Scan and add left it (the deploy that failed:
/// `driver "device:moxa-iologik-e1213": a node drives modbus-tcp and
/// enip-io devices`).
const ASS: &str = "device iologik_e1213 device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nin  iologik_e1213_di_00 bool iologik_e1213 ch:DI-00\n\ndevice liberty_lexium_mdrive_ethernet_lmd_ethernet_ip device:novanta-mdrive cip=243:15362:0x3cad8920\nin  liberty_lexium_mdrive_ethernet_lmd_ether bool liberty_lexium_mdrive_ethernet_lmd_ethernet_ip ch:enabled\n# placeholders: no device has these points yet (set the inputs on the I/O tab)\nin  start bool sim\nin  stop bool sim\nout running bool sim\nout motor_fwd bool sim\nout motor_rev bool sim\nout di0_active bool sim\n";

const E1213: &str = include_str!("../../../docs/devices/moxa-iologik-e1213.device");
const MDRIVE: &str = include_str!("../../../docs/devices/novanta-mdrive.device");

fn profiles(stem: &str) -> Option<String> {
    match stem {
        "moxa-iologik-e1213" => Some(E1213.to_string()),
        "novanta-mdrive" => Some(MDRIVE.to_string()),
        _ => None,
    }
}

/// What the bench scan found.
fn scan(identity: &str) -> Option<String> {
    match identity {
        "cip=991:515:0x2a629eae" => Some("192.168.33.60".into()),
        "cip=243:15362:0x3cad8920" => Some("192.168.33.1".into()),
        _ => None,
    }
}

fn nothing(_: &str) -> Option<String> {
    None
}

/// Nothing in what the deploy would say tells the program to use a
/// Skipper's name for a point the project names (contract C).
fn no_same_channel(m: &crate::skipper_map::ForSkipper) {
    let said = format!("{:?} {:?} {:?}", m.words(), m.notes, m.refused);
    assert!(
        !said.contains("the same channel") && !said.contains("in the program"),
        "the program is told to use the Skipper's name for a point the project names: {said}"
    );
}

/// The Skipper takes it, and so does a box.
fn both_take(map: &str) {
    if let Err(e) = helmsman_nodecore::iomap::parse(map) {
        panic!("the Skipper refuses it: {e:?}\n{map}");
    }
    if let Err(e) = helmsman_io::text::parse(map) {
        panic!("a box refuses it: {e:?}\n{map}");
    }
}

#[test]
fn the_failed_deploy_becomes_a_map_the_skipper_runs() {
    let m = for_skipper(Some(ASS), NODE, &profiles, &scan);
    // Under the project's names (contract C, 2026-11-29) the MDrive goes
    // as `liberty_lexium_mdrive_ethernet_lmd_ethernet_ip` with the point
    // `liberty_lexium_mdrive_ethernet_lmd_ether`, longer than a Skipper
    // takes: refused by name, and for nothing else.
    assert!(
        !m.refused.is_empty(),
        "the names are too long for a Skipper: {}",
        m.map
    );
    for r in &m.refused {
        assert!(
            r.starts_with("liberty_lexium_mdrive_ethernet_lmd_ether") && r.contains("at most 32 characters"),
            "{:?}",
            m.refused
        );
    }
    // The E1213 is not among the refused: its device and point go.
    assert!(
        m.refused.iter().all(|r| !r.contains("iologik")),
        "{:?}",
        m.refused
    );
    // The E1213 on EtherNet/IP (its profile's first transport), at the
    // address the scan saw, with the params a Skipper reads; DI-00 is di:0.
    assert!(
        m.map
            .contains("device iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\n"),
        "{}",
        m.map
    );
    assert!(
        m.map
            .contains("in  iologik_e1213_di_00 bool iologik_e1213 di:0\n"),
        "{}",
        m.map
    );
    assert!(!m.map.contains("cycle_ms"), "a box's param: {}", m.map);
    // The MDrive is the Skipper's drive (the same address): never a
    // second connection to it.
    assert!(m.map.matches("192.168.33.1 ").count() <= 1, "{}", m.map);
    // Nick 2026-11-29 (contract C): the project's name wins on the same
    // channel, so the program is never told to use the Skipper's
    // `enabled` instead.
    no_same_channel(&m);
    // The placeholders stay, under their one header.
    for p in ["in  start bool sim", "out di0_active bool sim"] {
        assert!(m.map.contains(p), "{p}: {}", m.map);
    }
    assert_eq!(m.map.matches(crate::placeholders::HEADER).count(), 1, "{}", m.map);
}

/// Made again from what it made, the map is the same and says nothing
/// more. On the recording's project (2026-11-29): `ASS` has names longer
/// than a Skipper takes, so under the project's names it is refused and
/// is no map to make twice.
#[test]
fn made_twice_it_is_the_same() {
    let node = recorded();
    let once = for_skipper(Some(&renamed()), &node, &profiles, &scan);
    assert!(once.refused.is_empty(), "{:?}", once.refused);
    let twice = for_skipper(Some(&once.map), &node, &profiles, &scan);
    assert_eq!(twice.map, once.map);
    assert!(
        twice.refused.is_empty() && twice.notes.is_empty(),
        "made from its own map it has nothing more to say: {twice:?}"
    );
    no_same_channel(&twice);
}

#[test]
fn an_identity_the_page_has_no_address_for_is_refused_before_anything_is_sent() {
    let m = for_skipper(Some(ASS), NODE, &profiles, &nothing);
    assert_eq!(m.refused.len(), 2, "{:?}", m.refused);
    assert!(
        m.refused[0].starts_with("iologik_e1213: the network scan did not find it at cip=991:515:0x2a629eae"),
        "{:?}",
        m.refused
    );
    assert!(m.unfound, "a scan may find them");
    let words = m.words().unwrap();
    assert!(
        words.starts_with("Not deployed: the Skipper cannot run iologik_e1213"),
        "{words}"
    );
    // Its point is not sent on a device that is not.
    assert!(!m.map.contains("ch:"), "{}", m.map);
}

#[test]
fn a_device_by_its_profile_at_a_host_needs_no_scan() {
    let p = "device rio device:moxa-iologik-e1213 192.168.33.60 enip-io.rpi_ms=200\nin  go bool rio ch:di-04\nout lamp bool rio ch:DO-01 safe=false\nin  n int rio ch:DI-00-count\n";
    let m = for_skipper(Some(p), NODE, &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    // The line's own enip-io.rpi_ms over the profile's.
    assert!(
        m.map
            .contains("device rio enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=200\n"),
        "{}",
        m.map
    );
    assert!(
        m.map.contains("in  go bool rio di:4\n"),
        "a channel is case-blind: {}",
        m.map
    );
    assert!(m.map.contains("out lamp bool rio do:1 safe=false\n"), "{}", m.map);
    assert!(m.map.contains("in  n int rio in:2:u32\n"), "{}", m.map);
}

#[test]
fn a_channel_the_profile_lacks_is_refused_by_name() {
    let p = "device rio device:moxa-iologik-e1213 192.168.33.60\nin  x bool rio ch:DI-99\n";
    let m = for_skipper(Some(p), NODE, &profiles, &nothing);
    assert_eq!(m.refused, ["x: rio has no channel DI-99 on enip-io"]);
}

#[test]
fn a_profile_the_project_lacks_or_a_driver_a_skipper_has_not_is_refused() {
    let p = "device r device:acme-widget 10.0.0.9\nin a bool r ch:X\ndevice ur ur-rtde 10.0.0.8\n";
    let m = for_skipper(Some(p), NODE, &profiles, &nothing);
    assert_eq!(m.refused.len(), 2, "{:?}", m.refused);
    assert!(m.refused[0].contains("no acme-widget.device"), "{:?}", m.refused);
    assert!(m.refused[1].contains("ur-rtde is not one"), "{:?}", m.refused);
}

#[test]
fn a_plain_line_keeps_only_the_params_a_skipper_reads() {
    let p = "device rio modbus-tcp 192.168.33.60:502 unit=2 poll_ms=20 eds=x.eds\nin  a bool rio di:0 poll_ms=5\n";
    let m = for_skipper(Some(p), NODE, &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    assert!(
        m.map.contains("device rio modbus-tcp 192.168.33.60:502 unit=2\n"),
        "{}",
        m.map
    );
}

/// The project once copied the Skipper's list and then added its own
/// placeholders, one under the name of a real point. Until 2026-11-30 that
/// one gave way to the Skipper's point with no word; now it is refused
/// naming both (Nick, `sim-name-real-output`), and the placeholder under a
/// name of its own is not.
#[test]
fn a_placeholder_named_like_a_copied_skipper_point_is_refused_and_another_is_kept() {
    let p = format!("{NODE}in  enabled bool sim\nin  start bool sim\n");
    let m = for_skipper(Some(&p), NODE, &profiles, &nothing);
    refused_for_a_real_point(&m, &["enabled", "drive", "in:0.0"]).unwrap();
    assert!(!m.refused.iter().any(|r| r.contains("start")), "{:?}", m.refused);
    let p = format!("{NODE}in  start bool sim\n");
    let m = for_skipper(Some(&p), NODE, &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    assert_eq!(m.map.matches(" enabled ").count(), 1, "{}", m.map);
    assert!(m.map.contains("in  start bool sim"), "{}", m.map);
}

#[test]
fn no_project_map_is_the_skippers_list() {
    let m = for_skipper(None, NODE, &profiles, &nothing);
    assert_eq!(m.map, NODE.trim_end().to_string() + "\n");
    assert_eq!(m.words(), None);
}

#[test]
fn a_name_longer_than_a_skipper_takes_is_refused_by_name() {
    let long = "a_very_long_device_point_name_of_40_char";
    assert_eq!(long.len(), 40);
    let p = format!("device rio modbus-tcp 192.168.33.60\nin  {long} bool rio di:0\nin  ok bool sim\n");
    let m = for_skipper(Some(&p), NODE, &profiles, &nothing);
    assert_eq!(m.refused.len(), 1, "{:?}", m.refused);
    assert!(
        m.refused[0].starts_with(&format!(
            "{long}: a Skipper names a point in at most 32 characters, and this is 40. Give it a shorter name"
        )),
        "{:?}",
        m.refused
    );
    assert!(m.map.contains("in  ok bool sim"), "{}", m.map);
}

/// A placeholder the page saved before under a name too long for a
/// Skipper (Nick's `ass`, 2026-11-24) is dropped, not refused: the port
/// in the program is what changes, and the deploy says that.
#[test]
fn a_placeholder_under_a_name_too_long_is_dropped() {
    let p = "in  liberty_lexium_mdrive_ethernet_lmd_ether bool sim\nin  ok bool sim\n";
    let m = for_skipper(Some(p), NODE, &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    assert!(!m.map.contains("liberty"), "{}", m.map);
    assert!(m.map.contains("in  ok bool sim"), "{}", m.map);
}

/// Nick 2026-11-25: a new project inherited the last program's
/// placeholders from the Skipper's list. The Skipper's own `sim` points
/// (and their header) are not part of the base; the project's are.
#[test]
fn the_skippers_own_placeholders_are_not_inherited() {
    let node = format!(
        "{NODE}{}\nin  start bool sim\nout motor_fwd bool sim\n",
        crate::placeholders::HEADER
    );
    let m = for_skipper(None, &node, &profiles, &nothing);
    assert_eq!(m.map, NODE.trim_end().to_string() + "\n");
    let mine = format!("{}\nin  go bool sim\n", crate::placeholders::HEADER);
    let m = for_skipper(Some(&mine), &node, &profiles, &nothing);
    assert!(
        m.map.contains("in  go bool sim") && !m.map.contains("motor_fwd"),
        "{}",
        m.map
    );
    both_take(&m.map);
}

// ---- the project's names win (Nick, 2026-11-29, from a screen recording) ----
//
// A page a box served edited project `first_time` against a Skipper that
// runs `drive` and an E1213. The user renamed `drive` to `motor`, added
// the E1213 as `IO` with its DI-00 named `light_switch`; the deploy was
// refused ("di_00 is the Skipper's iologik_e1213_di_00 (the same
// channel)") and the names went back to the Skipper's. Contract C: when
// a project device has a Skipper device's address, or a project point a
// Skipper point's channel, the map sent uses the project's names, the
// Skipper's other points on that device follow the project's device, and
// nothing is refused for it.

/// The Skipper's drive in the recording: its line and eight points.
pub(crate) const DRIVE: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  enabled  bool drive in:0.0\nin  moving   bool drive in:0.1\nin  position int  drive in:4:i32\nin  fault    int  drive in:8:i32\nout vmax     int  drive out:8:u32\nout enable   int  drive out:17:u8\nout current  int  drive out:18:u8\nout slew     int  drive out:20:i32\n";

/// The Skipper's E1213 in the recording, with its one point.
pub(crate) const SKIPPER_E1213: &str = "device iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool iologik_e1213 di:0\n";

/// The whole list the Skipper of the recording runs: the drive, the
/// E1213 and its `sim` group.
pub(crate) fn recorded() -> String {
    format!(
        "{DRIVE}{SKIPPER_E1213}{}\nin  start bool sim\nout running bool sim\n",
        crate::placeholders::HEADER
    )
}

/// The drive's eight points as `(dir, name, type, address)`.
pub(crate) const DRIVE_POINTS: [(&str, &str, &str, &str); 8] = [
    ("in", "enabled", "bool", "in:0.0"),
    ("in", "moving", "bool", "in:0.1"),
    ("in", "position", "int", "in:4:i32"),
    ("in", "fault", "int", "in:8:i32"),
    ("out", "vmax", "int", "out:8:u32"),
    ("out", "enable", "int", "out:17:u8"),
    ("out", "current", "int", "out:18:u8"),
    ("out", "slew", "int", "out:20:i32"),
];

/// The project after the recording's edits: the drive renamed `motor`
/// with its eight points, the E1213 added as `IO` by its profile at its
/// address with DI-00 as `light_switch`.
pub(crate) fn renamed() -> String {
    format!(
        "{}device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\n",
        DRIVE.replace(" drive ", " motor ")
    )
}

/// A map's lines by their words, the column padding dropped.
pub(crate) fn lines_of(map: &str) -> Vec<String> {
    map.lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// `map` has the line whose words are `want`.
#[track_caller]
fn has_line(map: &str, want: &str) {
    assert!(lines_of(map).iter().any(|l| l == want), "no `{want}` in:\n{map}");
}

/// No line of `map` names a device or a point `name` (its second word,
/// or the device column of a point).
#[track_caller]
fn names_nothing(map: &str, name: &str) {
    for l in lines_of(map) {
        let w: Vec<&str> = l.split(' ').collect();
        let named = match w.first() {
            Some(&"device") => w.get(1) == Some(&name),
            Some(&"in" | &"out") => w.get(1) == Some(&name) || w.get(3) == Some(&name),
            _ => false,
        };
        assert!(!named, "`{l}` names {name}:\n{map}");
    }
}

#[test]
fn a_renamed_drive_goes_to_the_skipper_under_the_projects_name_with_all_its_points() {
    let m = for_skipper(Some(&renamed()), &recorded(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    no_same_channel(&m);
    both_take(&m.map);
    has_line(
        &m.map,
        "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
    );
    for (dir, name, ty, at) in DRIVE_POINTS {
        has_line(&m.map, &format!("{dir} {name} {ty} motor {at}"));
    }
    names_nothing(&m.map, "drive");
    assert_eq!(
        m.map.matches("192.168.33.1 ").count(),
        1,
        "one connection: {}",
        m.map
    );
}

#[test]
fn the_recordings_light_switch_goes_under_the_projects_names_and_is_not_refused() {
    // As it was refused, `di_00`, and as the user renamed it.
    for point in ["di_00", "light_switch"] {
        let project =
            format!("device IO device:moxa-iologik-e1213 192.168.33.60\nin  {point} bool IO ch:DI-00\n");
        let m = for_skipper(Some(&project), &recorded(), &profiles, &nothing);
        assert!(m.refused.is_empty(), "{point}: {:?}", m.refused);
        no_same_channel(&m);
        both_take(&m.map);
        let io = lines_of(&m.map)
            .into_iter()
            .find(|l| l.starts_with("device IO "))
            .unwrap_or_else(|| panic!("{point}: no device IO in:\n{}", m.map));
        assert!(
            io.starts_with("device IO enip-io 192.168.33.60 ") && io.contains(" profile=moxa-e1213"),
            "{point}: in the Skipper's form: {io}"
        );
        has_line(&m.map, &format!("in {point} bool IO di:0"));
        names_nothing(&m.map, "iologik_e1213_di_00");
        names_nothing(&m.map, "iologik_e1213");
        assert_eq!(m.map.matches("192.168.33.60 ").count(), 1, "{point}: {}", m.map);
        // The Skipper's drive, which the project does not name, is kept whole.
        has_line(
            &m.map,
            "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
        );
        for (dir, name, ty, at) in DRIVE_POINTS {
            has_line(&m.map, &format!("{dir} {name} {ty} drive {at}"));
        }
    }
}

/// One point renamed on the Skipper's drive: it replaces the Skipper's,
/// and the Skipper's seven others are kept under the project's device.
#[test]
fn a_point_renamed_on_the_skippers_drive_replaces_its_point_and_the_rest_follow_the_projects_device() {
    let project = "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  running_now bool motor in:0.1\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    no_same_channel(&m);
    both_take(&m.map);
    has_line(&m.map, "in running_now bool motor in:0.1");
    names_nothing(&m.map, "moving");
    for (dir, name, ty, at) in DRIVE_POINTS.iter().filter(|p| p.1 != "moving") {
        has_line(&m.map, &format!("{dir} {name} {ty} motor {at}"));
    }
    names_nothing(&m.map, "drive");
    // The E1213 the project does not name is the Skipper's, as it was.
    has_line(&m.map, "in iologik_e1213_di_00 bool iologik_e1213 di:0");
}

/// A project device with a Skipper device's NAME at another address is
/// not the Skipper's device. What a deploy does with it today is kept
/// (read from the page on 2026-11-29: the project's device is not sent,
/// and its point is left out in words, naming it and the Skipper's
/// device), never a silent merge into the Skipper's line.
#[test]
fn a_project_device_with_a_skippers_name_at_another_address_is_not_merged_silently() {
    let project = "device drive modbus-tcp 192.168.33.99 unit=1\nin  part bool drive di:3\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    both_take(&m.map);
    assert!(!m.map.contains("192.168.33.99"), "{}", m.map);
    names_nothing(&m.map, "part");
    has_line(
        &m.map,
        "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
    );
    let said = m.words().expect("the deploy says what it left out");
    assert!(said.contains("part") && said.contains("drive"), "{said}");
}

/// Two project points on one channel of the Skipper's drive: the
/// Skipper's name goes, and the map either takes both (a Skipper would)
/// or is refused naming them; never "use the Skipper's name".
#[test]
fn two_project_points_on_one_skipper_channel() {
    let project = "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  running_now bool motor in:0.1\nin  busy bool motor in:0.1\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    no_same_channel(&m);
    names_nothing(&m.map, "moving");
    if m.refused.is_empty() {
        both_take(&m.map);
    } else {
        assert!(
            m.refused
                .iter()
                .any(|r| r.contains("busy") || r.contains("running_now")),
            "{:?}",
            m.refused
        );
    }
}

/// A Skipper that runs nothing yet: the project's own map, in the
/// Skipper's form, under its names.
#[test]
fn an_empty_skipper_list_sends_the_projects_map_under_its_names() {
    let m = for_skipper(Some(&renamed()), "", &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    has_line(
        &m.map,
        "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
    );
    has_line(&m.map, "in light_switch bool IO di:0");
    names_nothing(&m.map, "drive");
}

/// A Skipper list with lines that do not read as a map (a firmware's
/// leftover): the project's names still win on the devices that do.
#[test]
fn a_skipper_line_that_does_not_parse_does_not_cost_the_project_its_names() {
    let node = format!("{}in  broken bool\nwhat is this\n", recorded());
    let m = for_skipper(Some(&renamed()), &node, &profiles, &nothing);
    no_same_channel(&m);
    has_line(
        &m.map,
        "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
    );
    has_line(&m.map, "in light_switch bool IO di:0");
    names_nothing(&m.map, "iologik_e1213_di_00");
    assert!(
        !lines_of(&m.map).iter().any(|l| l.starts_with("device drive ")),
        "{}",
        m.map
    );
}

// ---- round two (Nick, 2026-11-29, review of draft PR #684) ----

/// The recording's E1213 as `IO`, `light_switch` on DI-00, and the user
/// adds DO-00 as `lamp` from + Add I/O. The Skipper lists only di:0 on that
/// unit. `lamp` goes to the Skipper on `IO` at do:0; it is not left out,
/// and no placeholder stands in for it.
#[test]
fn a_new_point_on_a_skippers_device_is_sent_on_that_device() {
    let project = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp bool IO ch:DO-00 safe=false\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    assert!(
        lines_of(&m.map)
            .iter()
            .any(|l| l.starts_with("out lamp bool IO do:0")),
        "lamp on IO at do:0:\n{}",
        m.map
    );
    has_line(&m.map, "in light_switch bool IO di:0");
    assert!(
        !lines_of(&m.map)
            .iter()
            .any(|l| l.starts_with("out lamp bool sim")),
        "{}",
        m.map
    );
    let said = format!("{:?} {:?}", m.words(), m.notes);
    assert!(!said.contains("lamp"), "lamp is sent, not left out: {said}");
}

/// The same point on a channel the unit does not have: the deploy is
/// refused naming the point and the channel, never left out quietly.
#[test]
fn a_new_point_on_a_channel_the_skippers_device_lacks_is_refused_by_name() {
    let project = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp bool IO ch:DO-99 safe=false\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    assert!(
        m.refused
            .iter()
            .any(|r| r.contains("lamp") && r.contains("DO-99")),
        "refused by name: {:?} (notes {:?})",
        m.refused,
        m.notes
    );
}

/// The Skipper has `light` on in:0.0 and `start` on in:0.1; the project
/// says `start` is in:0.0. The map sent has `start` on in:0.0 as the
/// project says, one `start` only, and the Skipper's in:0.1 point does not
/// keep that name quietly: it is dropped with words naming `start` and
/// in:0.1, or the deploy is refused naming `start`.
#[test]
fn a_project_point_takes_its_own_channel_never_the_skippers_point_of_that_name() {
    let line = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\n";
    let node = format!("{line}in  light bool drive in:0.0\nin  start bool drive in:0.1\n");
    let project = format!("{line}in  start bool drive in:0.0\n");
    let m = for_skipper(Some(&project), &node, &profiles, &nothing);
    let starts: Vec<String> = lines_of(&m.map)
        .into_iter()
        .filter(|l| l.split(' ').nth(1) == Some("start"))
        .collect();
    assert!(
        !starts.iter().any(|l| l.ends_with(" in:0.1")),
        "start is bound to a channel the project did not give it:\n{}",
        m.map
    );
    if m.refused.is_empty() {
        both_take(&m.map);
        assert_eq!(starts, ["in start bool drive in:0.0"], "{}", m.map);
        let said = format!("{:?} {:?}", m.words(), m.notes);
        assert!(
            said.contains("start") && said.contains("in:0.1"),
            "the Skipper's start on in:0.1 is dropped in words: {said}"
        );
    } else {
        assert!(m.refused.iter().any(|r| r.contains("start")), "{:?}", m.refused);
    }
}

// ---- a name is the same point only on the same channel (2026-11-29) ----
//
// PR #684 round five, case D. A project's real point is the Skipper's
// point of that name only when the device (under the merge's rules), the
// direction and the resolved channel are all the same. Otherwise the
// deploy is refused naming both, so a program never reads or drives a
// channel the project did not give that name. (A project `sim` point
// under a real point's name is further down.)

/// One row: what it is, the Skipper's list, the project's io.map, whether
/// the project has its profiles, and words one refusal has together.
type Refused = (&'static str, String, String, bool, &'static [&'static str]);

/// A Skipper drive's line and the E1213's, with no points.
const DRIVE_LINE: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\n";
const E1213_LINE: &str = "device IO device:moxa-iologik-e1213 192.168.33.60\n";

#[test]
fn a_name_the_skipper_has_on_another_channel_is_refused_naming_both() {
    let rows: Vec<Refused> = vec![
        (
            "on another of the Skipper's devices, by a profile's channel",
            recorded(),
            format!("{E1213_LINE}in  enabled bool IO ch:DI-01\n"),
            true,
            &["enabled", "IO", "drive"],
        ),
        (
            "on another of the Skipper's devices, by its address",
            recorded(),
            format!("{DRIVE_LINE}in  iologik_e1213_di_00 bool drive in:0.2\n"),
            true,
            &["iologik_e1213_di_00", "drive", "iologik_e1213"],
        ),
        (
            "on a device the Skipper does not have",
            recorded(),
            "device press modbus-tcp 192.168.33.70 unit=1\nin  enabled bool press di:0\n".into(),
            true,
            &["enabled", "press", "drive"],
        ),
        (
            "an output on a device the Skipper does not have",
            recorded(),
            "device press modbus-tcp 192.168.33.70 unit=1\nout vmax int press hr:4:u32\n".into(),
            true,
            &["vmax", "press", "drive"],
        ),
        (
            "a channel of a profile the project does not have",
            recorded(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n"),
            false,
            &["iologik_e1213_di_00", "IO"],
        ),
        (
            "a channel the profile does not have",
            recorded(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-99\n"),
            true,
            &["iologik_e1213_di_00", "DI-99"],
        ),
        (
            "a channel on a line with no profile",
            recorded(),
            "device IO enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool IO ch:DI-00\n"
                .into(),
            true,
            &["iologik_e1213_di_00", "DI-00"],
        ),
        (
            "another channel of the same device",
            format!("{DRIVE_LINE}in  light bool drive in:0.0\nin  start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.2\n"),
            true,
            &["start", "in:0.2", "in:0.1"],
        ),
        (
            "another channel of the same device, the names apart in case",
            format!("{DRIVE_LINE}in  Start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.2\n"),
            true,
            &["start", "in:0.2", "in:0.1"],
        ),
        (
            "the other direction at the same place",
            format!("{DRIVE_LINE}in  run bool drive in:0.0\n"),
            format!("{DRIVE_LINE}out run bool drive out:0.0\n"),
            true,
            &["run", "out:0.0", "in:0.0"],
        ),
        (
            "the other direction of the same number",
            "device press modbus-tcp 192.168.33.70 unit=1\nin  run bool press di:0\n".into(),
            "device press modbus-tcp 192.168.33.70 unit=1\nout run bool press coil:0\n".into(),
            true,
            &["run", "coil:0", "di:0"],
        ),
        (
            "renamed to a name the Skipper still has on another channel",
            format!("{DRIVE_LINE}in  light bool drive in:0.0\nin  start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n"),
            true,
            &["start", "in:0.0", "in:0.1"],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, has_profiles, words) in &rows {
        let none = |_: &str| None;
        let m = if *has_profiles {
            for_skipper(Some(project), node, &profiles, &nothing)
        } else {
            for_skipper(Some(project), node, &none, &nothing)
        };
        let named = m.refused.iter().any(|r| {
            let low = r.to_lowercase();
            words.iter().all(|w| low.contains(&w.to_lowercase()))
        });
        if !named {
            wrong.push(format!(
                "{what}: want one refusal with {words:?}; refused {:?}, notes {:?}, sent:\n{}",
                m.refused, m.notes, m.map
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

/// The other half: the same device, direction and resolved channel is one
/// point however it is spelt, and a name a rename in the same map freed
/// can be used again. Each row: the point lines the map sent has, each
/// name once.
#[test]
fn the_same_channel_is_one_point_and_a_freed_name_can_be_used_again() {
    let rows: Vec<(&str, String, String, &[&str])> = vec![
        (
            "the same point by its profile's channel",
            recorded(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n"),
            &["in iologik_e1213_di_00 bool IO di:0"],
        ),
        (
            "the Skipper reads the unit by Modbus, the project by its profile",
            "device rio modbus-tcp 192.168.33.60 unit=1\nin  part bool rio di:0\n".into(),
            format!("{E1213_LINE}in  part bool IO ch:DI-00\n"),
            &["in part bool IO di:0"],
        ),
        (
            "start renamed go, and a new start on the next channel",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n"),
            format!("{DRIVE_LINE}in  go bool drive in:0.0\nin  start bool drive in:0.1\n"),
            &["in go bool drive in:0.0", "in start bool drive in:0.1"],
        ),
        (
            "the same, the new start written first",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.1\nin  go bool drive in:0.0\n"),
            &["in go bool drive in:0.0", "in start bool drive in:0.1"],
        ),
        (
            "start renamed go, and a new start on another device",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n{SKIPPER_E1213}"),
            format!("{DRIVE_LINE}in  go bool drive in:0.0\n{E1213_LINE}in  start bool IO ch:DI-01\n"),
            &["in go bool drive in:0.0", "in start bool IO di:1"],
        ),
        (
            "two names swapped, each freed by the other's rename",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\nin  stop bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  stop bool drive in:0.0\nin  start bool drive in:0.1\n"),
            &["in stop bool drive in:0.0", "in start bool drive in:0.1"],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, want) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &nothing);
        let lines = lines_of(&m.map);
        let parsed = helmsman_nodecore::iomap::parse(&m.map);
        let missing: Vec<&&str> = want.iter().filter(|w| !lines.iter().any(|l| l == **w)).collect();
        if !m.refused.is_empty() || !missing.is_empty() || parsed.is_err() {
            wrong.push(format!(
                "{what}: refused {:?}, missing {missing:?}, the Skipper's parser {:?}, sent:\n{}",
                m.refused,
                parsed.err(),
                m.map
            ));
            continue;
        }
        one_spelling(&m.map).unwrap_or_else(|e| wrong.push(format!("{what}: {e}:\n{}", m.map)));
    }
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

/// No device or point name twice, case aside, and every point names its
/// device as that device's own line spells it.
fn one_spelling(map: &str) -> Result<(), String> {
    let mut devices: Vec<String> = Vec::new();
    let mut points: Vec<String> = Vec::new();
    let lines = lines_of(map);
    for l in &lines {
        let w: Vec<&str> = l.split(' ').collect();
        let (seen, name) = match w[0] {
            "device" => (&mut devices, w[1]),
            "in" | "out" => (&mut points, w[1]),
            _ => continue,
        };
        if seen.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            return Err(format!("{name} is there twice"));
        }
        seen.push(name.into());
    }
    for l in &lines {
        let w: Vec<&str> = l.split(' ').collect();
        if matches!(w[0], "in" | "out") && w[3] != "sim" && !devices.iter().any(|d| d == w[3]) {
            return Err(format!("`{l}` names a device no line spells so ({devices:?})"));
        }
    }
    Ok(())
}

/// Device names apart only in case (the Skipper's `io`, the project's
/// `IO`): the map sent spells the device one way and both parsers take it.
#[test]
fn device_names_apart_only_in_case_go_to_the_skipper_under_one_spelling() {
    let node = format!(
        "{DRIVE_LINE}in  enabled bool drive in:0.0\n{}in  di_01 bool io di:1\n",
        SKIPPER_E1213
            .replace(" iologik_e1213 ", " io ")
            .replace("iologik_e1213_di_00", "di_00")
    );
    helmsman_nodecore::iomap::parse(&node).expect("setup: the Skipper holds this list");
    for project in [
        format!("{E1213_LINE}in  light bool IO ch:DI-00\n"),
        format!("{E1213_LINE}in  di_00 bool IO ch:DI-00\n"),
        // Nothing but the device's line.
        E1213_LINE.to_string(),
        "device IO enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  light bool IO di:0\n".to_string(),
        // A new point beside the Skipper's own.
        format!("{E1213_LINE}in  third bool IO ch:DI-02\n"),
    ] {
        let m = for_skipper(Some(&project), &node, &profiles, &nothing);
        assert!(m.refused.is_empty(), "{project}: {:?}", m.refused);
        both_take(&m.map);
        if let Err(e) = one_spelling(&m.map) {
            panic!("{project}: {e}:\n{}", m.map);
        }
        assert_eq!(m.map.matches("192.168.33.60 ").count(), 1, "{}", m.map);
        // Made again from what it made, it is the same.
        let again = for_skipper(Some(&m.map), &node, &profiles, &nothing);
        assert_eq!(again.map, m.map, "{project}");
    }
}

// ---- which device, by what the project's line says (2026-11-30, J1) ----
//
// The review of ff563a76: devices were matched by host alone, so an output
// the project has on Modbus unit 2 went to unit 1's coil with no refusal.
// A device is its transport, host, port and unit (or EtherNet/IP
// connection), defaults filled in. Two units at one host are two devices,
// each with its own line, name and points. A channel moves to another
// transport only through a profile with it on both.
//
// What a point must reach is worked out from the PROJECT's line alone, by
// the Skipper's own parser, never from the map that was sent.

use helmsman_nodecore::iomap::{Addr, Device, Dir, IoMap, Link};

/// The Skipper's parser. On some addresses near 65535 it overflows (seen
/// 2026-11-30): a panic here, and a wrapped, accepted address in firmware,
/// which is built without overflow checks. Those addresses are out of
/// range, so a panic counts as refused.
fn node_parse(text: &str) -> Result<IoMap, String> {
    std::panic::catch_unwind(|| helmsman_nodecore::iomap::parse(text))
        .map_err(|_| "the parser overflowed".to_string())?
        .map_err(|e| format!("{e:?}"))
}

/// A device as its wire is reached: host, port, and unit or connection.
type Unit = ([u8; 4], u16, String);

fn unit_of(d: &Device) -> Unit {
    let link = match &d.link {
        Link::Modbus { unit } => format!("Modbus unit {unit}"),
        Link::Enip(e) => format!(
            "EtherNet/IP {}/{}:{}/{}:{}{}",
            e.configuration,
            e.o_to_t,
            e.o_to_t_len,
            e.t_to_o,
            e.t_to_o_len,
            if e.input_only { " input only" } else { "" }
        ),
    };
    (d.host, d.port, link)
}

/// One input or output of one unit.
type Wire = (Unit, Dir, Addr);

/// The device lines (under `name`) a project's device line can mean: its
/// own, or the E1213's profile on each of its transports.
fn meant(line: &str, name: &str) -> Vec<String> {
    let w: Vec<&str> = line.split_whitespace().collect();
    if w[2] != "device:moxa-iologik-e1213" {
        return vec![format!("device {name} {}", w[2..].join(" "))];
    }
    let host = w[3];
    let unit = w
        .iter()
        .find_map(|p| p.strip_prefix("modbus-tcp.unit="))
        .unwrap_or("1");
    vec![
        format!("device {name} enip-io {host} profile=moxa-e1213 rpi_ms=100"),
        format!("device {name} modbus-tcp {host} unit={unit}"),
    ]
}

/// The units a map's device line can mean.
fn units(line: &str) -> Vec<Unit> {
    meant(line, "d")
        .iter()
        .filter_map(|l| {
            // A list needs a point: one that any transport has.
            node_parse(&format!(
                "{l}\nin  p bool d {}\n",
                if l.contains("o2t=") { "in:0.0" } else { "di:0" }
            ))
            .ok()
        })
        .map(|m| unit_of(&m.devices[0]))
        .collect()
}

/// Each device line of `map` with its name.
fn device_lines(map: &str) -> Vec<(String, String)> {
    map.lines()
        .filter(|l| l.starts_with("device "))
        .map(|l| (l.split_whitespace().nth(1).unwrap().to_string(), l.to_string()))
        .collect()
}

/// Each real point of `map`: its line's words (direction, name, type,
/// device, address) and every wire its own line can mean.
fn wires(map: &str) -> Vec<(Vec<String>, Vec<Wire>)> {
    let devices = device_lines(map);
    map.lines()
        .filter(|l| l.starts_with("in ") || l.starts_with("out "))
        .map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>())
        .filter(|w| w[3] != "sim")
        .map(|w| {
            let line = &devices
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&w[3]))
                .unwrap_or_else(|| panic!("setup: {w:?} is on no device"))
                .1;
            let wires = meant(line, "d")
                .iter()
                .filter_map(|l| {
                    let at = w[4].strip_prefix("ch:").map_or_else(
                        || w[4].clone(),
                        |ch| {
                            let n: u8 = ch[3..].parse().unwrap();
                            match (&ch[..2], l.contains(" enip-io ")) {
                                ("DI", _) => format!("di:{n}"),
                                (_, true) => format!("do:{n}"),
                                _ => format!("coil:{n}"),
                            }
                        },
                    );
                    let m = node_parse(&format!("{l}\n{} p {} d {at}\n", w[0], w[2])).ok()?;
                    Some((unit_of(&m.devices[0]), m.points[0].dir, m.points[0].addr))
                })
                .collect();
            (w, wires)
        })
        .collect()
}

/// What became of a project's map on a Skipper's list.
#[derive(Debug, PartialEq)]
enum Merged {
    Refused(String),
    /// Each point where its own line has it; what was left out, said.
    Right {
        said: String,
    },
    Wrong(String),
}

fn judge(project: &str, node: &str) -> Merged {
    let m = for_skipper(Some(project), node, &profiles, &nothing);
    if !m.refused.is_empty() {
        return Merged::Refused(m.refused.join("; "));
    }
    let said = m.notes.join(" ");
    let wrong = |why: String| Merged::Wrong(format!("{why}\n-- sent (notes {said:?}):\n{}", m.map));
    let sent = match node_parse(&m.map) {
        Ok(s) => s,
        Err(e) => return wrong(format!("the Skipper refuses the list sent: {e:?}")),
    };
    let real: Vec<(String, String, Wire)> = sent
        .points
        .iter()
        .filter(|p| !p.is_sim())
        .map(|p| {
            let d = &sent.devices[p.device];
            (p.name.clone(), d.id.clone(), (unit_of(d), p.dir, p.addr))
        })
        .collect();
    for (w, meant) in wires(project) {
        let name = &w[1];
        let Some((_, on, wire)) = real.iter().find(|r| r.0.eq_ignore_ascii_case(name)) else {
            if said.contains(name.as_str()) {
                continue;
            }
            return wrong(format!("{name} is left out without a word"));
        };
        if !meant.contains(wire) {
            return wrong(format!(
                "WRONG WIRE: {name} is {meant:?} in the project, sent as {wire:?}"
            ));
        }
        if !on.eq_ignore_ascii_case(&w[3]) {
            return wrong(format!(
                "{name}'s device is {} in the project, sent as {on}",
                w[3]
            ));
        }
    }
    // Nothing of the Skipper's is lost, and a unit the project has not
    // named keeps its own name.
    let mine: Vec<Unit> = device_lines(project).iter().flat_map(|d| units(&d.1)).collect();
    for (w, at) in wires(node) {
        let Some((_, on, _)) = real.iter().find(|r| at.contains(&r.2)) else {
            return wrong(format!("the Skipper's {} ({at:?}) is gone", w[1]));
        };
        if !mine.contains(&at[0].0) && !on.eq_ignore_ascii_case(&w[3]) {
            return wrong(format!("the Skipper's {} went from {} to {on}", w[1], w[3]));
        }
    }
    Merged::Right { said }
}

/// What a row of [`which_device`] must come to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Want {
    /// Merged, every point on its own wire, nothing left out.
    Merge,
    /// Refused, with all of these words in it.
    Refuse(&'static [&'static str]),
    /// The Skipper's device name on another unit, port or transport:
    /// refused, or the words say what was left out (a deploy then refuses
    /// when the program uses one of its points).
    Said(&'static str),
    /// Refused or right: never a wrong wire.
    NeverWrong,
}

/// What it is, the Skipper's list, the project's map, what must come of it.
type DeviceRow = (&'static str, &'static str, &'static str, Want);

const U1: &str = "device a modbus-tcp 192.168.33.60 unit=1\nout valve bool a coil:0\nin  part bool a di:0\n";
const BOTH: &str = "device a modbus-tcp 192.168.33.60 unit=1\nout valve bool a coil:0\ndevice b modbus-tcp 192.168.33.60 unit=2\nout pump bool b coil:0\n";
const ENIP: &str = "device a enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout valve bool a do:0\n";
const DRIVE_CONN: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout run bool drive out:0.0\n";

fn device_rows() -> Vec<DeviceRow> {
    use Want::{Merge, NeverWrong, Refuse, Said};
    vec![
        (
            "unit 2 added beside the Skipper's unit 1",
            U1,
            "device b modbus-tcp 192.168.33.60 unit=2\nout pump bool b coil:0\n",
            Merge,
        ),
        (
            "unit 2 added, unit 1 in the project too",
            U1,
            "device a modbus-tcp 192.168.33.60 unit=1\nout valve bool a coil:0\ndevice b modbus-tcp 192.168.33.60 unit=2\nout pump bool b coil:0\n",
            Merge,
        ),
        (
            "both units on the Skipper, unit 2 renamed with its point",
            BOTH,
            "device press modbus-tcp 192.168.33.60 unit=2\nout clamp bool press coil:0\n",
            Merge,
        ),
        (
            "both units on the Skipper, unit 1 renamed (its default unit)",
            BOTH,
            "device press modbus-tcp 192.168.33.60\nout clamp bool press coil:0\n",
            Merge,
        ),
        (
            "both units on the Skipper, both renamed, unit 2 first",
            BOTH,
            "device two modbus-tcp 192.168.33.60 unit=2\nout second bool two coil:0\ndevice one modbus-tcp 192.168.33.60:502\nout first bool one coil:0\n",
            Merge,
        ),
        (
            "both units on the Skipper, their names swapped",
            BOTH,
            "device b modbus-tcp 192.168.33.60 unit=1\nout first bool b coil:0\ndevice a modbus-tcp 192.168.33.60 unit=2\nout second bool a coil:0\n",
            NeverWrong,
        ),
        (
            "both units on the Skipper, their points' names swapped",
            BOTH,
            "device a modbus-tcp 192.168.33.60 unit=1\nout pump bool a coil:0\ndevice b modbus-tcp 192.168.33.60 unit=2\nout valve bool b coil:0\n",
            NeverWrong,
        ),
        (
            "unit 2 under the name of unit 1's output",
            U1,
            "device b modbus-tcp 192.168.33.60 unit=2\nout valve bool b coil:0\n",
            Refuse(&["valve", "a", "b"]),
        ),
        (
            "the unit edited, its output's name kept",
            U1,
            "device a modbus-tcp 192.168.33.60 unit=2\nout valve bool a coil:0\n",
            Said("a"),
        ),
        (
            "the unit edited, its output renamed",
            U1,
            "device a modbus-tcp 192.168.33.60 unit=2\nout pump bool a coil:0\n",
            Said("a"),
        ),
        (
            "the port edited",
            U1,
            "device a modbus-tcp 192.168.33.60:503 unit=1\nout pump bool a coil:0\n",
            Said("a"),
        ),
        (
            "the transport edited",
            U1,
            "device a enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout pump bool a do:0\n",
            Said("a"),
        ),
        (
            "another port, under a name of its own",
            U1,
            "device b modbus-tcp 192.168.33.60:503 unit=1\nout pump bool b coil:0\n",
            Merge,
        ),
        (
            "the default port and unit written out, renamed",
            "device a modbus-tcp 192.168.33.60\nout valve bool a coil:0\n",
            "device press modbus-tcp 192.168.33.60:502 unit=1\nout clamp bool press coil:0\n",
            Merge,
        ),
        (
            "EtherNet/IP's port written out, renamed",
            ENIP,
            "device press enip-io 192.168.33.60:44818 profile=moxa-e1213 rpi_ms=100\nout clamp bool press do:0\n",
            Merge,
        ),
        (
            "its update time edited: the same connection, renamed",
            DRIVE_CONN,
            "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=50\nout go bool motor out:0.0\n",
            Merge,
        ),
        (
            "Modbus added beside EtherNet/IP at one host",
            ENIP,
            "device b modbus-tcp 192.168.33.60 unit=1\nout pump bool b coil:1\n",
            Merge,
        ),
        (
            "EtherNet/IP added beside Modbus at one host",
            U1,
            "device b enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout pump bool b do:1\n",
            Merge,
        ),
        (
            "both transports on the Skipper, the Modbus one renamed",
            "device a enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout valve bool a do:0\ndevice b modbus-tcp 192.168.33.60 unit=1\nin  part bool b di:0\n",
            "device press modbus-tcp 192.168.33.60 unit=1\nin  seen bool press di:0\n",
            Merge,
        ),
        // The Skipper's parser takes one EtherNet/IP connection a host.
        (
            "another EtherNet/IP connection to one host",
            DRIVE_CONN,
            "device other enip-io 192.168.33.1 config=2 o2t=113:36 t2o=101:16 rpi_ms=20\nout go bool other out:0.0\n",
            Refuse(&["other", "drive"]),
        ),
        (
            "a profile's device the Skipper has as Modbus unit 1",
            U1,
            "device press device:moxa-iologik-e1213 192.168.33.60\nout clamp bool press ch:DO-00\n",
            Merge,
        ),
        (
            "a profile's device beside Modbus unit 2",
            "device a modbus-tcp 192.168.33.60 unit=2\nout valve bool a coil:0\n",
            "device press device:moxa-iologik-e1213 192.168.33.60\nout clamp bool press ch:DO-00\n",
            Merge,
        ),
        (
            "a profile's device with both units on the Skipper",
            BOTH,
            "device press device:moxa-iologik-e1213 192.168.33.60\nout clamp bool press ch:DO-00\n",
            Merge,
        ),
        (
            "a profile's device set to unit 2, both units on the Skipper",
            BOTH,
            "device press device:moxa-iologik-e1213 192.168.33.60 modbus-tcp.unit=2\nout clamp bool press ch:DO-00\n",
            Merge,
        ),
        (
            "a profile's device beside Modbus at another port",
            "device a modbus-tcp 192.168.33.60:503 unit=1\nout valve bool a coil:0\n",
            "device press device:moxa-iologik-e1213 192.168.33.60\nout clamp bool press ch:DO-00\n",
            Merge,
        ),
    ]
}

/// Every row that does not come to what it must, at once.
#[test]
fn a_device_is_its_transport_host_port_and_unit_never_its_host_alone() {
    let rows = device_rows();
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|(what, node, project, want)| {
            let got = judge(project, node);
            let ok = match (want, &got) {
                (Want::Merge, Merged::Right { said }) => said.is_empty(),
                (Want::Refuse(words), Merged::Refused(why)) => words.iter().all(|w| {
                    why.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .any(|s| s == *w)
                }),
                (Want::Said(_), Merged::Refused(_))
                | (Want::NeverWrong, Merged::Refused(_) | Merged::Right { .. }) => true,
                // The old unit's own point may keep a name the project
                // has on the new one, but never without a word.
                (Want::Said(name), _) => {
                    let m = for_skipper(Some(project), node, &profiles, &nothing);
                    m.notes.iter().any(|n| {
                        n.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .any(|s| s == *name)
                    })
                }
                _ => false,
            };
            (!ok).then(|| format!("## {what}: want {want:?}, got {got:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n").replace("\\n", "\n")
    );
}

// The property: whatever the two maps, a merge that succeeds has each real
// point of the project on the wire its own line gives it.

/// A generated device's line after its name: several to a host.
const SHAPES: [&str; 16] = [
    "modbus-tcp 192.168.33.60",
    "modbus-tcp 192.168.33.60:502 unit=1",
    "modbus-tcp 192.168.33.60 unit=2",
    "modbus-tcp 192.168.33.60:503 unit=1",
    "modbus-tcp 192.168.33.60:503 unit=2",
    "enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100",
    "enip-io 192.168.33.60:44818 profile=moxa-e1213 rpi_ms=200",
    "enip-io 192.168.33.60 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
    "modbus-tcp 192.168.33.61 unit=1",
    "modbus-tcp 192.168.33.61 unit=2",
    "enip-io 192.168.33.61 profile=moxa-e1213 rpi_ms=100",
    "modbus-tcp 192.168.33.62",
    // Only a project's: by the profile.
    "device:moxa-iologik-e1213 192.168.33.60",
    "device:moxa-iologik-e1213 192.168.33.60 modbus-tcp.unit=2",
    "device:moxa-iologik-e1213 192.168.33.61",
    "device:moxa-iologik-e1213 192.168.33.62",
];
const A_SKIPPERS: usize = 12;
const SKIPPER_NAMES: [&str; 4] = ["io", "drive", "rio", "press"];
const PROJECT_NAMES: [&str; 6] = ["IO", "Drive", "rio", "press", "motor", "line"];
const POINT_NAMES: [&str; 7] = ["start", "Start", "go", "stop", "lamp", "LAMP", "run"];

/// A generated map: devices (a name, a shape) and points (output or not,
/// a name, which device, which channel).
#[derive(Debug, Clone)]
struct Gen {
    devices: Vec<(&'static str, &'static str)>,
    points: Vec<(bool, usize, usize, u8)>,
}

impl Gen {
    /// As a map: a device whose name or unit is there already is left out,
    /// and so is a point whose name or channel is.
    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let mut devices: Vec<(&str, &str)> = Vec::new();
        let mut taken: Vec<Unit> = Vec::new();
        for (name, shape) in &self.devices {
            let us = units(&format!("device {name} {shape}"));
            // One EtherNet/IP connection to a host.
            let clash = us.iter().any(|u| {
                taken
                    .iter()
                    .any(|t| t == u || (t.0 == u.0 && t.1 == 44818 && u.1 == 44818))
            });
            if clash || devices.iter().any(|d| d.0.eq_ignore_ascii_case(name)) {
                continue;
            }
            taken.extend(us);
            devices.push((name, shape));
            let _ = writeln!(out, "device {name} {shape}");
        }
        let mut names: Vec<&str> = Vec::new();
        let mut channels = Vec::new();
        for (is_out, name, device, n) in &self.points {
            if devices.is_empty() {
                break;
            }
            let (name, k) = (POINT_NAMES[*name], device % devices.len());
            if names.iter().any(|m| m.eq_ignore_ascii_case(name)) || channels.contains(&(*is_out, k, *n)) {
                continue;
            }
            names.push(name);
            channels.push((*is_out, k, *n));
            let (dev, shape) = devices[k];
            let at = match (is_out, shape) {
                (false, s) if s.starts_with("device:") => format!("ch:DI-{n:02}"),
                (true, s) if s.starts_with("device:") => format!("ch:DO-{n:02}"),
                (false, s) if s.contains("o2t=") => format!("in:0.{n}"),
                (true, s) if s.contains("o2t=") => format!("out:0.{n}"),
                (false, _) => format!("di:{n}"),
                (true, s) if s.starts_with("enip-io") => format!("do:{n}"),
                (true, _) => format!("coil:{n}"),
            };
            let _ = writeln!(
                out,
                "{} {name} bool {dev} {at}",
                if *is_out { "out" } else { "in" }
            );
        }
        out
    }
}

fn a_map(names: &'static [&'static str], shapes: usize) -> impl proptest::strategy::Strategy<Value = Gen> {
    use proptest::prelude::*;
    (
        proptest::collection::vec((0..names.len(), 0..shapes), 0..5),
        proptest::collection::vec((any::<bool>(), 0..POINT_NAMES.len(), 0..4_usize, 0..4_u8), 0..7),
    )
        .prop_map(move |(devices, points)| Gen {
            devices: devices.into_iter().map(|(n, s)| (names[n], SHAPES[s])).collect(),
            points,
        })
}

/// For any small lists with several units, ports and transports at one
/// host, a merge that succeeds is one the Skipper takes, with no name
/// twice, each real point of the project on the wire the PROJECT's own
/// line gives it (or said to be left out), and no channel of the Skipper's
/// lost. Not generated: `sim` points, and a project device under a Skipper
/// device's name that is another device (the rows above have those).
#[test]
fn any_merge_that_succeeds_binds_each_project_point_where_the_project_put_it() {
    use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};
    // The same cases every run, and no file of failures beside the source.
    let config = Config {
        cases: 6000,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let maps = (
        a_map(&SKIPPER_NAMES, A_SKIPPERS),
        a_map(&PROJECT_NAMES, SHAPES.len()),
    );
    let (merged, one_host) = (std::cell::Cell::new(0_u32), std::cell::Cell::new(0_u32));
    let ran = runner.run(&maps, |(node, mut project)| {
        let list = node.text();
        if !list.is_empty()
            && let Err(e) = node_parse(&list)
        {
            return Err(TestCaseError::fail(format!(
                "setup: no list a Skipper holds: {e:?}\n{list}"
            )));
        }
        let theirs = device_lines(&list);
        project.devices.retain(|(name, shape)| {
            let mine = units(&format!("device {name} {shape}"));
            theirs
                .iter()
                .all(|(n, l)| !n.eq_ignore_ascii_case(name) || units(l).iter().all(|u| mine.contains(u)))
        });
        let own = project.text();
        if (list.clone() + &own).is_empty() {
            return Ok(());
        }
        match judge(&own, &list) {
            Merged::Wrong(why) => Err(TestCaseError::fail(format!(
                "{why}\n-- the Skipper's list:\n{list}-- the project's io.map:\n{own}"
            ))),
            Merged::Refused(_) => Ok(()),
            Merged::Right { .. } => {
                let m = for_skipper(Some(&own), &list, &profiles, &nothing);
                if let Err(e) = one_spelling(&m.map) {
                    return Err(TestCaseError::fail(format!("{e}:\n{}", m.map)));
                }
                let hosts = |t: &str| -> Vec<[u8; 4]> {
                    device_lines(t)
                        .iter()
                        .filter_map(|d| units(&d.1).first().map(|u| u.0))
                        .collect()
                };
                let (h, p) = (hosts(&list), wires(&own));
                merged.set(merged.get() + u32::from(!p.is_empty()));
                let shared = hosts(&own).iter().any(|x| h.contains(x));
                one_host.set(one_host.get() + u32::from(!p.is_empty() && shared));
                Ok(())
            }
        }
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
    // Not vacuous: merges with points to place, many beside the Skipper's
    // own device at the same host.
    assert!(
        merged.get() > 600 && one_host.get() > 200,
        "only {} merges succeeded, {} at a shared host",
        merged.get(),
        one_host.get()
    );
}

// ---- a placeholder is never a real point (Nick, 2026-11-30) ----
//
// Case F2, card `sim-name-real-output`: a project `sim` point under the
// name of a real Skipper point is refused, naming the point and the
// Skipper's device and channel, with the two ways out. It never becomes
// the real point, and the real one is never dropped for it. The Skipper's
// own `sim` points are as they were. A name this deploy's renames free is
// still refused to a placeholder (case G7): until the new list is saved it
// is the real point's. (A real point may take one, case D.)

/// One refusal has all of `words` and says both ways out.
fn refused_for_a_real_point(m: &crate::skipper_map::ForSkipper, words: &[&str]) -> Result<(), String> {
    let said = m.refused.iter().any(|r| {
        let low = r.to_lowercase();
        words
            .iter()
            .chain(&["rename", "delete"])
            .all(|w| low.contains(&w.to_lowercase()))
    });
    if said {
        return Ok(());
    }
    Err(format!(
        "want one refusal with {words:?}, rename and delete; refused {:?}, notes {:?}, sent:\n{}",
        m.refused, m.notes, m.map
    ))
}

#[test]
fn a_placeholder_under_a_real_skipper_points_name_is_refused_naming_both() {
    let header = crate::placeholders::HEADER;
    let rows: [(&str, String, &[&str]); 8] = [
        (
            "an input",
            "in  enabled bool sim\n".into(),
            &["enabled", "drive", "in:0.0"],
        ),
        (
            "an output",
            "out vmax int sim\n".into(),
            &["vmax", "drive", "out:8:u32"],
        ),
        (
            "an output, the names apart in case",
            "out VMax int sim\n".into(),
            &["vmax", "drive", "out:8:u32"],
        ),
        (
            "an input, the names apart in case",
            "in  IOLOGIK_E1213_DI_00 bool sim\n".into(),
            &["iologik_e1213_di_00", "iologik_e1213", "di:0"],
        ),
        (
            "the other direction",
            "out enabled bool sim\n".into(),
            &["enabled", "drive", "in:0.0"],
        ),
        (
            "another type",
            "out enable bool sim\n".into(),
            &["enable", "drive", "out:17:u8"],
        ),
        (
            "one an earlier deploy added",
            format!("{header}\nin  stop bool sim\nout slew int sim\n"),
            &["slew", "drive", "out:20:i32"],
        ),
        (
            "on a unit the project renamed",
            format!("{DRIVE_LINE}in  enabled bool sim\n").replace(" drive ", " motor "),
            &["enabled", "drive", "in:0.0"],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, project, words) in &rows {
        let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
        if let Err(e) = refused_for_a_real_point(&m, words) {
            wrong.push(format!("{what}: {e}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

/// The Skipper's own placeholders are no real points: the project's under
/// their names, in any case, go as they did.
#[test]
fn a_placeholder_under_the_name_of_a_skippers_placeholder_goes_as_before() {
    for (project, line) in [
        ("in  start bool sim\nout running bool sim\n", "in start bool sim"),
        ("in  START bool sim\n", "in START bool sim"),
    ] {
        let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
        assert!(m.refused.is_empty(), "{project}: {:?}", m.refused);
        both_take(&m.map);
        has_line(&m.map, line);
    }
}

/// The Skipper's `start` goes as `go`, which frees the name for a real
/// point, never for a placeholder: it is on the Skipper's list now.
#[test]
fn a_placeholder_may_not_take_a_real_points_name_that_a_rename_frees() {
    let node = format!("{DRIVE_LINE}in  start bool drive in:0.0\nin  stop bool drive in:0.1\n");
    for sim in [
        "in  start bool sim\n",
        "in  START bool sim\n",
        "out start bool sim\n",
    ] {
        for project in [
            format!("{DRIVE_LINE}in  go bool drive in:0.0\n{sim}"),
            format!("{sim}{DRIVE_LINE}in  go bool drive in:0.0\n"),
        ] {
            let m = for_skipper(Some(&project), &node, &profiles, &nothing);
            if let Err(e) = refused_for_a_real_point(&m, &["start", "drive", "in:0.0"]) {
                panic!("{project}{e}");
            }
        }
    }
}

// ---- the Skipper's own address rules (2026-11-30, J10) ----
//
// An address is what the Skipper's parser says it is: bits 0 to 7, numbers
// in range, nothing wrapped, no panic. One it refuses is refused here, by
// point and address, whether the device is the Skipper's or new. One
// channel has one format and type, and a new device's names are each
// there once.

/// What the Skipper's parser makes of `line` (a point's, on device `d`) on
/// the device line `device` by itself.
fn alone(device: &str, line: &str) -> bool {
    node_parse(&format!("{device}\n{line}\n")).is_ok()
}

/// A point at `address` on the Skipper's own device and on a new one:
/// (what, its list, the project's map, whether the Skipper takes it).
fn placed(dir: &str, ty: &str, address: &str) -> Vec<(&'static str, String, String, bool)> {
    let enip = "enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20";
    let modbus = "modbus-tcp 192.168.33.70 unit=1";
    let point = format!("{dir} zz_point {ty} d {address}");
    let mut out = Vec::new();
    for (shape, first) in [(enip, "in  far bool d in:3.7"), (modbus, "in  far bool d di:31")] {
        let device = format!("device d {shape}");
        assert!(alone(&device, first), "setup: a Skipper holds {device} {first}");
        let ok = alone(&device, &point);
        let project = format!("{device}\n{point}\n");
        out.push((
            "on the Skipper's device",
            format!("{device}\n{first}\n"),
            project.clone(),
            ok,
        ));
        out.push(("on a new device", E1213_ALONE.into(), project, ok));
    }
    out
}

const E1213_ALONE: &str =
    "device other enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  seen bool other di:0\n";

/// Nothing the Skipper refuses gets past the merge: refused naming the
/// point and its address. `None`: as it must be.
fn address_wrong(dir: &str, ty: &str, address: &str) -> Option<String> {
    placed(dir, ty, address)
        .into_iter()
        .find_map(|(what, node, project, ok)| {
            let made = std::panic::catch_unwind(|| for_skipper(Some(&project), &node, &profiles, &nothing));
            let Ok(m) = made else {
                return Some(format!("{dir} {ty} {address} {what}: PANIC"));
            };
            if !ok {
                let named = m
                    .refused
                    .iter()
                    .any(|r| r.contains("zz_point") && r.contains(address));
                return (!named).then(|| {
                    format!(
                        "{dir} {ty} {address} {what}: the Skipper refuses it; refused {:?}, notes {:?}, sent:\n{}",
                        m.refused, m.notes, m.map
                    )
                });
            }
            match judge(&project, &node) {
                Merged::Wrong(why) => Some(format!("{dir} {ty} {address} {what}: {why}")),
                _ => None,
            }
        })
}

#[test]
fn an_address_the_skipper_refuses_is_refused_by_point_and_address() {
    let rows = [
        ("in ", "bool", "in:0.8"),
        ("in ", "bool", "in:0.255"),
        ("out", "bool", "out:0.9"),
        ("in ", "bool", "in:65535.7"),
        ("in ", "bool", "in:65536.0"),
        ("in ", "bool", "in:536870912.0"),
        ("in ", "bool", "in:4294967295.7"),
        ("in ", "bool", "in:2305843009213693952.0"),
        ("in ", "bool", "in:18446744073709551615.7"),
        ("out", "bool", "out:99999999999999999999999.1"),
        ("in ", "int", "in:65535:u32"),
        ("in ", "int", "in:4294967296:u8"),
        ("in ", "bool", "di:4294967296"),
        ("in ", "bool", "di:18446744073709551616"),
        ("out", "bool", "do:65536"),
        ("out", "bool", "coil:65536"),
        ("out", "bool", "coil:4294967296"),
        ("in ", "int", "hr:65536"),
        ("in ", "int", "hr:65535:u32"),
        ("in ", "int", "ir:4294967296:i32"),
        ("in ", "bool", "in:0."),
        ("in ", "bool", "in:.0"),
        ("in ", "bool", "in:-1.0"),
        ("in ", "bool", "in:0.0.0"),
        ("in ", "int", "in:0:u24"),
        ("in ", "bool", "di:"),
        ("in ", "real", "in:0:u32"),
        // And these it takes.
        ("in ", "bool", "in:0.7"),
        ("out", "int", "out:0:u32"),
        ("out", "bool", "coil:0"),
        ("in ", "int", "hr:3:i32"),
    ];
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|(dir, ty, at)| address_wrong(dir, ty, at))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

/// The same for addresses nobody wrote down: whatever is written, the
/// merge does not panic, refuses what the Skipper does, and puts what it
/// takes on its own wire.
#[test]
fn any_address_is_refused_or_is_the_skippers_own_reading_of_it() {
    use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};
    let config = Config {
        cases: 3000,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let address = "(in|out|di|do|coil|hr|ir):([0-9]{1,3}|[0-9]{4,11}|[0-9]{18,24})([.][0-9]{1,3}|:(u8|i8|u16|i16|u32|i32|f32|u32sw|x9))?";
    let made = (
        proptest::sample::select(vec!["in ", "out"]),
        proptest::sample::select(vec!["bool", "int", "real"]),
        address,
    );
    let taken = std::cell::Cell::new(0_u32);
    let ran = runner.run(&made, |(dir, ty, at)| {
        taken.set(taken.get() + u32::from(placed(dir, ty, &at).iter().any(|p| p.3)));
        address_wrong(dir, ty, &at).map_or(Ok(()), |why| Err(TestCaseError::fail(why)))
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
    assert!(taken.get() > 50, "not vacuous: the Skipper took {}", taken.get());
}

/// The Skipper's `position` is in:4:i32 and its `vmax` out:8:u32: the same
/// bytes read another way are no second point.
#[test]
fn one_channel_has_one_format_and_type_or_both_points_are_named() {
    let rows: [(&str, &str, &[&str]); 7] = [
        ("another sign", "in  pos int drive in:4:u32", &["pos", "position"]),
        (
            "another type",
            "in  pos real drive in:4:f32",
            &["pos", "position"],
        ),
        (
            "another width",
            "in  pos int drive in:4:i16",
            &["pos", "position"],
        ),
        (
            "part of its bytes",
            "in  pos int drive in:6:i16",
            &["pos", "position"],
        ),
        (
            "one of its bits",
            "in  pos bool drive in:4.0",
            &["pos", "position"],
        ),
        (
            "its own name, another format",
            "in  position int drive in:4:u32",
            &["position", "in:4:u32", "in:4:i32"],
        ),
        ("an output's", "out top int drive out:8:i32", &["top", "vmax"]),
    ];
    let wrong: Vec<String> = rows
        .iter()
        .filter_map(|(what, point, words)| {
            let m = for_skipper(
                Some(&format!("{DRIVE_LINE}{point}\n")),
                &recorded(),
                &profiles,
                &nothing,
            );
            let named = m.refused.iter().any(|r| words.iter().all(|w| r.contains(w)));
            (!named).then(|| {
                format!(
                    "{what}: want one refusal with {words:?}; refused {:?}, notes {:?}",
                    m.refused, m.notes
                )
            })
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {} rows:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_name_twice_on_new_devices_is_refused_by_name() {
    let press = "device press modbus-tcp 192.168.33.70 unit=1\n";
    for (what, project) in [
        (
            "on one device",
            format!("{press}in  guard bool press di:0\nin  guard bool press di:1\n"),
        ),
        (
            "apart in case",
            format!("{press}in  guard bool press di:0\nin  GUARD bool press di:1\n"),
        ),
        (
            "an input and an output",
            format!("{press}in  guard bool press di:0\nout guard bool press coil:1\n"),
        ),
        (
            "on two devices",
            format!(
                "{press}in  guard bool press di:0\ndevice line modbus-tcp 192.168.33.71 unit=1\nin  guard bool line di:0\n"
            ),
        ),
        (
            "two devices of one name",
            format!(
                "{press}in  guard bool press di:0\ndevice PRESS modbus-tcp 192.168.33.71 unit=1\nin  other bool PRESS di:0\n"
            ),
        ),
    ] {
        let m = for_skipper(Some(&project), &recorded(), &profiles, &nothing);
        let name = if what == "two devices of one name" {
            "press"
        } else {
            "guard"
        };
        assert!(
            m.refused.iter().any(|r| r.to_lowercase().contains(name)),
            "{what}: refused by name: {:?} (notes {:?}):\n{}",
            m.refused,
            m.notes,
            m.map
        );
    }
}
