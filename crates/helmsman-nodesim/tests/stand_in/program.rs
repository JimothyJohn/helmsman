//! Boot, the running program, and run, stop, restart and faults.

use std::time::Instant;

use serde_json::{Value, json};

use crate::fixtures::{BROKEN, FAULTY, LIT, MAP, MAP_2, MAP_BAD, PRESS, TIMED};
use crate::harness::{Start, TOKEN, find, wait, when};

/// Round 3. node.rs:339-369 loads the stored program and 406-411 shows it
/// stopped: no boot starts it (node.rs:14-16). `--program` is a record on
/// flash that says stopped (as the bench seed writes it, node.rs:291-303),
/// so the node says why: `recorded`, and saved. Run starts it.
#[test]
fn a_boot_loads_the_stored_program_stopped_until_run() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let modules = sim.get("/api/modules");
    assert_eq!(modules.as_array().map(Vec::len), Some(1), "{modules}");
    let m = find(&modules, "press");
    assert_eq!(m["status"], json!({ "state": "stopped" }));
    // node.rs:76 and 519: one fixed 10 ms scan.
    assert_eq!(m["scan_ms"], 10.0);
    assert_eq!(m["origin"], "node");
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.map_text(), MAP);
    let s = sim.state();
    assert_eq!(
        (&s["boots"], &s["module"], &s["run"], &s["scans"]),
        (&json!(1), &json!("press"), &json!("stopped"), &json!(0)),
        "{s}"
    );
    let n = sim.node();
    assert_eq!(n["keeps_stop"], true, "{n}");
    assert_eq!(n["stopped"], json!({ "why": "recorded", "saved": true }), "{n}");
    // Nothing scans while it is stopped, however long one waits.
    for e in sim.events().take(5) {
        assert_eq!(find(&e["modules"], "press")["stats"]["scans"], 0, "{e}");
    }
    assert_eq!(sim.state()["run"], "stopped");

    sim.run("press");
    assert_eq!(sim.stopped(), Value::Null, "running: nothing to say why");
    sim.wait_scans(30);
    let t = wait("the scan load", || {
        let m = find(&sim.get("/api/modules"), "press");
        if m["timing"].is_object() {
            Ok(m["timing"].clone())
        } else {
            Err(m.to_string())
        }
    });
    // state.rs:25: the newest 128 scans.
    assert!(
        t["window"].as_u64().is_some_and(|w| (1..=128).contains(&w)),
        "{t}"
    );
}

/// node.rs:313-317: nothing on flash is no program and the factory map
/// (`IoMap::factory` at 192.168.3.60, called `rio`). The scan loop still
/// publishes (node.rs:702-711), with no signals: they come from a program
/// (node.rs:406-411). Run has nothing to start (router.rs `refusal`
/// `NoProgram` is the sequence's; the router answers a name it does not know
/// 404 first). The first deploy is a start: it runs.
#[test]
fn with_nothing_on_flash_it_has_no_program_and_the_factory_map() {
    let sim = Start {
        token: Some(TOKEN),
        ..Start::default()
    }
    .start();
    let factory = helmsman_nodecore::iomap::IoMap::factory([192, 168, 3, 60], "rio").text;
    assert_eq!(sim.map_text(), factory);
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.get("/api/signals"), json!([]));
    let s = sim.state();
    assert_eq!((&s["module"], &s["run"]), (&Value::Null, &json!("none")), "{s}");
    let last = sim.events().take(3).pop().unwrap();
    assert_eq!(last["modules"], json!([]));
    assert_eq!(sim.stopped(), json!({ "why": "no_program", "saved": true }));
    assert_eq!(sim.control("press", "run").status, 404);
    // A Stop with nothing loaded claims no stop (router.rs `nothing_to_stop`).
    let j = sim.control("press", "stop").expect(404);
    assert_eq!(
        j,
        json!({ "error": "no program is loaded on this node, so there was nothing to stop" })
    );
    // And its first program starts.
    assert_eq!(sim.deploy("press", PRESS).status, 201);
    sim.wait_run("running");
}

/// Round 3. node.rs:351-356: a stored program that no longer compiles is
/// said on the console, and the node comes up without one, its map in
/// force; `GET /api/node` says why (`not_loaded`). Run has nothing to
/// start; a deploy brings a program and starts it.
#[test]
fn a_stored_program_that_does_not_compile_leaves_the_node_up_without_one() {
    let sim = Start::with(MAP, ("press", BROKEN)).start();
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.state()["run"], "none");
    assert_eq!(sim.state()["module"], Value::Null);
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.stopped()["why"], "not_loaded");
    assert_eq!(sim.control("press", "run").status, 404);
    // It is still what is on flash: the next boot says the same.
    sim.power_cycle();
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.stopped()["why"], "not_loaded");
    assert_eq!(sim.deploy("press", PRESS).status, 201);
    sim.wait_run("running");
}

/// Round 3. node.rs:313-337 and 340-358: a stored list that does not read
/// is kept as it is and shown with its reason (`GET /api/io_map`
/// `error`); the node makes no devices from it, and not the factory list
/// either, and does not load the program (node.rs:358). Run finds no
/// program by that name (router.rs `POST /api/modules/{name}/{action}`
/// looks for the module first), a deploy is refused 409 naming the list
/// (sequence.rs `ask`, `MapUnusable`), and a Stop has nothing to stop. A
/// list that works, checked and saved, brings the program back, stopped.
///
/// docs/FEATURES.md ("A stored I/O list that does not read") says the
/// program is loaded and stopped and Run is a 409; the P4 does not load
/// it, and this stand-in follows the P4 (reported to the main session).
#[test]
fn a_stored_list_that_does_not_read_is_kept_and_nothing_starts_until_one_is_saved() {
    let sim = Start::with(MAP_BAD, ("press", PRESS)).start();
    let j = sim.get("/api/io_map");
    assert_eq!(j["text"], MAP_BAD, "kept as it is: {j}");
    assert!(
        j["error"].as_str().is_some_and(|e| !e.is_empty()),
        "says why it is not used: {j}"
    );
    assert_eq!(
        sim.get("/api/devices"),
        json!([]),
        "no devices, and not the factory's"
    );
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.stopped()["why"], "map");
    assert_eq!(sim.control("press", "run").status, 404);
    let j = sim.deploy("press", PRESS).expect(409);
    assert_eq!(
        j["error"],
        "the I/O list saved on this node cannot run here, so nothing starts; save a list that works (nothing was changed)"
    );
    assert_eq!(sim.control("press", "stop").status, 404);
    sim.wait_scans(0);
    assert_eq!(sim.state()["run"], "none");

    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.get("/api/io_map")["error"], Value::Null);
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.state()["run"], "stopped");
    sim.wait_stopped("recorded", true);
    sim.run("press");
}

/// bind.rs:56-109 and state.rs:358-401: a sim input set through the API is
/// the program's input by name, its outputs are the points' values in
/// `/api/signals` and in the stream, a device's inputs read 0 and false,
/// and the program's other ports follow the points.
#[test]
fn a_sim_input_moves_the_outputs_that_the_signals_and_the_stream_show() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let mut stream = sim.events();
    for (name, value) in [("guard", json!(false)), ("level", json!(0)), ("gain", json!(0.0))] {
        sim.wait_signal(name, value);
        assert_eq!(sim.signal(name)["quality"], "good");
    }
    assert_eq!(sim.signal("lamp")["value"], false);

    sim.set("go", true);
    sim.set("setpt", -70_000);
    sim.set("gain", 1.25);
    sim.wait_signal("lamp", true);
    sim.wait_signal("echo", -70_000);
    sim.wait_signal("twice", 2.5);
    sim.wait_signal("latched", true);
    sim.wait_output("lamp", true);
    sim.wait_output("echo", -70_000);
    let event = wait("the stream to show the lamp on", || {
        let e = stream.next();
        if find(&e["signals"], "lamp")["value"] == true {
            Ok(e)
        } else {
            Err(e["signals"].to_string())
        }
    });
    assert_eq!(find(&event["modules"], "press")["status"]["state"], "running");
    // Off again: it follows both ways.
    sim.set("go", false);
    sim.wait_signal("lamp", false);
    sim.wait_output("lamp", false);
    assert_eq!(
        sim.signal("latched")["value"],
        true,
        "the program keeps its variables"
    );

    // Every point once, inputs before outputs, then the unbound ports.
    let signals = sim.get("/api/signals");
    let names: Vec<String> = signals
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_ascii_lowercase())
        .collect();
    let unbound: Vec<&str> = names.iter().skip(10).map(String::as_str).collect();
    assert_eq!(unbound, ["latched", "passes"], "{names:?}");
    for (name, dir, sim_point) in [
        ("guard", "in", false),
        ("go", "in", true),
        ("lamp", "out", false),
        ("echo", "out", true),
    ] {
        assert_eq!(
            names.iter().filter(|n| *n == name).count(),
            1,
            "{name} in {names:?}"
        );
        let s = find(&signals, name);
        assert_eq!((&s["dir"], &s["sim"]), (&json!(dir), &json!(sim_point)), "{s}");
    }
}

/// node.rs:655-686: one publication every tenth scan, and the scans count.
#[test]
fn seq_and_scans_advance_while_the_program_runs() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let scans = |e: &Value| {
        find(&e["modules"], "press")["stats"]["scans"]
            .as_u64()
            .unwrap_or_else(|| panic!("no scans in {e}"))
    };
    let events = sim.events().take(5);
    let (first, last) = (&events[0], &events[4]);
    assert!(scans(last) > scans(first), "{first}\n{last}");
    assert!(
        last["at_ms"].as_u64() > first["at_ms"].as_u64(),
        "{first}\n{last}"
    );
    sim.wait_scans(20);
    // The located counter goes out through the image (bind.rs:9).
    let from = sim.signal("tally")["value"].as_u64().unwrap();
    wait("%QW32 to count", || {
        let s = sim.signal("tally");
        when(s["value"].as_u64() > Some(from), s)
    });
}

/// Round 3. server.rs:526-563: a Stop zeroes what the devices are sent
/// and what is shared in the same lock hold as it is taken
/// (outputs.rs `zero`), the scans end, and "stopped" is written down
/// before the reply (sequence.rs `pass_step`). The reply says it is
/// `saved` and, device by device, what became of the zeros (router.rs
/// `stopped`): `rio` answered the write, `spare` has no outputs. `note`
/// is null only when it is saved and every device answered.
///
/// UNSAFE, as the firmware: the signals are only made by a running scan
/// (node.rs:652-656, against 702-708), so `/api/signals` and the stream go
/// on showing the outputs as they were, quality good, under new sequence
/// numbers and times.
#[test]
fn a_stop_zeroes_the_outputs_but_the_signals_keep_their_last_values() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("lamp", true);
    sim.wait_output("lamp", true);
    wait("the shared lamp", || {
        let s = find(&sim.get("/api/io_map")["shares"], "lamp");
        when(s["value"] == true && s["bound"] == true, s)
    });

    let j = sim.control("press", "stop").expect(200);
    assert_eq!(
        j,
        json!({
            "module": "press",
            "action": "stop",
            "status": { "state": "stopped" },
            "saved": true,
            "outputs": [
                { "device": "rio", "zeros": "answered" },
                { "device": "spare", "zeros": "no_outputs" },
            ],
            "note": null,
        })
    );
    assert_eq!(sim.stopped(), json!({ "why": "asked", "saved": true }));
    // All of it is done by the time the reply is sent (server.rs:528-545).
    assert_eq!(sim.output("lamp"), false);
    assert_eq!(sim.output("tally"), 0);
    let shares = sim.get("/api/io_map")["shares"].clone();
    assert_eq!(find(&shares, "lamp")["value"], false, "{shares}");
    assert_eq!(find(&shares, "passes")["value"], 0, "{shares}");
    assert_eq!(sim.state()["run"], "stopped");

    let scans = sim.scans();
    let events = sim.events().take(5);
    for e in &events {
        let m = find(&e["modules"], "press");
        assert_eq!(m["status"]["state"], "stopped");
        assert_eq!(m["stats"]["scans"], scans, "no scan runs: {m}");
        let lamp = find(&e["signals"], "lamp");
        assert_eq!(
            (&lamp["value"], &lamp["quality"]),
            (&json!(true), &json!("good")),
            "{lamp}"
        );
    }
    assert!(events[4]["at_ms"].as_u64() > events[0]["at_ms"].as_u64());
    // A second stop is taken too, and changes nothing.
    let j = sim.control("press", "stop").expect(200);
    assert_eq!(
        (&j["saved"], &j["status"]["state"]),
        (&json!(true), &json!("stopped")),
        "{j}"
    );
    assert_eq!(sim.scans(), scans);
}

/// node.rs:606-609: a run resumes the program with its variables as they
/// were. node.rs:603 cleared the output image, so a located output starts
/// again from zero while a variable of the program's own goes on.
#[test]
fn a_run_after_a_stop_resumes_with_the_variables_and_a_cleared_image() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("go", false);
    wait("both counters to pass 100", || {
        let (a, b) = (sim.signal("passes"), sim.signal("tally"));
        when(
            a["value"].as_u64() > Some(100) && b["value"].as_u64() > Some(100),
            (a, b),
        )
    });
    sim.control("press", "stop").expect(200);
    let scans = sim.scans();
    let j = sim.control("press", "run").expect(200);
    assert_eq!(j["status"]["state"], "running");
    sim.wait_scans(20);
    assert!(sim.scans() > scans, "the scan count goes on");
    assert_eq!(sim.signal("latched")["value"], true);
    // Both count one a scan, so their difference is what the stop cleared.
    let signals = sim.get("/api/signals");
    let (own, located) = (
        find(&signals, "passes")["value"].as_u64().unwrap(),
        find(&signals, "tally")["value"].as_u64().unwrap(),
    );
    assert!(own > 100, "its own variable went on: {own}");
    assert!(
        own - located >= 100,
        "the located one began again: {own} against {located}"
    );
}

/// Round 3. server.rs:219-245 reads a start's answer again after the
/// program's first scan (U13), and a Stop zeroes the outputs before it is
/// answered: the outputs a client reads after its reply are the new run's.
/// Each start writes to flash and spends the start budget (sequence.rs
/// `START_BURST`, 20 a boot): 8 deploys and 8 runs and restarts.
#[test]
fn a_reply_comes_after_the_next_scan_is_sent() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for round in 0..4 {
        sim.deploy("lit", LIT).expect(201);
        assert_eq!(sim.output("lamp"), true, "deploy, round {round}");
        assert!(sim.scans() >= 1, "deploy, round {round}");
        // `go` is off, so the first scan of this one turns it off.
        sim.deploy("press", PRESS).expect(201);
        assert_eq!(sim.output("lamp"), false, "deploy back, round {round}");
    }
    sim.set("go", true);
    sim.wait_output("lamp", true);
    for round in 0..8 {
        sim.control("press", "stop").expect(200);
        assert_eq!(sim.output("lamp"), false, "stop, round {round}");
        let action = if round % 2 == 0 { "run" } else { "restart" };
        sim.control("press", action).expect(200);
        assert_eq!(sim.output("lamp"), true, "{action}, round {round}");
    }
}

/// Round 3. U13: a start's answer is read after the program's first scan
/// (server.rs:228-239), and a fault since its start makes it `Faulted`
/// (sequence.rs `answer`): a deploy or a Run of a program that faults at
/// once is answered 500 "faulted" (router.rs `faulted_at_start`), never
/// running. The fault is recorded as a stop (node.rs:672-679), so the next
/// boot finds it stopped, not faulted, and starts nothing.
#[test]
fn a_program_that_faults_at_once_is_answered_faulted_and_comes_back_stopped() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    let error = "the program started and faulted on its first scan; it is stopped and its outputs are being set to zero (a device keeps its last outputs until its link is back)";
    let j = sim.deploy("faulty", FAULTY).expect(500);
    assert_eq!(
        j,
        json!({ "module": "faulty", "action": "deploy", "status": { "state": "faulted" }, "error": error })
    );
    assert_eq!(sim.state()["run"], "faulted");
    assert_eq!(sim.output("lamp"), false);
    sim.wait_stopped("fault", true);
    let j = sim.control("faulty", "run").expect(500);
    assert_eq!(
        j,
        json!({ "module": "faulty", "action": "run", "status": { "state": "faulted" }, "error": error })
    );
    assert_eq!(sim.state()["run"], "faulted");
    // The fault's "stopped" is written at the step after the fault: a cut
    // before it is a running record's (`unexpected_restart`).
    sim.wait_stopped("fault", true);
    sim.power_cycle();
    assert_eq!(sim.source("faulty"), FAULTY);
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("faulty"), &json!("stopped")),
        "{s}"
    );
    sim.wait_stopped("recorded", true);
    assert_eq!(sim.output("lamp"), false);
}

/// node.rs:610-615: a restart puts every variable back to its initial
/// value, clears the image and runs, stopped or not. The scan count is
/// not part of that (only a deploy clears it, node.rs:557).
#[test]
fn a_restart_resets_the_program_and_runs_it_stopped_or_not() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    for stopped in [false, true] {
        sim.set("go", true);
        sim.wait_signal("latched", true);
        sim.set("go", false);
        sim.wait_signal("lamp", false);
        if stopped {
            sim.control("press", "stop").expect(200);
        }
        let scans = sim.scans();
        let j = sim.control("press", "restart").expect(200);
        assert_eq!(
            j,
            json!({ "module": "press", "action": "restart", "status": { "state": "running" } })
        );
        sim.wait_signal("latched", false);
        assert_eq!(sim.state()["run"], "running");
        assert!(sim.scans() >= scans, "the scan count goes on");
    }
}

/// server.rs:206-213: a sim value goes into the input image whatever the
/// program is doing. The signals list does not move until a scan runs
/// (node.rs:656-685).
#[test]
fn a_sim_input_set_while_stopped_is_taken_and_acts_on_the_next_run() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.wait_signal("go", false);
    sim.control("press", "stop").expect(200);
    sim.set("go", true);
    for e in sim.events().take(3) {
        assert_eq!(find(&e["signals"], "go")["value"], false, "{e}");
    }
    assert_eq!(
        sim.output("lamp"),
        false,
        "nothing is driven by a stopped program"
    );
    sim.control("press", "run").expect(200);
    sim.wait_signal("go", true);
    sim.wait_output("lamp", true);
}

/// node.rs:637 and 641: the program's clock is the time since boot, so it
/// goes on while the program is stopped.
///
/// UNSAFE, as the firmware: a timer that was running when the program was
/// stopped has counted the whole stop when it runs again, and a step that
/// waits on it can end at once.
#[test]
fn a_timer_counts_the_time_the_program_was_stopped() {
    let sim = Start::with(MAP, ("timed", TIMED)).start_running();
    wait("the timer to run", || {
        let s = sim.signal("ms");
        when(s["value"].as_u64() > Some(0), s)
    });
    sim.control("timed", "stop").expect(200);
    let before = sim.signal("ms")["value"].as_u64().unwrap();
    let stopped = Instant::now();
    wait("a second and a half stopped", || {
        when(stopped.elapsed().as_millis() >= 1500, stopped.elapsed())
    });
    let scans = sim.scans();
    sim.control("timed", "run").expect(200);
    wait("a scan of the new run to show", || {
        let s = sim.signal("ms");
        when(s["value"].as_u64() != Some(before), s)
    });
    let (after, ran) = (sim.signal("ms")["value"].as_u64().unwrap(), sim.scans() - scans);
    assert!(
        after >= before + 1500,
        "{before} ms before a stop of over 1500 ms, {after} ms after it and {ran} scans"
    );
}

/// node.rs:660-700: a fault is the module's state with its text, the
/// outputs and the shared outputs go to zero and the scans end. As after a
/// stop, the signals stay as the last refresh had them.
#[test]
fn a_fault_stops_the_program_zeroes_the_outputs_and_says_why() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("lamp", true);
    sim.set("trip", true);
    sim.wait_run("faulted");
    let m = find(&sim.get("/api/modules"), "press");
    assert_eq!(m["status"]["state"], "faulted");
    let text = m["status"]["fault"]["text"].as_str().unwrap_or_default();
    assert!(text.to_lowercase().contains("zero"), "division by zero: {m}");
    assert_eq!(sim.output("lamp"), false);
    let shares = sim.get("/api/io_map")["shares"].clone();
    assert_eq!(find(&shares, "lamp")["value"], false, "{shares}");
    let scans = sim.scans();
    for e in sim.events().take(3) {
        assert_eq!(find(&e["modules"], "press")["stats"]["scans"], scans);
        assert_eq!(find(&e["signals"], "lamp")["value"], true, "{e}");
    }
    assert_eq!(sim.state()["run"], "faulted");
}

/// node.rs:851-856: a run clears the fault without resetting anything, so
/// the program faults again while its cause is there, and goes on from
/// where it was once it is not. node.rs:870-873: a restart starts it
/// clean.
#[test]
fn a_run_after_a_fault_goes_on_and_a_restart_starts_clean() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("trip", true);
    sim.wait_run("faulted");
    // A start taken before the fault's stop has begun to be written is
    // cancelled by it (sequence.rs `cancel`: `fault_due`), so wait for it.
    sim.wait_stopped("fault", true);
    let scans = sim.scans();
    // Round 3: its cause is still there, so it faults on the first scan of
    // the run, and the run is answered as faulted (U13).
    assert_eq!(
        sim.control("press", "run").expect(500)["status"]["state"],
        "faulted"
    );
    wait("the fault to come back on a new scan", || {
        let s = sim.state();
        when(s["run"] == "faulted" && s["scans"].as_u64() > Some(scans), s)
    });

    // The Run above faulted again: wait for that fault's stop too.
    sim.wait_stopped("fault", true);
    sim.set("trip", false);
    sim.set("go", false);
    sim.control("press", "run").expect(200);
    sim.wait_signal("lamp", false);
    sim.wait_scans(20);
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(
        sim.signal("latched")["value"],
        true,
        "its variables are as the fault left them"
    );

    sim.set("trip", true);
    sim.wait_run("faulted");
    // As above: a restart before the fault's stop has begun is cancelled.
    sim.wait_stopped("fault", true);
    sim.set("trip", false);
    sim.control("press", "restart").expect(200);
    sim.wait_signal("latched", false);
    assert_eq!(sim.state()["run"], "running");
}

/// Round 3. A Stop of a faulted program is taken and answered stopped
/// (server.rs:526-563), but only a running module becomes `stopped`
/// (server.rs:532, node.rs:847): the module keeps its fault and its text,
/// while `GET /api/node` says it was stopped by request (sequence.rs
/// `stop_now`: a Stop's reason is `asked`).
#[test]
fn a_stop_of_a_faulted_program_is_answered_stopped_and_the_module_keeps_its_fault() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("trip", true);
    sim.wait_run("faulted");
    let j = sim.control("press", "stop").expect(200);
    assert_eq!(
        (&j["status"]["state"], &j["saved"]),
        (&json!("stopped"), &json!(true)),
        "{j}"
    );
    let m = find(&sim.get("/api/modules"), "press");
    assert_eq!(m["status"]["state"], "faulted", "{m}");
    assert!(
        m["status"]["fault"]["text"]
            .as_str()
            .is_some_and(|t| !t.is_empty()),
        "{m}"
    );
    assert_eq!(sim.state()["run"], "faulted");
    sim.wait_stopped("asked", true);
}

/// Round 3. router.rs `POST /api/modules/{name}/{action}`: a Stop stops
/// whatever is loaded, whatever name it was sent with, and its answer
/// names that program. Run and Restart need the program's own name (in
/// its own case), and an action that is none of the three is not found.
#[test]
fn a_stop_by_any_name_stops_the_program_and_other_controls_need_its_name() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    assert_eq!(sim.control("other", "run").status, 404);
    assert_eq!(sim.control("PRESS", "restart").status, 404);
    assert_eq!(sim.control("press", "pause").status, 404);
    sim.wait_scans(10);
    assert_eq!(sim.state()["run"], "running");
    for name in ["other", "PRESS"] {
        let j = sim.control(name, "stop").expect(200);
        assert_eq!(
            (&j["module"], &j["action"]),
            (&json!("press"), &json!("stop")),
            "{name}: {j}"
        );
        assert_eq!(sim.state()["run"], "stopped");
        sim.run("press");
    }
}
