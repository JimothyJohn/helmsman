//! A map save and the restart after it, and what a restart loses.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixtures::{MAP, MAP_2, MAP_BAD, MAP_SIM, PRESS, padded, padded_map};
use crate::harness::{Reply, Sim, Start, TOKEN, escaped, find, wait, when};

/// Round 3. server.rs:322-367: a list save stops the program and writes
/// that down, writes the list and replies, then restarts the node
/// (node.rs:818-831): the API goes away, and comes back at the same
/// address with the new list and the stored program loaded and stopped
/// (`recorded`), its ports bound to the new list's points once Run starts
/// it.
#[test]
fn a_save_replies_then_restarts_into_the_new_map_at_the_same_address() {
    const REBOOT_MS: u32 = 3000;
    let sim = Start::with(MAP, ("press", PRESS))
        .reboot_ms(REBOOT_MS)
        .start_running();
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
    assert_eq!(sim.wait_run("stopped")["module"], "press");
    sim.wait_stopped("recorded", true);
    sim.run("press");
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

/// Round 3. A list save is a planned restart (`Ask::Save(Save::Map)`):
/// only with "stopped" on flash (runstate.rs `may_restart`), so the node
/// comes back stopped whether the program was running or stopped before
/// it (docs/EDGE.md "A Stop survives any restart"), its reason `recorded`.
/// A check stops nothing.
#[test]
fn a_save_comes_back_stopped_from_running_and_from_stopped() {
    for was_running in [true, false] {
        let sim = Start::with(MAP, ("press", PRESS)).start_running();
        if !was_running {
            sim.control("press", "stop").expect(200);
        }
        sim.pass_check(MAP_2);
        let want = if was_running { "running" } else { "stopped" };
        assert_eq!(sim.state()["run"], want, "a check does not stop or start it");
        assert_eq!(sim.put_map(MAP_2).status, 200);
        sim.wait_boot(2);
        let s = sim.state();
        assert_eq!(
            (&s["module"], &s["run"]),
            (&json!("press"), &json!("stopped")),
            "was running {was_running}: {s}"
        );
        sim.wait_stopped("recorded", true);
        for e in sim.events().take(3) {
            assert_eq!(find(&e["modules"], "press")["stats"]["scans"], 0, "{e}");
        }
        assert_eq!(sim.state()["run"], "stopped");
    }
}

/// Round 3. "Stopped" is on flash (node.rs:272-303 reads it at boot), so a
/// cut of the power leaves a stopped program stopped, and a faulted one
/// stopped too (a fault is written down as a stop, node.rs:672-679), each
/// with the reason `recorded`.
#[test]
fn a_power_cycle_leaves_a_stopped_or_faulted_program_stopped() {
    for fault in [false, true] {
        let sim = Start::with(MAP, ("press", PRESS)).start_running();
        if fault {
            sim.set("trip", true);
            sim.wait_run("faulted");
            sim.wait_stopped("fault", true);
        } else {
            sim.control("press", "stop").expect(200);
        }
        sim.power_cycle();
        let s = sim.state();
        assert_eq!(
            (&s["module"], &s["run"]),
            (&json!("press"), &json!("stopped")),
            "fault {fault}: {s}"
        );
        sim.wait_stopped("recorded", true);
        assert_eq!(sim.signal("trip")["value"], false, "the sim inputs are at zero");
        sim.run("press");
    }
}

/// Round 3. node.rs:280-290 and runstate.rs `why_at_boot`: a cut of the
/// power while the program runs does not start it again. It comes back
/// stopped and says it was an `unexpected_restart`, saved (that boot
/// writes "stopped" before anything else); the boot after that one finds
/// a stop on record.
#[test]
fn a_power_cycle_of_a_running_program_comes_back_stopped_and_says_so() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_output("lamp", true);
    sim.power_cycle();
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("press"), &json!("stopped")),
        "{s}"
    );
    sim.wait_stopped("unexpected_restart", true);
    assert_eq!(sim.output("lamp"), false);
    sim.power_cycle();
    sim.wait_stopped("recorded", true);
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
        let sim = Start::with(MAP, ("press", PRESS)).start_running();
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
        // Round 3: it comes back stopped; the values are read from a run.
        sim.run("press");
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
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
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

/// Round 3. sequence.rs `job_done` (`Compiled::TooBig` for a list): a
/// checked list that does not fit beside the program stops the program
/// (a list save stops first), loads it again, stopped, and is answered
/// 500 with server.rs:361's words; nothing is stored and nothing restarts.
/// The stop is not written either (`NotSaved { stopped_saved }` from a
/// record the deploy left saying running), so a cut after it is
/// `unexpected_restart`.
#[test]
fn a_map_that_does_not_fit_beside_the_program_is_not_saved() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    assert_eq!(sim.deploy("press", &padded(PRESS, 5000)).status, 201);
    let long = padded_map(MAP_2, 3500);
    sim.pass_check(&long);
    let j = sim.put_map(&long).expect(500);
    assert_eq!(
        j["error"],
        "the list could not be written to flash; nothing was changed and the program is stopped"
    );
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("press"), &json!("stopped")),
        "{s}"
    );
    assert_eq!(sim.stopped()["saved"], false);
    sim.events().take(15);
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.map_text(), MAP);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.source("press"), padded(PRESS, 5000));
    sim.wait_stopped("unexpected_restart", true);
}

/// With no program the list is stored beside an empty one, which is no
/// program at boot (runstate.rs `why_at_boot`: `no_program`).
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
    assert_eq!(sim.stopped()["why"], "no_program");
    // And a program deployed now is kept beside that map.
    sim.deploy("press", PRESS).expect(201);
    sim.power_cycle();
    assert_eq!(sim.state()["run"], "stopped");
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
