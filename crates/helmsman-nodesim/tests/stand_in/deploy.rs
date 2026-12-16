//! Deploys: what runs after one, and what the next boot runs.

use std::time::Instant;

use helmsman_nodecore::{iomap, program as slot};
use serde_json::{Value, json};

use crate::fixtures::{
    BROKEN, LIT, MAP, MAP_SIM, OTHER, PRESS, padded, padded_map, with_memory, with_output,
};
use crate::harness::{Start, TOKEN, find, request, try_raw};

/// Round 3. server.rs:384-416 and node.rs:910-998: the program replaces
/// the one before, under its own name, runs, and is written to flash as it
/// was sent. Either body is taken (router.rs `PUT /api/modules/{name}`).
/// The next boot loads it, stopped (node.rs:14-16); Run starts it.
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
            let want = if boot == 1 { "running" } else { "stopped" };
            assert_eq!(find(&modules, "other-2")["status"]["state"], want, "boot {boot}");
            assert_eq!(sim.source("other-2"), OTHER, "boot {boot}");
            assert_eq!(sim.ask("GET", "/api/modules/press", None, None, "").status, 404);
            assert_eq!(sim.state()["module"], "other-2");
            assert_eq!(sim.map_text(), MAP, "the map rides along in the record");
            if boot == 2 {
                // Its record says running (sequence.rs `Phase::Frame`):
                // a cut while it runs is not a stop on record.
                sim.wait_stopped("unexpected_restart", true);
                sim.run("other-2");
            }
            sim.wait_signal("mark", true);
            if boot == 1 {
                assert_eq!(sim.boots(), 1, "a deploy does not restart the node");
                sim.power_cycle();
            }
        }
    }
}

/// A deploy is a start (sequence.rs `Ask::Deploy`, docs/EDGE.md "A Stop
/// survives any restart"): to a stopped program it runs the new one, its
/// counts from zero, and spends a start. The next boot has it, stopped.
#[test]
fn a_deploy_to_a_stopped_program_starts_the_new_one_from_scan_zero() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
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
    assert_eq!(sim.state()["run"], "stopped");
}

/// Round 3. node.rs:943-998 drops the program before to make room and,
/// when the new one does not compile, loads it again (sequence.rs
/// `job_done`, `Compiled::Refused`: "the program before it goes on as it
/// was"). On a running node that is a start from its beginning, so the
/// refusal says what changed: 422 with the module, its state "running" and
/// the checker's lines (router.rs `deploy_refused_after`; server.rs:458-477).
/// Flash is not written: the next boot has the program before, stopped.
#[test]
fn a_refused_deploy_on_a_running_node_restarts_the_program_and_says_so() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("go", false);
    sim.wait_signal("lamp", false);
    assert_eq!(sim.signal("latched")["value"], true);
    let scans = sim.scans();

    let j = sim.deploy("newer", BROKEN).expect(422);
    assert_eq!(
        (&j["module"], &j["status"]),
        (&json!("press"), &json!({ "state": "running" })),
        "{j}"
    );
    assert_eq!(
        j["error"],
        "the program does not compile, so it was not deployed. The program that was running was started again from its beginning and is running now"
    );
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
    assert_eq!(sim.state()["run"], "stopped");
}

/// Round 3. server.rs:473-474: on a node that was not running, a refusal
/// changed nothing the engineer sees: 422 with the error and the lines
/// only (router.rs `deploy_refused`). The program stays stopped, its
/// outputs at zero, loaded again for the check, so a Run starts it from
/// its initial values.
#[test]
fn a_refused_deploy_to_a_stopped_program_leaves_it_stopped() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.control("press", "stop").expect(200);
    let scans = sim.scans();
    let j = sim.deploy("press", BROKEN).expect(422);
    assert_eq!(j["error"], "the program does not compile", "{j}");
    assert!(j["errors"].is_array(), "{j}");
    assert_eq!(j.get("module"), None, "{j}");
    for e in sim.events().take(5) {
        let m = find(&e["modules"], "press");
        assert_eq!(m["status"]["state"], "stopped");
        assert_eq!(m["stats"]["scans"], scans);
    }
    assert_eq!(sim.state()["run"], "stopped");
    assert_eq!(sim.output("lamp"), false);
    assert_eq!(sim.source("press"), PRESS);
    sim.wait_stopped("asked", true);

    sim.set("go", false);
    sim.control("press", "run").expect(200);
    sim.wait_signal("latched", false);
}

/// node.rs:1006-1018: nothing ran before, so nothing is put back.
#[test]
fn a_refused_deploy_to_a_node_with_no_program_leaves_it_with_none() {
    let sim = Start {
        token: Some(TOKEN),
        map: Some(MAP),
        ..Start::default()
    }
    .start();
    let j = sim.deploy("press", BROKEN).expect(422);
    assert_eq!(j["error"], "the program does not compile", "{j}");
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.state()["run"], "none");
    sim.power_cycle();
    assert_eq!(sim.state()["run"], "none");
}

/// Round 3. A fault is a stop (sequence.rs `fault`: `stop_now(Fault)`),
/// so a refused deploy to a faulted program is the stopped case: 422
/// with the lines only, nothing runs, and what is on flash stays.
#[test]
fn a_refused_deploy_to_a_faulted_program_runs_nothing() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("trip", true);
    sim.wait_run("faulted");
    // A deploy taken before the fault's stop has been written is called
    // off by it (409, "a Stop came first"), as in
    // `a_deploy_after_a_fault_leaves_off_an_output_that_no_program_drives`:
    // wait for the stop to be saved. Without this it failed 2 runs in 4
    // on a loaded machine (2026-12-13).
    sim.wait_stopped("fault", true);
    sim.set("trip", false);
    let scans = sim.scans();
    let j = sim.deploy("press", BROKEN).expect(422);
    assert_eq!(j.get("module"), None, "{j}");
    for e in sim.events().take(3) {
        let m = find(&e["modules"], "press");
        assert_ne!(m["status"]["state"], "running", "{m}");
        assert_eq!(m["stats"]["scans"], scans);
    }
    assert_ne!(sim.state()["run"], "running");
    assert_eq!(sim.stopped()["saved"], true);
    assert_eq!(sim.source("press"), PRESS);
}

/// Round 3. outputs.rs `load`: a program loaded by a deploy starts from a
/// cleared output image, so an output the old program had on and the new
/// one does not have is off from the new program's first scan, and stays
/// off.
#[test]
fn an_output_the_new_program_does_not_have_is_off_after_a_deploy() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    sim.deploy("other", OTHER).expect(201);
    assert_eq!(sim.output("lamp"), false, "at the reply");
    sim.wait_signal("mark", true);
    sim.wait_scans(30);
    assert_eq!(sim.output("lamp"), false, "driven by no program");
    sim.control("other", "stop").expect(200);
    assert_eq!(sim.output("lamp"), false);
}

/// Round 3. The same clear on a deploy after a fault: an output the fault
/// zeroed stays off under a program that does not drive it.
#[test]
fn a_deploy_after_a_fault_leaves_off_an_output_that_no_program_drives() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    sim.set("trip", true);
    sim.wait_run("faulted");
    assert_eq!(sim.output("lamp"), false);
    // A start taken before the fault's stop has begun to be written is
    // cancelled by it (sequence.rs `cancel`: `fault_due`), so wait for it.
    sim.wait_stopped("fault", true);
    sim.set("go", false);
    sim.deploy("other", OTHER).expect(201);
    sim.wait_signal("mark", true);
    sim.wait_scans(30);
    assert_eq!(sim.output("lamp"), false);
    // And the one that does drive it does.
    sim.deploy("lit", LIT).expect(201);
    assert_eq!(sim.output("lamp"), true);
}

/// Round 3. node.rs:943-948 and server.rs:403-406: a program that does
/// not fit its slot beside the list runs, is answered 202 with
/// `kept: false` and the node's reason, and the next boot loads the
/// program before it, stopped (sequence.rs `Phase::Unkept`).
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
            "why": "too big to keep on flash: it runs until the node restarts, then the program before it is loaded, stopped",
        })
    );
    assert_eq!(sim.source("big"), big);
    sim.wait_scans(10);
    sim.power_cycle();
    assert_eq!(sim.source("fits"), fits);
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("fits"), &json!("stopped")),
        "{s}"
    );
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
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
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
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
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

/// Round 3. server.rs:198-215: a request is taken or refused in one lock
/// hold, and a deploy under way refuses another start 503 Busy
/// (sequence.rs `ask`, router.rs `refusal`). Of two deploys at once one is
/// answered 201 and the other 201 (it came after) or 503 with the node's
/// words; the one running is whole, and the next boot loads that same
/// one, stopped.
#[test]
fn two_deploys_at_once_never_make_a_mix_of_the_two() {
    let a = padded(PRESS, 4000);
    let b = padded(OTHER, 4000);
    let sim = Start::with(MAP_SIM, ("first", PRESS)).start();
    // Up to two starts a round, under the 20 a boot (sequence.rs
    // `START_BURST`).
    for round in 0..6 {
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
                503 => assert_eq!(
                    r.json()["error"],
                    "the node is busy with another start, deploy or save; nothing was changed. Try again in a moment"
                ),
                _ => panic!("round {round}: {} {}", r.status, r.text()),
            }
        }
        assert!(
            replies.iter().all(Option::is_some),
            "round {round}: two requests are within the node's four connections: {replies:?}"
        );
        assert!(
            replies.iter().flatten().any(|r| r.status == 201),
            "round {round}: neither was accepted: {replies:?}"
        );
        let whole = |sim: &crate::harness::Sim, run: &str, when: &str| {
            let s = sim.wait_run(run);
            match s["module"].as_str() {
                Some("a") => assert_eq!(sim.source("a"), a, "round {round}, {when}"),
                Some("b") => assert_eq!(sim.source("b"), b, "round {round}, {when}"),
                _ => panic!("round {round}, {when}: {s}"),
            }
            s["module"].clone()
        };
        let running = whole(&sim, "running", "running");
        if round == 5 {
            sim.power_cycle();
            assert_eq!(whole(&sim, "stopped", "from flash"), running, "round {round}");
        }
    }
}

/// The map beside the program counts against its slot (record.rs `fits`),
/// and a deploy that no longer fits leaves both as they were there; the
/// next boot has the program before, stopped.
#[test]
fn a_deploy_that_does_not_fit_beside_a_long_map_leaves_both_on_flash() {
    let map = padded_map(MAP, 3500);
    let sim = Start::with(&map, ("press", PRESS)).start();
    assert_eq!(sim.deploy("big", &padded(OTHER, 5000)).status, 202);
    sim.power_cycle();
    assert_eq!(sim.map_text(), map);
    assert_eq!(sim.source("press"), PRESS);
    let s: Value = sim.state();
    assert_eq!(s["run"], "stopped", "{s}");
    sim.run("press");
}
