//! Deploys: what runs after one, and what the next boot runs.

use std::time::Instant;

use helmsman_nodecore::{iomap, program as slot};
use serde_json::{Value, json};

use crate::fixtures::{BROKEN, MAP, MAP_SIM, OTHER, PRESS, padded, padded_map, with_memory, with_output};
use crate::harness::{Start, TOKEN, find, request, try_raw, wait, when};

/// server.rs:260-290 and node.rs:541-569: the program replaces the one
/// before, under its own name, runs, and is written to flash as it was
/// sent. Either body is taken (router.rs:630-646).
#[test]
fn an_accepted_deploy_replaces_the_program_and_is_kept_byte_for_byte() {
    for as_json in [false, true] {
        let sim = Start::with(MAP, ("press", PRESS)).start();
        let r = if as_json {
            sim.ask(
                "PUT",
                "/api/modules/other-2",
                Some(TOKEN),
                Some("application/json"),
                &json!({ "source": OTHER }).to_string(),
            )
        } else {
            sim.deploy("other-2", OTHER)
        };
        assert_eq!(
            r.expect(201),
            json!({ "module": "other-2", "status": { "state": "running" }, "bytes": OTHER.len() })
        );
        for boot in 1..=2 {
            let modules = sim.get("/api/modules");
            assert_eq!(modules.as_array().map(Vec::len), Some(1), "{modules}");
            assert_eq!(find(&modules, "other-2")["status"]["state"], "running");
            assert_eq!(sim.source("other-2"), OTHER, "boot {boot}");
            assert_eq!(sim.ask("GET", "/api/modules/press", None, None, "").status, 404);
            assert_eq!(sim.state()["module"], "other-2");
            assert_eq!(sim.map_text(), MAP, "the map rides along (flash.rs:217-221)");
            sim.wait_signal("mark", true);
            if boot == 1 {
                assert_eq!(sim.boots(), 1, "a deploy does not restart the node");
                sim.power_cycle();
            }
        }
    }
}

/// node.rs:552 and 557-562: an accepted deploy clears `stopped` and the
/// counts.
///
/// UNSAFE, as the firmware: a deploy to a stopped program starts it.
#[test]
fn a_deploy_to_a_stopped_program_starts_the_new_one_from_scan_zero() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.wait_scans(300);
    sim.control("press", "stop").expect(200);
    let before = sim.scans();
    let sent = Instant::now();
    sim.deploy("press", OTHER).expect(201);
    assert_eq!(sim.state()["run"], "running");
    let after = sim.scans();
    // Not a speed limit: scans are 10 ms apart, so a count that went on
    // from `before` is told from one that has had time to reach it.
    assert!(
        after < before || sent.elapsed().as_millis() / 10 >= u128::from(before),
        "{before} scans before the deploy, {after} after it"
    );
    sim.wait_signal("mark", true);
    sim.power_cycle();
    assert_eq!(sim.source("press"), OTHER);
}

/// node.rs:570-597: a source that does not compile is refused with the
/// checker's lines (router.rs:678-683), the program before runs on and
/// flash is not written (server.rs:272-277).
///
/// UNSAFE, as the firmware: the program before was dropped to make room
/// (node.rs:545) and is compiled again, so it starts from its initial
/// values. A typo in a deploy restarts the running machine's program in
/// the middle of its cycle.
#[test]
fn a_refused_deploy_keeps_the_program_but_starts_it_again() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("go", false);
    sim.wait_signal("lamp", false);
    assert_eq!(sim.signal("latched")["value"], true);
    let scans = sim.scans();

    let j = sim.deploy("newer", BROKEN).expect(422);
    assert_eq!(j["error"], "the program does not compile");
    let errors = j["errors"]
        .as_array()
        .unwrap_or_else(|| panic!("no list of errors: {j}"));
    assert!(
        errors.iter().any(|e| e
            .as_str()
            .is_some_and(|e| e.to_lowercase().contains("nothing_here"))),
        "the checker's own words: {j}"
    );

    sim.wait_signal("latched", false);
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("press"), &json!("running")),
        "{s}"
    );
    assert_eq!(sim.source("press"), PRESS);
    assert!(sim.scans() >= scans, "the scan count goes on");
    sim.wait_scans(10);
    // What the sim inputs were set to is the node's, not the program's.
    sim.set("go", true);
    sim.wait_signal("lamp", true);
    assert_eq!(sim.boots(), 1);

    sim.power_cycle();
    assert_eq!(sim.source("press"), PRESS, "nothing of it reached flash");
    assert_eq!(sim.state()["run"], "running");
}

/// node.rs:570-592 does not touch `stopped` or the state: a program that
/// was stopped stays stopped through a refused deploy, its outputs at
/// zero, and a run then starts it from its initial values.
#[test]
fn a_refused_deploy_to_a_stopped_program_leaves_it_stopped() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.control("press", "stop").expect(200);
    let scans = sim.scans();
    sim.deploy("press", BROKEN).expect(422);
    for e in sim.events().take(5) {
        let m = find(&e["modules"], "press");
        assert_eq!(m["status"]["state"], "stopped");
        assert_eq!(m["stats"]["scans"], scans);
    }
    assert_eq!(sim.state()["run"], "stopped");
    assert_eq!(sim.output("lamp"), false);
    assert_eq!(sim.source("press"), PRESS);

    sim.set("go", false);
    sim.control("press", "run").expect(200);
    sim.wait_signal("latched", false);
}

/// node.rs:576-592: nothing ran before, so nothing is put back.
#[test]
fn a_refused_deploy_to_a_node_with_no_program_leaves_it_with_none() {
    let sim = Start {
        token: Some(TOKEN),
        map: Some(MAP),
        ..Start::default()
    }
    .start();
    sim.deploy("press", BROKEN).expect(422);
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.state()["run"], "none");
    sim.power_cycle();
    assert_eq!(sim.state()["run"], "none");
}

/// node.rs:570-597 and 697-700: a refused deploy leaves a fault standing,
/// and the program does not run.
#[test]
fn a_refused_deploy_to_a_faulted_program_leaves_the_fault() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("trip", true);
    sim.wait_run("faulted");
    sim.set("trip", false);
    let scans = sim.scans();
    sim.deploy("press", BROKEN).expect(422);
    for e in sim.events().take(3) {
        let m = find(&e["modules"], "press");
        assert_eq!(m["status"]["state"], "faulted", "{m}");
        assert_eq!(m["stats"]["scans"], scans);
    }
}

/// node.rs:541-569 never clears the output image (only a stop and a
/// restart do, node.rs:603 and 612), and every scan sends the whole image
/// (node.rs:654 and 679).
///
/// UNSAFE, as the firmware: an output the old program had on and the new
/// one does not have stays on, with nothing to turn it off but a stop.
#[test]
fn an_output_the_new_program_does_not_have_stays_on_until_a_stop() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    sim.deploy("other", OTHER).expect(201);
    sim.wait_signal("mark", true);
    sim.wait_scans(30);
    assert_eq!(sim.output("lamp"), true, "driven by no program");
    assert_eq!(sim.signal("lamp")["value"], true);
    // Through an explicit off and back: still the old program's value.
    sim.set("go", false);
    sim.wait_scans(30);
    assert_eq!(sim.output("lamp"), true);
    sim.control("other", "stop").expect(200);
    assert_eq!(sim.output("lamp"), false);
    sim.control("other", "run").expect(200);
    sim.wait_scans(30);
    assert_eq!(sim.output("lamp"), false);
}

/// node.rs:673-677 zeroes what is sent on a fault, and not the output
/// image it is made from.
///
/// UNSAFE, as the firmware: after a fault has turned an output off, a
/// deploy of a program that does not have that output turns it back on.
#[test]
fn a_deploy_after_a_fault_turns_an_output_back_on_that_no_program_drives() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    sim.set("trip", true);
    sim.wait_run("faulted");
    assert_eq!(sim.output("lamp"), false);
    sim.set("go", false);
    sim.deploy("other", OTHER).expect(201);
    sim.wait_output("lamp", true);
    sim.wait_scans(30);
    assert_eq!(sim.output("lamp"), true);
}

/// flash.rs:238-241 and server.rs:286-289: a program that does not fit its
/// slot beside the map runs, is answered 202 with `kept: false`, and is
/// gone at the next boot.
#[test]
fn a_program_too_big_for_its_slot_runs_until_the_next_boot() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let room = slot::MAX_SOURCE - MAP.len();
    // The last size that fits is kept...
    let fits = padded(OTHER, room);
    assert_eq!(sim.deploy("fits", &fits).status, 201);
    // ... and one byte more is not.
    let big = padded(OTHER, room + 1);
    let j = sim.deploy("big", &big).expect(202);
    assert_eq!(
        j,
        json!({
            "module": "big",
            "status": { "state": "running" },
            "kept": false,
            "why": "the program does not fit its flash slot",
        })
    );
    assert_eq!(sim.source("big"), big);
    sim.wait_scans(10);
    sim.power_cycle();
    assert_eq!(sim.source("fits"), fits);
    assert_eq!(sim.state()["module"], "fits");
}

/// node.rs:77-81: 192 bytes each way and 64 of memory.
#[test]
fn a_program_is_compiled_for_the_nodes_image() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for (src, status) in [
        (with_memory(63), 201),
        (with_memory(64), 422),
        (with_output(iomap::IMAGE_BYTES - 1), 201),
        (with_output(iomap::IMAGE_BYTES), 422),
    ] {
        let r = sim.deploy("sized", &src);
        assert_eq!(r.status, status, "{src}{}", r.text());
    }
}

/// router.rs:626-664: refused before anything happens to the program.
#[test]
fn a_deploy_that_is_not_a_program_at_all_changes_nothing() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("go", false);
    sim.wait_signal("lamp", false);
    let put = |path: &str, ctype: &str, body: &[u8]| {
        try_raw(sim.api, &request("PUT", path, Some(TOKEN), Some(ctype), body)).map(|r| r.status)
    };
    let long = format!("/api/modules/{}", "n".repeat(33));
    for (path, ctype, body) in [
        ("/api/modules/press", "text/plain", b"" as &[u8]),
        ("/api/modules/press", "text/plain", b" \r\n\t"),
        ("/api/modules/press", "text/plain", b"PROGRAM \xff\xfe"),
        ("/api/modules/press", "application/json", b"{\"source\": "),
        ("/api/modules/press", "application/json", b"{\"source\": 7}"),
        ("/api/modules/press", "application/json", b"[]"),
        ("/api/modules/pr%65ss", "text/plain", PRESS.as_bytes()),
        ("/api/modules/a.b", "text/plain", PRESS.as_bytes()),
        (&long, "text/plain", PRESS.as_bytes()),
    ] {
        assert_eq!(put(path, ctype, body), Some(400), "{path} {ctype}");
    }
    sim.wait_scans(20);
    assert_eq!(
        sim.signal("latched")["value"],
        true,
        "the program never left off running"
    );
    assert_eq!(sim.source("press"), PRESS);
}

/// server.rs:206-218: the sim values and the clock are the node's, so a
/// deploy leaves them.
#[test]
fn a_deploy_leaves_the_sim_values_and_the_clock() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("setpt", 41);
    let r = sim.ask(
        "PUT",
        "/api/time",
        Some(TOKEN),
        Some("application/json"),
        r#"{"unix_ms":1800000000000}"#,
    );
    assert_eq!(r.expect(200)["unix_ms"], 1_800_000_000_000_u64);
    sim.deploy("press", PRESS).expect(201);
    sim.wait_signal("echo", 41);
    let now = sim.get("/api/node")["unix_ms"].as_u64();
    assert!(now.is_some_and(|ms| ms >= 1_800_000_000_000), "{now:?}");
}

/// server.rs:260-276: one slot holds what a request asks of the scan loop
/// and one holds its outcome, so of two deploys at once one may be told
/// "the scan loop reported nothing" (500). Whatever each is told, one of
/// them is accepted, a program is never a mix of the two, and flash holds
/// one of them whole.
///
/// What the firmware does not promise, and this does not ask: that the
/// deploy that was told 201 is the one that runs, or that the one that
/// runs is the one on flash.
#[test]
fn two_deploys_at_once_never_make_a_mix_of_the_two() {
    let a = padded(PRESS, 4000);
    let b = padded(OTHER, 4000);
    let sim = Start::with(MAP_SIM, ("first", PRESS)).start();
    for round in 0..8 {
        let start = std::sync::Barrier::new(2);
        let replies = std::thread::scope(|s| {
            let go = |name: &'static str, source: &str| {
                let raw = request(
                    "PUT",
                    &format!("/api/modules/{name}"),
                    Some(TOKEN),
                    Some("text/plain"),
                    source.as_bytes(),
                );
                let (start, api) = (&start, sim.api);
                s.spawn(move || {
                    start.wait();
                    try_raw(api, &raw)
                })
            };
            let threads = [go("a", &a), go("b", &b)];
            threads.map(|t| t.join().unwrap())
        });
        for r in replies.iter().flatten() {
            match r.status {
                201 => {}
                500 => assert_eq!(r.json()["error"], "the scan loop reported nothing"),
                503 => assert_eq!(
                    r.json()["error"],
                    "the scan loop did not take the program in time"
                ),
                _ => panic!("round {round}: {} {}", r.status, r.text()),
            }
        }
        assert!(
            replies.iter().flatten().any(|r| r.status == 201),
            "round {round}: neither was accepted: {replies:?}"
        );
        assert!(
            replies.iter().all(Option::is_some),
            "round {round}: two requests are within the node's four connections: {replies:?}"
        );
        let whole = |sim: &crate::harness::Sim, when: &str| {
            let s = sim.wait_run("running");
            match s["module"].as_str() {
                Some("a") => assert_eq!(sim.source("a"), a, "round {round}, {when}"),
                Some("b") => assert_eq!(sim.source("b"), b, "round {round}, {when}"),
                _ => panic!("round {round}, {when}: {s}"),
            }
        };
        whole(&sim, "running");
        if round == 7 {
            sim.power_cycle();
            whole(&sim, "from flash");
        }
    }
}

/// The map beside the program counts against its slot (flash.rs:217-221),
/// and a deploy that no longer fits leaves both as they were there.
#[test]
fn a_deploy_that_does_not_fit_beside_a_long_map_leaves_both_on_flash() {
    let map = padded_map(MAP, 3500);
    let sim = Start::with(&map, ("press", PRESS)).start();
    assert_eq!(sim.deploy("big", &padded(OTHER, 5000)).status, 202);
    sim.power_cycle();
    assert_eq!(sim.map_text(), map);
    assert_eq!(sim.source("press"), PRESS);
    wait("the program to run", || {
        let s: Value = sim.state();
        when(s["run"] == "running", s)
    });
}
