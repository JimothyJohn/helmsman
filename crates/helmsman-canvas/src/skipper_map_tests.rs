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
    assert!(m.refused.is_empty(), "{:?}", m.refused);
    both_take(&m.map);
    // The Skipper's own list is kept whole, first.
    assert!(m.map.starts_with(NODE.trim_end()), "{}", m.map);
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
    // The MDrive is the Skipper's drive (the same address): no second
    // connection, and its point is left to the Skipper's.
    assert!(!m.map.contains("liberty_lexium"), "{}", m.map);
    assert_eq!(m.map.matches("192.168.33.1 ").count(), 1, "{}", m.map);
    assert!(
        m.notes
            .iter()
            .any(|n| n.contains("is the Skipper's own drive (192.168.33.1)")),
        "{:?}",
        m.notes
    );
    // Its point is the MDrive's `enabled` channel, which the Skipper has
    // as `enabled` (in:0.0): the program must use that name.
    assert_eq!(
        m.same,
        [(
            "liberty_lexium_mdrive_ethernet_lmd_ether".to_string(),
            "enabled".to_string()
        )]
    );
    // The placeholders stay, under their one header.
    for p in ["in  start bool sim", "out di0_active bool sim"] {
        assert!(m.map.contains(p), "{p}: {}", m.map);
    }
    assert_eq!(m.map.matches(crate::placeholders::HEADER).count(), 1, "{}", m.map);
}

#[test]
fn made_twice_it_is_the_same() {
    let once = for_skipper(Some(ASS), NODE, &profiles, &scan);
    let twice = for_skipper(Some(&once.map), NODE, &profiles, &scan);
    assert_eq!(twice.map, once.map);
    assert!(twice.refused.is_empty() && twice.notes.is_empty(), "{twice:?}");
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
/// placeholders. Until 2026-11-30 one under a real point's name gave way
/// to the Skipper's point with no word; now it is refused, naming both
/// (Nick, `sim-name-real-output`). One under a name of its own is kept.
#[test]
fn a_placeholder_named_like_a_copied_skipper_point_is_refused_and_another_is_kept() {
    let p = format!("{NODE}in  enabled bool sim\nin  start bool sim\n");
    let m = for_skipper(Some(&p), NODE, &profiles, &nothing);
    assert!(
        m.refused.iter().any(|r| r.contains("enabled")),
        "enabled is refused: {:?}",
        m.refused
    );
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
    let l = resolved(line);
    // A list needs a point: one its transport has.
    let at = if l.contains("o2t=") { "in:0.0" } else { "di:0" };
    let m = node_parse(&format!("{l}\nin p bool d {at}\n"))
        .unwrap_or_else(|e| panic!("setup: no Skipper device: {line}: {e:?}"));
    unit_of(&m.devices[0])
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
/// they were, and any "use this name" is true.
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
        if let Some((_, to)) = m.same.iter().find(|s| s.0.eq_ignore_ascii_case(name))
            && !theirs
                .iter()
                .any(|(t, at)| t[1].eq_ignore_ascii_case(to) && *at == meant)
        {
            return wrong(format!("FALSE ADVICE: {name} ({meant:?}) is said to be {to}"));
        }
    }
    for w in point_lines(project).iter().filter(|w| w[3] == "sim") {
        match find(&w[1]) {
            Some(p) if p.is_sim() => {}
            got => return wrong(format!("{} is sim in the project, sent as {got:?}", w[1])),
        }
    }
    for (w, at) in theirs {
        match find(&w[1]) {
            Some(p)
                if !p.is_sim()
                    && wire_of(p) == at
                    && sent.devices[p.device].id.eq_ignore_ascii_case(&w[3]) => {}
            got => return wrong(format!("the Skipper's {w:?} is now {got:?}")),
        }
    }
    Merged::Right
}

/// One refusal has all of `names`, one of each group of `differs`, and no
/// words that would have the program moved; `.same` offers none of them.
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
    } else if !m.same.is_empty() {
        "it offers another name for a point".to_string()
    } else {
        return Ok(());
    };
    Err(format!(
        "{why}; refused {:?}, notes {:?}, same {:?}, sent:\n{}",
        m.refused, m.notes, m.same, m.map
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
/// The bench's E1213 as the Skipper has it.
const SKIPPER_E1213: &str = "device iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool iologik_e1213 di:0\n";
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
/// has its name: not refused, the Skipper's list whole, and the same-channel
/// words name the point of the RIGHT unit.
#[test]
#[allow(clippy::too_many_lines)]
fn the_exact_same_device_merges_as_before_and_its_advice_is_of_that_device() {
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
    for (what, node, project, same) in &rows {
        let m = for_skipper(Some(project), node, &profiles, &scan);
        let want: Vec<(String, String)> = same.iter().map(|s| (s.0.into(), s.1.into())).collect();
        let mut got = m.same.clone();
        let mut sorted = want.clone();
        got.sort();
        sorted.sort();
        if !m.refused.is_empty() || got != sorted || m.map.trim_end() != node.trim_end() {
            wrong.push(format!(
                "## {what}: want it merged with {want:?} and the Skipper's list as it is; refused {:?}, same {:?}, sent:\n{}",
                m.refused, m.same, m.map
            ));
        }
    }
    all_rows(&wrong, rows.len());
}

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
            && m.same.is_empty()
            && m.notes.iter().any(|n| has_word(n, point));
        if !left_out {
            wrong.push(format!(
                "## {what}: {point} is on {at}; sent on {sent:?}, same {:?}, notes {:?}:\n{}",
                m.same, m.notes, m.map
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
        if !m.same.is_empty() || rewires(&said).is_some() {
            wrong.push(format!(
                "## {what}, under a name of its own: same {:?}, said {said}",
                m.same
            ));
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
/// whole map, byte for byte.
#[test]
fn ordinary_projects_and_the_bench_send_the_map_they_did() {
    let bench = format!("{NODE}{SKIPPER_E1213}");
    let rows: Vec<(&str, &str, String, String)> = vec![
        ("the bench, its own list copied", &bench, bench.clone(), bench.clone()),
        ("the bench, the E1213 and the drive by their profiles", &bench,
            format!("device drive device:novanta-mdrive 192.168.33.1\nin  enabled bool drive ch:enabled\n{E1213_LINE}in  iologik_e1213_di_00 bool IO ch:DI-00\n"),
            bench.clone()),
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
        if !m.refused.is_empty() || !m.same.is_empty() || m.map != *want {
            wrong.push(format!(
                "## {what}: refused {:?}, same {:?}, sent:\n{}-- want:\n{want}",
                m.refused, m.same, m.map
            ));
        } else {
            both_take(&m.map);
        }
    }
    all_rows(&wrong, rows.len());
}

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
/// host or name with any; each point under a real Skipper point's name is
/// that point; and no point is left out.
fn nothing_to_refuse(project: &str, node: &str) -> bool {
    let theirs: Vec<(String, Unit)> = device_lines(node)
        .into_iter()
        .map(|(n, l)| (n, unit(&l)))
        .collect();
    let points = wires(node);
    let devices_ok = device_lines(project).iter().all(|(n, l)| {
        let u = unit(l);
        theirs.iter().any(|t| t.1 == u) || !theirs.iter().any(|t| t.1.0 == u.0 || t.0.eq_ignore_ascii_case(n))
    });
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
/// it sent on 2026-11-30.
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
            ("the drive named motor", motor.clone(), PRESS5.to_string()),
            (
                "the drive named motor, with the placeholders",
                format!("{motor}{}", &node[PRESS5.len()..]),
                node.clone(),
            ),
        ];
        for (what, project, want) in rows {
            let m = for_skipper(Some(&project), &node, &profiles, &nothing);
            if !m.refused.is_empty() || !m.same.is_empty() || m.map != want {
                wrong.push(format!(
                    "## {what} (header: {header}): refused {:?}, same {:?}, sent:\n{}-- want:\n{want}",
                    m.refused, m.same, m.map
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
        if m.same.iter().any(|s| s.0.eq_ignore_ascii_case(name)) {
            wrong.push(format!("## {name}: offered another name: {:?}", m.same));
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
/// there is the Skipper's (not refused), and one under another name gets
/// the same-channel words, as `coil:0` does. On the E1213 by its
/// EtherNet/IP profile, `in:0.0` is `di:0` to the Skipper's parser, so it
/// is the same channel too. Another number is still another channel.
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
        if !m.refused.is_empty() || m.map != *node || !m.same.is_empty() {
            wrong.push(format!(
                "## {what}: refused {:?}, same {:?}, sent:\n{}-- want the Skipper's list",
                m.refused, m.same, m.map
            ));
        }
    }
    // Under another name: the same channel, with its words.
    let m = for_skipper(
        Some(&format!("{rio}\nout clamp bool rio coil:00\n")),
        U1,
        &profiles,
        &nothing,
    );
    if m.same != [("clamp".to_string(), "valve".to_string())] {
        wrong.push(format!(
            "## clamp on coil:00: not the Skipper's valve: same {:?}, refused {:?}, notes {:?}",
            m.same, m.refused, m.notes
        ));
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
