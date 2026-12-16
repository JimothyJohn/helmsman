//! A deploy to a Skipper never reaches another device's point (2026-11-30,
//! card `skipper-wrong-unit`; the rules are in `crate::skipper_map_tests`).
//! At the page: a refused project sends the Skipper nothing, its io.map is
//! byte for byte what it was on the page and on the box, and nothing the
//! page says, or gives the model, has the program moved to the other
//! point. Through Deploy, the deploy sheet and a Describe apply.

use super::*;
use crate::skipper_map_tests::{BOTH, PRESS5, U1, has_word, lines_of, rewires, says_do_not_use};

/// The bench Skipper's drive and E1213.
const BENCH: &str = "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nin  enabled  bool drive in:0.0\nout enable   int  drive out:17:u8\nout slew     int  drive out:20:i32\ndevice iologik_e1213 enip-io 192.168.33.60 profile=moxa-e1213 rpi_ms=100\nin  iologik_e1213_di_00 bool iologik_e1213 di:0\n";
const E1213: &str = include_str!("../../../../../docs/devices/moxa-iologik-e1213.device");
const E1213_FILE: &str = "moxa-iologik-e1213.device";

/// What it is, the Skipper's list, the project's, the words the refusal
/// has, and whether it says not to use the other's point (W3).
type Case = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
    bool,
);

const CASES: &[Case] = &[
    // Silent until 2026-11-30: the deploy went, to the other point.
    (
        "the unit edited, its output's name kept",
        U1,
        "device rio modbus-tcp 192.168.33.60 unit=2\nout valve bool rio coil:0\n",
        &["rio", "unit"],
        true,
    ),
    (
        "unit 2 under the name of unit 1's output",
        U1,
        "device press modbus-tcp 192.168.33.60 unit=2\nout valve bool press coil:0\n",
        &["rio", "press", "unit"],
        true,
    ),
    (
        "the outputs' names swapped between two units",
        BOTH,
        "device rio modbus-tcp 192.168.33.60 unit=1\nout pump bool rio coil:0\ndevice press modbus-tcp 192.168.33.60 unit=2\nout valve bool press coil:0\n",
        &["valve", "rio", "press"],
        false,
    ),
    (
        "an output of another host under the motor's enable",
        BENCH,
        "device press modbus-tcp 192.168.33.70 unit=1\nout enable int press hr:4\n",
        &["enable", "press", "hr:4", "drive", "out:17:u8"],
        false,
    ),
    (
        "another channel of the same device",
        U1,
        "device rio modbus-tcp 192.168.33.60 unit=1\nout valve bool rio coil:1\n",
        &["valve", "rio", "coil:1", "coil:0"],
        false,
    ),
    (
        "a point by its profile under the drive's enabled",
        BENCH,
        "device IO device:moxa-iologik-e1213 192.168.33.60\nin  enabled bool IO ch:DI-01\n",
        &["enabled", "IO", "drive", "in:0.0"],
        false,
    ),
    (
        "a saved placeholder under the motor's enable",
        BENCH,
        "# placeholders: no device has these points yet (set the inputs on the I/O tab)\nout enable int sim\n",
        &["enable", "drive", "out:17:u8", "rename", "delete"],
        false,
    ),
    (
        "a device at another host under the Skipper's device name, its output used",
        U1,
        "device rio modbus-tcp 192.168.33.61 unit=1\nout pump bool rio coil:5\n",
        &["rio", "192.168.33.60", "192.168.33.61"],
        true,
    ),
    // The false advice: "use valve, not pump, in the program".
    (
        "unit 2 beside unit 1",
        U1,
        "device press modbus-tcp 192.168.33.60 unit=2\nout pump bool press coil:0\n",
        &["rio", "press", "unit"],
        true,
    ),
    (
        "another port",
        U1,
        "device press modbus-tcp 192.168.33.60:503 unit=1\nout pump bool press coil:0\n",
        &["rio", "press", "503"],
        true,
    ),
    (
        "a profile's device, EtherNet/IP, beside Modbus",
        U1,
        "device press device:moxa-iologik-e1213 192.168.33.60\nout pump bool press ch:DO-00\n",
        &["rio", "press"],
        true,
    ),
];

/// A program with a port for each point of `map`, its outputs driven.
fn program(map: &str) -> String {
    use std::fmt::Write as _;
    let (mut ins, mut outs, mut body) = (String::new(), String::new(), String::new());
    for l in map.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        let (ty, value) = if w.get(2) == Some(&"bool") {
            ("BOOL", "TRUE")
        } else {
            ("DINT", "1")
        };
        match w.first() {
            Some(&"in") => {
                let _ = writeln!(ins, "  {} : {ty};", w[1]);
            }
            Some(&"out") => {
                let _ = writeln!(outs, "  {} : {ty};", w[1]);
                let _ = writeln!(body, "{} := {value};", w[1]);
            }
            _ => {}
        }
    }
    format!("PROGRAM main\nVAR_INPUT\n{ins}END_VAR\nVAR_OUTPUT\n{outs}END_VAR\n{body}END_PROGRAM\n")
}

/// The page with `first_time` (this program and map) beside a Skipper
/// whose list is `node`.
fn page_for(b: &Bench, jar: &Jar, node: &str, map: &str, main: &str) -> (Harness, Skipper) {
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), node);
    let files = [("main.st", main), ("io.map", map), (E1213_FILE, E1213)];
    let h = skipper_page(b, jar, &mut sk, &Made::With(&files));
    (h, sk)
}

/// Everything the page says: the deploy, the notice, the messages and all
/// the last frame drew.
fn said(h: &mut Harness) -> String {
    let drawn = texts_in(h, Rect::EVERYTHING).join("\n");
    let v = h.bv();
    format!(
        "{:?}\n{:?}\n{}\n{drawn}",
        v.projects.deploy,
        v.projects.notice,
        v.log.full_text()
    )
}

/// Whether a Skipper call writes to it. The page sets its clock whenever
/// it is out (`PUT /api/time`), deploy or not.
fn deploys_something(q: &PReq) -> bool {
    q.method != "GET" && q.url != "/api/time"
}

fn box_map(b: &Bench, project: &str) -> Json {
    b.json(&format!("/api/projects/{project}/files/io.map"))["text"].clone()
}

/// What is wrong with a page that must have refused `case`, if anything.
fn not_refused(b: &Bench, h: &mut Harness, sk: &Skipper, case: &Case) -> Option<String> {
    let (_, _, map, words, do_not_use) = *case;
    let wrote: Vec<String> = sk
        .calls
        .iter()
        .filter(|q| deploys_something(q))
        .map(|q| format!("{} {}", q.method, q.url))
        .collect();
    if !wrote.is_empty() {
        return Some(format!("the Skipper was sent {wrote:?}"));
    }
    let deploy = h.bv().projects.deploy.clone();
    let page = text_of(&h.bv().projects, "io.map");
    if page != map || box_map(b, "first_time") != map {
        return Some(format!(
            "io.map was rewritten: on the page {page:?}, on the box {}; {deploy:?}",
            box_map(b, "first_time")
        ));
    }
    let Deploy::Failed(why) = &deploy else {
        return Some(format!("not refused: {deploy:?}"));
    };
    let low = why.to_lowercase();
    // One of `a|b`, each a whole word (an address anywhere).
    let has = |w: &str| {
        if w.contains('|') {
            has_word(why, w)
        } else {
            low.contains(&w.to_lowercase())
        }
    };
    if let Some(w) = words.iter().find(|w| !has(w)) {
        return Some(format!("the refusal has no {w:?}: {why}"));
    }
    if do_not_use && !says_do_not_use(why) {
        return Some(format!("the refusal does not say not to use the other: {why}"));
    }
    let all = said(h);
    rewires(&all).map(|w| format!("the page says {w:?}: {all}"))
}

fn none_wrong(wrong: &[String], cases: usize) {
    assert!(
        wrong.is_empty(),
        "{} wrong in {cases} cases:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Each of `cases`, its program a port for each point, through Deploy:
/// what is wrong with each, if anything.
fn refused_by_deploy(cases: &[Case]) -> Vec<String> {
    let mut wrong = Vec::new();
    for case in cases {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = page_for(&b, &jar, case.1, case.2, &program(case.2));
        h.bv().projects.deploy();
        steps(&b, &jar, &mut sk, &mut h, 30);
        h.wait(0.3);
        if let Some(e) = not_refused(&b, &mut h, &sk, case) {
            wrong.push(format!("## {}: {e}", case.0));
        }
    }
    wrong
}

#[test]
fn deploy_refuses_another_devices_point_and_sends_and_changes_nothing() {
    none_wrong(&refused_by_deploy(CASES), CASES.len());
}

/// The sheet, from the Code header's arrow: whether the refusal is on the
/// sheet already or comes when Deploy on it is pressed.
#[test]
fn the_deploy_sheet_refuses_another_devices_point_and_sends_and_changes_nothing() {
    none_wrong(&refused_by_sheet(CASES), CASES.len());
}

/// [`refused_by_deploy`] through the sheet.
fn refused_by_sheet(cases: &[Case]) -> Vec<String> {
    let mut wrong = Vec::new();
    for case in cases {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = page_for(&b, &jar, case.1, case.2, &program(case.2));
        h.app.chrome.show_code();
        h.wait(0.3);
        h.press("code deploy");
        steps(&b, &jar, &mut sk, &mut h, 30);
        h.wait(0.3);
        let opened = said(&mut h);
        if let Some(w) = rewires(&opened) {
            wrong.push(format!("## {}: the sheet says {w:?}", case.0));
        }
        if h.app.chrome.rect("deploy sheet deploy").is_some() {
            h.press("deploy sheet deploy");
            steps(&b, &jar, &mut sk, &mut h, 30);
            h.wait(0.3);
        }
        if let Some(e) = not_refused(&b, &mut h, &sk, case) {
            wrong.push(format!("## {}: {e}", case.0));
        }
    }
    wrong
}

/// A program the page cannot build is refused for its map all the same:
/// the check may not wait on the build.
#[test]
fn a_program_that_does_not_build_does_not_get_the_map_past_the_refusal() {
    let mut wrong = Vec::new();
    for case in &CASES[..3] {
        let b = Bench::new();
        let jar = Jar::default();
        let main = "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := ;\nEND_PROGRAM\n";
        let (mut h, mut sk) = page_for(&b, &jar, case.1, case.2, main);
        h.bv().projects.deploy();
        steps(&b, &jar, &mut sk, &mut h, 30);
        let map = case.2;
        if text_of(&h.bv().projects, "io.map") != map || box_map(&b, "first_time") != map {
            wrong.push(format!("## {}: io.map was rewritten", case.0));
        }
        if sk.calls.iter().any(deploys_something) {
            wrong.push(format!("## {}: the Skipper was sent something", case.0));
        }
    }
    none_wrong(&wrong, 3);
}

/// Deploy pressed before the page has read the project's io.map (a slow
/// link): with the map not known there is nothing to compare, so nothing
/// goes to the Skipper, and the box's io.map is as it was.
#[test]
fn deploy_before_the_projects_map_is_read_sends_nothing_past_the_refusal() {
    let mut wrong = Vec::new();
    for case in &CASES[..4] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = page_for(&b, &jar, case.1, case.2, &program(case.2));
        let o = h.bv().projects.open.as_mut().unwrap();
        o.bufs
            .insert("io.map".into(), crate::box_projects::Buf::default());
        h.bv().projects.deploy();
        steps(&b, &jar, &mut sk, &mut h, 30);
        let wrote: Vec<&str> = sk
            .calls
            .iter()
            .filter(|q| deploys_something(q))
            .map(|q| q.url.as_str())
            .collect();
        if !wrote.is_empty() {
            wrong.push(format!("## {}: the Skipper was sent {wrote:?}", case.0));
        }
        if box_map(&b, "first_time") != case.2 {
            wrong.push(format!("## {}: io.map was rewritten", case.0));
        }
    }
    none_wrong(&wrong, 4);
}

/// A device named by its identity under the name the Skipper has for one,
/// before any scan: the page does not take it for the Skipper's. It scans,
/// and goes on as it did when that is where it is; somewhere else it is
/// refused.
#[test]
fn an_identity_under_a_skippers_name_is_scanned_for_before_it_is_compared() {
    let identity = "cip=991:515:0x2a629eae";
    let map = format!(
        "device iologik_e1213 device:moxa-iologik-e1213 {identity}\nin  iologik_e1213_di_00 bool iologik_e1213 ch:DI-00\n"
    );
    for (host, same) in [("192.168.33.60", true), ("192.168.33.61", false)] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, _sk) = page_for(&b, &jar, BENCH, &map, &program(&map));
        let p = &mut h.bv().projects;
        p.node_map = Some(BENCH.into());
        p.deploy();
        assert_eq!(p.deploy, Deploy::Scanning, "{host}: scanned for first");
        let _ = p.poll();
        assert_eq!(text_of(p, "io.map"), map, "{host}: not rewritten meanwhile");
        p.scanned(vec![(identity.into(), host.into())]);
        if same {
            assert!(p.deploy.busy(), "{host}: goes on: {:?}", p.deploy);
            let sent = p.for_skipper().map(|m| m.map).unwrap_or_default();
            same_lines(&sent, BENCH, "the list it sent before");
            assert_eq!(
                text_of(p, "io.map"),
                map,
                "{host}: io.map keeps the project's lines"
            );
        } else {
            assert!(
                matches!(&p.deploy, Deploy::Failed(w) if rewires(w).is_none()),
                "{host}: {:?}",
                p.deploy
            );
            assert_eq!(text_of(p, "io.map"), map, "{host}: not rewritten");
        }
    }
}

// ---- what goes as before ----

/// What the page makes of `map` on a deploy to a Skipper with `node`: the
/// deploy's state, the io.map it keeps, and the list it would send the
/// Skipper (since this salvage of #684 the two differ: io.map keeps the
/// project's lines, the list sent is the merge, contract C).
fn placed(node: &str, map: &str, main: &str) -> (Deploy, String, String) {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _sk) = page_for(&b, &jar, node, map, main);
    let p = &mut h.bv().projects;
    p.node_map = Some(node.into());
    p.deploy();
    let sent = p.for_skipper().map(|m| m.map).unwrap_or_default();
    (p.deploy.clone(), text_of(p, "io.map"), sent)
}

/// `a` and `b` have the same lines, by their words, in any order.
#[track_caller]
fn same_lines(a: &str, b: &str, what: &str) {
    let mut x = lines_of(a);
    let mut y = lines_of(b);
    x.retain(|l| !l.is_empty());
    y.retain(|l| !l.is_empty());
    x.sort();
    y.sort();
    assert_eq!(x, y, "{what}:\n{a}\n---\n{b}");
}

/// A port with no line in the project's io.map is the Skipper's point of
/// its name, and one with no point anywhere gets its placeholder, neither
/// refused. Saved and deployed again, that placeholder is not refused.
#[test]
fn a_port_with_no_line_binds_as_before_and_the_pages_own_placeholder_is_no_clash() {
    let main = "PROGRAM main\nVAR_INPUT\n  go : BOOL;\nEND_VAR\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := go;\nEND_PROGRAM\n";
    let first = "device line modbus-tcp 192.168.33.70 unit=1\n";
    let want = format!("{U1}{first}{}\nin  go bool sim\n", crate::placeholders::HEADER);
    let (deploy, map, sent) = placed(U1, first, main);
    assert!(deploy.busy(), "{deploy:?}");
    same_lines(&sent, &want, "the list sent");
    // io.map keeps the project's lines and gets the page's placeholder for
    // `go`, and none of the Skipper's lines (contract C).
    keeps_the_projects_lines(first, &map);
    assert!(
        sim_line(&map, "go").is_some(),
        "the placeholder for go in io.map:\n{map}"
    );
    assert!(
        sim_line(&map, "valve").is_none(),
        "valve is the Skipper's:\n{map}"
    );
    assert!(
        !device_lines_named(&map, "rio"),
        "the Skipper's device in io.map:\n{map}"
    );
    // Again, the Skipper on the list that was sent, the project on the
    // io.map the first deploy left: the placeholder is no clash.
    let (deploy, again, sent) = placed(&want, &map, main);
    assert!(deploy.busy(), "again: {deploy:?}");
    assert_eq!(again, map, "again: io.map as the first deploy left it");
    same_lines(&sent, &want, "again: the list sent");
}

/// A saved placeholder that has since become a real point of the Skipper's
/// is refused; with its line deleted, as the refusal says, the port binds
/// to the real point.
#[test]
fn a_placeholder_whose_point_became_real_is_refused_until_its_line_is_gone() {
    let main = "PROGRAM main\nVAR_INPUT\n  go : BOOL;\nEND_VAR\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := go;\nEND_PROGRAM\n";
    let header = crate::placeholders::HEADER;
    let saved = format!("{U1}{header}\nin  go bool sim\n");
    let now = format!("{U1}in  go bool rio di:7\n");
    let (deploy, map, _) = placed(&now, &saved, main);
    assert!(
        matches!(&deploy, Deploy::Failed(w) if ["go", "rio", "di:7", "rename", "delete"]
            .iter()
            .all(|x| w.to_lowercase().contains(x)) && rewires(w).is_none()),
        "{deploy:?}"
    );
    assert_eq!(map, saved, "not rewritten");
    let (deploy, map, sent) = placed(&now, U1, main);
    assert!(deploy.busy(), "its line gone: {deploy:?}");
    same_lines(
        &sent,
        &now,
        "its line gone: the list sent binds go to the real point",
    );
    assert_eq!(
        map, U1,
        "its line gone: io.map is the project's, no placeholder for go"
    );
}

/// A device under a Skipper device's name at another host, none of its
/// points used by the program: refused before anything is written, with
/// no advice, and io.map keeps its lines (round 3, Q3, 2026-11-30: until
/// then the deploy went and io.map was rewritten without them). More in
/// `round_three_tests`.
#[test]
fn a_same_named_device_elsewhere_that_the_program_does_not_use_is_refused_and_io_map_kept() {
    let main = "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := TRUE;\nEND_PROGRAM\n";
    let map = "device rio modbus-tcp 192.168.33.61 unit=1\nout pump bool rio coil:5\n";
    let (deploy, sent, _) = placed(U1, map, main);
    assert!(
        matches!(&deploy, Deploy::Failed(w) if rewires(w).is_none()),
        "not refused at Deploy: {deploy:?}"
    );
    assert_eq!(sent, map, "io.map rewritten");
}

/// The bench's project and one new device at a host of its own: the same
/// map as on 2026-11-30.
#[test]
fn the_bench_and_an_ordinary_project_place_the_map_they_did() {
    let new = "device press modbus-tcp 192.168.33.70 unit=2\nout clamp bool press coil:0\n";
    for (map, want) in [
        (BENCH.to_string(), BENCH.to_string()),
        (new.into(), format!("{BENCH}{new}")),
    ] {
        let (deploy, kept, sent) = placed(BENCH, &map, &program(&map));
        assert!(deploy.busy(), "{map}: {deploy:?}");
        same_lines(&sent, &want, "the list sent");
        assert_eq!(kept, map, "io.map keeps the project's lines (contract C)");
    }
}

/// The bench's E1213 under the project's own name `IO`, by its profile:
/// the deploy goes on, and io.map keeps the project's lines and never gets
/// the Skipper's name for that device (contract C, Nick 2026-11-29; until
/// this salvage of #684 io.map became the Skipper's list).
#[test]
fn the_bench_e1213_under_the_projects_name_keeps_that_name_in_io_map() {
    let map = "device IO device:moxa-iologik-e1213 192.168.33.60\nin  iologik_e1213_di_00 bool IO ch:DI-00\n";
    let (deploy, kept, sent) = placed(BENCH, map, &program(map));
    assert!(deploy.busy(), "{deploy:?}");
    keeps_the_projects_lines(map, &kept);
    assert!(
        !device_lines_named(&kept, "iologik_e1213"),
        "the Skipper's name for the project's IO:\n{kept}"
    );
    assert!(
        device_lines_named(&sent, "IO"),
        "sent under the project's name:\n{sent}"
    );
    assert!(
        !device_lines_named(&sent, "iologik_e1213"),
        "the Skipper's name for the project's IO is sent too:\n{sent}"
    );
    // The point itself lands on IO's first input, as the Skipper reads it.
    assert!(
        lines_of(&sent).iter().any(|l| {
            l == "in iologik_e1213_di_00 bool IO di:0" || l == "in iologik_e1213_di_00 bool IO ch:DI-00"
        }),
        "iologik_e1213_di_00 on IO's di:0 in the list sent:\n{sent}"
    );
}

/// Every line of `map` is in `sent`, by its words.
#[track_caller]
fn keeps_the_projects_lines(map: &str, sent: &str) {
    let lines = lines_of(sent);
    for l in lines_of(map) {
        assert!(lines.contains(&l), "no `{l}` in io.map:\n{sent}");
    }
}

/// Whether `map` has a device line named `name`, case aside.
fn device_lines_named(map: &str, name: &str) -> bool {
    lines_of(map).iter().any(|l| {
        let w: Vec<&str> = l.split(' ').collect();
        w.first() == Some(&"device") && w.get(1).is_some_and(|n| n.eq_ignore_ascii_case(name))
    })
}

/// Really the same channel under another name: the project's name wins
/// (contract C, Nick 2026-11-29). The deploy goes on with no word that
/// would have the program use the Skipper's name, and io.map keeps the
/// project's names, never the Skipper's `valve` or `rio`. Until this
/// salvage of #684 the deploy was refused with "Not deployed: clamp is the
/// Skipper's valve (the same channel): use valve, not clamp, in the
/// program. Describe can make the change."
#[test]
fn the_same_channel_under_another_name_goes_under_the_projects_name() {
    let map = "device line modbus-tcp 192.168.33.60 unit=1\nout clamp bool line coil:0\n";
    let (deploy, kept, sent) = placed(U1, map, &program(map));
    assert!(deploy.busy(), "{deploy:?}");
    assert!(rewires(&format!("{deploy:?}")).is_none(), "{deploy:?}");
    keeps_the_projects_lines(map, &kept);
    for (what, list) in [("io.map", &kept), ("the list sent", &sent)] {
        assert!(!device_lines_named(list, "rio"), "{what}: {list}");
        assert!(
            !lines_of(list)
                .iter()
                .any(|l| l.split(' ').nth(1) == Some("valve")),
            "{what}: {list}"
        );
    }
    assert!(
        lines_of(&sent).iter().any(|l| l == "out clamp bool line coil:0"),
        "clamp on line's coil:0 is sent:\n{sent}"
    );
}

// ---- Describe ----

/// The Skipper's list, the project's for `LAMP` (`start`, `lamp`), words
/// the model is told, and whether it is told not to use the other's point.
const DESCRIBED: &[Case] = &[
    (
        "the unit edited, its output's name kept",
        "device rio modbus-tcp 192.168.33.60 unit=1\nout lamp bool rio coil:0\n",
        "device rio modbus-tcp 192.168.33.60 unit=2\nout lamp bool rio coil:0\nin  start bool sim\n",
        &["rio", "unit"],
        true,
    ),
    (
        "unit 2 beside unit 1",
        U1,
        "device press modbus-tcp 192.168.33.60 unit=2\nout lamp bool press coil:0\nin  start bool sim\n",
        &["rio", "press", "unit"],
        true,
    ),
    (
        "another port",
        U1,
        "device press modbus-tcp 192.168.33.60:503 unit=1\nout lamp bool press coil:0\nin  start bool sim\n",
        &["rio", "press", "503"],
        true,
    ),
    (
        "another host, the Skipper's point's name",
        "device rio modbus-tcp 192.168.33.60 unit=1\nout lamp bool rio coil:0\n",
        "device press modbus-tcp 192.168.33.70 unit=1\nout lamp bool press coil:3\nin  start bool sim\n",
        &["lamp", "press", "coil:3", "rio", "coil:0"],
        false,
    ),
    (
        "a placeholder under the Skipper's point's name",
        "device rio modbus-tcp 192.168.33.60 unit=1\nout lamp bool rio coil:0\n",
        "out lamp bool sim\nin  start bool sim\n",
        &["lamp", "rio", "coil:0", "rename", "delete"],
        false,
    ),
];

/// What a Describe change on a Skipper's page did, asked, answered and
/// applied: the model's first message, every call the page sent, io.map on
/// the page and the box after, and everything it said.
struct Described {
    told: String,
    sent: Vec<PReq>,
    page_map: String,
    box_map: Json,
    all: String,
}

/// Project `line` with `LAMP` and `map`, the Skipper's list `node` (`None`:
/// not read yet): "hold the lamp off while jog is on" asked, answered and
/// applied.
fn describe_apply(what: &str, node: Option<&str>, map: &str) -> Described {
    use crate::box_agent::Incoming;
    use crate::instruct_tests::LAMP;
    use serde_json::json;

    let b = Bench::new();
    let jar = Jar::default();
    let ctx = egui::Context::default();
    let mut v = page(&b, &jar, Some(("alice", ALICE)));
    make(
        &b,
        &jar,
        &mut v.projects,
        "line",
        &[("main.st", LAMP), ("io.map", map)],
    );
    v.projects.open_file("main.st");
    let run = |v: &mut BoxView, seen: &mut Vec<PReq>| {
        for _ in 0..10 {
            v.tick(&ctx);
            seen.extend(v.psent.iter().cloned());
            pump(&b, &jar, v, &ctx, 1.0);
        }
    };
    let mut sent = Vec::new();
    run(&mut v, &mut sent);
    v.watches_node = true;
    v.state.io_map = node.map(Into::into);
    v.state.io_map_node = true;
    v.tick(&ctx);

    v.instruct.draft = "hold the lamp off while jog is on".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "{what}: {:?}", v.instruct.outcome);
    let first: Json = serde_json::from_str(&v.chat_sent[0].body).unwrap();
    let told = first["message"].as_str().unwrap().to_string();

    let jogged = LAMP
        .replace("  start : BOOL;\n", "  start : BOOL;\n  jog : BOOL;\n")
        .replace("lamp := start;", "lamp := start AND NOT jog;");
    let scenario = "(* The lamp stays off while jog is on. *)\nPROGRAM test_jog\nVAR_INPUT lamp : BOOL; END_VAR\nVAR_OUTPUT start : BOOL; jog : BOOL; done : BOOL; END_VAR\nVAR n : INT; off_with_jog : ASSERT; END_VAR\nstart := TRUE;\njog := TRUE;\nn := n + 1;\nIF n > 3 THEN off_with_jog(COND := NOT lamp); done := TRUE; END_IF;\nEND_PROGRAM\n";
    let answer =
        format!("Why: jog holds the lamp off.\n\n```st\n{jogged}```\n\n```st scenario\n{scenario}```\n");
    let ev = |n: &str, d: Json| format!("event: {n}\ndata: {d}\n\n");
    let seq = v.chat_sent[0].seq;
    let body = [
        ev("session", json!({"id": "s1"})),
        ev("text", json!({ "delta": answer })),
        ev("done", json!({"stop": "end_turn", "why": null})),
    ]
    .concat();
    v.agent.apply(Incoming::Chunk { seq, text: body });
    v.agent.apply(Incoming::End { seq });
    run(&mut v, &mut sent);
    apply_on_box(&mut v);
    run(&mut v, &mut sent);
    assert!(
        sent.iter()
            .any(|q| q.method == "PUT" && q.url.ends_with("/files/main.st")),
        "{what}: setup: the change is applied"
    );
    let mut all = format!(
        "{:?}\n{:?}\n{:?}\n{}",
        v.projects.deploy,
        v.projects.notice,
        v.instruct.outcome,
        v.log.full_text()
    );
    for q in &v.chat_sent {
        all.push_str(&q.body);
    }
    Described {
        told,
        sent,
        page_map: text_of(&v.projects, "io.map"),
        box_map: box_map(&b, "line"),
        all,
    }
}

/// A Describe change on a Skipper's page, asked, answered and applied: the
/// model is never told to use the other's point (and is told not to, or of
/// the clash), and Apply sends the Skipper nothing, leaves io.map as it
/// was and says nothing of the kind.
#[test]
fn describe_never_moves_the_program_to_another_devices_point() {
    let mut wrong = Vec::new();
    for (what, node, map, words, do_not_use) in DESCRIBED {
        let d = describe_apply(what, Some(*node), map);
        let low = d.told.to_lowercase();
        if let Some(w) = words.iter().find(|w| !low.contains(&w.to_lowercase())) {
            wrong.push(format!("## {what}: the model is not told of the clash, no {w:?}"));
        }
        if *do_not_use && !says_do_not_use(&d.told) {
            wrong.push(format!("## {what}: the model is not told not to use the other"));
        }
        if let Some(q) = d.sent.iter().find(|q| q.call.on_node() && deploys_something(q)) {
            wrong.push(format!("## {what}: the Skipper was sent {} {}", q.method, q.url));
        }
        if d.page_map != *map || d.box_map != *map {
            wrong.push(format!(
                "## {what}: io.map was rewritten: on the page {:?}, on the box {}",
                d.page_map, d.box_map
            ));
        }
        if let Some(w) = rewires(&d.all) {
            wrong.push(format!("## {what}: it says {w:?}: {}", d.all));
        }
    }
    none_wrong(&wrong, DESCRIBED.len());
}

// ---- settled after the first tests (2026-11-30): W5, W6, W7 and the
// Skipper's list read again before each write ----

/// `n` rounds of [`step`], half a second of page time after each, so what
/// the page reads on a timer (the Skipper's check) gets read.
fn settle(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, n: usize) {
    for _ in 0..n {
        step(b, jar, sk, h);
        h.wait(0.5);
    }
}

/// [`page_for`] beside a Skipper that runs the comms check and saves a
/// checked list, as press-5 does; `map: None` is a project with no io.map.
fn checking_page(b: &Bench, jar: &Jar, node: &str, map: Option<&str>, main: &str) -> (Harness, Skipper) {
    let mut sk = Skipper::new(Some(("main", OLD, State::Running)), node);
    sk.checks = true;
    let mut files = vec![("main.st", main), (E1213_FILE, E1213)];
    if let Some(m) = map {
        files.push(("io.map", m));
    }
    let h = skipper_page(b, jar, &mut sk, &Made::With(&files));
    (h, sk)
}

/// What the Skipper was asked to change: "METHOD /url" of each write.
fn writes(sk: &Skipper) -> Vec<String> {
    sk.calls
        .iter()
        .filter(|q| deploys_something(q))
        .map(|q| format!("{} {}", q.method, q.url))
        .collect()
}

/// The text of every write the Skipper was sent.
fn written(sk: &Skipper) -> String {
    sk.calls
        .iter()
        .filter(|q| deploys_something(q))
        .map(|q| String::from_utf8_lossy(q.body.as_deref().unwrap_or_default()).into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Deploy pressed (`sheet`: the Code header's arrow, then Deploy on the
/// sheet when it offers it) and given time to finish.
fn press_deploy(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, sheet: bool) {
    if sheet {
        h.app.chrome.show_code();
        h.wait(0.3);
        h.press("code deploy");
        settle(b, jar, sk, h, 10);
        if h.app.chrome.rect("deploy sheet deploy").is_some() {
            h.press("deploy sheet deploy");
        }
    } else {
        h.bv().projects.deploy();
    }
    settle(b, jar, sk, h, 40);
}

/// Whether `map` has the line `line` as it is.
fn has_line(map: &str, line: &str) -> bool {
    map.lines().any(|l| l == line)
}

/// A line of `map` that makes `name` a `sim` point.
fn sim_line<'a>(map: &'a str, name: &str) -> Option<&'a str> {
    map.lines().find(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        matches!(w.first(), Some(&("in" | "out")))
            && w.get(1).is_some_and(|n| n.eq_ignore_ascii_case(name))
            && w.get(3).is_some_and(|d| d.eq_ignore_ascii_case("sim"))
    })
}

// W5. A point on a device the Skipper has, on a channel it has no point on.

/// The program uses each one's point: refused before anything is sent or
/// written, naming the point, its device and channel, and saying to add
/// the line to the Skipper's own I/O list first, which restarts it.
const NO_POINT_THERE: &[Case] = &[
    (
        "an output on the Skipper's Modbus unit, on a coil it has no point on",
        U1,
        "device rio modbus-tcp 192.168.33.60 unit=1\nout extra bool rio coil:5\n",
        &["extra", "rio", "coil:5", "i/o list", "restart"],
        false,
    ),
    (
        "an output on the Skipper's drive, on a bit it has no point on",
        BENCH,
        "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout brake bool drive out:0.3\n",
        &["brake", "drive", "out:0.3", "i/o list", "restart"],
        false,
    ),
    (
        "an output by the E1213's profile, on a channel the Skipper has no point on",
        BENCH,
        "device IO device:moxa-iologik-e1213 192.168.33.60\nout horn bool IO ch:DO-03\n",
        &["horn", "IO|iologik_e1213", "DO-03|do:3", "i/o list", "restart"],
        false,
    ),
    (
        "an input on the Skipper's unit, under a device name of the project's own",
        U1,
        "device line modbus-tcp 192.168.33.60:502 unit=1\nin  seen bool line di:6\n",
        &["seen", "line|rio", "di:6", "i/o list", "restart"],
        false,
    ),
];

#[test]
fn deploy_refuses_a_used_point_where_the_skippers_device_has_none_and_never_makes_it_sim() {
    none_wrong(&refused_by_deploy(NO_POINT_THERE), NO_POINT_THERE.len());
}

#[test]
fn the_deploy_sheet_refuses_a_used_point_where_the_skippers_device_has_none() {
    none_wrong(&refused_by_sheet(NO_POINT_THERE), NO_POINT_THERE.len());
}

/// The program does not use it: the deploy goes, the point is left out in
/// words, its line stays in io.map as it was (on the page and the box), it
/// is never a `sim` line, and nothing the Skipper is sent has it.
#[test]
fn a_point_where_the_skippers_device_has_none_and_the_program_does_not_use_is_left_out_and_kept() {
    let rows = [
        (
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nout extra bool rio coil:5\n",
            "out extra bool rio coil:5",
            "extra",
            "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := TRUE;\nEND_PROGRAM\n",
        ),
        (
            BENCH,
            "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout enable int drive out:17:u8\nout brake bool drive out:0.3\n",
            "out brake bool drive out:0.3",
            "brake",
            "PROGRAM main\nVAR_OUTPUT\n  enable : DINT;\nEND_VAR\nenable := 1;\nEND_PROGRAM\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (node, map, line, name, main) in rows {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, node, Some(map), main);
        press_deploy(&b, &jar, &mut sk, &mut h, false);
        let deploy = h.bv().projects.deploy.clone();
        let page = text_of(&h.bv().projects, "io.map");
        let on_box = box_map(&b, "first_time").as_str().unwrap_or_default().to_string();
        let log = h.bv().log.full_text();
        if !matches!(deploy, Deploy::Done(_)) || !writes(&sk).iter().any(|w| w == "PUT /api/modules/main") {
            wrong.push(format!(
                "## {name}: not deployed: {deploy:?}, wrote {:?}",
                writes(&sk)
            ));
        }
        if !has_line(&page, line) || !has_line(&on_box, line) {
            wrong.push(format!(
                "## {name}: its line is gone from io.map: on the page {page:?}, on the box {on_box:?}"
            ));
        }
        if let Some(l) = sim_line(&page, name).or_else(|| sim_line(&on_box, name)) {
            wrong.push(format!("## {name}: io.map makes it sim: {l:?}"));
        }
        if has_word(&written(&sk), name) {
            wrong.push(format!("## {name}: the Skipper was sent it: {}", written(&sk)));
        }
        if !has_word(&log, name) {
            wrong.push(format!("## {name}: not said to be left out: {log}"));
        }
    }
    none_wrong(&wrong, 2);
}

/// Describe's Apply on a project whose program uses such a point: the
/// program file is written, but io.map keeps the point's real line (never
/// a `sim` one), and the Skipper is sent nothing.
#[test]
fn describe_never_turns_a_real_line_of_the_project_into_a_placeholder() {
    let rows = [
        (
            "device rio modbus-tcp 192.168.33.60 unit=1\nin  part bool rio di:0\n",
            "device rio modbus-tcp 192.168.33.60 unit=1\nout lamp bool rio coil:5\nin  start bool sim\n",
            "out lamp bool rio coil:5",
        ),
        (
            BENCH,
            "device drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout lamp bool drive out:0.3\nin  start bool sim\n",
            "out lamp bool drive out:0.3",
        ),
    ];
    let mut wrong = Vec::new();
    for (node, map, line) in rows {
        let d = describe_apply(line, Some(node), map);
        if !has_line(&d.page_map, line) || !d.box_map.as_str().is_some_and(|m| has_line(m, line)) {
            wrong.push(format!(
                "## {line}: its line is gone: on the page {:?}, on the box {}",
                d.page_map, d.box_map
            ));
        }
        if let Some(l) =
            sim_line(&d.page_map, "lamp").or_else(|| d.box_map.as_str().and_then(|m| sim_line(m, "lamp")))
        {
            wrong.push(format!("## {line}: io.map makes lamp sim: {l:?}"));
        }
        if let Some(q) = d.sent.iter().find(|q| q.call.on_node() && deploys_something(q)) {
            wrong.push(format!("## {line}: the Skipper was sent {} {}", q.method, q.url));
        }
        if let Some(w) = rewires(&d.all) {
            wrong.push(format!("## {line}: it says {w:?}"));
        }
    }
    none_wrong(&wrong, 2);
}

/// What W5 must not take away: a Describe Apply still adds the placeholder
/// for a new port no line names, and keeps the project's own lines.
#[test]
fn describe_still_adds_the_placeholder_for_a_new_port_that_no_line_names() {
    let map =
        "device press modbus-tcp 192.168.33.70 unit=1\nout lamp bool press coil:5\nin  start bool sim\n";
    let d = describe_apply(
        "a new device",
        Some("device rio modbus-tcp 192.168.33.60 unit=1\nin  part bool rio di:0\n"),
        map,
    );
    for line in map.lines().chain(["in  jog bool sim"]) {
        assert!(has_line(&d.page_map, line), "{line:?}: {:?}", d.page_map);
    }
    assert_eq!(d.box_map, Json::String(d.page_map.clone()), "saved");
}

/// W7 for Describe: with the Skipper's list not read, an Apply rewrites no
/// io.map and sends the Skipper nothing.
#[test]
fn describe_with_the_skippers_list_not_read_rewrites_no_io_map() {
    let map =
        "device press modbus-tcp 192.168.33.70 unit=1\nout lamp bool press coil:5\nin  start bool sim\n";
    let d = describe_apply("not read", None, map);
    assert_eq!(d.page_map, map);
    assert_eq!(d.box_map, Json::String(map.into()));
    assert!(
        !d.sent.iter().any(|q| q.call.on_node() && deploys_something(q)),
        "the Skipper was sent something"
    );
}

// W6. Located I/O.

/// A device of the project's own at a host of its own: in the list sent it
/// comes after the Skipper's drive and E1213, in the project's list alone
/// it is first, so a located address means another point.
const PRESS: &str =
    "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\nin  part bool press di:0\n";

/// What it is, the program, and the address the refusal names.
const LOCATED: &[(&str, &str, &str)] = &[
    (
        "AT in a VAR block",
        "PROGRAM main\nVAR_INPUT\n  part : BOOL;\nEND_VAR\nVAR\n  q AT %QX0.0 : BOOL;\nEND_VAR\nq := part;\nEND_PROGRAM\n",
        "%QX0.0",
    ),
    (
        "an output written with no AT",
        "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\n%QX0.0 := TRUE;\nclamp := TRUE;\nEND_PROGRAM\n",
        "%QX0.0",
    ),
    (
        "an input read with no AT",
        "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nclamp := %IX0.0;\nEND_PROGRAM\n",
        "%IX0.0",
    ),
];

/// A located program whose list to send lays its points out otherwise
/// than its own list: refused naming the address, nothing sent, io.map as
/// it was. Through Deploy and the sheet.
#[test]
fn a_located_program_whose_points_the_list_to_send_moves_is_refused_naming_the_address() {
    let mut wrong = Vec::new();
    for sheet in [false, true] {
        for (what, main, at) in LOCATED {
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(PRESS), main);
            press_deploy(&b, &jar, &mut sk, &mut h, sheet);
            let case: Case = (what, BENCH, PRESS, &[], false);
            let mut e = not_refused(&b, &mut h, &sk, &case);
            if e.is_none()
                && let Deploy::Failed(why) = &h.bv().projects.deploy
                && !why.to_uppercase().contains(at)
            {
                e = Some(format!("the refusal has no {at}: {why}"));
            }
            if let Some(e) = e {
                wrong.push(format!("## {what} (sheet: {sheet}): {e}"));
            }
        }
    }
    none_wrong(&wrong, LOCATED.len() * 2);
}

/// What W6 must not refuse: no io.map (the Skipper's list as it is), a
/// project list that is the Skipper's, an address only in a comment or a
/// string. Each deploys to the end.
#[test]
fn located_io_goes_as_before_with_no_io_map_the_skippers_own_list_or_only_in_comments() {
    let at = LOCATED[0].1;
    let rows: [(&str, Option<&str>, &str); 4] = [
        ("no io.map", None, at),
        ("the Skipper's own list", Some(BENCH), at),
        (
            "in comments",
            Some(PRESS),
            "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\n(* not %QX0.0 *)\n// nor %IX0.1\nclamp := TRUE;\nEND_PROGRAM\n",
        ),
        (
            "in a string",
            Some(PRESS),
            "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nVAR\n  s : STRING := '%QX0.0';\nEND_VAR\nclamp := TRUE;\nEND_PROGRAM\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (what, map, main) in rows {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, BENCH, map, main);
        press_deploy(&b, &jar, &mut sk, &mut h, false);
        let deploy = h.bv().projects.deploy.clone();
        if !matches!(deploy, Deploy::Done(_)) || !writes(&sk).iter().any(|w| w == "PUT /api/modules/main") {
            wrong.push(format!("## {what}: {deploy:?}, wrote {:?}", writes(&sk)));
        }
    }
    none_wrong(&wrong, 4);
}

// W7. The Skipper's list not read yet.

/// Deploy before the page has read the Skipper's I/O list: refused in
/// those words, nothing sent to the Skipper (no check either), io.map as
/// it was. The list arriving deploys nothing by itself; Deploy pressed
/// again then goes. Through Deploy and the sheet, a list that would be
/// sent as it is and one that would change.
#[test]
fn deploy_before_the_skippers_list_is_read_is_refused_and_sends_nothing_until_pressed_again() {
    let mut wrong = Vec::new();
    for sheet in [false, true] {
        for map in [BENCH, PRESS] {
            let what = format!("{} (sheet: {sheet})", map.lines().next().unwrap_or_default());
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(map), &program(map));
            sk.hold_io_map = true;
            h.bv().state.io_map = None;
            h.bv().projects.node_map = None;
            steps(&b, &jar, &mut sk, &mut h, 3);
            assert!(
                h.bv().state.io_map.is_none() && h.bv().projects.node_map.is_none(),
                "{what}: setup: the page has not read the Skipper's list"
            );
            press_deploy(&b, &jar, &mut sk, &mut h, sheet);
            let deploy = h.bv().projects.deploy.clone();
            if !writes(&sk).is_empty() {
                wrong.push(format!("## {what}: the Skipper was sent {:?}", writes(&sk)));
            }
            if !matches!(&deploy, Deploy::Failed(w)
                if w.to_lowercase().contains("the skipper's i/o list has not been read yet"))
            {
                wrong.push(format!("## {what}: not refused in its words: {deploy:?}"));
            }
            if text_of(&h.bv().projects, "io.map") != map || box_map(&b, "first_time") != map {
                wrong.push(format!("## {what}: io.map was rewritten"));
            }
            // The list arrives.
            let before = writes(&sk).len();
            release_maps(&b, &jar, &mut sk, &mut h);
            if h.bv().state.io_map.is_none() {
                h.bv().state.io_map = Some(BENCH.into());
            }
            settle(&b, &jar, &mut sk, &mut h, 6);
            if writes(&sk).len() > before {
                wrong.push(format!(
                    "## {what}: deployed by itself when the list came: {:?}",
                    &writes(&sk)[before..]
                ));
            }
            let before = writes(&sk).len();
            press_deploy(&b, &jar, &mut sk, &mut h, false);
            if !writes(&sk)[before..].iter().any(|w| w == "PUT /api/modules/main") {
                wrong.push(format!(
                    "## {what}: Deploy pressed again did not go: {:?}",
                    h.bv().projects.deploy
                ));
            }
        }
    }
    none_wrong(&wrong, 4);
}

// The Skipper's list read again before each write.

/// The bench's list with the drive's enable on another byte: another
/// screen's change, which a fresh comparison would refuse.
fn moved(list: &str) -> String {
    let to = list.replace("drive out:17:u8", "drive out:21:u8");
    assert_ne!(to, list, "setup: the list has the drive's enable");
    to
}

/// What it is, the project's io.map, the call after which the Skipper's
/// list changes (`None`: at once, after Deploy compared), to what, and the
/// writes that may not go.
type Changed = (
    &'static str,
    &'static str,
    Option<&'static str>,
    String,
    &'static [&'static str],
);

/// The Skipper's list changes after the page compared it and before one of
/// its writes: that write and every later one are not sent, and the
/// deploy fails.
#[test]
fn a_skipper_list_changed_after_the_comparison_stops_the_deploy_before_its_next_write() {
    let merged = format!("{BENCH}{PRESS}");
    let rows: [Changed; 4] = [
        (
            "the same list, changed before the program goes",
            BENCH,
            None,
            moved(BENCH),
            &["PUT /api/modules/main"],
        ),
        (
            "a new list, changed before its check",
            PRESS,
            None,
            moved(BENCH),
            &[
                "POST /api/io_map/check",
                "PUT /api/io_map",
                "PUT /api/modules/main",
            ],
        ),
        (
            "a new list, changed after its check",
            PRESS,
            Some("POST /api/io_map/check"),
            moved(BENCH),
            &["PUT /api/io_map", "PUT /api/modules/main"],
        ),
        (
            "a new list, changed after it was saved",
            PRESS,
            Some("PUT /api/io_map"),
            moved(&merged),
            &["PUT /api/modules/main"],
        ),
    ];
    let mut wrong = Vec::new();
    for (what, map, after, to, never) in rows {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(map), &program(map));
        match after {
            None => {
                h.bv().projects.deploy();
                sk.view.io_map.clone_from(&to);
            }
            Some(call) => {
                sk.change_after = Some((call.into(), to.clone()));
                h.bv().projects.deploy();
            }
        }
        settle(&b, &jar, &mut sk, &mut h, 40);
        let wrote = writes(&sk);
        if sk.change_after.is_some() {
            wrong.push(format!("## {what}: setup: {after:?} never came; wrote {wrote:?}"));
            continue;
        }
        let deploy = h.bv().projects.deploy.clone();
        if let Some(w) = never.iter().find(|w| wrote.iter().any(|x| x == *w)) {
            wrong.push(format!(
                "## {what}: {w} went on a list that had changed; wrote {wrote:?}, {deploy:?}"
            ));
        } else if !matches!(deploy, Deploy::Failed(_)) {
            wrong.push(format!("## {what}: not stopped: {deploy:?}"));
        }
    }
    none_wrong(&wrong, 4);
}

/// With the list as compared, each write goes: the same list sends only
/// the program; a new one is checked, saved, then the program.
#[test]
fn with_the_skippers_list_unchanged_every_write_goes_and_the_deploy_is_done() {
    for (map, want, list) in [
        (BENCH, vec!["PUT /api/modules/main"], BENCH.to_string()),
        (
            PRESS,
            vec![
                "POST /api/io_map/check",
                "PUT /api/io_map",
                "PUT /api/modules/main",
            ],
            format!("{BENCH}{PRESS}"),
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(map), &program(map));
        press_deploy(&b, &jar, &mut sk, &mut h, false);
        assert!(
            matches!(h.bv().projects.deploy, Deploy::Done(_)),
            "{map}: {:?}",
            h.bv().projects.deploy
        );
        assert_eq!(writes(&sk), want, "{map}");
        assert_eq!(sk.view.io_map, list, "{map}");
    }
}

// The bench as it is (the Skipper's own list, read 2026-11-30).

/// press-5's list with its two placeholders, under the page's header or
/// not.
fn press5(header: bool) -> String {
    let h = if header {
        format!("{}\n", crate::placeholders::HEADER)
    } else {
        String::new()
    };
    format!("{PRESS5}{h}out lamp bool sim\nin  iologik_e1213_di_01 bool sim\n")
}

/// Its own list, with and without the placeholder lines, and the drive
/// named `motor` as one project's history has it (the same connection, so
/// the same device): each deploys with no refusal and leaves the Skipper
/// the list it did on 2026-11-30, byte for byte. The drive named `motor`
/// is `motor` on the Skipper since this salvage of #684 (contract C),
/// compared by its words.
#[test]
fn the_bench_list_of_2026_11_30_deploys_as_it_did() {
    let motor = PRESS5
        .replace("device drive", "device motor")
        .replace(" drive ", " motor ");
    let placeholders = format!(
        "{}\nin  iologik_e1213_di_01 bool sim\nout lamp bool sim\n",
        crate::placeholders::HEADER
    );
    let mut wrong = Vec::new();
    for header in [true, false] {
        let node = press5(header);
        // The program has a port for every point, placeholders too.
        let main = program(&press5(true));
        let rows = [
            ("its own list", node.clone(), node.clone()),
            (
                "without the placeholder lines",
                PRESS5.to_string(),
                format!("{PRESS5}{placeholders}"),
            ),
            (
                "the drive named motor",
                motor.clone(),
                format!("{motor}{placeholders}"),
            ),
            (
                "the drive named motor, with the placeholders",
                format!("{motor}{}", &node[PRESS5.len()..]),
                format!("{motor}{}", &node[PRESS5.len()..]),
            ),
        ];
        for (what, map, after) in rows {
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = checking_page(&b, &jar, &node, Some(&map), &main);
            press_deploy(&b, &jar, &mut sk, &mut h, false);
            let deploy = h.bv().projects.deploy.clone();
            let same = if what.contains("motor") {
                lines_of(&sk.view.io_map) == lines_of(&after)
            } else {
                sk.view.io_map == after
            };
            if !matches!(deploy, Deploy::Done(_)) || !same {
                wrong.push(format!(
                    "## {what} (header: {header}): {deploy:?}, wrote {:?}, the Skipper's list now:\n{}-- want:\n{after}",
                    writes(&sk),
                    sk.view.io_map
                ));
            }
        }
    }
    none_wrong(&wrong, 8);
}

mod profile_channel_tests;
mod round_three_tests;
mod what_was_checked_tests;
