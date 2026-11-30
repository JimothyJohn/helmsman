//! A map save and the restart after it, and what a restart loses.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixtures::{MAP, MAP_2, MAP_BAD, MAP_SIM, PRESS, padded, padded_map};
use crate::harness::{Reply, Sim, Start, TOKEN, escaped, find, wait, when};

/// server.rs:219-237 writes the map and replies, then 115-122 restarts the
/// node: the API goes away, and comes back at the same address with the
/// new map (node.rs:294-316) and the stored program running, its ports
/// bound to the new map's points (node.rs:509-512).
#[test]
fn a_save_replies_then_restarts_into_the_new_map_at_the_same_address() {
    const REBOOT_MS: u32 = 3000;
    let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(REBOOT_MS).start();
    let mut stream = sim.events();
    stream.next();
    sim.pass_check(MAP_2);
    let r = sim.put_map(MAP_2);
    let replied = Instant::now();
    assert_eq!(r.expect(200), json!({ "saved": true, "restarting": true }));

    stream.wait_end();
    wait("the API to go away", || {
        match sim.attempt("GET", "/api/node", None, None, "") {
            None => Ok(()),
            Some(r) => Err(format!("{} from boot {}", r.status, sim.boots())),
        }
    });
    sim.wait_boot(2);
    // Only from below: how soon after it is up to the machine.
    assert!(
        replied.elapsed() >= Duration::from_millis(u64::from(REBOOT_MS)),
        "back after {:?}; --reboot-ms is {REBOOT_MS}",
        replied.elapsed()
    );

    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.wait_run("running")["module"], "press");
    assert_eq!(
        sim.get("/api/devices").as_array().map(Vec::len),
        Some(1),
        "the devices are the new map's"
    );
    // `go` is a point no more: it is the program's port, and cannot be set.
    wait("the new map's signals", || {
        let s = sim.get("/api/signals");
        when(
            s.as_array().is_some_and(|l| {
                l.iter().any(|x| x["name"] == "extra")
                    && l.iter().any(|x| {
                        x["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("go")) && x["sim"] == false
                    })
            }),
            s,
        )
    });
    let r = sim.ask(
        "PUT",
        "/api/signals/go",
        Some(TOKEN),
        Some("application/json"),
        r#"{"value":true}"#,
    );
    assert_eq!(r.status, 409, "{}", r.text());
    sim.set("setpt", 9);
    sim.wait_signal("echo", 9);
    // And the next boot has it too.
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP_2);
}

/// UNSAFE, as the firmware today. "Stopped" is a variable of the scan loop
/// (node.rs:519), so the restart after a save loses it, and the stored
/// program runs: saving an I/O list starts a program that an operator had
/// stopped. Card `map-save-restart` will change this (a stop kept across a
/// save); this test changes with the firmware, and not before.
#[test]
fn a_save_starts_a_program_that_was_stopped() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.control("press", "stop").expect(200);
    assert_eq!(sim.state()["run"], "stopped");
    sim.pass_check(MAP_2);
    assert_eq!(sim.state()["run"], "stopped", "a check does not start it");
    assert_eq!(sim.put_map(MAP_2).status, 200);
    sim.wait_boot(2);
    assert_eq!(sim.wait_run("running")["module"], "press");
    sim.wait_scans(10);
    assert_eq!(
        find(&sim.get("/api/modules"), "press")["status"]["state"],
        "running"
    );
}

/// UNSAFE, as the firmware: the same for a cut of the power (node.rs:519).
#[test]
fn a_power_cycle_starts_a_program_that_was_stopped() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.control("press", "stop").expect(200);
    sim.power_cycle();
    sim.wait_run("running");
    sim.wait_scans(10);
}

/// A fault is RAM too: the program runs again after a restart.
#[test]
fn a_power_cycle_starts_a_program_that_had_faulted() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("trip", true);
    sim.wait_run("faulted");
    sim.power_cycle();
    sim.wait_run("running");
    assert_eq!(sim.signal("trip")["value"], false, "the sim inputs are at zero");
}

fn set_clock(sim: &Sim) {
    let r = sim.ask(
        "PUT",
        "/api/time",
        Some(TOKEN),
        Some("application/json"),
        r#"{"unix_ms":1800000000000}"#,
    );
    r.expect(200);
    assert!(sim.get("/api/node")["unix_ms"].is_u64());
    assert!(sim.events().next()["at_unix_ms"].is_u64());
}

/// state.rs:145-201 is all RAM: the clock (state.rs:174-175), the sim
/// values (in `inputs`), the check's record, the uptime and the program's
/// variables start again, after a power cycle and after a save alike. The
/// program and the map do not.
#[test]
fn a_restart_loses_the_clock_the_sim_values_the_check_and_the_variables() {
    for by_save in [false, true] {
        let sim = Start::with(MAP, ("press", PRESS)).start();
        set_clock(&sim);
        sim.set("setpt", 1234);
        sim.set("gain", 2.5);
        sim.set("go", true);
        sim.wait_signal("latched", true);
        sim.wait_signal("echo", 1234);
        wait("a second of uptime", || {
            let n = sim.get("/api/node");
            when(n["uptime_ms"].as_u64() >= Some(1000), n)
        });
        sim.pass_check(MAP_2);
        let cut = Instant::now();
        let map = if by_save {
            assert_eq!(sim.put_map(MAP_2).status, 200);
            sim.wait_boot(2);
            MAP_2
        } else {
            sim.power_cycle();
            MAP
        };
        let node = sim.get("/api/node");
        assert_eq!(node["unix_ms"], Value::Null, "by_save {by_save}: {node}");
        assert!(
            node["uptime_ms"]
                .as_u64()
                .is_some_and(|up| u128::from(up) <= cut.elapsed().as_millis()),
            "{node} {:?} after the cut",
            cut.elapsed()
        );
        assert_eq!(sim.events().next()["at_unix_ms"], Value::Null);
        let check = sim.get("/api/io_map/check");
        assert_eq!(
            (&check["state"], &check["may_save"]),
            (&json!("none"), &json!(false)),
            "{check}"
        );
        assert_eq!(sim.put_map(MAP_SIM).status, 409, "the check went with it");
        sim.wait_scans(20);
        for (name, value) in [
            ("setpt", json!(0)),
            ("echo", json!(0)),
            ("gain", json!(0.0)),
            ("latched", json!(false)),
        ] {
            assert_eq!(sim.signal(name)["value"], value, "{name}, by_save {by_save}");
        }
        assert_eq!(sim.map_text(), map);
        assert_eq!(sim.source("press"), PRESS);
    }
}

/// Watches a node for longer than a restart takes to begin (server.rs:118-119:
/// under a second after the reply) and checks that none did, and that
/// nothing was stored: the next boot has `map`.
#[track_caller]
fn neither_stored_nor_restarted(sim: &Sim, map: &str, refused: impl FnOnce() -> Vec<(u16, Reply)>) {
    let boots = sim.boots();
    for (want, r) in refused() {
        assert_eq!(r.status, want, "{}", r.text());
    }
    let mut stream = sim.events();
    // An event is ten scans, so 15 of them are a second and a half; a
    // restart would end the stream.
    let seen = stream.take(15);
    assert_eq!(find(&seen[14]["modules"], "press")["status"]["state"], "running");
    assert_eq!(sim.boots(), boots);
    assert_eq!(sim.map_text(), map);
    drop(stream);
    sim.power_cycle();
    assert_eq!(sim.map_text(), map, "it reached flash");
    assert_eq!(sim.source("press"), PRESS);
}

/// router.rs:448-463: no token, a text that is not a map, or one no check
/// has passed. Each is refused before the firmware does anything.
#[test]
fn a_refused_save_neither_stores_nor_restarts() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    neither_stored_nor_restarted(&sim, MAP, || {
        let mut got = vec![(409, sim.put_map(MAP_2)), (422, sim.put_map(MAP_BAD))];
        assert!(
            got[0].1.json()["error"]
                .as_str()
                .unwrap()
                .contains("not been checked")
        );
        assert!(got[1].1.json()["error"].as_str().unwrap().contains("line 3"));
        sim.pass_check(MAP_2);
        let put = |token, ctype, body: &str| sim.ask("PUT", "/api/io_map", token, Some(ctype), body);
        got.push((401, put(None, "text/plain", MAP_2)));
        got.push((401, put(Some("tok-7f3a91c3"), "text/plain", MAP_2)));
        // Checked, but another text by one byte.
        got.push((409, sim.put_map(&format!("{MAP_2}\n"))));
        got.push((422, sim.put_map("")));
        got.push((400, put(Some(TOKEN), "application/json", "{\"text\": 5}")));
        got.push((400, put(Some(TOKEN), "application/json", "{")));
        got
    });
}

/// flash.rs:229-241 and server.rs:230-236: a checked map that does not fit
/// beside the program is 500 and neither stored nor followed by a restart.
#[test]
fn a_map_that_does_not_fit_beside_the_program_is_not_saved() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    assert_eq!(sim.deploy("press", &padded(PRESS, 5000)).status, 201);
    let long = padded_map(MAP_2, 3500);
    sim.pass_check(&long);
    let j = sim.put_map(&long).expect(500);
    assert_eq!(j["error"], "the program does not fit its flash slot");
    sim.events().take(15);
    assert_eq!(sim.boots(), 1);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.source("press"), padded(PRESS, 5000));
}

/// flash.rs:229-236: with no program the map is stored beside an empty one,
/// which does not compile at boot (node.rs:267): still no program.
#[test]
fn a_save_on_a_node_with_no_program_comes_back_with_the_map_and_none() {
    let sim = Start {
        token: Some(TOKEN),
        ..Start::default()
    }
    .start();
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.get("/api/modules"), json!([]));
    let s = sim.state();
    assert_eq!((&s["module"], &s["run"]), (&Value::Null, &json!("none")), "{s}");
    // And a program deployed now is kept beside that map.
    sim.deploy("press", PRESS).expect(201);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
}

/// The text is kept as the engineer wrote it, whichever body carried it
/// (router.rs:427-445, iomap.rs:1497).
#[test]
fn a_map_sent_as_json_is_kept_byte_for_byte() {
    let text = format!("# \u{b5}m, a tab\t, a blank \n\n{MAP_2}# no newline at the end");
    let body = json!({ "text": text }).to_string();
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let send = |method, path| sim.ask(method, path, Some(TOKEN), Some("application/json"), &body);
    assert_eq!(send("POST", "/api/io_map/check").status, 202);
    assert_eq!(sim.wait_checked()["text"], text);
    assert_eq!(send("PUT", "/api/io_map").status, 200);
    sim.wait_boot(2);
    assert_eq!(sim.map_text(), text);
}

fn form(map: &str, auth: Option<&str>) -> String {
    let auth = auth.map_or(String::new(), |t| format!("&auth={t}"));
    format!("map={}{auth}", escaped(map))
}

/// router.rs:384-414: the node's own page has one button. The first post
/// of a text checks it (303 to the page), the next one saves it (303, then
/// the restart).
#[test]
fn the_pages_form_checks_a_map_then_saves_it_and_restarts() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let post = |auth| {
        sim.ask(
            "POST",
            "/io_map",
            None,
            Some("application/x-www-form-urlencoded"),
            &form(MAP_2, auth),
        )
    };
    assert_eq!(post(None).status, 401);
    assert_eq!(post(Some("tok-7f3a91c3")).status, 401);
    assert_eq!(sim.get("/api/io_map/check")["state"], "none");
    let r = post(Some(TOKEN));
    assert_eq!((r.status, r.header("location")), (303, Some("/settings")));
    assert_eq!(sim.wait_checked()["may_save"], true);
    let page = sim.ask("GET", "/settings", None, None, "").text();
    assert!(page.contains("Save this map and restart"), "{page}");
    let r = post(Some(TOKEN));
    assert_eq!(
        (r.status, r.header("location")),
        (303, Some("/settings?map_saved"))
    );
    sim.wait_boot(2);
    assert_eq!(sim.map_text(), MAP_2);
}
