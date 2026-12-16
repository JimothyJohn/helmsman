//! Round 2 of `skipper-wrong-unit` (the review of 242af031, 2026-11-30):
//! a Skipper deploy writes only on a fresh read of the Skipper's list that
//! answered with the list this deploy compared (R1), keeps a kept point's
//! device line with it (R2), sends exactly the program it checked (R3),
//! and takes a program that does not build as using every held point
//! (R4). Also the Run question's Deploy, which must be the Deploy button's.

use super::*;

/// The body a Skipper answers `GET /api/io_map` with when its list is
/// `list`.
fn list_body(list: &str) -> String {
    let mut v = crate::node_api_tests::view();
    v.io_map = list.into();
    node::io_map(&v).to_string()
}

/// "METHOD /url" of each call the Skipper was sent from `from` on.
fn calls_from(sk: &Skipper, from: usize) -> Vec<String> {
    sk.calls[from..]
        .iter()
        .map(|q| format!("{} {}", q.method, q.url))
        .collect()
}

/// [`step`] with half a second of page time until the Skipper has answered
/// `call` ("METHOD /url"), at most `n` rounds: whether it came.
fn until_call(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, call: &str, n: usize) -> bool {
    for _ in 0..n {
        if writes(sk).iter().any(|w| w == call) {
            return true;
        }
        step(b, jar, sk, h);
        h.wait(0.5);
    }
    writes(sk).iter().any(|w| w == call)
}

// ---- R1. A write goes only on a 2xx read that answers with the list ----

/// How a read of the Skipper's list is answered instead of with its list.
fn bad_answers(other: &str, with_no_answer: bool) -> Vec<(&'static str, u16, String)> {
    let mut v = vec![
        ("404", 404, r#"{"error":"not found"}"#.to_string()),
        ("500", 500, r#"{"error":"internal"}"#.to_string()),
        ("503", 503, r#"{"error":"busy"}"#.to_string()),
        ("a 200 that is not JSON", 200, "<html>busy</html>".to_string()),
        ("a 200 with no list in it", 200, "{}".to_string()),
        ("a 200 with another list", 200, list_body(other)),
    ];
    if with_no_answer {
        v.push(("no answer (status 0)", 0, String::new()));
    }
    v
}

/// One place a fresh read comes before a write: the project's io.map, the
/// call after which reads go wrong (`None`: from Deploy on), the list the
/// "another list" answer carries, and the writes that may not go.
struct ReadBefore {
    what: &'static str,
    map: &'static str,
    after: Option<&'static str>,
    other: String,
    never: &'static [&'static str],
}

/// Each bad answer at `at`: what went wrong, if anything. Expected: none
/// of `never` is sent, the deploy fails and says so.
fn bad_reads_stop(at: &ReadBefore, with_no_answer: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    for (how, status, body) in bad_answers(&at.other, with_no_answer) {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(at.map), &program(at.map));
        sk.bad_reads = Some(BadReads {
            after: at.after.map(Into::into),
            status,
            body,
            times: usize::MAX,
            answered: 0,
        });
        h.bv().projects.deploy();
        settle(&b, &jar, &mut sk, &mut h, 40);
        let wrote = writes(&sk);
        let deploy = h.bv().projects.deploy.clone();
        let read = sk.bad_reads.as_ref().map_or(0, |r| r.answered);
        let row = format!("## {} ({how})", at.what);
        if let Some(after) = at.after
            && !wrote.iter().any(|w| w == after)
        {
            wrong.push(format!(
                "{row}: setup: {after} never went; wrote {wrote:?}, {deploy:?}"
            ));
            continue;
        }
        if let Some(w) = at.never.iter().find(|w| wrote.iter().any(|x| x == *w)) {
            let read = if read == 0 {
                "with no fresh read at all".to_string()
            } else {
                format!("after {read} such read(s)")
            };
            wrong.push(format!("{row}: {w} went {read}; wrote {wrote:?}, {deploy:?}"));
            continue;
        }
        match &deploy {
            Deploy::Failed(why) if !why.trim().is_empty() && rewires(why).is_none() => {}
            other => wrong.push(format!("{row}: the user is not told: {other:?}")),
        }
    }
    wrong
}

/// The read before the check of a new list.
#[test]
fn a_bad_read_before_the_check_sends_nothing() {
    let at = ReadBefore {
        what: "the read before the check",
        map: PRESS,
        after: None,
        other: moved(BENCH),
        never: &[
            "POST /api/io_map/check",
            "PUT /api/io_map",
            "PUT /api/modules/main",
        ],
    };
    let wrong = bad_reads_stop(&at, true);
    none_wrong(&wrong, 7);
}

/// The read before the save of a checked list.
#[test]
fn a_bad_read_before_the_list_save_saves_nothing_and_sends_no_program() {
    let at = ReadBefore {
        what: "the read before the list save",
        map: PRESS,
        after: Some("POST /api/io_map/check"),
        other: moved(BENCH),
        never: &["PUT /api/io_map", "PUT /api/modules/main"],
    };
    let wrong = bad_reads_stop(&at, true);
    none_wrong(&wrong, 7);
}

/// The read before the program, the Skipper's list as it is (no list to
/// send): no answer is no exception here.
#[test]
fn a_bad_read_before_the_program_on_an_unchanged_list_sends_no_program() {
    let at = ReadBefore {
        what: "the read before the program, the list unchanged",
        map: BENCH,
        after: None,
        other: moved(BENCH),
        never: &["PUT /api/modules/main"],
    };
    let wrong = bad_reads_stop(&at, true);
    none_wrong(&wrong, 7);
}

/// The read before the program after this deploy saved its list: every
/// answer but "no answer" (the Skipper restarting, below) stops it.
#[test]
fn a_bad_read_after_this_deploys_save_sends_no_program() {
    let at = ReadBefore {
        what: "the read before the program, after the list was saved",
        map: PRESS,
        after: Some("PUT /api/io_map"),
        other: moved(&format!("{BENCH}{PRESS}")),
        never: &["PUT /api/modules/main"],
    };
    let wrong = bad_reads_stop(&at, false);
    none_wrong(&wrong, 6);
}

/// The one retry: right after this deploy's own list save the Skipper is
/// restarting and does not answer. Read again, and the program goes once a
/// read answers with the list saved.
#[test]
fn a_skipper_restarting_on_this_deploys_list_is_read_again_and_the_program_goes() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(PRESS), &program(PRESS));
    let times = 2;
    sk.bad_reads = Some(BadReads {
        after: Some("PUT /api/io_map".into()),
        status: 0,
        body: String::new(),
        times,
        answered: 0,
    });
    h.bv().projects.deploy();
    settle(&b, &jar, &mut sk, &mut h, 60);
    let all = calls_from(&sk, 0);
    let deploy = h.bv().projects.deploy.clone();
    assert!(
        matches!(deploy, Deploy::Done(_)),
        "not deployed: {deploy:?}; calls {all:?}"
    );
    let saved = all
        .iter()
        .position(|c| c == "PUT /api/io_map")
        .expect("the list was saved");
    let program = all
        .iter()
        .position(|c| c == "PUT /api/modules/main")
        .expect("the program went");
    let reads = all[saved..program]
        .iter()
        .filter(|c| *c == "GET /api/io_map")
        .count();
    assert!(
        reads > times,
        "the program went on a read that did not answer: {reads} read(s) of the list between the save and the program, {times} unanswered; calls {all:?}"
    );
    assert_eq!(sk.view.io_map, format!("{BENCH}{PRESS}"));
}

/// A second deploy compares for itself: its comparison is of the list the
/// Skipper has after the first deploy, and a read that answers with the
/// list the FIRST deploy compared stops it.
#[test]
fn a_second_deploy_never_goes_on_the_first_deploys_comparison() {
    let b = Bench::new();
    let jar = Jar::default();
    let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(PRESS), &program(PRESS));
    press_deploy(&b, &jar, &mut sk, &mut h, false);
    let first = h.bv().projects.deploy.clone();
    assert!(
        matches!(first, Deploy::Done(_)),
        "setup: the first deploy: {first:?}"
    );
    let now = format!("{BENCH}{PRESS}");
    assert_eq!(sk.view.io_map, now, "setup: the Skipper has the list sent");
    // The page reads the Skipper's list as it is now.
    let mut read = false;
    for _ in 0..40 {
        if h.bv().projects.node_map.as_deref() == Some(now.as_str()) {
            read = true;
            break;
        }
        step(&b, &jar, &mut sk, &mut h);
        h.wait(0.5);
    }
    assert!(
        read,
        "setup: the page read the list the first deploy left: {:?}",
        h.bv().projects.node_map
    );
    let from = writes(&sk).len();
    h.bv().projects.deploy();
    // Another screen puts back the list the first deploy compared.
    sk.view.io_map = BENCH.into();
    settle(&b, &jar, &mut sk, &mut h, 40);
    let wrote = writes(&sk)[from..].to_vec();
    let deploy = h.bv().projects.deploy.clone();
    assert!(
        !wrote.iter().any(|w| w == "PUT /api/modules/main") && matches!(deploy, Deploy::Failed(_)),
        "the second deploy went on a list it did not compare: wrote {wrote:?}, {deploy:?}"
    );
}

// ---- R2. A kept point keeps its device line ----

/// What a deploy did: its state, its writes, io.map on the page and on the
/// box after it, and the Skipper's list after it.
struct Went {
    deploy: Deploy,
    wrote: Vec<String>,
    page: String,
    on_box: String,
    list: String,
}

fn deploy_once(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness) -> Went {
    let from = writes(sk).len();
    press_deploy(b, jar, sk, h, false);
    Went {
        deploy: h.bv().projects.deploy.clone(),
        wrote: writes(sk)[from..].to_vec(),
        page: text_of(&h.bv().projects, "io.map"),
        on_box: box_map(b, "first_time").as_str().unwrap_or_default().to_string(),
        list: sk.view.io_map.clone(),
    }
}

/// A device line's words after its name, spaces made one.
fn after_name(line: &str) -> String {
    line.split_whitespace().skip(2).collect::<Vec<_>>().join(" ")
}

/// What a second deploy of the same project wrote, if it was not what it
/// had to: the Skipper already has the list the first one sent (under the
/// project's names, contract C), and a list is saved only when it differs
/// from the Skipper's, so the second sends the program the first sent and
/// nothing of the list.
fn not_as_the_first(first: &Went, second: &Went) -> Option<String> {
    let program: Vec<String> = first
        .wrote
        .iter()
        .filter(|w| w.starts_with("PUT /api/modules/"))
        .cloned()
        .collect();
    if !matches!(second.deploy, Deploy::Done(_)) {
        return Some(format!("not deployed: {:?}", second.deploy));
    }
    if second.wrote != program {
        return Some(format!(
            "wrote {:?}, not only the program {program:?}",
            second.wrote
        ));
    }
    if second.on_box != first.on_box || second.page != first.page {
        return Some(format!("io.map {:?}, first {:?}", second.on_box, first.on_box));
    }
    if second.list != first.list {
        return Some(format!(
            "the Skipper's list {:?}, first {:?}",
            second.list, first.list
        ));
    }
    None
}

/// What is wrong with `saved` as the project's io.map that still has
/// `point` on `device` (the whole line, as the project had it).
fn not_loading(saved: &str, device: &str, point: &str) -> Option<String> {
    if let Err(e) = helmsman_io::text::parse(saved) {
        return Some(format!("a box does not load it: {e:?}"));
    }
    if !has_line(saved, point) {
        return Some(format!("its point line {point:?} is gone"));
    }
    let name = device.split_whitespace().nth(1).unwrap_or_default();
    let named: Vec<&str> = saved
        .lines()
        .filter(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            w.first() == Some(&"device") && w.get(1).is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .collect();
    match named.as_slice() {
        [] => Some(format!(
            "no device {name} in it: {point:?} is on a device declared nowhere"
        )),
        [one] if after_name(one) == after_name(device) => None,
        [one] => Some(format!(
            "{name} is now {one:?}, not {device:?}: its point is looked up on another device"
        )),
        many => Some(format!("{name} is declared {} times: {many:?}", many.len())),
    }
}

/// The program uses only `valve`; the project has a point on the
/// Skipper's unit, on a channel with no Skipper point, under a device name
/// of its own. Deployed, the saved io.map loads and has that point on that
/// device; deployed again, it ends as the first did. Where the Skipper has a
/// device of that name elsewhere, it may also be refused, sending nothing.
#[test]
fn a_kept_point_keeps_its_device_line_and_a_second_deploy_goes_as_the_first() {
    let device = "device line modbus-tcp 192.168.33.60:502 unit=1";
    let point = "in  seen bool line di:6";
    let map = format!("{device}\n{point}\n");
    let main = "PROGRAM main\nVAR_OUTPUT\n  valve : BOOL;\nEND_VAR\nvalve := TRUE;\nEND_PROGRAM\n";
    let elsewhere = format!("{U1}device line modbus-tcp 192.168.33.70 unit=1\nin  gate bool line di:0\n");
    let mut wrong = Vec::new();
    for (what, node, may_refuse) in [
        ("the Skipper's unit 1", U1.to_string(), false),
        (
            "the Skipper has its own device named line, elsewhere",
            elsewhere,
            true,
        ),
    ] {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, &node, Some(&map), main);
        let first = deploy_once(&b, &jar, &mut sk, &mut h);
        if may_refuse && matches!(first.deploy, Deploy::Failed(_)) {
            if !first.wrote.is_empty() || first.page != map || first.on_box != map || first.list != node {
                wrong.push(format!(
                    "## {what}: refused, but wrote {:?}, io.map on the page {:?}, on the box {:?}",
                    first.wrote, first.page, first.on_box
                ));
            }
            continue;
        }
        if !matches!(first.deploy, Deploy::Done(_)) {
            wrong.push(format!("## {what}: not deployed: {:?}", first.deploy));
            continue;
        }
        if first.page != first.on_box {
            wrong.push(format!(
                "## {what}: io.map on the page {:?} is not the box's {:?}",
                first.page, first.on_box
            ));
        }
        if let Some(e) = not_loading(&first.on_box, device, point) {
            wrong.push(format!("## {what}: the io.map saved: {e}:\n{}", first.on_box));
            continue;
        }
        if !device_lines_named(&first.list, "line") || device_lines_named(&first.list, "rio") {
            wrong.push(format!(
                "## {what}: the Skipper's list is not under the project's device name line: {:?}",
                first.list
            ));
        }
        let second = deploy_once(&b, &jar, &mut sk, &mut h);
        if let Some(e) = not_as_the_first(&first, &second) {
            wrong.push(format!("## {what}: deployed again: {e}"));
        }
    }
    none_wrong(&wrong, 2);
}

/// The same for a point by the E1213's profile and one on the drive: the
/// device line stays as the project wrote it.
#[test]
fn a_kept_point_by_profile_or_on_the_drive_keeps_its_device_line() {
    let rows = [
        (
            "device IO device:moxa-iologik-e1213 192.168.33.60",
            "out horn bool IO ch:DO-03",
            "PROGRAM main\nVAR_OUTPUT\n  enable : DINT;\nEND_VAR\nenable := 1;\nEND_PROGRAM\n",
        ),
        (
            "device motor enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20",
            "out brake bool motor out:0.3",
            "PROGRAM main\nVAR_OUTPUT\n  enable : DINT;\nEND_VAR\nenable := 1;\nEND_PROGRAM\n",
        ),
    ];
    let mut wrong = Vec::new();
    for (device, point, main) in rows {
        let map = format!("{device}\n{point}\n");
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(&map), main);
        let first = deploy_once(&b, &jar, &mut sk, &mut h);
        if !matches!(first.deploy, Deploy::Done(_)) {
            wrong.push(format!("## {point}: not deployed: {:?}", first.deploy));
            continue;
        }
        if let Some(e) = not_loading(&first.on_box, device, point) {
            wrong.push(format!("## {point}: the io.map saved: {e}:\n{}", first.on_box));
            continue;
        }
        if first.on_box != map {
            wrong.push(format!(
                "## {point}: io.map is not the project's lines: {:?}",
                first.on_box
            ));
        }
        let second = deploy_once(&b, &jar, &mut sk, &mut h);
        if let Some(e) = not_as_the_first(&first, &second) {
            wrong.push(format!("## {point}: deployed again: {e}"));
        }
    }
    none_wrong(&wrong, 2);
}

// ---- R3. The program sent is the program checked ----

/// PRESS with a point on the drive the program does not use (held).
const HELD: &str = "device press modbus-tcp 192.168.33.70 unit=1\nout clamp bool press coil:0\nin  part bool press di:0\ndevice drive enip-io 192.168.33.1 config=1 o2t=112:36 t2o=100:16 rpi_ms=20\nout brake bool drive out:0.3\n";

/// When the program changes: right after Deploy, once the Skipper has the
/// check of the list (during the device check), once it has saved the
/// list (before the program).
const MOMENTS: [Option<&str>; 3] = [None, Some("POST /api/io_map/check"), Some("PUT /api/io_map")];

/// What is wrong, if anything, with the program the Skipper was sent after
/// the program changed to one with `marker` in it: it may be the program
/// checked, `checked`, or nothing.
fn unchecked_sent(sk: &Skipper, checked: &str, marker: &str) -> Option<String> {
    let bodies = written(sk);
    if bodies.contains(marker) {
        return Some(format!(
            "the Skipper was sent the changed program ({marker:?} in a write)"
        ));
    }
    if sk.deploys() > 0 {
        let runs = sk
            .view
            .module
            .as_ref()
            .map(|m| m.source.clone())
            .unwrap_or_default();
        if runs.trim() != checked.trim() {
            return Some(format!(
                "the Skipper runs a program that is not the one checked:\n{runs}"
            ));
        }
    }
    None
}

/// An edit in the editor while the deploy is under way: the edited program
/// is never sent. Either the checked program goes, or the deploy stops
/// (which of the two is not pinned).
#[test]
fn an_edit_during_a_skipper_deploy_is_never_sent_unchecked() {
    let edits: [(&str, &str, String, &str); 2] = [
        (
            "a located output",
            PRESS,
            program(PRESS).replace("END_PROGRAM", "%QX0.0 := TRUE;\nEND_PROGRAM"),
            "%QX0.0",
        ),
        ("the held point used", HELD, program(HELD), "brake"),
    ];
    let mut wrong = Vec::new();
    for (what, map, edited, marker) in &edits {
        let main = program(PRESS);
        assert!(
            !main.contains(marker),
            "setup: the program checked has no {marker}"
        );
        for at in MOMENTS {
            let row = format!(
                "## {what}, edited {}",
                at.map_or("right after Deploy".into(), |c| format!("after {c}"))
            );
            let b = Bench::new();
            let jar = Jar::default();
            let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(map), &main);
            h.bv().projects.deploy();
            if let Some(call) = at
                && !until_call(&b, &jar, &mut sk, &mut h, call, 40)
            {
                wrong.push(format!(
                    "{row}: setup: {call} never went: {:?}",
                    h.bv().projects.deploy
                ));
                continue;
            }
            h.bv()
                .projects
                .open
                .as_mut()
                .unwrap()
                .bufs
                .get_mut("main.st")
                .unwrap()
                .text
                .clone_from(edited);
            settle(&b, &jar, &mut sk, &mut h, 40);
            if let Some(e) = unchecked_sent(&sk, &main, marker) {
                wrong.push(format!(
                    "{row}: {e}; {:?}, wrote {:?}",
                    h.bv().projects.deploy,
                    writes(&sk)
                ));
            }
        }
    }
    none_wrong(&wrong, edits.len() * MOMENTS.len());
}

/// LAMP's project at a host of its own, `jog` with a line of its own.
const LAMP_MAP: &str = "device press modbus-tcp 192.168.33.70 unit=1\nout lamp bool press coil:0\nin  start bool press di:0\nin  jog bool press di:1\n";

/// "hold the lamp off while jog is on" sent and answered on `h`'s page;
/// the change is held for Apply.
fn describe_held(h: &mut Harness) {
    use crate::box_agent::Incoming;
    use crate::instruct_tests::LAMP;
    use serde_json::json;
    let ctx = h.ctx.clone();
    let v = h.bv();
    v.instruct.draft = "hold the lamp off while jog is on".into();
    v.send_instruction(&ctx);
    assert_eq!(v.chat_sent.len(), 1, "setup: asked: {:?}", v.instruct.outcome);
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
}

/// A Describe change held, Deploy pressed, then Apply right after it,
/// during the device check, or between the list save and the program: the
/// applied program is never sent unchecked.
#[test]
fn a_describe_apply_during_a_skipper_deploy_is_never_sent_unchecked() {
    use crate::instruct_tests::LAMP;
    let mut wrong = Vec::new();
    for at in MOMENTS {
        let row = format!(
            "## Apply {}",
            at.map_or("right after Deploy".into(), |c| format!("after {c}"))
        );
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, BENCH, Some(LAMP_MAP), LAMP);
        for _ in 0..10 {
            step(&b, &jar, &mut sk, &mut h);
        }
        describe_held(&mut h);
        settle(&b, &jar, &mut sk, &mut h, 4);
        assert!(
            h.bv().instruct.pending.is_some(),
            "setup: the change is held for Apply: {:?}",
            h.bv().instruct.outcome
        );
        h.bv().projects.deploy();
        if let Some(call) = at
            && !until_call(&b, &jar, &mut sk, &mut h, call, 40)
        {
            wrong.push(format!(
                "{row}: setup: {call} never went: {:?}",
                h.bv().projects.deploy
            ));
            continue;
        }
        apply_by_tick_on_box(h.bv());
        settle(&b, &jar, &mut sk, &mut h, 40);
        let buf = text_of(&h.bv().projects, "main.st");
        assert!(
            buf.contains("NOT jog"),
            "{row}: setup: Apply changed the program: {buf}"
        );
        if let Some(e) = unchecked_sent(&sk, LAMP, "NOT jog") {
            wrong.push(format!(
                "{row}: {e}; {:?}, wrote {:?}",
                h.bv().projects.deploy,
                writes(&sk)
            ));
        }
    }
    none_wrong(&wrong, MOMENTS.len());
}

// ---- R4. A program that does not build uses every held point ----

/// The held point is refused as if the program used it: nothing sent or
/// written, and the refusal names it, its device and channel, and says to
/// add it to the Skipper's I/O list first, which restarts it.
#[test]
fn a_program_that_does_not_build_is_refused_for_every_held_point() {
    let rows: [(&str, &str, &str, &[&str]); 2] = [
        (
            U1,
            "device rio modbus-tcp 192.168.33.60 unit=1\nout extra bool rio coil:5\n",
            "PROGRAM main\nVAR_OUTPUT\n  extra : BOOL;\nEND_VAR\nextra := ;\nEND_PROGRAM\n",
            &["extra", "rio", "coil:5", "i/o list", "restart"],
        ),
        (
            BENCH,
            HELD,
            "PROGRAM main\nVAR_OUTPUT\n  clamp : BOOL;\nEND_VAR\nclamp := ;\nEND_PROGRAM\n",
            &["brake", "drive", "out:0.3", "i/o list", "restart"],
        ),
    ];
    let mut wrong = Vec::new();
    for (node, map, main, words) in rows {
        let b = Bench::new();
        let jar = Jar::default();
        let (mut h, mut sk) = checking_page(&b, &jar, node, Some(map), main);
        press_deploy(&b, &jar, &mut sk, &mut h, false);
        let case: Case = (words[0], node, map, words, false);
        if let Some(e) = not_refused(&b, &mut h, &sk, &case) {
            wrong.push(format!("## {}: {e}", words[0]));
        }
    }
    none_wrong(&wrong, 2);
}

// ---- The Run question's Deploy is the Deploy button's ----

/// Press Deploy one way from a page as it starts (nothing has pressed
/// Deploy yet, so the page has not chosen where a deploy goes): the Run
/// question's Deploy (`question`), or the Code header's arrow; then Deploy
/// on the sheet when it offers it.
fn deploy_from_start(b: &Bench, jar: &Jar, sk: &mut Skipper, h: &mut Harness, question: bool) {
    h.bv().projects.to_node = false;
    steps(b, jar, sk, h, 3);
    if question {
        press_run(b, jar, sk, h);
        assert!(asking(h), "setup: Run asks");
        h.press(ASK_DEPLOY);
    } else {
        h.app.chrome.show_code();
        h.wait(0.3);
        h.press("code deploy");
    }
    settle(b, jar, sk, h, 4);
    if h.app.chrome.rect("deploy sheet deploy").is_some() {
        h.press("deploy sheet deploy");
    }
    settle(b, jar, sk, h, 40);
}

/// Pre-existing (review of 242af031): Run on a program the Skipper does
/// not run asks, and Deploy on that question opens the deploy sheet. From
/// a page that has not deployed yet, that sheet's Deploy must go to the
/// Skipper through every Skipper check, as the Code header's does: a
/// project that deploys goes to the Skipper, one with another device's
/// point is refused with nothing sent. The Code header's path is run
/// beside it from the same start.
#[test]
fn deploy_on_the_run_question_goes_to_the_skipper_as_the_deploy_button_does() {
    let mut wrong = Vec::new();
    for question in [false, true] {
        let way = if question {
            "the Run question"
        } else {
            "the Code header"
        };
        // A project that deploys: its list checked, saved, then the program.
        let b = Bench::new();
        let jar = Jar::default();
        let mut sk = Skipper::new(Some(("main", OLD, State::Stopped)), BENCH);
        sk.checks = true;
        let main = program(PRESS);
        let files = [("main.st", main.as_str()), ("io.map", PRESS), (E1213_FILE, E1213)];
        let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&files));
        deploy_from_start(&b, &jar, &mut sk, &mut h, question);
        let deploy = h.bv().projects.deploy.clone();
        let runs = sk.view.module.as_ref().is_some_and(|m| m.source == main);
        if !matches!(deploy, Deploy::Done(_)) || !runs || sk.view.io_map != format!("{BENCH}{PRESS}") {
            wrong.push(format!(
                "## {way}, a project that deploys: {deploy:?}; the Skipper was sent {:?} and runs the project: {runs}",
                writes(&sk)
            ));
        }
        // Another device's point: refused, nothing sent.
        for case in &CASES[..2] {
            let b = Bench::new();
            let jar = Jar::default();
            let mut sk = Skipper::new(Some(("main", OLD, State::Stopped)), case.1);
            let main = program(case.2);
            let files = [
                ("main.st", main.as_str()),
                ("io.map", case.2),
                (E1213_FILE, E1213),
            ];
            let mut h = skipper_page(&b, &jar, &mut sk, &Made::With(&files));
            deploy_from_start(&b, &jar, &mut sk, &mut h, question);
            if let Some(e) = not_refused(&b, &mut h, &sk, case) {
                wrong.push(format!("## {way}, {}: {e}", case.0));
            }
        }
    }
    none_wrong(&wrong, 6);
}
