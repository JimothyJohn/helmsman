//! A deploy to a Skipper never reaches another device's point (2026-11-30,
//! card `skipper-wrong-unit`; the rules are in `crate::skipper_map_tests`).
//! At the page: a refused project sends the Skipper nothing, its io.map is
//! byte for byte what it was on the page and on the box, and nothing the
//! page says, or gives the model, has the program moved to the other
//! point. Through Deploy, the deploy sheet and a Describe apply.

use super::*;
use crate::skipper_map_tests::{BOTH, U1, rewires, says_do_not_use};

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
    if let Some(w) = words.iter().find(|w| !low.contains(&w.to_lowercase())) {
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

#[test]
fn deploy_refuses_another_devices_point_and_sends_and_changes_nothing() {
    let mut wrong = Vec::new();
    for case in CASES {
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
    none_wrong(&wrong, CASES.len());
}

/// The sheet, from the Code header's arrow: whether the refusal is on the
/// sheet already or comes when Deploy on it is pressed.
#[test]
fn the_deploy_sheet_refuses_another_devices_point_and_sends_and_changes_nothing() {
    let mut wrong = Vec::new();
    for case in CASES {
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
    none_wrong(&wrong, CASES.len());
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
            assert_eq!(text_of(p, "io.map"), BENCH, "the list it sent before");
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
/// deploy's state and the io.map it would save.
fn placed(node: &str, map: &str, main: &str) -> (Deploy, String) {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, _sk) = page_for(&b, &jar, node, map, main);
    let p = &mut h.bv().projects;
    p.node_map = Some(node.into());
    p.deploy();
    (p.deploy.clone(), text_of(p, "io.map"))
}

/// A port with no line in the project's io.map is the Skipper's point of
/// its name, and one with no point anywhere gets its placeholder, neither
/// refused. Saved and deployed again, that placeholder is not refused.
#[test]
fn a_port_with_no_line_binds_as_before_and_the_pages_own_placeholder_is_no_clash() {
    let main = "PROGRAM main\nVAR_INPUT\n  go : BOOL;\nEND_VAR\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := go;\nEND_PROGRAM\n";
    let first = "device line modbus-tcp 192.168.33.70 unit=1\n";
    let want = format!("{U1}{first}{}\nin  go bool sim\n", crate::placeholders::HEADER);
    let (deploy, map) = placed(U1, first, main);
    assert!(deploy.busy(), "{deploy:?}");
    assert_eq!(map, want);
    // Again, the Skipper on the list that was sent.
    let (deploy, map) = placed(&want, &want, main);
    assert!(deploy.busy(), "again: {deploy:?}");
    assert_eq!(map, want, "again");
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
    let (deploy, map) = placed(&now, &saved, main);
    assert!(
        matches!(&deploy, Deploy::Failed(w) if ["go", "rio", "di:7", "rename", "delete"]
            .iter()
            .all(|x| w.to_lowercase().contains(x)) && rewires(w).is_none()),
        "{deploy:?}"
    );
    assert_eq!(map, saved, "not rewritten");
    let (deploy, map) = placed(&now, U1, main);
    assert!(deploy.busy(), "its line gone: {deploy:?}");
    assert_eq!(map, now);
}

/// A device under a Skipper device's name at another host, none of its
/// points used by the program: as before, with no advice.
#[test]
fn a_same_named_device_elsewhere_that_the_program_does_not_use_goes_as_before() {
    let main = "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := TRUE;\nEND_PROGRAM\n";
    let map = "device rio modbus-tcp 192.168.33.61 unit=1\nout pump bool rio coil:5\n";
    let (deploy, sent) = placed(U1, map, main);
    assert!(deploy.busy(), "{deploy:?}");
    assert_eq!(sent, U1);
}

/// The bench's project and one new device at a host of its own: the same
/// map as on 2026-11-30.
#[test]
fn the_bench_and_an_ordinary_project_place_the_map_they_did() {
    let new = "device press modbus-tcp 192.168.33.70 unit=2\nout clamp bool press coil:0\n";
    for (map, want) in [
        (BENCH.to_string(), BENCH.to_string()),
        (
            "device IO device:moxa-iologik-e1213 192.168.33.60\nin  iologik_e1213_di_00 bool IO ch:DI-00\n"
                .into(),
            BENCH.into(),
        ),
        (new.into(), format!("{BENCH}{new}")),
    ] {
        let (deploy, sent) = placed(BENCH, &map, &program(&map));
        assert!(deploy.busy(), "{map}: {deploy:?}");
        assert_eq!(sent, want);
    }
}

/// Really the same channel under another name: the words are as they were.
#[test]
fn the_same_channel_under_another_name_is_refused_with_the_words_it_had() {
    let map = "device line modbus-tcp 192.168.33.60 unit=1\nout clamp bool line coil:0\n";
    let (deploy, sent) = placed(U1, map, &program(map));
    assert_eq!(
        deploy,
        Deploy::Failed(
            "Not deployed: clamp is the Skipper's valve (the same channel): use valve, not clamp, in the program. Describe can make the change."
                .into()
        )
    );
    assert_eq!(sent, map);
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

/// A Describe change on a Skipper's page, asked, answered and applied: the
/// model is never told to use the other's point (and is told not to, or of
/// the clash), and Apply sends the Skipper nothing, leaves io.map as it
/// was and says nothing of the kind.
#[test]
fn describe_never_moves_the_program_to_another_devices_point() {
    use crate::box_agent::Incoming;
    use crate::instruct_tests::LAMP;
    use serde_json::json;

    let mut wrong = Vec::new();
    for (what, node, map, words, do_not_use) in DESCRIBED {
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
        v.state.io_map = Some((*node).into());
        v.state.io_map_node = true;
        v.tick(&ctx);

        v.instruct.draft = "hold the lamp off while jog is on".into();
        v.send_instruction(&ctx);
        assert_eq!(v.chat_sent.len(), 1, "{what}: {:?}", v.instruct.outcome);
        let first: Json = serde_json::from_str(&v.chat_sent[0].body).unwrap();
        let told = first["message"].as_str().unwrap().to_string();
        let low = told.to_lowercase();
        if let Some(w) = words.iter().find(|w| !low.contains(&w.to_lowercase())) {
            wrong.push(format!("## {what}: the model is not told of the clash, no {w:?}"));
        }
        if *do_not_use && !says_do_not_use(&told) {
            wrong.push(format!("## {what}: the model is not told not to use the other"));
        }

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

        if let Some(q) = sent.iter().find(|q| q.call.on_node() && deploys_something(q)) {
            wrong.push(format!("## {what}: the Skipper was sent {} {}", q.method, q.url));
        }
        let page_map = text_of(&v.projects, "io.map");
        if page_map != *map || box_map(&b, "line") != *map {
            wrong.push(format!(
                "## {what}: io.map was rewritten: on the page {page_map:?}, on the box {}",
                box_map(&b, "line")
            ));
        }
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
        if let Some(w) = rewires(&all) {
            wrong.push(format!("## {what}: it says {w:?}: {all}"));
        }
    }
    none_wrong(&wrong, DESCRIBED.len());
}
