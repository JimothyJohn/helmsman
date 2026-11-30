//! Boot, the running program, and run, stop, restart and faults.

use std::time::Instant;

use serde_json::{Value, json};

use crate::fixtures::{BROKEN, FAULTY, LIT, MAP, MAP_BAD, PRESS, TIMED};
use crate::harness::{Start, TOKEN, find, wait, when};

/// node.rs:255-273 compiles the stored program, node.rs:349-354 and 507-519
/// run it (`stopped` starts false). The source is the stored one.
#[test]
fn a_boot_compiles_and_runs_the_stored_program() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let modules = sim.get("/api/modules");
    assert_eq!(modules.as_array().map(Vec::len), Some(1), "{modules}");
    let m = find(&modules, "press");
    assert_eq!(m["status"], json!({ "state": "running" }));
    // node.rs:65 and 432: one fixed 10 ms scan.
    assert_eq!(m["scan_ms"], 10.0);
    assert_eq!(m["origin"], "node");
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.map_text(), MAP);
    let s = sim.state();
    assert_eq!(
        (&s["boots"], &s["module"], &s["run"]),
        (&json!(1), &json!("press"), &json!("running")),
        "{s}"
    );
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

/// node.rs:286-300: nothing on flash is no program and the factory map
/// (`IoMap::factory` at 192.168.3.60, called `rio`). The scan loop still
/// publishes (node.rs:701-709), with no signals: they come from a program
/// (node.rs:349-354).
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
    assert_eq!(sim.control("press", "run").status, 404);
    // And its first program starts.
    assert_eq!(sim.deploy("press", PRESS).status, 201);
    sim.wait_run("running");
}

/// node.rs:267-272: a stored program that no longer compiles is said on
/// the console, and the node comes up without one, its map in force.
#[test]
fn a_stored_program_that_does_not_compile_leaves_the_node_up_without_one() {
    let sim = Start::with(MAP, ("press", BROKEN)).start();
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.state()["run"], "none");
    assert_eq!(sim.state()["module"], Value::Null);
    assert_eq!(sim.map_text(), MAP);
    // It is still what is on flash: the next boot says the same.
    sim.power_cycle();
    assert_eq!(sim.get("/api/modules"), json!([]));
    assert_eq!(sim.deploy("press", PRESS).status, 201);
    sim.wait_run("running");
}

/// node.rs:311-314: a stored map that does not parse is the factory map,
/// and the program runs all the same, with nothing it names bound.
#[test]
fn a_stored_map_that_does_not_parse_is_the_factory_map_and_the_program_runs() {
    let sim = Start::with(MAP_BAD, ("press", PRESS)).start();
    let factory = helmsman_nodecore::iomap::IoMap::factory([192, 168, 3, 60], "rio").text;
    for _ in 0..2 {
        assert_eq!(sim.map_text(), factory);
        sim.wait_run("running");
        sim.wait_scans(10);
        // server.rs:284 and flash.rs:217-221: the next deploy keeps the
        // stored text as it was, so the next boot falls back again.
        assert_eq!(sim.deploy("press", PRESS).status, 201);
        sim.power_cycle();
    }
}

/// bind.rs:56-109 and state.rs:358-401: a sim input set through the API is
/// the program's input by name, its outputs are the points' values in
/// `/api/signals` and in the stream, a device's inputs read 0 and false,
/// and the program's other ports follow the points.
#[test]
fn a_sim_input_moves_the_outputs_that_the_signals_and_the_stream_show() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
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
    let sim = Start::with(MAP, ("press", PRESS)).start();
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

/// node.rs:601-605 and 625-628: a stop fills the output image with zeros,
/// what the devices are sent and what is shared go to zero, and the scans
/// end.
///
/// UNSAFE, as the firmware: the signals are only made by a running scan
/// (node.rs:656-659, against 701-706), so `/api/signals` and the stream go
/// on showing the outputs as they were, quality good, under new sequence
/// numbers and times.
#[test]
fn a_stop_zeroes_the_outputs_but_the_signals_keep_their_last_values() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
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
        json!({ "module": "press", "action": "stop", "status": { "state": "stopped" } })
    );
    // All of it is done by the time the reply is sent (server.rs:297-301).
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
    // A second stop changes nothing.
    assert_eq!(sim.control("press", "stop").status, 200);
    assert_eq!(sim.scans(), scans);
}

/// node.rs:606-609: a run resumes the program with its variables as they
/// were. node.rs:603 cleared the output image, so a located output starts
/// again from zero while a variable of the program's own goes on.
#[test]
fn a_run_after_a_stop_resumes_with_the_variables_and_a_cleared_image() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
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

/// node.rs:539-689 is one run with no wait in it, so a request cannot see
/// its slot empty (server.rs:305-314) before the scan that follows is
/// sent: the outputs a client reads after its reply are the new program's.
#[test]
fn a_reply_comes_after_the_next_scan_is_sent() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for round in 0..10 {
        sim.deploy("lit", LIT).expect(201);
        assert_eq!(sim.output("lamp"), true, "deploy, round {round}");
        assert!(sim.scans() >= 1, "deploy, round {round}");
        // `go` is off, so the first scan of this one turns it off.
        sim.deploy("press", PRESS).expect(201);
        assert_eq!(sim.output("lamp"), false, "deploy back, round {round}");
    }
    sim.set("go", true);
    sim.wait_output("lamp", true);
    for round in 0..10 {
        sim.control("press", "stop").expect(200);
        assert_eq!(sim.output("lamp"), false, "stop, round {round}");
        let action = if round % 2 == 0 { "run" } else { "restart" };
        sim.control("press", action).expect(200);
        assert_eq!(sim.output("lamp"), true, "{action}, round {round}");
    }
}

/// The same run of code faults a program that faults at once, before the
/// reply. router.rs:668-673 says "running" whatever happened, and
/// server.rs:272-285 keeps the program.
///
/// UNSAFE, as the firmware: a deploy is answered 201 and "running" for a
/// program that has already faulted, and every later boot faults too. A
/// run of a program whose fault is still there is answered the same way.
#[test]
fn a_program_that_faults_at_once_is_still_answered_running_and_kept() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    let j = sim.deploy("faulty", FAULTY).expect(201);
    assert_eq!(j["status"]["state"], "running");
    assert_eq!(sim.state()["run"], "faulted");
    assert_eq!(sim.output("lamp"), false);
    let j = sim.control("faulty", "run").expect(200);
    assert_eq!(j["status"]["state"], "running");
    assert_eq!(sim.state()["run"], "faulted");
    sim.power_cycle();
    assert_eq!(sim.source("faulty"), FAULTY);
    sim.wait_run("faulted");
}

/// node.rs:610-615: a restart puts every variable back to its initial
/// value, clears the image and runs, stopped or not. The scan count is
/// not part of that (only a deploy clears it, node.rs:557).
#[test]
fn a_restart_resets_the_program_and_runs_it_stopped_or_not() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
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
    let sim = Start::with(MAP, ("press", PRESS)).start();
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
    let sim = Start::with(MAP, ("timed", TIMED)).start();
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
    let sim = Start::with(MAP, ("press", PRESS)).start();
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

/// node.rs:606-609 and 697-700: a run clears the fault without resetting
/// anything, so the program faults again while its cause is there, and
/// goes on from where it was once it is not. node.rs:610-615: a restart
/// starts it clean.
#[test]
fn a_run_after_a_fault_goes_on_and_a_restart_starts_clean() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("trip", true);
    sim.wait_run("faulted");
    let scans = sim.scans();
    assert_eq!(
        sim.control("press", "run").expect(200)["status"]["state"],
        "running"
    );
    wait("the fault to come back on a new scan", || {
        let s = sim.state();
        when(s["run"] == "faulted" && s["scans"].as_u64() > Some(scans), s)
    });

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
    sim.set("trip", false);
    sim.control("press", "restart").expect(200);
    sim.wait_signal("latched", false);
    assert_eq!(sim.state()["run"], "running");
}

/// node.rs:600-605 and 618-624: a stop of a faulted program is taken, and
/// its fault is gone from the state: nothing shows why it stopped.
#[test]
fn a_stop_of_a_faulted_program_replaces_the_fault() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("trip", true);
    sim.wait_run("faulted");
    sim.control("press", "stop").expect(200);
    let m = find(&sim.get("/api/modules"), "press");
    assert_eq!(m["status"], json!({ "state": "stopped" }));
    assert_eq!(sim.state()["run"], "stopped");
}

/// router.rs:181-198.
#[test]
fn a_control_of_another_module_or_of_no_known_kind_is_not_found() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    assert_eq!(sim.control("other", "stop").status, 404);
    assert_eq!(sim.control("PRESS", "stop").status, 404);
    assert_eq!(sim.control("press", "pause").status, 404);
    sim.wait_scans(10);
    assert_eq!(sim.state()["run"], "running");
}
