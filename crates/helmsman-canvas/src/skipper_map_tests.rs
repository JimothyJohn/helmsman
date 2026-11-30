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
        // Not a name: an address the unit's line on the Skipper cannot
        // have, which its parser would refuse once sent.
        (
            "a Modbus address on a unit the Skipper drives by EtherNet/IP",
            SKIPPER_E1213.into(),
            "device IO modbus-tcp 192.168.33.60 unit=1\nout lamp bool IO coil:0\n".into(),
            true,
            &["lamp", "coil:0"],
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

// The property: whatever the two maps, a merge that succeeds binds each
// real point of the project where the project put it.

/// How a generated device's line is written.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Modbus,
    Enip,
    /// By the E1213's profile (a project's only).
    Profile,
}

/// A generated point: output or not, its name, which device, which
/// channel, and (on `EtherNet/IP`) whether it is spelt by the assembly.
type GenPoint = (bool, usize, usize, u8, bool);

const HOSTS: [u8; 4] = [60, 61, 62, 63];
const SKIPPER_NAMES: [&str; 4] = ["io", "drive", "rio", "press"];
const PROJECT_NAMES: [&str; 6] = ["IO", "Drive", "rio", "press", "motor", "line"];
const POINT_NAMES: [&str; 7] = ["start", "Start", "go", "stop", "lamp", "LAMP", "run"];

/// A generated map: its devices (name, the host's last byte, how the line
/// is written) and its points.
#[derive(Debug, Clone)]
struct Gen {
    devices: Vec<(&'static str, u8, Kind)>,
    points: Vec<GenPoint>,
}

/// A point's address as its map writes it.
fn address(kind: Kind, out: bool, n: u8, by_assembly: bool) -> String {
    match (kind, out, by_assembly) {
        (Kind::Profile, false, _) => format!("ch:DI-{n:02}"),
        (Kind::Profile, true, _) => format!("ch:DO-{n:02}"),
        (Kind::Enip, false, true) => format!("in:0.{n}"),
        (Kind::Enip, true, true) => format!("out:0.{n}"),
        (_, false, _) => format!("di:{n}"),
        (Kind::Enip, true, false) => format!("do:{n}"),
        (Kind::Modbus, true, _) => format!("coil:{n}"),
    }
}

impl Gen {
    /// As a map; devices and points a map may not hold together (a name or
    /// a channel twice) are left out, the first kept.
    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        for (name, host, kind) in &self.devices {
            let _ = match kind {
                Kind::Modbus => writeln!(out, "device {name} modbus-tcp 192.168.33.{host} unit=1"),
                Kind::Enip => writeln!(
                    out,
                    "device {name} enip-io 192.168.33.{host} profile=moxa-e1213 rpi_ms=100"
                ),
                Kind::Profile => writeln!(out, "device {name} device:moxa-iologik-e1213 192.168.33.{host}"),
            };
        }
        for (dir, name, _, device, at) in self.kept() {
            let _ = writeln!(out, "{dir} {name} bool {device} {at}");
        }
        out
    }

    /// The points in the text: direction, name, host, device name, address.
    fn kept(&self) -> Vec<(&'static str, &'static str, u8, &'static str, String)> {
        let mut out: Vec<(&str, &str, u8, &str, String)> = Vec::new();
        let mut channels = Vec::new();
        for (is_out, name, device, n, by_assembly) in &self.points {
            if self.devices.is_empty() {
                break;
            }
            let (dev, host, kind) = self.devices[device % self.devices.len()];
            let name = POINT_NAMES[*name];
            // The E1213 has four outputs, and one channel is one point
            // whichever way it is spelt.
            let channel = (*is_out, host, n % 4);
            if channels.contains(&channel) || out.iter().any(|p| p.1.eq_ignore_ascii_case(name)) {
                continue;
            }
            channels.push(channel);
            let at = address(kind, *is_out, n % 4, *by_assembly);
            out.push((if *is_out { "out" } else { "in" }, name, host, dev, at));
        }
        out
    }
}

/// Up to three devices, one a host, named apart case aside, and points.
fn a_map(
    names: &'static [&'static str],
    kinds: &'static [Kind],
) -> impl proptest::strategy::Strategy<Value = Gen> {
    use proptest::prelude::*;
    let device = (0..names.len(), 0..HOSTS.len(), 0..kinds.len());
    let point = (
        any::<bool>(),
        0..POINT_NAMES.len(),
        0..3_usize,
        0..4_u8,
        any::<bool>(),
    );
    (
        proptest::collection::vec(device, 0..4),
        proptest::collection::vec(point, 0..6),
    )
        .prop_map(move |(ds, points)| {
            let mut devices: Vec<(&'static str, u8, Kind)> = Vec::new();
            for (n, h, k) in ds {
                let (name, host) = (names[n], HOSTS[h]);
                if !devices
                    .iter()
                    .any(|d| d.0.eq_ignore_ascii_case(name) || d.1 == host)
                {
                    devices.push((name, host, kinds[k]));
                }
            }
            Gen { devices, points }
        })
}

/// What must hold of the map made from `project` on a Skipper running
/// `node`, when it is not refused.
fn binds_as_the_project_says(node: &Gen, project: &Gen) -> Result<bool, String> {
    use helmsman_nodecore::iomap::{Dir, parse};
    let m = for_skipper(Some(&project.text()), &node.text(), &profiles, &nothing);
    // Nothing on either side is no map to send, not a merge.
    if !m.refused.is_empty() || (node.text() + &project.text()).is_empty() {
        return Ok(false);
    }
    let sent = parse(&m.map).map_err(|e| format!("the Skipper refuses the map sent: {e:?}\n{}", m.map))?;
    one_spelling(&m.map).map_err(|e| format!("{e}:\n{}", m.map))?;
    for (dir, name, host, device, at) in project.kept() {
        let Some(p) = sent.points.iter().find(|p| p.name.eq_ignore_ascii_case(name)) else {
            if m.notes.iter().any(|n| n.contains(name)) {
                continue;
            }
            return Err(format!(
                "`{dir} {name}` is left out without a word ({:?}):\n{}",
                m.notes, m.map
            ));
        };
        let line = lines_of(&m.map)
            .into_iter()
            .find(|l| l.starts_with("device ") && l.contains(&format!(" 192.168.33.{host} ")))
            .ok_or_else(|| format!("no device at .{host} for `{dir} {name}` ({device}):\n{}", m.map))?;
        // What the project's address is on the transport that was sent:
        // the profile's own table for a channel, else as written.
        let driver = line.split(' ').nth(2).unwrap();
        let resolved = at.strip_prefix("ch:").map_or_else(
            || at.clone(),
            |ch| {
                let n = ch[3..].trim_start_matches('0');
                let n = if n.is_empty() { "0" } else { n };
                match (&ch[..2], driver) {
                    ("DI", _) => format!("di:{n}"),
                    (_, "enip-io") => format!("do:{n}"),
                    _ => format!("coil:{n}"),
                }
            },
        );
        let sent_as = line.split(' ').nth(1).unwrap();
        let alone = parse(&format!("{line}\n{dir} {name} bool {sent_as} {resolved}\n")).map_err(|e| {
            format!(
                "`{dir} {name}` at {at} is no channel of {line}, and was not refused ({e:?}):\n{}",
                m.map
            )
        })?;
        let want = &alone.points[0];
        let on_host = (!p.is_sim()).then(|| sent.devices[p.device].host);
        let want_dir = if dir == "out" { Dir::Out } else { Dir::In };
        if on_host != Some([192, 168, 33, host]) || p.dir != want_dir || p.addr != want.addr {
            return Err(format!(
                "the project's `{dir} {name}` is .{host} {at}; sent as {:?} {:?} on {on_host:?}:\n{}",
                p.dir, p.addr, m.map
            ));
        }
    }
    Ok(true)
}

/// For any small project and Skipper lists, a merge that succeeds is a map
/// the Skipper takes, with no name twice, and has each real point of the
/// project on its own unit, direction and resolved channel (or says it
/// left it out). Left out of what is generated: `sim` points in the
/// project, and a project device under a Skipper device's name at another
/// address, whose points a deploy judges by what the program uses.
#[test]
fn any_merge_that_succeeds_binds_each_project_point_where_the_project_put_it() {
    use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};
    // The same cases every run, and no file of failures beside the source.
    let config = Config {
        cases: 4000,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let maps = (
        a_map(&SKIPPER_NAMES, &[Kind::Modbus, Kind::Enip]),
        a_map(&PROJECT_NAMES, &[Kind::Modbus, Kind::Enip, Kind::Profile]),
    );
    let made = std::cell::Cell::new(0_u32);
    let ran = runner.run(&maps, |(node, mut project)| {
        project.devices.retain(|d| {
            !node
                .devices
                .iter()
                .any(|n| n.0.eq_ignore_ascii_case(d.0) && n.1 != d.1)
        });
        let list = node.text();
        if !list.is_empty()
            && let Err(e) = helmsman_nodecore::iomap::parse(&list)
        {
            return Err(TestCaseError::fail(format!(
                "setup: no list a Skipper holds: {e:?}\n{list}"
            )));
        }
        match binds_as_the_project_says(&node, &project) {
            Ok(ok) => {
                made.set(made.get() + u32::from(ok && !project.kept().is_empty()));
                Ok(())
            }
            Err(why) => Err(TestCaseError::fail(format!(
                "{why}\n-- the Skipper's list:\n{list}-- the project's io.map:\n{}",
                project.text()
            ))),
        }
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
    // Not vacuous: many of them were merges with points to place.
    assert!(made.get() > 400, "only {} merges succeeded", made.get());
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
