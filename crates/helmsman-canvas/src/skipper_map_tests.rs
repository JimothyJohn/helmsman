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

/// A plant engineer reads the refusal (CLAUDE.md, "Errors a user
/// meets"): the point, its device and the channel, in plain words. The
/// transport's io.map keyword (`enip-io`, `modbus-tcp`) is not a word for
/// them; "EtherNet/IP" or "Modbus TCP" may name it, or nothing.
#[test]
fn a_channel_the_profile_lacks_is_refused_by_name() {
    let p = "device rio device:moxa-iologik-e1213 192.168.33.60\nin  x bool rio ch:DI-99\n";
    let m = for_skipper(Some(p), NODE, &profiles, &nothing);
    assert_eq!(m.refused.len(), 1, "{:?}", m.refused);
    plain_channel_refusal(&m.refused[0], "x", "rio", "DI-99");
}

/// A refusal of `point` on `device` for a channel the unit lacks, in a
/// plant engineer's words.
#[track_caller]
fn plain_channel_refusal(r: &str, point: &str, device: &str, channel: &str) {
    assert!(
        r.contains(point) && r.contains(device) && r.contains(channel) && r.contains("no channel"),
        "names {point}, {device} and {channel}: {r}"
    );
    for id in ["enip-io", "modbus-tcp"] {
        assert!(!r.contains(id), "the transport's keyword {id}: {r}");
    }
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
/// placeholders. Until 2026-11-30 one under a real point's name gave way
/// to the Skipper's point with no word; now it is refused, naming both
/// (Nick, `sim-name-real-output`). One under a name of its own is kept.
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
/// not the Skipper's device, and is never merged into the Skipper's line.
/// The merge, which does not see the program, refuses it naming the
/// device, or leaves it out in words naming its point and the device; the
/// page refuses the deploy either way (round 3, Q3, 2026-11-30:
/// `wrong_device_tests::round_three_tests`). Until then the deploy went on
/// without it, which this test said on 2026-11-29.
#[test]
fn a_project_device_with_a_skippers_name_at_another_address_is_not_merged_silently() {
    let project = "device drive modbus-tcp 192.168.33.99 unit=1\nin  part bool drive di:3\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    let said = m.words().expect("the deploy says what it did with it");
    assert!(rewires(&said).is_none(), "{said}");
    if !m.refused.is_empty() {
        assert!(m.refused.iter().any(|r| has_word(r, "drive")), "{:?}", m.refused);
        return;
    }
    both_take(&m.map);
    assert!(!m.map.contains("192.168.33.99"), "{}", m.map);
    names_nothing(&m.map, "part");
    has_line(
        &m.map,
        "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
    );
    assert!(has_word(&said, "part") && has_word(&said, "drive"), "{said}");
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

// ---- round two (review of draft PR #684, 2026-11-29) ----
//
// Its first case, a new point on a Skipper device's channel that the
// Skipper lists no point for (`lamp` on DO-00 of `IO`), sent on that
// device, is withdrawn: W5 (2026-11-30, `skipper-wrong-unit`) leaves such
// a point out with a note, or refuses it when the program uses it, until
// it is on the Skipper's own I/O list
// (`a_point_where_the_skippers_device_has_none_is_never_sent_and_always_named`).

/// A new point (`lamp`) on a channel the recording's E1213 does not have:
/// the deploy is refused naming the point and the channel, never left out
/// quietly.
#[test]
fn a_new_point_on_a_channel_the_skippers_device_lacks_is_refused_by_name() {
    let project = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00\nout lamp bool IO ch:DO-99 safe=false\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    let r = m
        .refused
        .iter()
        .find(|r| r.contains("lamp") && r.contains("DO-99"))
        .unwrap_or_else(|| panic!("refused by name: {:?} (notes {:?})", m.refused, m.notes));
    plain_channel_refusal(r, "lamp", "IO", "DO-99");
}

/// `lamp` on a channel of one of the Skipper's devices where the page has
/// no table of the unit's channels: the E1213 written as the Skipper
/// writes it (no `device:` profile) with `ch:DO-99`, and the drive's raw
/// assembly at `out:30:u8`. FEATURES: a point on a channel "the unit does
/// not have" is refused by name; one on a Skipper device's channel the
/// Skipper lists no point for "is as that feature says" (W5: not used,
/// left out with a note). With no table the page cannot say the unit
/// lacks the channel, so W5 holds it: not refused, not sent, named in a
/// note.
#[test]
fn a_point_on_a_channel_of_a_unit_with_no_known_table_is_held_as_w5_says() {
    for (what, project) in [
        (
            "the E1213 as the Skipper writes it",
            "device IO enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  light_switch bool IO di:0\nout lamp bool IO ch:DO-99 safe=false\n",
        ),
        (
            "the drive's raw assembly",
            "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout lamp int drive out:30:u8\n",
        ),
    ] {
        let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
        assert!(m.refused.is_empty(), "{what}: held, not refused: {:?}", m.refused);
        names_nothing(&m.map, "lamp");
        assert!(
            m.notes.iter().any(|n| n.contains("lamp")),
            "{what}: a note names lamp: {:?}",
            m.notes
        );
    }
}

// ---- R-3 (review of the salvage, round 3): the line sent for a
// Skipper channel is the project's ----

/// A project point on one of the Skipper's own channels carries its own
/// options (the Skipper's firmware takes each: unit, min, max, warn,
/// alarm, decimals, wired; helmsman-nodecore iomap.rs): they go to the
/// Skipper with the project's name, never dropped while io.map shows
/// them kept. The list sent parses on the Skipper.
#[test]
fn a_project_point_on_a_skipper_channel_goes_with_its_own_options() {
    let opts = [
        "unit=mm",
        "min=0",
        "max=500",
        "warn=10..450",
        "alarm=..490",
        "decimals=1",
        "wired=ifm/if6123",
    ];
    let project = format!("{DRIVE_LINE}in  pos int drive in:4:i32 {}\n", opts.join(" "));
    let m = for_skipper(Some(&project), &recorded(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    let line = lines_of(&m.map)
        .into_iter()
        .find(|l| l.starts_with("in pos int drive "))
        .unwrap_or_else(|| panic!("no line for pos:\n{}", m.map));
    for o in opts {
        assert!(
            line.split(' ').any(|w| w == o),
            "`{o}` is dropped from `{line}` (notes {:?})",
            m.notes
        );
    }
    helmsman_nodecore::iomap::parse(&m.map)
        .unwrap_or_else(|e| panic!("the Skipper refuses it: {e:?}\n{}", m.map));
}

/// A `bool` point takes `unit=` and `wired=` on the Skipper: the E1213's
/// input under the project's name keeps them.
#[test]
fn a_project_bool_point_on_a_skipper_channel_keeps_its_unit_and_wired() {
    let project = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  light_switch bool IO ch:DI-00 unit=V wired=ifm/if6123\n";
    let m = for_skipper(Some(project), &recorded(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    let line = lines_of(&m.map)
        .into_iter()
        .find(|l| l.starts_with("in light_switch bool IO "))
        .unwrap_or_else(|| panic!("no line for light_switch:\n{}", m.map));
    for o in ["unit=V", "wired=ifm/if6123"] {
        assert!(line.split(' ').any(|w| w == o), "`{o}` is dropped from `{line}`");
    }
    helmsman_nodecore::iomap::parse(&m.map)
        .unwrap_or_else(|e| panic!("the Skipper refuses it: {e:?}\n{}", m.map));
}

/// The project types the Skipper's `position` (int, in:4:i32) as `real`:
/// refused, naming the point and both types, never sent as the
/// Skipper's `int` under the project's name.
#[test]
fn a_project_point_typed_otherwise_than_the_skippers_channel_is_refused_naming_both_types() {
    let project = format!("{DRIVE_LINE}in  pos real drive in:4:i32\n");
    let m = for_skipper(Some(&project), &recorded(), &profiles, &nothing);
    assert!(
        m.refused
            .iter()
            .any(|r| r.contains("pos") && r.contains("int") && r.contains("real")),
        "refused naming pos, int and real: {:?} (notes {:?}; sent:\n{})",
        m.refused,
        m.notes,
        m.map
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
    // A refused map is sent nowhere; what the Agent is told then is
    // pinned by `a_refused_list_leaves_the_agent_the_skippers_own_points`
    // (box_projects_tests.rs): the Skipper's own `start` on in:0.1.
    if m.refused.is_empty() {
        assert!(
            !starts.iter().any(|l| l.ends_with(" in:0.1")),
            "start is bound to a channel the project did not give it:\n{}",
            m.map
        );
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

// ---- never another device's point (2026-11-30, `skipper-wrong-unit`) ----
//
// The merge took a project device for the Skipper's by its host alone, and
// a point for the Skipper's by its name alone, so a project's output could
// drive another unit, another device or another channel with no refusal,
// or the page said to make the program do so. The contract:
//
// - W3. A device is its transport, host, port and unit (or EtherNet/IP
//   connection), defaults filled in. An exact match is looked for first. A
//   device with none, at a Skipper device's host or under its name (or
//   that cannot be told apart from one), is refused: both named, what
//   differs, and not to use the other's point.
// - W1. A project point may have a real Skipper point's name only as that
//   very point: same device, direction, channel and format.
// - W2. A project `sim` point may not have a real Skipper point's name.
//
// What a point means comes from the PROJECT's own line, read by the
// Skipper's parser, never from the list that was sent.

use helmsman_nodecore::iomap::{Addr, Device, Dir, Link, parse as node_parse};

/// A device as it is reached: host, port, and unit or connection.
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

/// One input or output of one unit, with its format.
type Wire = (Unit, Dir, Addr, Option<helmsman_nodecore::iomap::Fmt>);

/// A project's device line as `device d ...` on the transport it resolves
/// to: the E1213's profile goes by EtherNet/IP, its first.
fn resolved(line: &str) -> String {
    let w: Vec<&str> = line.split_whitespace().collect();
    if w[2] == "device:moxa-iologik-e1213" {
        return format!("device d enip-io {} profile=moxa-e1213 rpi_ms=100", w[3]);
    }
    format!("device d {}", w[2..].join(" "))
}

/// The unit a device line means, by the Skipper's parser.
fn unit(line: &str) -> Unit {
    unit_if(line).unwrap_or_else(|e| panic!("setup: no Skipper device: {line}: {e}"))
}

/// [`unit`], or why the Skipper's parser takes no such device.
fn unit_if(line: &str) -> Result<Unit, String> {
    let l = resolved(line);
    // A list needs a point: one its transport has.
    let at = if l.contains("o2t=") { "in:0.0" } else { "di:0" };
    let m = node_parse(&format!("{l}\nin p bool d {at}\n")).map_err(|e| format!("{e:?}"))?;
    Ok(unit_of(&m.devices[0]))
}

/// Each device line of `map` with its name.
fn device_lines(map: &str) -> Vec<(String, String)> {
    map.lines()
        .filter(|l| l.starts_with("device "))
        .map(|l| (l.split_whitespace().nth(1).unwrap().to_string(), l.to_string()))
        .collect()
}

/// The words of each point line of `map`: direction, name, type, device
/// and (not for `sim`) address.
fn point_lines(map: &str) -> Vec<Vec<String>> {
    map.lines()
        .filter(|l| l.starts_with("in ") || l.starts_with("out "))
        .map(|l| l.split_whitespace().map(str::to_string).collect())
        .collect()
}

/// Whether a real point is written above its device's line, which a box
/// takes and a Skipper does not.
fn point_above_its_device(map: &str) -> bool {
    let mut seen: Vec<&str> = Vec::new();
    map.lines().any(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        if w.first() == Some(&"device") {
            seen.push(w[1]);
            return false;
        }
        matches!(w.first(), Some(&("in" | "out")))
            && w[3] != "sim"
            && !seen.iter().any(|s| s.eq_ignore_ascii_case(w[3]))
    })
}

/// Each real point of `map`, its line's words and the wire they mean.
fn wires(map: &str) -> Vec<(Vec<String>, Wire)> {
    let devices = device_lines(map);
    point_lines(map)
        .into_iter()
        .filter(|w| w[3] != "sim")
        .map(|w| {
            let line = &devices
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&w[3]))
                .unwrap_or_else(|| panic!("setup: {w:?} is on no device"))
                .1;
            let at = w[4].strip_prefix("ch:").map_or_else(
                || w[4].clone(),
                |ch| {
                    let n: u8 = ch[3..].parse().unwrap();
                    format!("{}:{n}", ch[..2].to_ascii_lowercase())
                },
            );
            let text = format!("{}\n{} p {} d {at}\n", resolved(line), w[0], w[2]);
            let m = node_parse(&text).unwrap_or_else(|e| panic!("setup: {e:?}\n{text}"));
            let p = &m.points[0];
            (w, (unit_of(&m.devices[0]), p.dir, p.addr, p.fmt))
        })
        .collect()
}

/// Whether `text` has `word` (or one of them, with `|` between): whole, in
/// any case; a channel or an address (it has a `:` or a `.`) anywhere.
pub(crate) fn has_word(text: &str, word: &str) -> bool {
    if word.contains('|') {
        return word.split('|').any(|w| has_word(text, w));
    }
    let (text, word) = (text.to_lowercase(), word.to_lowercase());
    if word.contains([':', '.', '/', '-', ' ']) {
        return text.contains(&word);
    }
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|s| s == word)
}

/// Words that would have the program moved to another point.
pub(crate) fn rewires(said: &str) -> Option<&'static str> {
    let low = said.to_lowercase();
    ["the same channel", "describe can make the change"]
        .into_iter()
        .find(|w| low.contains(w))
}

/// Says not to use something.
pub(crate) fn says_do_not_use(said: &str) -> bool {
    let low = said.to_lowercase().replace('\u{2019}', "'");
    low.contains("do not use") || low.contains("don't use")
}

/// What became of a project's map on a Skipper's list.
#[derive(Debug)]
enum Merged {
    Refused,
    /// Every point where its own line has it; what was left out, said.
    Right,
    Wrong(String),
}

/// The safety property. When nothing is refused the Skipper takes the
/// list, each real point of the project is on the wire the PROJECT's own
/// line means (or it is said to be left out, and nothing has its name), no
/// `sim` point of the project is real, the Skipper's own points are where
/// they were, and nothing says to use another name. Names follow contract
/// C (Nick, 2026-11-29): a Skipper point on a wire the project names goes
/// under the project's name, and the Skipper's name for it goes; a Skipper
/// device the project has goes under the project's device name.
fn judge(project: &str, node: &str) -> Merged {
    let m = for_skipper(Some(project), node, &profiles, &nothing);
    if !m.refused.is_empty() {
        return match m.refused.iter().find_map(|r| rewires(r)) {
            Some(w) => Merged::Wrong(format!("a refusal says {w:?}: {:?}", m.refused)),
            None => Merged::Refused,
        };
    }
    let said = m.notes.join(" ");
    let wrong = |why: String| Merged::Wrong(format!("{why}\n-- sent (notes {said:?}):\n{}", m.map));
    if m.map.trim().is_empty() && project.is_empty() && wires(node).is_empty() {
        // Nothing but the Skipper's own placeholders, which are not kept.
        return Merged::Right;
    }
    let sent = match node_parse(&m.map) {
        Ok(s) => s,
        // A point above its device's line, as the project has it: the
        // Skipper takes none of the list, so nothing is driven.
        Err(_) if point_above_its_device(project) => return Merged::Refused,
        Err(e) => return wrong(format!("the Skipper refuses the list sent: {e:?}")),
    };
    let find = |name: &str| sent.points.iter().find(|p| p.name.eq_ignore_ascii_case(name));
    let wire_of = |p: &helmsman_nodecore::iomap::Point| -> Wire {
        (unit_of(&sent.devices[p.device]), p.dir, p.addr, p.fmt)
    };
    let theirs = wires(node);
    for (w, meant) in wires(project) {
        let name = &w[1];
        match find(name) {
            Some(p) if p.is_sim() => return wrong(format!("{name} is real in the project, sent as sim")),
            Some(p) if wire_of(p) != meant => {
                return wrong(format!(
                    "WRONG WIRE: {name} is {meant:?} in the project, sent as {:?}",
                    wire_of(p)
                ));
            }
            Some(_) => {}
            None if has_word(&said, name) => {}
            None => return wrong(format!("{name} is left out without a word")),
        }
    }
    if let Some(w) = rewires(&format!("{:?} {said}", m.words())) {
        return wrong(format!("it says {w:?}"));
    }
    for w in point_lines(project).iter().filter(|w| w[3] == "sim") {
        match find(&w[1]) {
            Some(p) if p.is_sim() => {}
            got => return wrong(format!("{} is sim in the project, sent as {got:?}", w[1])),
        }
    }
    let mine = wires(project);
    // The project's name for each unit it has a device line for.
    let named: Vec<(String, Unit)> = device_lines(project)
        .into_iter()
        .filter_map(|(n, l)| unit_if(&l).ok().map(|u| (n, u)))
        .collect();
    for (w, at) in theirs {
        let device = named
            .iter()
            .find(|(_, u)| *u == at.0)
            .map_or(w[3].as_str(), |(n, _)| n.as_str());
        if let Some((pw, _)) = mine.iter().find(|(_, x)| *x == at) {
            // The project names this wire: its point is checked above,
            // and the Skipper's name for it is gone.
            if !pw[1].eq_ignore_ascii_case(&w[1])
                && let Some(p) = find(&w[1])
            {
                return wrong(format!(
                    "the Skipper's {} is still sent ({:?}) beside the project's {} on its wire",
                    w[1],
                    wire_of(p),
                    pw[1]
                ));
            }
            continue;
        }
        match find(&w[1]) {
            Some(p)
                if !p.is_sim()
                    && wire_of(p) == at
                    && sent.devices[p.device].id.eq_ignore_ascii_case(device) => {}
            got => {
                return wrong(format!(
                    "the Skipper's {w:?} (on the device the project calls {device}) is now {got:?}"
                ));
            }
        }
    }
    Merged::Right
}

/// One refusal has all of `names`, one of each group of `differs`, and no
/// words that would have the program moved.
fn refuses(
    m: &crate::skipper_map::ForSkipper,
    names: &[&str],
    differs: &[&[&str]],
    do_not_use: bool,
) -> Result<(), String> {
    let hit = m.refused.iter().any(|r| {
        names.iter().all(|w| has_word(r, w))
            && differs.iter().all(|g| g.iter().any(|w| has_word(r, w)))
            && (!do_not_use || says_do_not_use(r))
    });
    let said = format!("{:?} {:?} {:?}", m.words(), m.refused, m.notes);
    let why = if !hit {
        format!("no one refusal has {names:?} and {differs:?} (says not to use the other: {do_not_use})")
    } else if let Some(w) = rewires(&said) {
        format!("it says {w:?}")
    } else {
        return Ok(());
    };
    Err(format!(
        "{why}; refused {:?}, notes {:?}, sent:\n{}",
        m.refused, m.notes, m.map
    ))
}

fn all_rows(wrong: &[String], rows: usize) {
    assert!(
        wrong.is_empty(),
        "{} of {rows} rows:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

pub(crate) const U1: &str =
    "device rio modbus-tcp 192.168.33.60 unit=1\nout valve bool rio coil:0\nin  part bool rio di:0\n";
pub(crate) const BOTH: &str = "device rio modbus-tcp 192.168.33.60 unit=1\nout valve bool rio coil:0\ndevice press modbus-tcp 192.168.33.60 unit=2\nout pump bool press coil:0\n";
const ENIP: &str =
    "device rio enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout valve bool rio do:0\n";
const DRIVE_LINE: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\n";
const E1213_LINE: &str = "device IO device:moxa-iologik-e1213 192.168.33.60\n";

const UNITS: &[&[&str]] = &[&["unit"], &["1"], &["2"]];
const PORTS: &[&[&str]] = &[&["port"], &["502"], &["503"]];
const TRANSPORTS: &[&[&str]] = &[&["modbus", "modbus-tcp"], &["enip-io", "EtherNet/IP"]];
const CONNECTION: &[&[&str]] = &[&["connection"]];

/// What it is, the Skipper's list, the project's, the names a refusal
/// has, and what differs (one word of each group).
type Apart = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static [&'static str]],
);

#[test]
#[allow(clippy::too_many_lines)]
fn a_device_that_is_not_the_skippers_is_refused_naming_both_and_what_differs() {
    let rows: &[Apart] = &[
        (
            "unit 2 added beside the Skipper's unit 1",
            U1,
            "device press modbus-tcp 192.168.33.60 unit=2\nout pump bool press coil:0\n",
            &["press", "rio"],
            UNITS,
        ),
        (
            "the same, the Skipper's unit not written",
            "device rio modbus-tcp 192.168.33.60\nout valve bool rio coil:0\n",
            "device press modbus-tcp 192.168.33.60 unit=2\nout pump bool press coil:0\n",
            &["press", "rio"],
            UNITS,
        ),
        (
            "unit 2 added to a copy of the Skipper's lines",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nout valve bool rio coil:0\ndevice press modbus-tcp 192.168.33.60 unit=2\nout pump bool press coil:0\n",
            &["press", "rio"],
            UNITS,
        ),
        (
            "unit 2 under the name of unit 1's output",
            U1,
            "device press modbus-tcp 192.168.33.60 unit=2\nout valve bool press coil:0\n",
            &["press", "rio"],
            UNITS,
        ),
        (
            "the unit edited, its output's name kept",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=2\nout valve bool rio coil:0\n",
            &["rio"],
            UNITS,
        ),
        (
            "the unit edited, its output renamed",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=2\nout pump bool rio coil:0\n",
            &["rio"],
            UNITS,
        ),
        (
            "the unit edited, the names apart in case, tabs and a comment",
            U1,
            "device RIO modbus-tcp\t192.168.33.60 unit=2 # the press\nout VALVE bool RIO coil:0 # its valve\n",
            &["rio"],
            UNITS,
        ),
        (
            "the port edited",
            U1,
            "device rio modbus-tcp 192.168.33.60:503 unit=1\nout pump bool rio coil:0\n",
            &["rio"],
            PORTS,
        ),
        (
            "another port under a name of its own",
            U1,
            "device press modbus-tcp 192.168.33.60:503 unit=1\nout pump bool press coil:0\n",
            &["press", "rio"],
            PORTS,
        ),
        (
            "the transport edited",
            U1,
            "device rio enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout pump bool rio do:0\n",
            &["rio"],
            TRANSPORTS,
        ),
        (
            "Modbus beside EtherNet/IP",
            ENIP,
            "device press modbus-tcp 192.168.33.60 unit=1\nout pump bool press coil:1\n",
            &["press", "rio"],
            TRANSPORTS,
        ),
        (
            "EtherNet/IP beside Modbus",
            U1,
            "device press enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nout pump bool press do:1\n",
            &["press", "rio"],
            TRANSPORTS,
        ),
        (
            "another EtherNet/IP connection",
            "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout run bool drive out:0.0\n",
            "device other enip-io 192.168.33.1 config=2 o2t=113:36 t2o=101:16 rpi_ms=20\nout go bool other out:0.0\n",
            &["other", "drive"],
            CONNECTION,
        ),
        (
            "an input-only connection beside the exclusive owner's",
            ENIP,
            "device press enip-io 192.168.33.60 profile=moxa-e1213 connection=input-only rpi_ms=100\nin  seen bool press di:0\n",
            &["press", "rio"],
            CONNECTION,
        ),
        (
            "a profile's device (EtherNet/IP) the Skipper has as Modbus unit 1",
            U1,
            "device press device:moxa-iologik-e1213 192.168.33.60\nout clamp bool press ch:DO-00\n",
            &["press", "rio"],
            TRANSPORTS,
        ),
        (
            "the same, its output under the Skipper's name",
            U1,
            "device press device:moxa-iologik-e1213 192.168.33.60\nout valve bool press ch:DO-01\n",
            &["press", "rio"],
            TRANSPORTS,
        ),
        (
            "a profile's device beside Modbus unit 2",
            "device rio modbus-tcp 192.168.33.60 unit=2\nout valve bool rio coil:0\n",
            "device line device:moxa-iologik-e1213 192.168.33.60\nout clamp bool line ch:DO-00\n",
            &["line", "rio"],
            TRANSPORTS,
        ),
        (
            "a profile's device with unit 2 for Modbus, which it does not use",
            BOTH,
            "device line device:moxa-iologik-e1213 192.168.33.60 modbus-tcp.unit=2\nout clamp bool line ch:DO-00\n",
            &["line"],
            TRANSPORTS,
        ),
        (
            "a profile's device beside Modbus at another port",
            "device rio modbus-tcp 192.168.33.60:503 unit=1\nout valve bool rio coil:0\n",
            "device line device:moxa-iologik-e1213 192.168.33.60\nout clamp bool line ch:DO-00\n",
            &["line", "rio"],
            TRANSPORTS,
        ),
        (
            "a profile's device the scan found at the Skipper's Modbus unit",
            U1,
            "device line device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nout clamp bool line ch:DO-00\n",
            &["line", "rio"],
            TRANSPORTS,
        ),
        (
            "a profile the project lacks, at the Skipper's host",
            U1,
            "device line device:acme-widget 192.168.33.60\nout clamp bool line ch:DO-00\n",
            &["line", "rio"],
            &[],
        ),
        (
            "a driver a Skipper has not, at the Skipper's host",
            U1,
            "device ur ur-rtde 192.168.33.60\nout clamp bool ur do:0\n",
            &["ur", "rio"],
            &[],
        ),
        (
            "a unit that is no number",
            U1,
            "device line modbus-tcp 192.168.33.60 unit=x\nout clamp bool line coil:0\n",
            &["line", "rio"],
            &[],
        ),
        (
            "a unit no device has",
            U1,
            "device line modbus-tcp 192.168.33.60 unit=0\nout clamp bool line coil:0\n",
            &["line", "rio"],
            &[],
        ),
        (
            "two units in one line",
            U1,
            "device line modbus-tcp 192.168.33.60 unit=1 unit=2\nout clamp bool line coil:0\n",
            &["line", "rio"],
            &[],
        ),
        (
            "the host with leading zeros, which the Skipper reads as the same",
            U1,
            "device line modbus-tcp 192.168.033.060 unit=2\nout clamp bool line coil:0\n",
            &["line", "rio"],
            UNITS,
        ),
        // #684's case D (2026-11-29) had it refused for the point; W3
        // refuses the device.
        (
            "#684 D: a Modbus address on a unit the Skipper drives by EtherNet/IP",
            SKIPPER_E1213,
            "device IO modbus-tcp 192.168.33.60 unit=1\nout lamp bool IO coil:0\n",
            &["IO", "iologik_e1213"],
            TRANSPORTS,
        ),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, names, differs) in rows {
        let m = for_skipper(Some(project), node, &profiles, &scan);
        if let Err(e) = refuses(&m, names, differs, true) {
            wrong.push(format!("## {what}: {e}"));
        }
    }
    all_rows(&wrong, rows.len());
}

/// What it is, the Skipper's list, the project's, and the names the
/// project has for a Skipper point (its name, the Skipper's).
type Same = (
    &'static str,
    String,
    String,
    &'static [(&'static str, &'static str)],
);

/// The exact same device is found first, whatever else is at its host or
/// has its name, and merges under the project's names (contract C, Nick
/// 2026-11-29): each project point on its own wire, the Skipper's name for
/// a wire the project renames gone, the Skipper's other points where they
/// were ([`judge`]), and no "use the Skipper's name" anywhere. Until this
/// salvage of #684 it merged under the Skipper's names, with that advice
/// (the `skipper-wrong-unit` brief left the names to #684). Where the
/// project's name for one unit is the Skipper's name for another
/// ([`SAME_NAME_ELSEWHERE`]), the two cannot both go: refused, naming the
/// project's device and the Skipper's name for it (round 3, Q1,
/// 2026-11-30; `round_three_tests` has its words at the page).
#[test]
#[allow(clippy::too_many_lines)]
fn the_exact_same_device_merges_under_the_projects_names_with_no_advice() {
    let rows: Vec<Same> = vec![
        ("both units, copied", BOTH.into(), BOTH.into(), &[]),
        ("both units on the Skipper, unit 2 renamed with its output", BOTH.into(),
            "device line modbus-tcp 192.168.33.60 unit=2\nout clamp bool line coil:0\n".into(),
            &[("clamp", "pump")]),
        ("unit 2's output renamed, its device name kept", BOTH.into(),
            "device press modbus-tcp 192.168.33.60 unit=2\nout clamp bool press coil:0\n".into(),
            &[("clamp", "pump")]),
        ("both units on the Skipper, unit 1 renamed (its unit not written)", BOTH.into(),
            "device line modbus-tcp 192.168.33.60\nout clamp bool line coil:0\n".into(),
            &[("clamp", "valve")]),
        ("both renamed, unit 2 first", BOTH.into(),
            "device two modbus-tcp 192.168.33.60 unit=2\nout second bool two coil:0\ndevice one modbus-tcp 192.168.33.60:502\nout first bool one coil:0\n".into(),
            &[("second", "pump"), ("first", "valve")]),
        ("the two device names swapped, each output where it was", BOTH.into(),
            "device press modbus-tcp 192.168.33.60 unit=1\nout valve bool press coil:0\ndevice rio modbus-tcp 192.168.33.60 unit=2\nout pump bool rio coil:0\n".into(),
            &[]),
        ("the two device names swapped, the outputs renamed", BOTH.into(),
            "device press modbus-tcp 192.168.33.60 unit=1\nout first bool press coil:0\ndevice rio modbus-tcp 192.168.33.60 unit=2\nout second bool rio coil:0\n".into(),
            &[("first", "valve"), ("second", "pump")]),
        ("the Skipper's own rename gave unit 1's name to unit 2",
            "device press modbus-tcp 192.168.33.60 unit=1\nout valve bool press coil:0\ndevice rio modbus-tcp 192.168.33.60 unit=2\nout pump bool rio coil:0\n".into(),
            "device rio modbus-tcp 192.168.33.60 unit=1\nout clamp bool rio coil:0\n".into(),
            &[("clamp", "valve")]),
        ("the same over two hosts",
            "device press modbus-tcp 192.168.33.60\nout valve bool press coil:0\ndevice rio modbus-tcp 192.168.33.61\nout pump bool rio coil:0\n".into(),
            "device rio modbus-tcp 192.168.33.60\nout clamp bool rio coil:0\n".into(),
            &[("clamp", "valve")]),
        ("the default port and unit written out",
            "device rio modbus-tcp 192.168.33.60\nout valve bool rio coil:0\n".into(),
            "device line modbus-tcp 192.168.33.60:502 unit=1\nout clamp bool line coil:0\n".into(),
            &[("clamp", "valve")]),
        ("the same numbers with leading zeros", U1.into(),
            "device line modbus-tcp 192.168.033.060:0502 unit=01\nout clamp bool line coil:0\n".into(),
            &[("clamp", "valve")]),
        ("EtherNet/IP's port written out", ENIP.into(),
            "device line enip-io 192.168.33.60:44818 profile=moxa-e1213 rpi_ms=100\nout clamp bool line do:0\n".into(),
            &[("clamp", "valve")]),
        ("its update time edited: the same connection",
            format!("{DRIVE_LINE}out run bool drive out:0.0\n"),
            "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=50\nout go bool motor out:0.0\n".into(),
            &[("go", "run")]),
        ("both transports on the Skipper, the Modbus one renamed",
            format!("{ENIP}device press modbus-tcp 192.168.33.60 unit=1\nin  part bool press di:0\n"),
            "device line modbus-tcp 192.168.33.60 unit=1\nin  seen bool line di:0\n".into(),
            &[("seen", "part")]),
        ("a profile's device the Skipper has by EtherNet/IP", ENIP.into(),
            "device line device:moxa-iologik-e1213 192.168.33.60\nout clamp bool line ch:DO-00\n".into(),
            &[("clamp", "valve")]),
        ("the same, with Modbus there too, which the profile is not", format!("device press modbus-tcp 192.168.33.60 unit=1\nout pump bool press coil:0\n{ENIP}"),
            "device line device:moxa-iologik-e1213 192.168.33.60\nout clamp bool line ch:DO-00\n".into(),
            &[("clamp", "valve")]),
        ("a point of the Skipper's name on its own channel, by the profile",
            format!("{NODE}{SKIPPER_E1213}"),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n"),
            &[]),
        ("the same point, its name apart in case", U1.into(),
            "device line modbus-tcp 192.168.33.60\nout Valve bool line coil:0\n".into(),
            &[]),
        ("the same register, its default format written out",
            "device rio modbus-tcp 192.168.33.60 unit=1\nout speed int rio hr:5\n".into(),
            "device rio modbus-tcp 192.168.33.60 unit=1\nout speed int rio hr:5:u16\n".into(),
            &[]),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, renames) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &scan);
        let said = format!("{:?} {:?} {:?}", m.words(), m.refused, m.notes);
        if let Some(w) = rewires(&said) {
            wrong.push(format!("## {what}: it says {w:?}: {said}"));
            continue;
        }
        if let Some((_, mine, theirs)) = SAME_NAME_ELSEWHERE.iter().find(|c| c.0 == *what) {
            if let Err(e) = refuses(&m, &[*mine, *theirs], &[], false) {
                wrong.push(format!("## {what}: {e}"));
            }
            continue;
        }
        if !m.refused.is_empty() {
            wrong.push(format!("## {what}: refused {:?}, sent:\n{}", m.refused, m.map));
            continue;
        }
        match judge(project, node) {
            Merged::Right => {}
            Merged::Refused => {
                wrong.push(format!("## {what}: the Skipper takes none of it:\n{}", m.map));
                continue;
            }
            Merged::Wrong(why) => {
                wrong.push(format!("## {what}: {why}"));
                continue;
            }
        }
        let sent = point_lines(&m.map);
        for (mine, theirs) in *renames {
            if !sent.iter().any(|w| w[1].eq_ignore_ascii_case(mine)) {
                wrong.push(format!(
                    "## {what}: {mine} is not sent under the project's name:\n{}",
                    m.map
                ));
            }
            if sent.iter().any(|w| w[1].eq_ignore_ascii_case(theirs)) {
                wrong.push(format!(
                    "## {what}: the Skipper's {theirs} is still sent for the project's {mine}:\n{}",
                    m.map
                ));
            }
        }
    }
    all_rows(&wrong, rows.len());
}

/// Rows of [`the_exact_same_device_merges_under_the_projects_names_with_no_advice`]
/// where the project's name for one unit is the Skipper's name for
/// another: the row, the project's device name, the Skipper's name for
/// that device.
const SAME_NAME_ELSEWHERE: [(&str, &str, &str); 2] = [
    (
        "the Skipper's own rename gave unit 1's name to unit 2",
        "rio",
        "press",
    ),
    ("the same over two hosts", "rio", "press"),
];

/// What it is, the Skipper's list, the project's map, whether the project
/// has its profiles, and the words of one refusal.
type Named = (&'static str, String, String, bool, &'static [&'static str]);

/// W1. Both points with their devices and channels, at any host.
#[test]
#[allow(clippy::too_many_lines)]
fn a_project_point_under_another_points_name_is_refused_naming_both() {
    let bench = format!("{NODE}{SKIPPER_E1213}");
    let press = "device press modbus-tcp 192.168.33.70 unit=1\n";
    let rows: Vec<Named> = vec![
        ("an output on a new device at another host", bench.clone(),
            format!("{press}out enable int press hr:4\n"), true,
            &["enable", "press", "hr:4", "drive", "out:17:u8"]),
        ("the same, apart in case", bench.clone(),
            format!("{press}out Enable int press hr:4\n"), true,
            &["enable", "press", "hr:4", "drive", "out:17:u8"]),
        ("another output, with a format", bench.clone(),
            format!("{press}out vmax int press hr:4:u32\n"), true,
            &["vmax", "press", "hr:4:u32", "drive", "out:8:u32"]),
        ("an input on a new device at another host", bench.clone(),
            format!("{press}in  enabled bool press di:0\n"), true,
            &["enabled", "press", "di:0", "drive", "in:0.0"]),
        ("on a new device found by a profile at another host", bench.clone(),
            "device far device:moxa-iologik-e1213 192.168.33.80\nin  enabled bool far ch:DI-01\n".into(), true,
            &["enabled", "far", "di:1|DI-01", "drive", "in:0.0"]),
        ("on the Skipper's other device", bench.clone(),
            format!("{DRIVE_LINE}in  iologik_e1213_di_00 bool drive in:0.2\n"), true,
            &["iologik_e1213_di_00", "drive", "in:0.2", "iologik_e1213", "di:0"]),
        ("by its profile, on the Skipper's other device", bench.clone(),
            format!("{E1213_LINE}in  enabled bool IO ch:DI-01\n"), true,
            &["enabled", "IO", "di:1|DI-01", "drive", "in:0.0"]),
        ("by its profile, another channel", bench.clone(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-01\n"), true,
            &["iologik_e1213_di_00", "IO", "di:1|DI-01", "iologik_e1213", "di:0"]),
        ("a channel its profile does not have", bench.clone(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-99\n"), true,
            &["iologik_e1213_di_00", "DI-99"]),
        ("a channel of a profile the project does not have", bench.clone(),
            "device far device:moxa-iologik-e1213 192.168.33.80\nin  iologik_e1213_di_00 bool far ch:DI-00\n".into(), false,
            &["far"]),
        ("a channel on a line with no profile", bench,
            "device IO enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool IO ch:DI-00\n".into(), true,
            &["iologik_e1213_di_00", "DI-00"]),
        ("another channel of the same device",
            format!("{DRIVE_LINE}in  start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.2\n"), true,
            &["start", "drive", "in:0.2", "in:0.1"]),
        ("an output on another channel of the same device",
            format!("{DRIVE_LINE}out run bool drive out:0.0\n"),
            format!("{DRIVE_LINE}out run bool drive out:0.1\n"), true,
            &["run", "drive", "out:0.1", "out:0.0"]),
        ("the other direction",
            format!("{DRIVE_LINE}in  run bool drive in:0.0\n"),
            format!("{DRIVE_LINE}out run bool drive out:0.0\n"), true,
            &["run", "drive", "out:0.0", "in:0.0"]),
        ("the other direction of one register",
            format!("{press}out speed int press hr:5\n"),
            format!("{press}in  speed int press hr:5\n"), true,
            &["speed", "press", "hr:5"]),
        ("another format of one register",
            format!("{press}in  temp int press hr:5:u32\n"),
            format!("{press}in  temp int press hr:5:u32sw\n"), true,
            &["temp", "press", "hr:5:u32sw"]),
        ("two names swapped on one device",
            format!("{press}out valve bool press coil:0\nout pump bool press coil:1\n"),
            format!("{press}out pump bool press coil:0\nout valve bool press coil:1\n"), true,
            &["valve", "press", "coil:1", "coil:0"]),
        ("the outputs' names swapped between two units", BOTH.into(),
            "device rio modbus-tcp 192.168.33.60 unit=1\nout pump bool rio coil:0\ndevice press modbus-tcp 192.168.33.60 unit=2\nout valve bool press coil:0\n".into(), true,
            &["valve", "rio", "press", "coil:0"]),
        (
            "another name on the Skipper's channel, whose name is on another: no advice to use it",
            format!("{press}out valve bool press coil:0\n"),
            format!("{press}out clamp bool press coil:0\nout valve bool press coil:1\n"),
            true,
            &["valve", "press", "coil:1", "coil:0"],
        ),
        ("a name the Skipper has now swapped in its own list",
            format!("{press}out pump bool press coil:0\nout valve bool press coil:1\n"),
            format!("{press}out valve bool press coil:0\n"), true,
            &["valve", "press", "coil:0", "coil:1"]),
        ("the name of one Skipper point on another's channel",
            format!("{press}out valve bool press coil:0\nout pump bool press coil:1\n"),
            format!("{press}out pump bool press coil:0\n"), true,
            &["pump", "press", "coil:0", "coil:1"]),
        ("a point of the box's own image", U1.into(),
            "out valve bool box %QX0.0\n".into(), true,
            &["valve", "box", "rio", "coil:0"]),
        ("on a device the project does not list, another channel", U1.into(),
            "out valve bool rio coil:1\n".into(), true,
            &["valve", "rio", "coil:1", "coil:0"]),
        ("written before its device's line", U1.into(),
            "out valve bool press coil:4\ndevice press modbus-tcp 192.168.33.70 unit=1\n".into(), true,
            &["valve", "press", "coil:4", "rio", "coil:0"]),
        // #684's case D (2026-11-29), on the recording's list.
        ("#684 D: on another of the Skipper's devices, by a profile's channel", recorded(),
            format!("{E1213_LINE}in  enabled bool IO ch:DI-01\n"), true,
            &["enabled", "IO", "drive"]),
        ("#684 D: on another of the Skipper's devices, by its address", recorded(),
            format!("{DRIVE_LINE}in  iologik_e1213_di_00 bool drive in:0.2\n"), true,
            &["iologik_e1213_di_00", "drive", "iologik_e1213"]),
        ("#684 D: on a device the Skipper does not have", recorded(),
            "device press modbus-tcp 192.168.33.70 unit=1\nin  enabled bool press di:0\n".into(), true,
            &["enabled", "press", "drive"]),
        ("#684 D: an output on a device the Skipper does not have", recorded(),
            "device press modbus-tcp 192.168.33.70 unit=1\nout vmax int press hr:4:u32\n".into(), true,
            &["vmax", "press", "drive"]),
        // At the Skipper E1213's host with no profile to read: W3 refuses
        // the device, which #684 had refused for its point's name.
        ("#684 D: a channel of a profile the project does not have, at the Skipper's host", recorded(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n"), false,
            &["IO", "iologik_e1213"]),
        ("#684 D: a channel the profile does not have", recorded(),
            format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-99\n"), true,
            &["iologik_e1213_di_00", "DI-99"]),
        ("#684 D: a channel on a line with no profile", recorded(),
            "device IO enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool IO ch:DI-00\n".into(), true,
            &["iologik_e1213_di_00", "DI-00"]),
        ("#684 D: another channel of the same device",
            format!("{DRIVE_LINE}in  light bool drive in:0.0\nin  start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.2\n"), true,
            &["start", "in:0.2", "in:0.1"]),
        ("#684 D: another channel of the same device, the names apart in case",
            format!("{DRIVE_LINE}in  Start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.2\n"), true,
            &["start", "in:0.2", "in:0.1"]),
        ("#684 D: the other direction at the same place",
            format!("{DRIVE_LINE}in  run bool drive in:0.0\n"),
            format!("{DRIVE_LINE}out run bool drive out:0.0\n"), true,
            &["run", "out:0.0", "in:0.0"]),
        ("#684 D: the other direction of the same number",
            format!("{press}in  run bool press di:0\n"),
            format!("{press}out run bool press coil:0\n"), true,
            &["run", "coil:0", "di:0"]),
        ("#684 D: renamed to a name the Skipper still has on another channel",
            format!("{DRIVE_LINE}in  light bool drive in:0.0\nin  start bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n"), true,
            &["start", "in:0.0", "in:0.1"]),
        // #684 let a rename in the same map free a name; W1 does not.
        ("#684 D, withdrawn: start renamed go, and a new start on the next channel",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n"),
            format!("{DRIVE_LINE}in  go bool drive in:0.0\nin  start bool drive in:0.1\n"), true,
            &["start", "drive", "in:0.1", "in:0.0"]),
        ("#684 D, withdrawn: the same, the new start written first",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n"),
            format!("{DRIVE_LINE}in  start bool drive in:0.1\nin  go bool drive in:0.0\n"), true,
            &["start", "drive", "in:0.1", "in:0.0"]),
        ("#684 D, withdrawn: start renamed go, and a new start on another device",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\n{SKIPPER_E1213}"),
            format!("{DRIVE_LINE}in  go bool drive in:0.0\n{E1213_LINE}in  start bool IO ch:DI-01\n"), true,
            &["start", "IO", "di:1|DI-01", "drive", "in:0.0"]),
        ("#684 D, withdrawn: two names swapped, each freed by the other's rename",
            format!("{DRIVE_LINE}in  start bool drive in:0.0\nin  stop bool drive in:0.1\n"),
            format!("{DRIVE_LINE}in  stop bool drive in:0.0\nin  start bool drive in:0.1\n"), true,
            &["start|stop", "drive", "in:0.0", "in:0.1"]),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, has_profiles, names) in &rows {
        let none = |_: &str| None;
        let m = if *has_profiles {
            for_skipper(Some(project), node, &profiles, &nothing)
        } else {
            for_skipper(Some(project), node, &none, &nothing)
        };
        if let Err(e) = refuses(&m, names, &[], false) {
            wrong.push(format!("## {what}: {e}"));
        }
    }
    all_rows(&wrong, rows.len());
}

/// A name the project itself gives two points (a box's parser takes it):
/// only one could go, so the other's program port would reach the wrong
/// one. Refused by name.
#[test]
fn a_name_the_project_gives_two_points_is_refused() {
    let rows = [
        (
            "on two devices",
            "device press modbus-tcp 192.168.33.70\ndevice line modbus-tcp 192.168.33.71\nout clamp bool press coil:0\nout CLAMP bool line coil:0\n",
        ),
        (
            "on two channels",
            "device press modbus-tcp 192.168.33.70\nout clamp bool press coil:0\nout clamp bool press coil:1\n",
        ),
        (
            "a placeholder left above the real one",
            "in  clamp bool sim\ndevice press modbus-tcp 192.168.33.70\nin  Clamp bool press di:0\n",
        ),
        (
            "a placeholder below the real one",
            "device press modbus-tcp 192.168.33.70\nout clamp bool press coil:0\nout clamp bool sim\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (what, project) in rows {
        let m = for_skipper(Some(project), U1, &profiles, &nothing);
        if let Err(e) = refuses(&m, &["clamp"], &[], false) {
            wrong.push(format!("## {what}: {e}"));
        }
    }
    all_rows(&wrong, rows.len());
}

/// Two project devices of one name (a box's parser takes them): a point on
/// that name is on neither for certain. And a point written above its
/// device's line is on THAT device, not on the Skipper's of that name.
#[test]
fn a_device_name_means_the_projects_own_device_whatever_the_order_of_its_lines() {
    let rows = [
        (
            "two devices of one name, the first the Skipper's",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\ndevice RIO modbus-tcp 192.168.33.70\nout clamp bool RIO coil:0\n",
            "clamp",
            "192.168.33.70",
        ),
        (
            "unit 1 under the name the Skipper has for unit 2, its point first",
            BOTH,
            "out clamp bool press coil:3\ndevice press modbus-tcp 192.168.33.60 unit=1\n",
            "clamp",
            "unit=1",
        ),
        (
            "another unit under the Skipper's name, its point first",
            U1,
            "out clamp bool rio coil:3\ndevice rio modbus-tcp 192.168.33.60 unit=2\n",
            "clamp",
            "unit=2",
        ),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, point, at) in rows {
        let m = for_skipper(Some(project), node, &profiles, &nothing);
        if !m.refused.is_empty() {
            continue;
        }
        let sent = node_parse(&m.map).map(|s| {
            s.points
                .iter()
                .filter(|p| p.name == point)
                .map(|p| format!("{:?}", unit_of(&s.devices[p.device])))
                .collect::<Vec<_>>()
        });
        // Left out in words, the only other thing it may do.
        let left_out = sent.as_ref().is_ok_and(Vec::is_empty)
            && rewires(&m.notes.join(" ")).is_none()
            && m.notes.iter().any(|n| has_word(n, point));
        if !left_out {
            wrong.push(format!(
                "## {what}: {point} is on {at}; sent on {sent:?}, notes {:?}:\n{}",
                m.notes, m.map
            ));
        }
    }
    all_rows(&wrong, rows.len());
}

/// W3, a Skipper's device name where the project's device cannot be told
/// to be it, or is at another host. What a program uses of it is refused at
/// the page; here, a point under a Skipper point's name is refused, and
/// nothing ever says a point is one of the Skipper's.
#[test]
fn a_device_under_a_skippers_name_elsewhere_or_unknown_is_never_taken_for_it() {
    let mut wrong = Vec::new();
    let lines = [
        ("another host", "device rio modbus-tcp 192.168.33.61 unit=1\n"),
        ("a host name", "device rio modbus-tcp moxa.local unit=1\n"),
        (
            "an identity no scan found",
            "device rio modbus-tcp mac=00-90-e8-7e-af-be unit=1\n",
        ),
        ("no address", "device rio modbus-tcp\n"),
    ];
    for (what, line) in lines {
        let named = format!("{line}out valve bool rio coil:0\n");
        let m = for_skipper(Some(&named), U1, &profiles, &nothing);
        if let Err(e) = refuses(&m, &["rio"], &[], false) {
            wrong.push(format!("## {what}, under the Skipper's point's name: {e}"));
        }
        let own = format!("{line}out clamp bool rio coil:0\n");
        let m = for_skipper(Some(&own), U1, &profiles, &nothing);
        let said = format!("{:?} {:?}", m.words(), m.notes);
        if rewires(&said).is_some() {
            wrong.push(format!("## {what}, under a name of its own: said {said}"));
        }
    }
    all_rows(&wrong, lines.len() * 2);
}

/// W2. Naming the point and the Skipper's device and channel, with the two
/// ways out.
#[test]
fn a_placeholder_under_a_real_skipper_points_name_is_refused_naming_both() {
    let node = format!("{NODE}{SKIPPER_E1213}");
    let header = crate::placeholders::HEADER;
    let rows: Vec<(&str, String, &[&str])> = vec![
        (
            "an input",
            "in  enabled bool sim\n".into(),
            &["enabled", "drive", "in:0.0"],
        ),
        (
            "an output",
            "out enable int sim\n".into(),
            &["enable", "drive", "out:17:u8"],
        ),
        (
            "apart in case",
            "out VMax int sim\n".into(),
            &["vmax", "drive", "out:8:u32"],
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
            "SIM in capitals, which the Skipper takes",
            "out enable int SIM\n".into(),
            &["enable", "drive", "out:17:u8"],
        ),
        (
            "a saved one, under the page's own header",
            format!("{header}\nin  stop bool sim\nout slew int sim\n"),
            &["slew", "drive", "out:20:i32"],
        ),
        (
            "beside a copy of the Skipper's lines",
            format!("{NODE}out slew int sim\n"),
            &["slew", "drive", "out:20:i32"],
        ),
        (
            "on the E1213",
            "in  iologik_e1213_di_00 bool sim\n".into(),
            &["iologik_e1213_di_00", "iologik_e1213", "di:0"],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, project, words) in &rows {
        let m = for_skipper(Some(project), &node, &profiles, &nothing);
        let words: Vec<&str> = words.iter().copied().chain(["rename", "delete"]).collect();
        if let Err(e) = refuses(&m, &words, &[], false) {
            wrong.push(format!("## {what}: {e}"));
        }
    }
    all_rows(&wrong, rows.len());
}

/// The Skipper's own placeholders are no real points: the project's points
/// of those names, `sim` or real, go as they did.
#[test]
fn a_name_the_skipper_only_has_as_a_placeholder_is_free() {
    let node = format!("{U1}{}\nin  start bool sim\n", crate::placeholders::HEADER);
    for (project, line) in [
        ("in  start bool sim\n", "in  start bool sim"),
        (
            "device line modbus-tcp 192.168.33.70\nin  start bool line di:0\n",
            "in  start bool line di:0",
        ),
    ] {
        let m = for_skipper(Some(project), &node, &profiles, &nothing);
        assert!(m.refused.is_empty(), "{project}: {:?}", m.refused);
        both_take(&m.map);
        assert!(m.map.contains(line), "{project}: {}", m.map);
    }
}

/// Ordinary projects and the bench, sent as they were on 2026-11-30: the
/// whole map, byte for byte. The one row that names a device of the
/// Skipper's otherwise (the E1213 as `IO`) goes under the project's name
/// since this salvage of #684 (contract C), compared by its words.
#[test]
fn ordinary_projects_and_the_bench_send_the_map_they_did() {
    let bench = format!("{NODE}{SKIPPER_E1213}");
    let as_io = bench
        .replace("device iologik_e1213 ", "device IO ")
        .replace(" bool iologik_e1213 di:0", " bool IO di:0");
    let rows: Vec<(&str, &str, String, String)> = vec![
        ("the bench, its own list copied", &bench, bench.clone(), bench.clone()),
        (BY_WORDS, &bench,
            format!("device drive device:novanta-mdrive 192.168.33.1\nin  enabled bool drive ch:enabled\n{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n"),
            as_io),
        ("the bench, both by identity, as a scan found them", &bench,
            "device iologik_e1213 device:moxa-iologik-e1213 cip=991:515:0x2a629eae\nin  iologik_e1213_di_00 bool iologik_e1213 ch:DI-00\ndevice drive device:novanta-mdrive cip=243:15362:0x3cad8920\nin  enabled bool drive ch:enabled\n".into(),
            bench.clone()),
        ("a new device at a host of its own", NODE,
            "device press modbus-tcp 192.168.33.70 unit=2\nout clamp bool press coil:0 safe=false\n".into(),
            format!("{NODE}device press modbus-tcp 192.168.33.70 unit=2\nout clamp bool press coil:0 safe=false\n")),
        ("two units at a host the Skipper does not have", NODE,
            "device rio modbus-tcp 192.168.33.70 unit=1\nout valve bool rio coil:0\ndevice press modbus-tcp 192.168.33.70 unit=2\nout pump bool press coil:0\n".into(),
            format!("{NODE}device rio modbus-tcp 192.168.33.70 unit=1\nout valve bool rio coil:0\ndevice press modbus-tcp 192.168.33.70 unit=2\nout pump bool press coil:0\n")),
        ("only placeholders", NODE, "in  start bool sim\nout lamp bool sim\n".into(),
            format!("{NODE}in  start bool sim\nout lamp bool sim\n")),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, want) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &scan);
        let same = if *what == BY_WORDS {
            lines_of(&m.map) == lines_of(want)
        } else {
            m.map == *want
        };
        let said = format!("{:?} {:?}", m.words(), m.notes);
        if !m.refused.is_empty() || !same || rewires(&said).is_some() {
            wrong.push(format!(
                "## {what}: refused {:?}, said {said}, sent:\n{}-- want:\n{want}",
                m.refused, m.map
            ));
        } else {
            both_take(&m.map);
        }
    }
    all_rows(&wrong, rows.len());
}

/// The row of [`ordinary_projects_and_the_bench_send_the_map_they_did`]
/// that is compared by its words.
const BY_WORDS: &str = "the bench, the E1213 and the drive by their profiles";

// The property, over any mix of hosts, units, ports, transports and names.

/// A generated device's line after its name: several to a host.
const SHAPES: [&str; 17] = [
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
    // Only a project's.
    "modbus-tcp 192.168.033.060 unit=02",
    "device:moxa-iologik-e1213 192.168.33.60",
    "device:moxa-iologik-e1213 192.168.33.60 modbus-tcp.unit=2",
    "device:moxa-iologik-e1213 192.168.33.61",
    "device:moxa-iologik-e1213 192.168.33.62",
];
const A_SKIPPERS: usize = 12;
const SKIPPER_NAMES: [&str; 4] = ["io", "drive", "rio", "press"];
const PROJECT_NAMES: [&str; 6] = ["IO", "Drive", "rio", "press", "motor", "line"];
const POINT_NAMES: [&str; 9] = [
    "start", "Start", "go", "stop", "lamp", "LAMP", "run", "horn", "fan",
];

/// A generated point: an output or not, its name, device and channel, and
/// whether it is `sim`.
type GenPoint = (bool, usize, usize, u8, bool);

/// A generated map, its points written above its devices or below.
#[derive(Debug, Clone)]
struct Gen {
    devices: Vec<(&'static str, &'static str)>,
    points: Vec<GenPoint>,
    points_first: bool,
}

impl Gen {
    /// As a map: a device whose name or unit is there already is left out,
    /// and so is a point whose name or channel is.
    fn text(&self) -> String {
        use std::fmt::Write as _;
        let mut lines = String::new();
        let mut devices: Vec<(&str, &str)> = Vec::new();
        let mut taken: Vec<Unit> = Vec::new();
        for (name, shape) in &self.devices {
            let u = unit(&format!("device {name} {shape}"));
            // A Skipper makes one EtherNet/IP connection to a host.
            let clash = taken
                .iter()
                .any(|t| *t == u || (t.0 == u.0 && t.1 == 44818 && u.1 == 44818));
            if clash || devices.iter().any(|d| d.0.eq_ignore_ascii_case(name)) {
                continue;
            }
            taken.push(u);
            devices.push((name, shape));
            let _ = writeln!(lines, "device {name} {shape}");
        }
        let mut out = String::new();
        let mut names: Vec<&str> = Vec::new();
        let mut channels = Vec::new();
        for (is_out, name, device, n, sim) in &self.points {
            let name = POINT_NAMES[*name];
            if names.iter().any(|m| m.eq_ignore_ascii_case(name)) {
                continue;
            }
            let dir = if *is_out { "out" } else { "in" };
            if *sim {
                names.push(name);
                let _ = writeln!(out, "{dir} {name} bool sim");
                continue;
            }
            if devices.is_empty() {
                continue;
            }
            let k = device % devices.len();
            if channels.contains(&(*is_out, k, *n)) {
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
            let _ = writeln!(out, "{dir} {name} bool {dev} {at}");
        }
        if self.points_first {
            out + &lines
        } else {
            lines + &out
        }
    }
}

fn a_map(
    names: &'static [&'static str],
    shapes: usize,
    any_order: bool,
) -> impl proptest::strategy::Strategy<Value = Gen> {
    use proptest::prelude::*;
    (
        proptest::collection::vec((0..names.len(), 0..shapes), 0..5),
        proptest::collection::vec(
            (
                any::<bool>(),
                0..POINT_NAMES.len(),
                0..4_usize,
                0..4_u8,
                proptest::bool::weighted(0.15),
            ),
            0..7,
        ),
        proptest::bool::weighted(0.1),
    )
        .prop_map(move |(devices, points, first)| Gen {
            devices: devices.into_iter().map(|(n, s)| (names[n], SHAPES[s])).collect(),
            points,
            points_first: any_order && first,
        })
}

/// Whether the contract leaves nothing to refuse, from the two lists
/// alone: each project device is exactly one of the Skipper's or shares no
/// host or name with any; under the project's names (contract C) no two
/// devices of the list to send have one name; each point under a real
/// Skipper point's name is that point; and no point is left out.
fn nothing_to_refuse(project: &str, node: &str) -> bool {
    let theirs: Vec<(String, Unit)> = device_lines(node)
        .into_iter()
        .map(|(n, l)| (n, unit(&l)))
        .collect();
    let points = wires(node);
    let mine: Vec<(String, Unit)> = device_lines(project)
        .into_iter()
        .map(|(n, l)| (n, unit(&l)))
        .collect();
    let devices_ok = mine.iter().all(|(n, u)| {
        theirs.iter().any(|t| t.1 == *u)
            || !theirs.iter().any(|t| t.1.0 == u.0 || t.0.eq_ignore_ascii_case(n))
    });
    // The device names the list to send has: the project's for a unit it
    // has, the Skipper's for the rest.
    let mut sent: Vec<String> = theirs
        .iter()
        .map(|(n, u)| mine.iter().find(|m| m.1 == *u).map_or(n, |m| &m.0).to_lowercase())
        .collect();
    sent.extend(
        mine.iter()
            .filter(|m| !theirs.iter().any(|t| t.1 == m.1))
            .map(|m| m.0.to_lowercase()),
    );
    let mut unique = sent.clone();
    unique.sort();
    unique.dedup();
    let devices_ok = devices_ok && unique.len() == sent.len();
    let named = |name: &str| points.iter().find(|p| p.0[1].eq_ignore_ascii_case(name));
    devices_ok
        && wires(project).iter().all(|(w, at)| match named(&w[1]) {
            Some((_, theirs)) => theirs == at,
            None => !theirs.iter().any(|t| t.1 == at.0) || points.iter().any(|p| p.1 == *at),
        })
        && point_lines(project)
            .iter()
            .all(|w| w[3] != "sim" || named(&w[1]).is_none())
}

/// For any two small lists: the merge is refused, or each real point of
/// the project is where the PROJECT's own line has it, none of its `sim`
/// points is real, and the Skipper's are as they were ([`judge`]). And
/// what the contract has nothing against is not refused.
#[test]
fn any_merge_not_refused_has_each_project_point_where_the_project_put_it() {
    use proptest::test_runner::{Config, RngAlgorithm, TestCaseError, TestRng, TestRunner};
    // The same cases every run, and no file of failures beside the source.
    let config = Config {
        cases: 8000,
        failure_persistence: None,
        ..Config::default()
    };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let maps = (
        a_map(&SKIPPER_NAMES, A_SKIPPERS, false),
        a_map(&PROJECT_NAMES, SHAPES.len(), true),
    );
    let (right, shared) = (std::cell::Cell::new(0_u32), std::cell::Cell::new(0_u32));
    let ran = runner.run(&maps, |(node, project)| {
        let (list, own) = (node.text(), project.text());
        if !list.is_empty()
            && let Err(e) = node_parse(&list)
        {
            return Err(TestCaseError::fail(format!(
                "setup: no list a Skipper holds: {e:?}\n{list}"
            )));
        }
        if (list.clone() + &own).is_empty() {
            return Ok(());
        }
        let both = format!("-- the Skipper's list:\n{list}-- the project's io.map:\n{own}");
        match judge(&own, &list) {
            Merged::Wrong(why) => return Err(TestCaseError::fail(format!("{why}\n{both}"))),
            Merged::Refused if !project.points_first && nothing_to_refuse(&own, &list) => {
                let m = for_skipper(Some(&own), &list, &profiles, &nothing);
                return Err(TestCaseError::fail(format!(
                    "refused for nothing: {:?}\n{both}",
                    m.refused
                )));
            }
            Merged::Refused => {}
            Merged::Right => {
                let (mine, theirs) = (wires(&own), device_lines(&list));
                let at_one = mine
                    .iter()
                    .any(|(_, at)| theirs.iter().any(|(_, l)| unit(l).0 == at.0.0));
                right.set(right.get() + u32::from(!mine.is_empty()));
                shared.set(shared.get() + u32::from(at_one));
            }
        }
        Ok(())
    });
    if let Err(e) = ran {
        panic!("{e}");
    }
    // Not vacuous: merges with real points, many at a host the Skipper has.
    assert!(
        right.get() > 500 && shared.get() > 100,
        "only {} merges with points, {} at a shared host",
        right.get(),
        shared.get()
    );
}

// ---- settled after the first tests (2026-11-30) ----

/// press-5's own list, read 2026-11-30 (the bench).
pub(crate) const PRESS5: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  enabled  bool drive in:0.0\nin  moving   bool drive in:0.1\nin  position int  drive in:4:i32\nin  fault    int  drive in:8:i32\nout vmax     int  drive out:8:u32\nout enable   int  drive out:17:u8\nout current  int  drive out:18:u8\nout slew     int  drive out:20:i32\ndevice iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool iologik_e1213 di:0\n";

/// [`PRESS5`] with its two placeholders, under the page's header or not.
/// They are `sim` on the Skipper too, so no real point has their names.
fn press5(header: bool) -> String {
    let h = if header {
        format!("{}\n", crate::placeholders::HEADER)
    } else {
        String::new()
    };
    format!("{PRESS5}{h}out lamp bool sim\nin  iologik_e1213_di_01 bool sim\n")
}

/// The bench as it is: a project with exactly its list, with and without
/// the placeholder lines, and with the drive named `motor` as one
/// project's history has it (the same connection: the same device, its
/// points the same channels). Not refused, no other name offered, the map
/// it sent on 2026-11-30, byte for byte; the drive named `motor` goes
/// under that name since this salvage of #684 (contract C), compared by
/// its words.
#[test]
fn the_bench_list_of_2026_11_30_merges_as_it_did() {
    let motor = PRESS5
        .replace("device drive", "device motor")
        .replace(" drive ", " motor ");
    let mut wrong = Vec::new();
    for header in [true, false] {
        let node = press5(header);
        let rows = [
            ("its own list", node.clone(), node.clone()),
            (
                "without the placeholder lines",
                PRESS5.to_string(),
                PRESS5.to_string(),
            ),
            ("the drive named motor", motor.clone(), motor.clone()),
            (
                "the drive named motor, with the placeholders",
                format!("{motor}{}", &node[PRESS5.len()..]),
                format!("{motor}{}", &node[PRESS5.len()..]),
            ),
        ];
        for (what, project, want) in rows {
            let m = for_skipper(Some(&project), &node, &profiles, &nothing);
            let same = if what.contains("motor") {
                lines_of(&m.map) == lines_of(&want)
            } else {
                m.map == want
            };
            let said = format!("{:?} {:?}", m.words(), m.notes);
            if !m.refused.is_empty() || !same || rewires(&said).is_some() {
                wrong.push(format!(
                    "## {what} (header: {header}): refused {:?}, said {said}, sent:\n{}-- want:\n{want}",
                    m.refused, m.map
                ));
            } else {
                both_take(&m.map);
            }
        }
    }
    all_rows(&wrong, 8);
}

/// W5 at the merge, which does not see the program (the page decides,
/// `wrong_device_tests`): a point on one of the Skipper's devices, on a
/// channel the Skipper has no point on, is never sent, real or `sim`, nor
/// offered under another name. Left out, a note names it; refused, the
/// refusal names it and its channel and says to add it to the Skipper's
/// I/O list.
#[test]
fn a_point_where_the_skippers_device_has_none_is_never_sent_and_always_named() {
    let bench = format!("{NODE}{SKIPPER_E1213}");
    let rows: [(&str, String, &str, &str); 4] = [
        (
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nout extra bool rio coil:5\n".into(),
            "extra",
            "coil:5",
        ),
        (
            NODE,
            format!("{DRIVE_LINE}out brake bool drive out:0.3\n"),
            "brake",
            "out:0.3",
        ),
        (
            &bench,
            format!("{E1213_LINE}out horn bool IO ch:DO-03\n"),
            "horn",
            "do:3|DO-03",
        ),
        (
            U1,
            "device line modbus-tcp 192.168.33.60:502 unit=1\nin  seen bool line di:6\n".into(),
            "seen",
            "di:6",
        ),
    ];
    let mut wrong = Vec::new();
    for (node, project, name, at) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &nothing);
        let said = format!("{:?} {:?}", m.refused, m.notes);
        if let Some(w) = rewires(&said) {
            wrong.push(format!("## {name}: it says {w:?}: {said}"));
        }
        if m.refused.is_empty() {
            if point_lines(&m.map)
                .iter()
                .any(|w| w[1].eq_ignore_ascii_case(name))
            {
                wrong.push(format!("## {name}: sent:\n{}", m.map));
            }
            if !m.notes.iter().any(|n| has_word(n, name)) {
                wrong.push(format!("## {name}: left out without a word: {:?}", m.notes));
            }
        } else if !m
            .refused
            .iter()
            .any(|r| has_word(r, name) && has_word(r, at) && r.to_lowercase().contains("i/o list"))
        {
            wrong.push(format!(
                "## {name}: no refusal names it, {at} and the I/O list: {:?}",
                m.refused
            ));
        }
    }
    all_rows(&wrong, rows.len());
}

// ---- Round 2 (review of 242af031, 2026-11-30): the nits that change
// what a user sees or what is refused ----

/// A channel the Skipper's own parser reads as the same place is the same
/// channel, however it is written: a point under the Skipper point's name
/// there is the Skipper's (not refused), and one under another name takes
/// that channel under the project's name, as on `coil:0` (contract C;
/// until this salvage of #684 it got the same-channel words). On the E1213
/// by its EtherNet/IP profile, `in:0.0` is `di:0` to the Skipper's parser,
/// so it is the same channel too. Another number is still another channel.
#[test]
fn a_channel_written_another_way_is_the_same_channel() {
    // Setup: the Skipper's parser reads each pair as one place.
    let place = |device: &str, point: &str| {
        let m = node_parse(&format!("{device}\n{point}\n")).unwrap_or_else(|e| panic!("setup: {e:?}"));
        (m.points[0].dir, m.points[0].addr)
    };
    let rio = "device rio modbus-tcp 192.168.33.60 unit=1";
    let io = "device IO enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100";
    for (device, a, b) in [
        (rio, "out p bool rio coil:00", "out p bool rio coil:0"),
        (rio, "in  p bool rio di:000", "in  p bool rio di:0"),
        (io, "in  p bool IO in:0.0", "in  p bool IO di:0"),
    ] {
        assert_eq!(place(device, a), place(device, b), "setup: {a} is {b}");
    }
    let rows: [(&str, &str, String); 4] = [
        ("coil:00 for coil:0", U1, format!("{rio}\nout valve bool rio coil:00\n")),
        ("di:000 for di:0", U1, format!("{rio}\nin  part bool rio di:000\n")),
        ("both, with the unit written 01", U1,
            "device rio modbus-tcp 192.168.33.60 unit=01\nout valve bool rio coil:00\nin  part bool rio di:000\n".into()),
        ("in:0.0 for the E1213's di:0", SKIPPER_E1213, format!("{io}\nin  iologik_e1213_di_00 bool IO in:0.0\n")),
    ];
    let mut wrong = Vec::new();
    for (what, node, project) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &nothing);
        // The E1213 goes under the project's `IO`, its point as it was.
        let want = node.replace(" iologik_e1213 ", " IO ");
        let same = if *node == SKIPPER_E1213 {
            lines_of(&m.map) == lines_of(&want)
        } else {
            m.map == *node
        };
        let said = format!("{:?} {:?}", m.words(), m.notes);
        if !m.refused.is_empty() || !same || rewires(&said).is_some() {
            wrong.push(format!(
                "## {what}: refused {:?}, said {said}, sent:\n{}-- want:\n{want}",
                m.refused, m.map
            ));
        }
    }
    // Under another name: the same channel, under the project's name.
    let clamp = format!("{rio}\nout clamp bool rio coil:00\n");
    match judge(&clamp, U1) {
        Merged::Right => {}
        other => wrong.push(format!(
            "## clamp on coil:00: not valve's channel under the name clamp: {other:?}"
        )),
    }
    // Another number is another channel.
    let m = for_skipper(
        Some(&format!("{rio}\nout valve bool rio coil:50\n")),
        U1,
        &profiles,
        &nothing,
    );
    if let Err(e) = refuses(&m, &["valve", "rio", "coil:50"], &[], false) {
        wrong.push(format!("## coil:50 is not coil:5 or coil:0: {e}"));
    }
    all_rows(&wrong, rows.len() + 2);
}

/// Whether `text` says "an in" or "an out" (a direction as a noun).
fn an_in_or_out(text: &str) -> Option<&'static str> {
    let low = format!(" {} ", text.to_lowercase());
    [
        " an in ", " an out ", " an in,", " an out,", " an in.", " an out.",
    ]
    .into_iter()
    .find(|w| low.contains(w))
}

/// A direction in words is "input" or "output", never "an in" or "an out".
#[test]
fn a_refusal_says_input_and_output() {
    let rows: [(&str, &str, String, &[&str]); 3] = [
        (
            "the other direction",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nin  valve bool rio coil:0\n".into(),
            &["input", "output"],
        ),
        (
            "another channel, an output",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nout valve bool rio coil:1\n".into(),
            &["output"],
        ),
        (
            "another channel, an input",
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nin  part bool rio di:1\n".into(),
            &["input"],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, node, project, words) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &nothing);
        let said = m.refused.join("\n");
        if m.refused.is_empty() {
            wrong.push(format!("## {what}: setup: not refused"));
        } else if let Some(w) = an_in_or_out(&said) {
            wrong.push(format!("## {what}: it says {:?}: {said}", w.trim()));
        } else if let Some(w) = words.iter().find(|w| !has_word(&said, w)) {
            wrong.push(format!("## {what}: no {w:?}: {said}"));
        }
    }
    all_rows(&wrong, rows.len());
}

/// A profile the project does not have, at a Skipper device's host: the
/// refusal says the profile could not be read (naming it), not that the
/// two differ in transport, which is not known.
#[test]
fn a_profile_that_could_not_be_read_at_a_skippers_host_is_said_as_such() {
    let rows = [
        (
            U1,
            "device line device:acme-widget 192.168.33.60\nout clamp bool line ch:DO-00\n",
        ),
        (
            SKIPPER_E1213,
            "device line device:acme-widget 192.168.33.60\nin  seen bool line ch:DI-00\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (node, project) in rows {
        let m = for_skipper(Some(project), node, &profiles, &nothing);
        let Some(r) = m.refused.iter().find(|r| has_word(r, "line")) else {
            wrong.push(format!(
                "## {project:?}: not refused naming line: {:?}",
                m.refused
            ));
            continue;
        };
        if !(has_word(r, "acme-widget") && has_word(r, "profile") && has_word(r, "read")) {
            wrong.push(format!(
                "## {project:?}: does not say the profile acme-widget could not be read: {r}"
            ));
        } else if r.to_lowercase().contains("transport") {
            wrong.push(format!(
                "## {project:?}: says the transport differs, which is not known: {r}"
            ));
        }
    }
    all_rows(&wrong, rows.len());
}

/// What each point of `project`'s own list is at, by the Skipper's parser,
/// in the list `list` (`None`: not in it), and the point at `address`.
fn places(project: &str, list: &str, address: &str) -> (Vec<(String, Option<String>)>, Option<String>) {
    let layout: Vec<(String, String)> = node_parse(list)
        .unwrap_or_else(|e| panic!("setup: {e:?}\n{list}"))
        .layout()
        .into_iter()
        .map(|(n, _, at)| (n.to_lowercase(), at))
        .collect();
    let own = point_lines(project)
        .into_iter()
        .map(|w| {
            let n = w[1].to_lowercase();
            let at = layout.iter().find(|(x, _)| *x == n).map(|(_, a)| a.clone());
            (n, at)
        })
        .collect();
    let at = layout.iter().find(|(_, a)| a == address).map(|(n, _)| n.clone());
    (own, at)
}

/// A 4-token `SIM` line is a sim to the Skipper (`in x bool SIM`), laid
/// out where the Skipper lays a `sim`: a located program is refused
/// exactly when one of the project's own points (that sim among them), or
/// the point at its address, is elsewhere in the list sent, by the
/// Skipper's own layout, whether the line says `sim` or `SIM`.
#[test]
fn a_located_program_beside_a_sim_in_capitals_is_laid_out_as_the_skipper_lays_it() {
    let program = "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nclamp := %IX0.0;\nEND_PROGRAM\n";
    let press = "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\nin  part bool press di:0\n";
    let mut wrong = Vec::new();
    let mut moved = 0;
    for sim in ["sim", "SIM"] {
        let x = format!("in  x bool {sim}\n");
        let rows = [
            (
                "last, a placeholder after it",
                format!("{press}{x}"),
                format!("{press}{x}in  y bool sim\n"),
            ),
            ("first, moved last", format!("{x}{press}"), format!("{press}{x}")),
            (
                "last, a placeholder before it",
                format!("{press}{x}"),
                format!("{press}in  y bool sim\n{x}"),
            ),
            (
                "two, their order swapped",
                format!("{press}{x}in  z bool sim\n"),
                format!("{press}in  z bool sim\n{x}"),
            ),
        ];
        for (what, project, sent) in rows {
            let (own, at) = places(&project, &project, "%IX0.0");
            let (own_sent, at_sent) = places(&project, &sent, "%IX0.0");
            let differs = own != own_sent || at != at_sent;
            moved += usize::from(differs);
            let refused = crate::skipper_map::located_refusal(program, &project, &sent);
            if differs != refused.is_some() {
                wrong.push(format!(
                    "## {sim}, {what}: the Skipper lays the project's points out {own:?} alone and {own_sent:?} in the list sent; refused: {refused:?}"
                ));
            }
        }
    }
    assert!(
        moved > 0 && moved < 8,
        "setup: some rows move a point, some do not: {moved}"
    );
    all_rows(&wrong, 8);
}

/// A located refusal names the point the address is in the project's own
/// list and the one it would be in the list sent.
#[test]
fn a_located_refusal_names_the_point_at_the_address_in_both_lists() {
    let program = "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nclamp := %IX0.0;\nEND_PROGRAM\n";
    let press = "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\nin  part bool press di:0\n";
    let sent = format!("{NODE}{SKIPPER_E1213}{press}");
    let (_, own) = places(press, press, "%IX0.0");
    let (_, there) = places(press, &sent, "%IX0.0");
    let (Some(own), Some(there)) = (own, there) else {
        panic!("setup: %IX0.0 is a point in both lists")
    };
    let r = crate::skipper_map::located_refusal(program, press, &sent).expect("refused: %IX0.0 moves");
    for name in [&own, &there] {
        assert!(
            has_word(&r, name),
            "the refusal does not name {name} (at %IX0.0): {r}"
        );
    }
}

/// Differential: the program's direct addresses are the ones the language's
/// own tokens have (`helmsman_iec::ast::direct_addresses`), none in a
/// comment, a string or a pragma. With the project's own list and the list
/// sent laying `%IX0.0` and `%QX0.0` out differently, a program is refused
/// exactly when its tokens use one.
#[test]
fn a_located_refusal_reads_the_programs_addresses_as_the_language_does() {
    let press = "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\nin  part bool press di:0\n";
    let sent = format!("{NODE}{SKIPPER_E1213}{press}");
    let bodies = [
        "clamp := %IX0.0;",
        "(* %QX0.0 *) clamp := TRUE;",
        "// %QX0.0\nclamp := TRUE;",
        "s := '%QX0.0'; clamp := TRUE;",
        "w := \"%QX0.0\"; clamp := TRUE;",
        "s := 'it$'s %QX0.0'; clamp := TRUE;",
        "s := '(*'; %QX0.0 := TRUE; t := '*)'; clamp := TRUE;",
        "s := '//'; %QX0.0 := TRUE; clamp := TRUE;",
        "(* (* nested *) %QX0.0 *) clamp := TRUE;",
        "(* a *) %QX0.0 := TRUE; (* b *) clamp := TRUE;",
        "clamp:=%IX0.0;",
        "clamp := %ix0.0;",
        "{attribute 'x' := '%QX0.0'} clamp := TRUE;",
        "(* a comment that never ends %QX0.0",
        "clamp := part_%IX0;",
    ];
    let mut wrong = Vec::new();
    for body in bodies {
        let program = format!(
            "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nVAR\n  s : STRING;\n  t : STRING;\n  w : WSTRING;\nEND_VAR\n{body}\nEND_PROGRAM\n"
        );
        let tokens = helmsman_iec::ast::direct_addresses(&program);
        let uses = tokens
            .iter()
            .any(|a| a.eq_ignore_ascii_case("IX0.0") || a.eq_ignore_ascii_case("QX0.0"));
        let refused = crate::skipper_map::located_refusal(&program, press, &sent);
        if uses != refused.is_some() {
            wrong.push(format!(
                "## {body:?}: the language's tokens {tokens:?}; refused: {refused:?}"
            ));
        }
    }
    all_rows(&wrong, bodies.len());
}

// ---- a name is the same point only on the same channel (2026-11-29) ----
//
// PR #684 round five, case D: a project's real point is the Skipper's
// point of that name only when the device, the direction and the
// resolved channel are all the same. dev's W1 (2026-11-30) says the same,
// so case D's rows are in W1's table
// (`a_project_point_under_another_points_name_is_refused_naming_both`,
// the rows marked "#684 D"). Its one exception, a name a rename in the
// same map frees ("start renamed go, and a new start on the next
// channel"), is withdrawn: W1 refuses it (its row "another name on the
// Skipper's channel, whose name is on another"), and those rows are in
// W1's table too. A Modbus line for a unit the Skipper drives by
// EtherNet/IP is a W3 row now.

/// The other half: the same device, direction and resolved channel is one
/// point however it is spelt: the E1213's DI-00 by its profile, under the
/// Skipper point's name and the project's device name.
#[test]
fn the_same_channel_by_a_profiles_channel_is_one_point() {
    let project = format!("{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n");
    let m = for_skipper(Some(&project), &recorded(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    has_line(&m.map, "in iologik_e1213_di_00 bool IO di:0");
    if let Err(e) = one_spelling(&m.map) {
        panic!("{e}:\n{}", m.map);
    }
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

/// The first property (#684, 2026-11-29): one device to a host, by its
/// line, by EtherNet/IP or by a profile. Whatever the two maps, a merge
/// that succeeds binds each real point of the project where the project
/// put it. Its own module, beside the second property above (any mix of
/// hosts, units, ports and transports), whose generator it does not share.
mod one_device_a_host {
    use super::*;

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
                    Kind::Profile => {
                        writeln!(out, "device {name} device:moxa-iologik-e1213 192.168.33.{host}")
                    }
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
        let sent =
            parse(&m.map).map_err(|e| format!("the Skipper refuses the map sent: {e:?}\n{}", m.map))?;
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
}

// ---- a placeholder is never a real point (Nick, 2026-11-30) ----
//
// Case F2, card `sim-name-real-output`: a project `sim` point under the
// name of a real Skipper point is refused, naming the point and the
// Skipper's device and channel, with the two ways out. It never becomes
// the real point, and the real one is never dropped for it. The Skipper's
// own `sim` points are as they were. A name this deploy's renames free is
// still refused to a placeholder (case G7): until the new list is saved it
// is the real point's. (Case D let a real point take one; W1 does not.)
// dev's own W2 test of the same name is above; this one is on the
// recording's list.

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
fn a_placeholder_under_a_real_skipper_points_name_on_the_recorded_list_is_refused_naming_both() {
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

// ---- Card `handwritten-profile-channel-check` (Nick, 2026-12-13,
// "refuse it too"): a hand-written `profile=moxa-e1213` line is checked
// against the profile's channels (di:0 to di:11, do:0 to do:7) before a
// Skipper deploy, as a library `device:` line is ----

/// The bench Skipper's list: its E1213 line is the one a project may copy.
fn bench() -> String {
    recorded()
}

/// `point` of the E1213 as the Skipper writes its line, on the Skipper's own
/// device (formerly "held" with a note), and on a new device of the project
/// at another address (formerly sent on). `dir` is `in` or `out`.
fn on_the_skippers_own(dir: &str, point: &str) -> String {
    format!("{SKIPPER_E1213}{dir} probe bool iologik_e1213 {point}\n")
}

fn on_a_new_device(dir: &str, point: &str) -> String {
    format!("device rio enip-io 192.168.33.61 profile=moxa-e1213 rpi_ms=100\n{dir} probe bool rio {point}\n")
}

/// Both layouts of a point: what is wrong with each, if anything.
fn layouts(dir: &str, point: &str) -> [(&'static str, String); 2] {
    [
        ("the Skipper's own device", on_the_skippers_own(dir, point)),
        ("a new device", on_a_new_device(dir, point)),
    ]
}

#[test]
fn a_point_past_the_profiles_channels_is_refused_by_name_on_either_layout() {
    for (dir, point, device_word) in [
        ("out", "do:8", "do:7"),
        ("out", "do:99", "do:7"),
        ("in", "di:12", "di:11"),
        ("in", "di:99", "di:11"),
        ("out", "DO:99", "do:7"),
    ] {
        for (what, project) in layouts(dir, point) {
            let m = for_skipper(Some(&project), &bench(), &profiles, &nothing);
            assert_eq!(
                m.refused.len(),
                1,
                "{what} {point}: {:?} notes {:?}\n{}",
                m.refused,
                m.notes,
                m.map
            );
            let r = &m.refused[0];
            assert!(
                r.contains("probe")
                    && r.contains(point)
                    && r.contains("no channel")
                    && r.contains(device_word),
                "{what} {point}: names the point, the channel and the last one the profile has: {r}"
            );
            for id in ["enip-io", "modbus-tcp"] {
                assert!(
                    !r.contains(id),
                    "{what} {point}: the transport's keyword {id}: {r}"
                );
            }
            assert!(
                !m.map.contains(" probe "),
                "{what} {point}: a refused point is not in the map: {}",
                m.map
            );
            assert!(
                m.words().is_some_and(|w| w.starts_with("Not deployed")),
                "{what} {point}: {:?}",
                m.words()
            );
        }
    }
}

#[test]
fn the_last_channel_of_the_profile_is_accepted_and_goes() {
    for (dir, point) in [("out", "do:7"), ("out", "do:0"), ("in", "di:11"), ("in", "di:0")] {
        // On a new device it is sent. On one of the Skipper's own it is on
        // no point of the Skipper's list, which is as it was: not refused.
        let own = for_skipper(
            Some(&on_the_skippers_own(dir, point)),
            &bench(),
            &profiles,
            &nothing,
        );
        assert!(
            !own.refused.iter().any(|r| r.contains("no channel")),
            "own {point}: refused as past the profile: {:?}",
            own.refused
        );
        let m = for_skipper(Some(&on_a_new_device(dir, point)), &bench(), &profiles, &nothing);
        assert!(m.refused.is_empty(), "new {point}: {:?}", m.refused);
        both_take(&m.map);
        assert!(
            point_lines(&m.map).iter().any(|w| w[1] == "probe"),
            "new {point}: sent: {}",
            m.map
        );
    }
}

/// A typo that is not even a u16 is still a channel the unit lacks.
#[test]
fn a_point_with_a_huge_channel_number_is_refused_too() {
    let mut wrong = Vec::new();
    for (dir, point) in [("out", "do:99999"), ("out", "do:70000"), ("in", "di:4294967296")] {
        for (what, project) in layouts(dir, point) {
            let m = for_skipper(Some(&project), &bench(), &profiles, &nothing);
            if m.refused.is_empty() || m.map.contains(" probe ") {
                wrong.push(format!(
                    "{what} {point}: refused {:?}, notes {:?}",
                    m.refused, m.notes
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_profile_nothing_knows_is_refused_naming_the_line_and_what_to_fix() {
    for p in ["nosuch", "moxa-e1214", "MOXA-E1213", "moxa-iologik-e1213"] {
        let project =
            format!("device rio enip-io 192.168.33.61 profile={p} rpi_ms=100\nin  probe bool rio di:0\n");
        let m = for_skipper(Some(&project), &bench(), &profiles, &nothing);
        assert_eq!(m.refused.len(), 1, "{p}: {:?}", m.refused);
        let r = &m.refused[0];
        assert!(
            r.starts_with("rio:") && r.contains(p) && r.contains("moxa-e1213"),
            "{p}: names the device, the profile and the one there is: {r}"
        );
        assert!(r.contains("Nothing was sent"), "{p}: says nothing was sent: {r}");
        assert!(r.contains("profile="), "{p}: says what to fix: {r}");
        assert!(!m.map.contains("rio"), "{p}: the line is not sent: {}", m.map);
    }
}

/// A profile it is the Skipper's own line carries, mistyped, is refused too.
#[test]
fn a_mistyped_profile_on_a_copy_of_the_skippers_own_line_is_refused() {
    let project = format!(
        "{}in  probe bool iologik_e1213 di:0\n",
        SKIPPER_E1213.replace("profile=moxa-e1213", "profile=moxa-e12l3")
    );
    let m = for_skipper(Some(&project), &bench(), &profiles, &nothing);
    assert!(
        m.refused
            .iter()
            .any(|r| r.contains("moxa-e12l3") && r.contains("Nothing was sent")),
        "{:?} {:?}",
        m.refused,
        m.notes
    );
    assert!(!m.map.contains("moxa-e12l3"), "{}", m.map);
}

/// Lines that name no profile are as they were: raw assembly offsets on an
/// EtherNet/IP device and any channel of a Modbus one are not checked
/// against a table the line never named.
#[test]
fn a_line_with_no_profile_is_not_checked_against_one() {
    for project in [
        "device drv2 enip-io 192.168.33.62 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout probe int drv2 out:30:u8\nin  seen int drv2 in:12:i32\n",
        "device rio modbus-tcp 192.168.33.61\nout probe bool rio coil:20\nin  seen bool rio di:20\n",
    ] {
        let m = for_skipper(Some(project), &bench(), &profiles, &nothing);
        assert!(m.refused.is_empty(), "{project}: {:?}", m.refused);
        both_take(&m.map);
        assert!(
            point_lines(&m.map).iter().any(|w| w[1] == "probe")
                && point_lines(&m.map).iter().any(|w| w[1] == "seen"),
            "{project}: {}",
            m.map
        );
    }
}

/// A library device's own refusal and acceptance are as they were.
#[test]
fn a_library_device_line_is_checked_as_before() {
    let ok = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  a bool IO ch:DI-11\nout b bool IO ch:DO-07 safe=false\n";
    let m = for_skipper(Some(ok), &bench(), &profiles, &nothing);
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    for (dir, ch) in [("in", "DI-12"), ("out", "DO-08"), ("out", "DO-99")] {
        let p = format!("device IO device:moxa-iologik-e1213 192.168.33.60\n{dir} probe bool IO ch:{ch}\n");
        let m = for_skipper(Some(&p), &bench(), &profiles, &nothing);
        assert_eq!(m.refused.len(), 1, "{ch}: {:?}", m.refused);
        plain_channel_refusal(&m.refused[0], "probe", "IO", ch);
    }
}

/// Only a point that is refused is left out: the project's other points
/// on the same device still go, and a refusal is per point.
#[test]
fn a_good_point_beside_a_bad_one_is_not_refused() {
    let project = "device rio enip-io 192.168.33.61 profile=moxa-e1213 rpi_ms=100\nin  good bool rio di:3\nout bad bool rio do:99\nout fine bool rio do:7\n";
    let m = for_skipper(Some(project), &bench(), &profiles, &nothing);
    assert_eq!(m.refused.len(), 1, "{:?}", m.refused);
    assert!(m.refused[0].starts_with("bad:"), "{:?}", m.refused);
    assert!(
        !m.refused.iter().any(|r| r.contains("good") || r.contains("fine")),
        "{:?}",
        m.refused
    );
}

/// The box and the Skipper refuse the same lines on their own (the page's
/// check is the same answer given earlier): both parsers, as a box and a
/// Skipper read a list.
#[test]
fn the_skippers_parser_and_a_boxs_refuse_what_the_page_refuses() {
    // A box reads the list, then checks it against its profiles
    // (`IoMap::validate`); either step refusing is a refusal.
    let box_takes = |list: &str| helmsman_io::text::parse(list).is_ok_and(|f| f.map.validate().is_ok());
    for line in [
        "in  probe bool rio di:12\n",
        "out probe bool rio do:8\n",
        "out probe bool rio do:99\n",
    ] {
        let list = format!("device rio enip-io 192.168.33.61 profile=moxa-e1213 rpi_ms=100\n{line}");
        assert!(
            helmsman_nodecore::iomap::parse(&list).is_err(),
            "the Skipper takes {list}"
        );
        assert!(!box_takes(&list), "a box takes {list}");
    }
    let unknown = "device rio enip-io 192.168.33.61 profile=nosuch rpi_ms=100\nin  probe bool rio di:0\n";
    assert!(
        helmsman_nodecore::iomap::parse(unknown).is_err(),
        "the Skipper takes an unknown profile"
    );
    assert!(!box_takes(unknown), "a box takes an unknown profile");
}
