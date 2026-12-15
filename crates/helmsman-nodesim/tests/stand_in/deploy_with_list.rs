//! Round 3: `POST /api/deploy`, a program and its I/O list in one request
//! (router.rs `POST /api/deploy`, server.rs:418-454), and the store that
//! no longer reads.

use serde_json::{Value, json};

use crate::fixtures::{BROKEN, LIT, MAP, MAP_2, MAP_BAD, OTHER, PRESS, padded, padded_map};
use crate::harness::{Start, TOKEN, sha256};

const STALE: &str =
    "the I/O list on this node changed since it was read; nothing was deployed. Read it again and redeploy";
const WANT: &str =
    "want {\"name\", \"source\", \"io_map\", \"base_io_map_sha256\"}, all text, and nothing else";
/// server.rs:492-493, 9ed8eabf.
const UNREADABLE_SETTINGS: &str = "the program stored on this node cannot be read, so the settings were not saved and nothing was changed. Deploy a program to repair the store, then save the settings again";
const UNREADABLE_LIST: &str = "the program stored on this node cannot be read, so the list was not saved and nothing was changed. Deploy a program with this list to repair the store";

/// A list change is a planned restart: the program is stopped and written
/// down, the pair is written, the node answers 202 (router.rs
/// `deployed_on_map`) and restarts with the new program on the new list,
/// loaded and stopped (`recorded`) until Run. As for a list save, the new
/// list must have passed a check first (router.rs `save_or_check`; the
/// P4 always has a check in its view, state.rs:337): unchecked, it is 409
/// with the check as it stands, and nothing stops.
#[test]
fn a_deploy_on_a_new_list_restarts_onto_the_pair_stopped() {
    for was_running in [true, false] {
        let sim = Start::with(MAP, ("press", PRESS)).start();
        if was_running {
            sim.run("press");
            sim.set("go", true);
            sim.wait_output("lamp", true);
        }
        let j = sim.deploy_with("other", OTHER, MAP_2, MAP).expect(409);
        assert_eq!(j["check"]["state"], "none", "{j}");
        assert!(
            j["error"]
                .as_str()
                .is_some_and(|e| e.contains("not been checked")),
            "{j}"
        );
        let want = if was_running { "running" } else { "stopped" };
        assert_eq!(sim.state()["run"], want, "an unchecked list stops nothing");
        sim.pass_check(MAP_2);
        let j = sim.deploy_with("other", OTHER, MAP_2, MAP).expect(202);
        assert_eq!(
            j,
            json!({
                "module": "other",
                "action": "deploy",
                "restarting": true,
                "status": { "state": "stopped" },
                "io_map_sha256": sha256(MAP_2),
            }),
            "was running {was_running}"
        );
        sim.wait_boot(2);
        assert_eq!(sim.map_text(), MAP_2);
        assert_eq!(sim.source("other"), OTHER);
        let s = sim.state();
        assert_eq!(
            (&s["module"], &s["run"]),
            (&json!("other"), &json!("stopped")),
            "{s}"
        );
        sim.wait_stopped("recorded", true);
        assert_eq!(sim.get("/api/io_map")["sha256"], sha256(MAP_2));
        sim.run("other");
        sim.wait_signal("mark", true);
    }
}

/// The base is checked before anything else about the list: a stale one
/// is 412 with the node's own `sha256`, and nothing changes or stops.
#[test]
fn a_stale_base_is_412_with_the_current_sha_and_nothing_stops() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    for (base, io_map) in [(MAP_2, MAP_2), (MAP_2, MAP), ("", MAP_2), (MAP_2, "nonsense\n")] {
        let j = sim.deploy_with("other", OTHER, io_map, base).expect(412);
        assert_eq!(
            j,
            json!({ "error": STALE, "io_map_sha256": sha256(MAP) }),
            "base {base:?}"
        );
    }
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.source("press"), PRESS);
}

/// The node's own list as the new one is a plain deploy (router.rs: it
/// is `deploy_source`): 201, no restart.
#[test]
fn a_deploy_on_the_same_list_is_a_plain_deploy() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let j = sim.deploy_with("lit", LIT, MAP, MAP).expect(201);
    assert_eq!(
        j,
        json!({ "module": "lit", "status": { "state": "running" }, "bytes": LIT.len() })
    );
    assert_eq!(sim.output("lamp"), true);
    assert_eq!(sim.boots(), 1);
}

/// Bodies that are not the four texts, and nothing else, are 400 with the
/// reason; a name that is no name, a base that is no SHA-256 and an empty
/// program on a new list too. None stops anything. Without the token: 401.
#[test]
fn a_body_that_is_not_a_deploy_is_refused_and_nothing_stops() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let base = sha256(MAP);
    let send = |body: &str| sim.ask("POST", "/api/deploy", Some(TOKEN), Some("application/json"), body);
    let full = |extra: Value| {
        let mut j = json!({
            "name": "other",
            "source": OTHER,
            "io_map": MAP_2,
            "base_io_map_sha256": base,
        });
        for (k, v) in extra.as_object().unwrap() {
            if v.is_null() {
                j.as_object_mut().unwrap().remove(k);
            } else {
                j[k] = v.clone();
            }
        }
        j.to_string()
    };
    for body in [
        String::new(),
        "{".into(),
        "[]".into(),
        "null".into(),
        full(json!({ "extra": "x" })),
        full(json!({ "name": null })),
        full(json!({ "io_map": null })),
        full(json!({ "source": 5 })),
        full(json!({ "io_map": ["x"] })),
        full(json!({ "base_io_map_sha256": null })),
    ] {
        let r = send(&body);
        assert_eq!(r.status, 400, "{body}: {}", r.text());
        assert_eq!(r.json(), json!({ "error": WANT }), "{body}");
    }
    for bad in [
        base.to_uppercase(),
        base[..63].to_string(),
        format!("{base}0"),
        "g".repeat(64),
    ] {
        let r = send(&full(json!({ "base_io_map_sha256": bad })));
        assert_eq!(r.status, 400, "{bad}: {}", r.text());
        assert_eq!(
            r.json()["error"],
            "base_io_map_sha256 is the I/O list's SHA-256 as 64 lowercase hex digits"
        );
    }
    for name in ["", "a.b", "has space", &"n".repeat(33)] {
        let r = send(&full(json!({ "name": name })));
        assert_eq!(r.status, 400, "{name:?}: {}", r.text());
    }
    let r = send(&full(json!({ "source": " \n" })));
    assert_eq!(r.expect(400), json!({ "error": "empty program" }));
    for token in [None, Some("tok-7f3a91c3")] {
        let r = sim.ask(
            "POST",
            "/api/deploy",
            token,
            Some("application/json"),
            &full(json!({})),
        );
        assert_eq!(r.status, 401, "{token:?}: {}", r.text());
    }
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.map_text(), MAP);
}

/// A list that does not read is 422 naming its line; a program and list
/// too big for a slot is 413; neither stops anything.
#[test]
fn a_bad_or_too_big_list_is_refused_and_nothing_stops() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let j = sim.deploy_with("other", OTHER, MAP_BAD, MAP).expect(422);
    assert!(j["error"].as_str().is_some_and(|e| e.contains("line 3")), "{j}");
    let long = padded_map(MAP_2, 3500);
    sim.pass_check(&long);
    let r = sim.deploy_with("other", &padded(OTHER, 5000), &long, MAP);
    let j = r.expect(413);
    assert!(
        j["error"].as_str().is_some_and(
            |e| e.starts_with("too big to keep on this node: ") && e.ends_with("; nothing was deployed")
        ),
        "{j}"
    );
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(sim.boots(), 1);
}

/// A program that does not compile on a new list: on a running node the
/// list change stopped it first and it stays stopped, 422 with its state
/// (router.rs `deploy_refused_after`, "stopped"); on a stopped node, 422
/// with the lines only. No restart, nothing stored.
#[test]
fn a_program_that_does_not_compile_on_a_new_list_is_refused() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.pass_check(MAP_2);
    let j = sim.deploy_with("press", BROKEN, MAP_2, MAP).expect(422);
    assert_eq!(
        (&j["module"], &j["status"]),
        (&json!("press"), &json!({ "state": "stopped" })),
        "{j}"
    );
    assert_eq!(
        j["error"],
        "the program does not compile, so it was not deployed. The program that was running was stopped before the check and stays stopped: press Run to start it again"
    );
    assert!(j["errors"].as_array().is_some_and(|e| !e.is_empty()), "{j}");
    assert_eq!(sim.state()["run"], "stopped");
    assert_eq!(sim.output("lamp"), false);
    let j = sim.deploy_with("press", BROKEN, MAP_2, MAP).expect(422);
    assert_eq!(j["error"], "the program does not compile", "{j}");
    assert_eq!(j.get("module"), None, "{j}");
    assert_eq!(sim.boots(), 1);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.source("press"), PRESS);
}

/// `POST /flash {"program": "unreadable"}`: both program slots fail their
/// check. Neither a settings save nor a list save goes ahead on such a
/// store (server.rs:253-275, 322-367: the node's own words); a deploy with
/// a list writes a new record and repairs it.
#[test]
fn a_store_that_does_not_read_is_repaired_by_a_deploy_with_its_list() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    let r = sim.ctl("POST", "/flash", r#"{"program":"unreadable"}"#);
    assert_eq!(r.status, 200, "{}", r.text());
    sim.power_cycle();
    let r = sim.ask(
        "PUT",
        "/api/settings",
        Some(TOKEN),
        Some("application/json"),
        r#"{"name":"press-9"}"#,
    );
    assert_eq!(r.expect(500), json!({ "error": UNREADABLE_SETTINGS }));
    sim.pass_check(MAP_2);
    let j = sim.put_map(MAP_2).expect(500);
    assert_eq!(j, json!({ "error": UNREADABLE_LIST }));
    assert_eq!(sim.boots(), 2);
    let base = sim.map_text();
    sim.deploy_with("press", PRESS, MAP_2, &base).expect(202);
    sim.wait_boot(3);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
    sim.wait_stopped("recorded", true);
}

/// `POST /flash` takes exactly `{"program": "unreadable"}`.
#[test]
fn a_flash_body_that_is_not_one_is_refused() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    for body in [
        "",
        "{}",
        "null",
        r#"{"program":"bad"}"#,
        r#"{"program":"Unreadable"}"#,
        r#"{"program":1}"#,
        r#"{"program":"unreadable","list":"unreadable"}"#,
    ] {
        let r = sim.ctl("POST", "/flash", body);
        assert_eq!(r.status, 400, "{body}: {}", r.text());
    }
    sim.power_cycle();
    assert_eq!(sim.source("press"), PRESS, "nothing was armed");
}

/// server.rs:418-454 (P4), the texts at 488-493 and router.rs
/// `deploy_on_map_not_saved`: a deploy on a new list whose frame write
/// fails is 500 and the node does not restart. It reads the store to say
/// which: nothing landed (`refuse`), or the pair is on flash all the same
/// (`half`: "they are there now ... the new program and list load at the
/// node's next restart"). The program before is loaded again, stopped, on
/// the list it runs; a cut of the power loads what flash holds.
#[test]
fn a_deploy_on_a_new_list_not_confirmed_says_whether_the_pair_landed() {
    const NOT_SAVED: &str = "the program and the list could not be written to flash; nothing was changed and the program is stopped";
    const LANDED: &str = "the node could not confirm that the program and the list were written to flash, but they are there now; it did not restart onto them. The program that was loaded before, if any, is loaded again, stopped, and the new program and list load at the node's next restart. A program deployed before then is stored with the list the node runs on now, which replaces them";
    for (mode, landed) in [("refuse", false), ("half", true)] {
        let sim = Start::with(MAP, ("press", PRESS)).start_running();
        sim.pass_check(MAP_2);
        sim.fault(&json!({ "step": "save", "mode": mode }));
        let r = sim.deploy_with("other", OTHER, MAP_2, MAP);
        let want = if landed { LANDED } else { NOT_SAVED };
        assert_eq!(r.expect(500), json!({ "error": want }), "{mode}");
        // Longer than a restart takes to begin.
        sim.events().take(15);
        assert_eq!(sim.boots(), 1, "{mode}: it did not restart");
        assert_eq!(sim.map_text(), MAP, "{mode}: it runs on the list it had");
        let s = sim.state();
        assert_eq!(
            (&s["module"], &s["run"]),
            (&json!("press"), &json!("stopped")),
            "{mode}: {s}"
        );
        if !landed {
            // Loaded, so a Run starts it ("nothing was changed").
            sim.run("press");
            sim.control("press", "stop").expect(200);
        }
        sim.power_cycle();
        let (map, name, source) = if landed {
            (MAP_2, "other", OTHER)
        } else {
            (MAP, "press", PRESS)
        };
        assert_eq!(sim.map_text(), map, "{mode}: what flash holds");
        assert_eq!(sim.source(name), source, "{mode}");
        assert_eq!(sim.state()["run"], "stopped", "{mode}");
    }
}

/// Card `handwritten-profile-channel-check`: the stand-in refuses a hand-written
/// `profile=moxa-e1213` line whose point is past the profile's channels, and a
/// profile it does not have, as a Skipper does: 422 naming the line, nothing
/// stops and nothing is stored.
#[test]
fn a_hand_written_profile_line_with_a_missing_channel_or_profile_is_refused_and_nothing_stops() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let head = "device e enip-io 192.168.254.61 profile=moxa-e1213 rpi_ms=100\n";
    for (list, line) in [
        (format!("{head}out lamp bool e do:8\n"), 2),
        (format!("{head}out lamp bool e do:99\n"), 2),
        (format!("{head}in  go bool e di:12\n"), 2),
        (
            "device e enip-io 192.168.254.61 profile=nosuch rpi_ms=100\nin  go bool e di:0\n".to_string(),
            1,
        ),
    ] {
        let j = sim.deploy_with("other", OTHER, &list, MAP).expect(422);
        assert!(
            j["error"]
                .as_str()
                .is_some_and(|e| e.contains(&format!("line {line}"))),
            "{list}: {j}"
        );
        assert_eq!(sim.state()["run"], "running", "{list}");
        assert_eq!(sim.map_text(), MAP, "{list}");
        assert_eq!(sim.boots(), 1, "{list}");
    }
}
