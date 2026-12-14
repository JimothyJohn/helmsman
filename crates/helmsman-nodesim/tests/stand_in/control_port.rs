//! The control port: faults, the request log, the node's state, device
//! answers. Its shapes are this crate's own (card `node-sim`); what a
//! refusal says is the node's.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixtures::{MAP, MAP_2, OTHER, PRESS};
use crate::harness::{Reply, Sim, Start, TOKEN, find, request, request_to, try_raw, wait, when};

/// Every step a fault can be armed for.
const STEPS: [&str; 5] = ["deploy", "check", "save", "control", "module"];

/// The request of a step, as a page sends it, against [`MAP`] and [`PRESS`]:
/// each would change something if it were carried out.
fn sent(step: &str) -> Vec<u8> {
    let text = Some("text/plain");
    match step {
        "deploy" => request("PUT", "/api/modules/other", Some(TOKEN), text, OTHER.as_bytes()),
        "check" => request("POST", "/api/io_map/check", Some(TOKEN), text, MAP.as_bytes()),
        "save" => request("PUT", "/api/io_map", Some(TOKEN), text, MAP_2.as_bytes()),
        "control" => request("POST", "/api/modules/press/stop", Some(TOKEN), None, b""),
        "module" => request("GET", "/api/modules/press", None, None, b""),
        other => panic!("no step {other}"),
    }
}

/// As the log writes the step's request.
fn line(step: &str, status: &str) -> String {
    let what = match step {
        "deploy" => "PUT /api/modules/other",
        "check" => "POST /api/io_map/check",
        "save" => "PUT /api/io_map",
        "control" => "POST /api/modules/press/stop",
        "module" => "GET /api/modules/press",
        other => panic!("no step {other}"),
    };
    format!("{what} {status}")
}

/// A node that has run a while, with `latched` set (so a restart of the
/// program would show) and a passed check of [`MAP_2`] (so a save would be
/// carried out).
fn ready() -> Sim {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.set("go", false);
    sim.wait_signal("lamp", false);
    sim.pass_check(MAP_2);
    sim
}

/// Nothing of any step was carried out on a [`ready`] node.
#[track_caller]
fn untouched(sim: &Sim, step: &str) {
    let s = sim.state();
    assert_eq!(
        (&s["boots"], &s["module"], &s["run"]),
        (&json!(1), &json!("press"), &json!("running")),
        "{step}: {s}"
    );
    sim.wait_scans(20);
    assert_eq!(
        sim.signal("latched")["value"],
        true,
        "{step}: the program was restarted"
    );
    assert_eq!(sim.map_text(), MAP, "{step}");
    let c = sim.get("/api/io_map/check");
    assert_eq!(
        (&c["state"], &c["text"]),
        (&json!("done"), &json!(MAP_2)),
        "{step}: {c}"
    );
}

/// The step done as if no fault had ever been armed.
#[track_caller]
fn carried_out(sim: &Sim, step: &str, r: &Reply) {
    let status = match step {
        "deploy" => 201,
        "check" => 202,
        _ => 200,
    };
    assert_eq!(r.status, status, "{step}: {}", r.text());
    match step {
        "deploy" => assert_eq!(sim.source("other"), OTHER),
        "check" => assert_eq!(sim.wait_checked()["text"], MAP),
        "save" => {
            sim.wait_boot(2);
            assert_eq!(sim.map_text(), MAP_2);
        }
        "control" => assert_eq!(sim.state()["run"], "stopped"),
        _ => assert_eq!(r.json()["source"], PRESS),
    }
}

/// The node's words for a list save that did not land (server.rs:361).
const NOT_WRITTEN: &str =
    "the list could not be written to flash; nothing was changed and the program is stopped";
/// server.rs:489 and 490, 9ed8eabf.
const LIST_LANDED: &str = "the node could not confirm that the list was written to flash, but it is there now; it did not restart onto it. The program is stopped, on the list it had until the node restarts, and the new list loads at the next restart. A program deployed before then is stored with the list the node runs on now, which replaces the new one";
const DIVERGED_LIST: &str = "the list was not saved and nothing was changed: the stored program is not the one this node is running, since a deploy did not fit or a save could not be confirmed. Deploy a program that fits, or restart the node, then save the list again";

/// What the node itself says when it has not done the step: server.rs's
/// check (a check under way), router.rs's module read (no such module).
///
/// A deploy or a control has no refusal of its own to arm: theirs come
/// from the sequence (`POST /scan` and the start budget make real ones,
/// `holds.rs` and `starts.rs`), and a save's is below.
#[test]
fn a_refusal_is_the_nodes_own_and_nothing_is_carried_out() {
    for (step, status, error) in [
        ("check", 409, "a check is already running"),
        ("module", 404, "no such module on this node"),
    ] {
        let sim = ready();
        sim.fault(&json!({ "step": step, "mode": "refuse", "times": 2 }));
        for _ in 0..2 {
            let r = try_raw(sim.api, &sent(step)).unwrap_or_else(|| panic!("{step}: no reply"));
            assert_eq!(r.status, status, "{step}: {}", r.text());
            assert_eq!(r.json(), json!({ "error": error }), "{step}");
            assert_eq!(r.header("access-control-allow-origin"), Some("*"), "{step}");
        }
        assert_eq!(sim.logged(&line(step, &status.to_string())), 2, "{step}");
        untouched(&sim, step);
        // It was armed for two.
        let r = try_raw(sim.api, &sent(step)).unwrap();
        carried_out(&sim, step, &r);
    }
}

/// Round 3. A list save stops the program and writes that down before it
/// writes the list (sequence.rs, `Ask::Save(Save::Map)`), and #761 judges
/// the list's write by what the slots read back (flash.rs:304-327):
///
/// - `refuse`: the write failed and flash holds what it held. 500 with
///   the node's words, no restart, the program stopped, the old list in
///   force. The stop is not on flash: a list save writes "stopped" only in
///   its own frame (sequence.rs: the zeros, then `Phase::Frame`, and a
///   frame that failed ends the job), so the record still says running
///   and the next boot, on the old list, says `unexpected_restart`.
/// - `refuse_written`: the driver said it failed but the record reads
///   back whole: it counts as written, so the save goes on to its reply
///   and its restart, onto the new list, stopped.
#[test]
fn a_save_is_judged_by_what_flash_reads_back() {
    let sim = ready();
    sim.fault(&json!({ "step": "save", "mode": "refuse" }));
    let r = try_raw(sim.api, &sent("save")).expect("a reply");
    assert_eq!(r.status, 500, "{}", r.text());
    assert_eq!(r.json(), json!({ "error": NOT_WRITTEN }));
    assert_eq!(r.header("access-control-allow-origin"), Some("*"));
    assert_eq!(sim.logged(&line("save", "500")), 1);
    // Longer than a restart takes to begin.
    sim.events().take(15);
    let s = sim.state();
    assert_eq!(
        (&s["boots"], &s["module"], &s["run"]),
        (&json!(1), &json!("press"), &json!("stopped")),
        "{s}"
    );
    assert_eq!(sim.stopped()["saved"], false);
    assert_eq!(sim.output("lamp"), false);
    assert_eq!(sim.map_text(), MAP);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.source("press"), PRESS);
    sim.wait_stopped("unexpected_restart", true);

    let sim = ready();
    sim.fault(&json!({ "step": "save", "mode": "refuse_written" }));
    let j = sim.put_map(MAP_2).expect(200);
    assert_eq!(j, json!({ "saved": true, "restarting": true }));
    sim.wait_boot(2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.state()["run"], "stopped");
    sim.wait_stopped("recorded", true);
}

/// Round 3. `half`: the list's frame lands in its slot, the other slot no
/// longer reads, and the driver reports an error. server.rs:342-363 reads
/// the store and finds the new list there: 500 with `LIST_LANDED`, no
/// restart, the program stopped on the list it had. From then on what is
/// stored differs from what runs, and a list save is refused before
/// anything stops (server.rs:184-196, 322-333: `DIVERGED_LIST`), a running
/// program left running. A cut of the power loads what is stored: the
/// new list, stopped.
#[test]
fn a_save_that_landed_but_was_not_confirmed_is_said_and_holds_off_the_next_save() {
    let sim = ready();
    sim.fault(&json!({ "step": "save", "mode": "half" }));
    let j = sim.put_map(MAP_2).expect(500);
    assert_eq!(j, json!({ "error": LIST_LANDED }));
    sim.events().take(15);
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.map_text(), MAP, "it runs on the list it had");
    assert_eq!(sim.state()["run"], "stopped");
    sim.run("press");
    sim.pass_check(MAP_2);
    let j = sim.put_map(MAP_2).expect(500);
    assert_eq!(j, json!({ "error": DIVERGED_LIST }));
    assert_eq!(sim.state()["run"], "running", "refused before anything stops");
    assert_eq!(sim.boots(), 1);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.state()["run"], "stopped");
    assert_eq!(sim.stopped()["saved"], true);
    // And the list is saved as ever once what runs is what is stored.
    sim.save(MAP);
    assert_eq!(sim.map_text(), MAP);
}

/// Round 3. After a `half` save a plain deploy is stored with the list
/// the node runs on (node.rs:1001-1005 and 1086-1091; `LIST_LANDED` says
/// so): the new list on flash is replaced, and the next boot has the old
/// list with the new program.
#[test]
fn a_deploy_after_a_save_that_landed_stores_the_list_that_runs() {
    let sim = ready();
    sim.fault(&json!({ "step": "save", "mode": "half" }));
    assert_eq!(sim.put_map(MAP_2).status, 500);
    sim.deploy("other", OTHER).expect(201);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.source("other"), OTHER);
    assert_eq!(sim.state()["run"], "stopped");
}

/// A page on any site can send a simple POST to a loopback address, and
/// one whose name has been pointed at 127.0.0.1 can read the replies too.
/// A browser says where such a request comes from (`Origin`) or what name
/// it used (`Host`): either is refused, and does nothing. The API port is
/// the node's, and takes both as the node does.
#[test]
fn the_control_port_takes_nothing_from_a_web_page() {
    let sim = ready();
    let own = sim.control.to_string();
    let port = sim.control.port();
    let mut heads: Vec<String> = [
        "Origin: http://evil.example".to_string(),
        "Origin: null".into(),
        "Origin:".into(),
        "ORIGIN: https://evil.example".into(),
        format!("Origin: http://{own}"),
        format!("Origin: http://{}", sim.api),
    ]
    .iter()
    .map(|origin| format!("Host: {own}\r\n{origin}\r\n"))
    .collect();
    heads.extend(
        [
            String::new(),
            "skipper".into(),
            "evil.example".into(),
            format!("evil.example:{port}"),
            format!("{own}.evil.example"),
            format!("evil.example@{own}"),
            "127.0.0.1".into(),
            format!("0.0.0.0:{port}"),
            sim.api.to_string(),
        ]
        .iter()
        .map(|host| format!("Host: {host}\r\n")),
    );
    // No name at all is not its own name either (brief R5).
    heads.push(String::new());
    // Two names are one too many, whichever comes first.
    heads.push(format!("Host: {own}\r\nHost: evil.example\r\n"));
    heads.push(format!("Host: evil.example\r\nHost: {own}\r\n"));

    let requests = [
        ("POST", "/power-cycle", ""),
        (
            "POST",
            "/faults",
            r#"{"step":"module","mode":"drop","times":1000}"#,
        ),
        ("POST", "/devices", r#"{"name":"rio","answer":"down"}"#),
        ("POST", "/scan", r#"{"hold":"store"}"#),
        ("POST", "/clock", r#"{"advance_ms":60000}"#),
        ("POST", "/flash", r#"{"program":"unreadable"}"#),
        ("DELETE", "/faults", ""),
        ("DELETE", "/devices", ""),
        ("OPTIONS", "/faults", ""),
        ("GET", "/state", ""),
        ("GET", "/log", ""),
        ("GET", "/outputs", ""),
        ("GET", "/scan", ""),
        ("GET", "/nothing", ""),
    ];
    sim.fault(&json!({ "step": "control", "mode": "drop" }));
    for head in &heads {
        for (method, path, body) in requests {
            for ctype in ["text/plain", "application/x-www-form-urlencoded"] {
                let raw = format!(
                    "{method} {path} HTTP/1.1\r\n{head}Content-Type: {ctype}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let r = try_raw(sim.control, raw.as_bytes())
                    .unwrap_or_else(|| panic!("no reply to {method} {path} with {head:?}"));
                assert_eq!(r.status, 403, "{method} {path} with {head:?}: {}", r.text());
                assert!(
                    r.json()["error"].as_str().is_some_and(|e| !e.is_empty()),
                    "{}",
                    r.text()
                );
                assert_eq!(r.json().as_object().unwrap().len(), 1, "{}", r.text());
                assert!(
                    !r.head.to_ascii_lowercase().contains("access-control-"),
                    "{}",
                    r.head
                );
            }
        }
    }
    // None of it did anything, and the fault that was armed still is.
    assert_eq!(sim.scan(), json!({ "hold": null, "waiting": null }));
    assert_eq!(find(&sim.get("/api/devices"), "rio")["state"], "up");
    assert_eq!(sim.source("press"), PRESS);
    untouched(&sim, "a web page");
    assert!(try_raw(sim.api, &sent("control")).is_none());

    let page = "GET /api/node HTTP/1.1\r\nHost: evil.example\r\nOrigin: http://evil.example\r\n\r\n";
    let r = try_raw(sim.api, page.as_bytes()).expect("a reply to a page on the API");
    assert_eq!(
        (r.status, r.header("access-control-allow-origin")),
        (200, Some("*"))
    );
}

/// A dropped request gets no reply at all, is logged with no status, and
/// was not carried out. `times` is 1 unless given.
#[test]
fn a_drop_closes_without_a_reply_and_nothing_is_carried_out() {
    for step in STEPS {
        let sim = ready();
        sim.fault(&json!({ "step": step, "mode": "drop" }));
        let r = try_raw(sim.api, &sent(step));
        assert!(r.is_none(), "{step}: {r:?}");
        assert_eq!(sim.logged(&line(step, "null")), 1, "{step}: {:?}", sim.log());
        untouched(&sim, step);
        let r = try_raw(sim.api, &sent(step)).unwrap();
        carried_out(&sim, step, &r);
    }
}

/// A delayed request is carried out first and answered late: what it did
/// is there for others to see while its reply is not. The reply goes when
/// `ms` are up, or at once when the faults are cleared.
///
/// Round 3: a save is the exception. The node waits for its reply to
/// leave for at most a second (node.rs:77-78 `FLUSH_WAIT`, 818-831) and
/// then restarts all the same, so a save's delayed reply never comes: the
/// connection ends with the restart, and the node is back on the new
/// list, stopped.
#[test]
fn a_delay_carries_the_request_out_and_answers_late() {
    for step in STEPS {
        let sim = ready();
        sim.fault(&json!({ "step": step, "mode": "delay", "ms": 600_000 }));
        let raw = sent(step);
        let api = sim.api;
        let asked = std::thread::spawn(move || try_raw(api, &raw));
        wait("the request to be logged", || {
            when(sim.logged(&line(step, "null")) == 1, sim.log())
        });
        match step {
            "deploy" => {
                wait("the deploy to have run", || {
                    let s = sim.state();
                    when(s["module"] == "other" && s["run"] == "running", s)
                });
            }
            "check" => {
                wait("the check to have finished", || {
                    let c = sim.get("/api/io_map/check");
                    when(c["text"] == MAP && c["state"] == "done", c)
                });
            }
            "control" => {
                sim.wait_run("stopped");
            }
            "save" => {
                sim.wait_boot(2);
                assert_eq!(sim.map_text(), MAP_2);
                assert_eq!(sim.state()["run"], "stopped");
                let r = asked.join().unwrap();
                assert!(r.is_none(), "a reply from before the restart: {r:?}");
                continue;
            }
            "module" => untouched(&sim, step),
            other => panic!("no step {other}"),
        }
        assert!(!asked.is_finished(), "{step}: answered already");
        assert_eq!(sim.logged(&line(step, "null")), 1, "{step}");
        assert_eq!(sim.boots(), 1, "{step}");

        let r = sim.ctl("DELETE", "/faults", "");
        assert_eq!(r.status, 200, "{}", r.text());
        let r = asked
            .join()
            .unwrap_or_else(|_| panic!("{step}: the request's client gave up (see its panic above)"))
            .unwrap_or_else(|| panic!("{step}: no reply after the delay"));
        carried_out(&sim, step, &r);
        wait("the log to have its status", || {
            when(
                sim.logged(&line(step, &r.status.to_string())) >= 1 && sim.logged(&line(step, "null")) == 0,
                sim.log(),
            )
        });
    }
}

#[test]
fn a_delay_lasts_its_ms() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.fault(&json!({ "step": "module", "mode": "delay", "ms": 700, "times": 1 }));
    let asked = Instant::now();
    assert_eq!(sim.source("press"), PRESS);
    // Only from below.
    assert!(
        asked.elapsed() >= Duration::from_millis(700),
        "{:?}",
        asked.elapsed()
    );
}

/// A fault is for requests the node would have carried out. One it turns
/// away itself gets the node's own answer, and uses up no fault: the token
/// rules hold with a fault armed.
#[test]
fn a_request_the_node_turns_away_itself_meets_no_fault() {
    let sim = ready();
    for step in ["deploy", "check", "save", "control"] {
        sim.fault(&json!({ "step": step, "mode": "drop" }));
    }
    let text = Some("text/plain");
    for token in [None, Some("tok-7f3a91c3")] {
        for (method, path, body) in [
            ("PUT", "/api/modules/other", OTHER),
            ("POST", "/api/io_map/check", MAP),
            ("PUT", "/api/io_map", MAP_2),
            // A Stop needs no token (docs/EDGE.md, Nick 2026-12-13), so
            // it is no request the node turns away: Restart stands in.
            ("POST", "/api/modules/press/restart", ""),
        ] {
            assert_eq!(
                sim.ask(method, path, token, text, body).status,
                401,
                "{method} {path}"
            );
        }
    }
    assert_eq!(sim.deploy("other", " ").status, 400);
    // A Stop by any name is the program's (router.rs); a Run is not.
    assert_eq!(sim.control("nobody", "run").status, 404);
    assert_eq!(sim.put_map("nonsense\n").status, 422);
    assert_eq!(sim.start_check("nonsense\n").status, 422);
    assert_eq!(sim.put_map(MAP).status, 409, "that text was not checked");
    // Each is still armed.
    for step in ["deploy", "check", "save", "control"] {
        assert!(try_raw(sim.api, &sent(step)).is_none(), "{step}");
    }
    untouched(&sim, "all");
}

/// Faults are the test's, not the node's: they outlive a restart. One step
/// holds one fault, the last one armed, and the others are their own.
#[test]
fn a_fault_outlives_a_restart_is_replaced_by_the_next_and_is_cleared() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.fault(&json!({ "step": "check", "mode": "refuse", "times": 5 }));
    sim.fault(&json!({ "step": "control", "mode": "drop", "times": 5 }));
    sim.power_cycle();
    assert_eq!(sim.start_check(MAP).status, 409);
    assert_eq!(sim.get("/api/io_map/check")["state"], "none");
    sim.fault(&json!({ "step": "check", "mode": "drop", "times": 1 }));
    assert!(try_raw(sim.api, &sent("check")).is_none());
    sim.pass_check(MAP);
    assert!(try_raw(sim.api, &sent("control")).is_none());
    let r = sim.ctl("DELETE", "/faults", "");
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(sim.control("press", "stop").status, 200);
}

/// A body that is not exactly a fault, or a device's answer, is 400 with
/// the reason, and arms nothing: a test with a typo fails there and not
/// three steps later.
#[test]
fn a_garbage_body_is_refused_and_arms_nothing() {
    let sim = ready();
    let deep = "[".repeat(8000);
    for body in [
        "",
        "garbage",
        "null",
        "[]",
        "{}",
        "{\"step\":\"deploy\"",
        &deep,
        r#"{"step":"deploy"}"#,
        r#"{"mode":"refuse"}"#,
        r#"{"step":"reboot","mode":"refuse"}"#,
        r#"{"step":"Deploy","mode":"refuse"}"#,
        r#"{"step":"deploy","mode":"explode"}"#,
        r#"{"step":1,"mode":"refuse"}"#,
        r#"{"step":["deploy"],"mode":"refuse"}"#,
        r#"{"step":"deploy","mode":"delay"}"#,
        r#"{"step":"deploy","mode":"delay","ms":-1}"#,
        r#"{"step":"deploy","mode":"delay","ms":1.5}"#,
        r#"{"step":"deploy","mode":"delay","ms":"5"}"#,
        r#"{"step":"deploy","mode":"delay","ms":18446744073709551615}"#,
        r#"{"step":"deploy","mode":"drop","times":0}"#,
        r#"{"step":"deploy","mode":"drop","times":-1}"#,
        r#"{"step":"deploy","mode":"drop","times":"2"}"#,
        r#"{"step":"deploy","mode":"drop","tims":2}"#,
        // Their refusals are the sequence's (see above).
        r#"{"step":"deploy","mode":"refuse"}"#,
        r#"{"step":"control","mode":"refuse"}"#,
        // Only a save's write is judged by what flash reads back.
        r#"{"step":"deploy","mode":"refuse_written"}"#,
        r#"{"step":"control","mode":"refuse_written"}"#,
        r#"{"step":"check","mode":"refuse_written"}"#,
        r#"{"step":"module","mode":"refuse_written"}"#,
        r#"{"step":"deploy","mode":"half"}"#,
        r#"{"step":"control","mode":"half"}"#,
        r#"{"step":"check","mode":"half"}"#,
        r#"{"step":"module","mode":"half"}"#,
    ] {
        let shown = &body[..body.len().min(60)];
        let r = sim.ctl("POST", "/faults", body);
        assert_eq!(r.status, 400, "{shown}: {}", r.text());
        assert!(
            r.json()["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{shown}: {}",
            r.text()
        );
    }
    for body in [
        "",
        "{}",
        r#"{"name":"rio"}"#,
        r#"{"answer":"down"}"#,
        r#"{"name":"","answer":"down"}"#,
        r#"{"name":7,"answer":"down"}"#,
        r#"{"name":"rio","answer":"maybe"}"#,
        r#"{"name":"rio","answer":"down","error":5}"#,
        r#"{"name":"rio","answer":"down","eror":"x"}"#,
    ] {
        let r = sim.ctl("POST", "/devices", body);
        assert_eq!(r.status, 400, "{body}: {}", r.text());
    }
    let bytes = request_to(
        &sim.control.to_string(),
        "POST",
        "/faults",
        None,
        Some("application/json"),
        b"{\"step\":\"\xff\xfe\"}",
    );
    assert_eq!(try_raw(sim.control, &bytes).map(|r| r.status), Some(400));

    assert_eq!(find(&sim.get("/api/devices"), "rio")["state"], "up");
    untouched(&sim, "garbage");
    for step in ["module", "deploy"] {
        let r = try_raw(sim.api, &sent(step)).unwrap_or_else(|| panic!("{step}: dropped"));
        carried_out(&sim, step, &r);
    }
}

/// The log is what the API was asked, in order, with the status it gave:
/// a script can tell what a page did. It has the method, the path and the
/// status and nothing else: no header, no query, no body, no token. It
/// goes on across a restart.
#[test]
fn the_log_has_each_request_in_order_and_no_secret() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    assert_eq!(sim.log(), [""; 0]);
    let secret = format!("/api/modules?token={TOKEN}&x=1");
    assert_eq!(sim.ask("GET", &secret, Some(TOKEN), None, "").status, 200);
    assert_eq!(
        sim.ask("OPTIONS", "/api/modules/press", None, None, "").status,
        204
    );
    assert_eq!(
        sim.ask("PUT", "/api/modules/press", None, None, PRESS).status,
        401
    );
    assert_eq!(sim.control("press", "stop").status, 200);
    assert_eq!(
        sim.ask("DELETE", "/api/modules/press", None, None, "").status,
        405
    );
    let form = format!("map=x&auth={TOKEN}");
    assert_eq!(sim.ask("POST", "/io_map", None, None, &form).status, 422);
    drop(sim.events());
    sim.fault(&json!({ "step": "deploy", "mode": "drop" }));
    assert!(
        sim.attempt("PUT", "/api/modules/press", Some(TOKEN), None, PRESS)
            .is_none()
    );
    sim.power_cycle();
    let log = sim.log();
    let want = [
        "GET /api/modules 200",
        "OPTIONS /api/modules/press 204",
        "PUT /api/modules/press 401",
        "POST /api/modules/press/stop 200",
        "DELETE /api/modules/press 405",
        "POST /io_map 422",
        "GET /api/events 200",
        "PUT /api/modules/press null",
        // The wait for the next boot.
        "GET /api/node 200",
    ];
    assert_eq!(log, want);

    let raw = sim.ctl("GET", "/log", "");
    assert!(!raw.text().contains(TOKEN), "{}", raw.text());
    for entry in raw.json().as_array().unwrap() {
        let mut keys: Vec<&String> = entry.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["method", "path", "status"], "{entry}");
    }
    for path in ["/state", "/outputs"] {
        let text = sim.ctl("GET", path, "").text();
        assert!(!text.contains(TOKEN), "{path}: {text}");
    }
}

/// The state is four fields, and the outputs are the running map's `out`
/// points by name, numbers as numbers.
#[test]
fn the_state_and_the_outputs_have_their_shape() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    let s = sim.state();
    let mut keys: Vec<&String> = s.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, ["boots", "module", "run", "scans"], "{s}");
    sim.set("gain", 0.25);
    sim.wait_output("twice", 0.5);
    let o = sim.ctl("GET", "/outputs", "").expect(200);
    let mut names: Vec<&String> = o.as_object().unwrap().keys().collect();
    names.sort();
    assert_eq!(names, ["echo", "lamp", "tally", "twice"], "{o}");
    assert!(
        o["lamp"].is_boolean() && o["tally"].is_i64() && o["twice"].is_f64(),
        "{o}"
    );
    let none = Start::default().start();
    let s = none.state();
    assert_eq!((&s["module"], &s["scans"]), (&Value::Null, &json!(0)), "{s}");
    let o = none.ctl("GET", "/outputs", "").expect(200);
    assert_eq!(o["do0"], false, "the factory map's outputs: {o}");
}

/// P4 flash.rs `write_settings`: a driver error returns before any
/// read-back, so a settings write that failed is failed even when its
/// record landed (server.rs:253-275, router.rs `settings_not_saved`): 500,
/// no restart, the settings in use unchanged. The record that landed is
/// the newer of the two (settings.rs `next`), so the next boot is on it;
/// one refused leaves the old settings for the next boot.
#[test]
fn a_settings_write_that_failed_but_landed_is_in_force_from_the_next_boot() {
    for (mode, landed) in [("refuse", false), ("refuse_written", true)] {
        let sim = Start::with(MAP, ("press", PRESS)).start_running();
        let name = sim.get("/api/settings")["name"].clone();
        assert_ne!(name, json!("press-9"));
        sim.fault(&json!({ "step": "save", "mode": mode }));
        let r = sim.ask(
            "PUT",
            "/api/settings",
            Some(TOKEN),
            Some("application/json"),
            r#"{"name":"press-9"}"#,
        );
        let j = r.expect(500);
        if !landed {
            assert_eq!(
                j,
                json!({ "error": "the settings could not be written to flash; nothing was changed and the program is stopped" })
            );
        }
        // Longer than a restart takes to begin.
        sim.events().take(15);
        assert_eq!(sim.boots(), 1, "{mode}: it did not restart");
        assert_eq!(sim.get("/api/settings")["name"], name, "{mode}: in use");
        assert_eq!(sim.state()["run"], "stopped", "{mode}");
        sim.power_cycle();
        let want = if landed { json!("press-9") } else { name };
        assert_eq!(sim.get("/api/settings")["name"], want, "{mode}: the next boot");
    }
}

/// The brief (S11): a fault is for requests the node would carry out. One
/// the node refuses outright is answered at once as the firmware answers
/// it and uses no fault up: the next request of that step the node takes
/// is the one that meets it. Refused while a list save is under way, a
/// start is 503 restarting (sequence.rs `held`: a save's job is a
/// restart); while a Run waits on its write, 503 busy (router.rs
/// `refusal`).
#[test]
fn a_request_refused_while_a_save_runs_meets_no_fault_and_leaves_it_armed() {
    const RESTARTING: &str = "the node is restarting; nothing was changed. Try again when it is back";
    const BUSY: &str =
        "the node is busy with another start, deploy or save; nothing was changed. Try again in a moment";
    let deploy = || {
        request(
            "PUT",
            "/api/modules/other",
            Some(TOKEN),
            Some("text/plain"),
            OTHER.as_bytes(),
        )
    };
    let run = || request("POST", "/api/modules/press/run", Some(TOKEN), None, b"");
    for (window, refused) in [("save", RESTARTING), ("run", BUSY)] {
        for (step, mode) in [
            ("deploy", "drop"),
            ("deploy", "delay"),
            ("control", "drop"),
            ("control", "delay"),
        ] {
            let at = format!("{step} {mode} while a {window} waits");
            let raw = if step == "deploy" { deploy() } else { run() };
            let sim = ready();
            if window == "run" {
                sim.control("press", "stop").expect(200);
            }
            sim.hold(Some("store"));
            let api = sim.api;
            let first = if window == "save" { sent("save") } else { run() };
            let waits = std::thread::spawn(move || try_raw(api, &first));
            sim.wait_waiting("write");
            let mut fault = json!({ "step": step, "mode": mode });
            if mode == "delay" {
                fault["ms"] = json!(20_000);
            }
            sim.fault(&fault);
            let asked = Instant::now();
            let r = try_raw(sim.api, &raw);
            let took = asked.elapsed();
            let r = r.unwrap_or_else(|| panic!("{at}: no reply to a request the node refuses"));
            assert_eq!(r.status, 503, "{at}: {}", r.text());
            assert_eq!(r.json(), json!({ "error": refused }), "{at}");
            assert!(took < Duration::from_secs(10), "{at}: refused after {took:?}");

            sim.hold(None);
            let _ = waits.join();
            if window == "save" {
                sim.wait_boot(2);
            } else {
                sim.wait_run("running");
            }
            if mode == "drop" {
                let r = try_raw(sim.api, &raw);
                assert!(r.is_none(), "{at}: the refusal used the fault up: {r:?}");
                let s = sim.state();
                let run = if window == "save" { "stopped" } else { "running" };
                assert_eq!(
                    (&s["module"], &s["run"]),
                    (&json!("press"), &json!(run)),
                    "{at}: the dropped request was carried out: {s}"
                );
            }
        }
    }
}

/// `GET /state` is one boot (brief S3: boots, module, run and scans as
/// that boot shows them). Every boot comes back stopped (Round 3), so a
/// reply whose count is past the cut and that says running, or carries as
/// many scans as the boot that was cut had, pairs the new count with the
/// boot before it.
#[test]
fn the_state_never_pairs_a_new_boot_count_with_the_boot_before() {
    let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(20).start_running();
    for round in 0..20 {
        sim.wait_scans(30);
        let before = sim.state();
        assert_eq!(before["run"], "running", "round {round}: {before}");
        let n = before["boots"].as_u64().unwrap();
        let scans = before["scans"].as_u64().unwrap();
        let back = AtomicBool::new(false);
        std::thread::scope(|s| {
            // Readers on their own connections, so one is always asking
            // as the next boot takes over.
            let readers: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        let mut bad = None;
                        while !back.load(Ordering::Relaxed) && bad.is_none() {
                            let s = sim.state();
                            if s["boots"].as_u64() > Some(n)
                                && (s["run"] == "running" || s["scans"].as_u64() >= Some(scans))
                            {
                                bad = Some(s);
                            }
                        }
                        bad
                    })
                })
                .collect();
            sim.cut_power();
            wait("the next boot to serve its API", || {
                when(sim.boots() > n, ())?;
                match sim.attempt("GET", "/api/node", None, None, "") {
                    Some(r) => when(r.status == 200, r.status),
                    None => Err("no reply from the API".into()),
                }
            });
            back.store(true, Ordering::Relaxed);
            for r in readers {
                if let Some(s) = r.join().unwrap() {
                    panic!("round {round}: {s} has the count of a new boot and the state of {before}");
                }
            }
        });
        sim.run("press");
    }
}

/// A hold asked for while the node restarts is refused with a 409 that
/// says so (decided 2026-12-12, after review), and a reset always
/// completes: the next boot serves its API, holds nothing, and takes the
/// next power cycle. The program was running, so the next boot has
/// "stopped" to write down before its API is up.
#[test]
fn a_hold_asked_for_while_the_node_restarts_is_refused_and_the_reset_completes() {
    for hold in ["step", "store"] {
        let sim = Start::with(MAP, ("press", PRESS)).reboot_ms(1500).start_running();
        sim.cut_power();
        let r = sim.ctl("POST", "/scan", &json!({ "hold": hold }).to_string());
        assert_eq!(r.status, 409, "{hold}: {}", r.text());
        assert!(
            r.json()["error"].as_str().is_some_and(|e| e.contains("restart")),
            "{hold}: {}",
            r.text()
        );
        sim.wait_boot(2);
        assert_eq!(sim.scan(), json!({ "hold": null, "waiting": null }), "{hold}");
        sim.power_cycle();
        sim.wait_stopped("recorded", true);
    }
}
