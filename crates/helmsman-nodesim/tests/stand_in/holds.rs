//! Round 3: the holds of `POST /scan`, and what the firmware of #761 does
//! with requests that meet a slow step.
//!
//! The firmware takes every request through nodecore's `Sequence` in one
//! lock hold (server.rs:179-215): a Stop is always taken and zeroes the
//! outputs before that returns, a start, deploy or save is a job, one at a
//! time. The Runner carries out one `Step` a poll inside the scan loop
//! (node.rs:614-620, 813-907). Two real orderings make a step wait, and
//! the two holds stretch them:
//!
//! - `store`: a step that needs the flash store or the heap (`compile`,
//!   `restore`, `write`, `change`) finds it held and is tried again on the
//!   next tick (node.rs:887, 894-898, `Wait::Again`), as it does while
//!   another task holds the store: a firmware download (ota.rs:332), its
//!   confirm (ota.rs:201), a read of the store (server.rs:326, 347, 441).
//!   The scans, the API, the reads and the streams go on.
//! - `step`: the next slow step begins and does not end until the hold
//!   is let go, as a long compile does. It runs in the scan loop's task,
//!   on the one executor the HTTP tasks share (node.rs:238, 536-541), so
//!   while it lasts nothing else happens: no scan, no reply, no event.
//!
//! A request waits for its answer up to `APPLY_TIMEOUT` (server.rs:38,
//! 216-246) and reads the clock before it reads the answer, so one whose
//! answer comes after five seconds is told 504 (a Stop, 202), even when
//! it was done in the end.
//!
//! The holds of rounds 1 and 2 (`take`, `apply`, one pending slot, a 503
//! after two seconds) modelled a firmware #761 replaced; their tests are
//! gone with it.

use std::net::SocketAddr;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixtures::{LIT, MAP, MAP_2, PRESS};
use crate::harness::{Reply, Sim, Start, TOKEN, request, try_raw, wait, when};

/// server.rs:38.
const APPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Longer than that by enough for a busy machine to have started the
/// request's five seconds.
const WELL_OVER: Duration = Duration::from_secs(7);

const BUSY: &str =
    "the node is busy with another start, deploy or save; nothing was changed. Try again in a moment";

fn act(action: &str) -> Vec<u8> {
    let path = format!("/api/modules/press/{action}");
    request("POST", &path, Some(TOKEN), None, b"")
}

fn put(name: &str, source: &str) -> Vec<u8> {
    let path = format!("/api/modules/{name}");
    request("PUT", &path, Some(TOKEN), Some("text/plain"), source.as_bytes())
}

/// A request in a thread of its own: its reply, and how long that took
/// from before it was sent.
type Asked = JoinHandle<(Option<Reply>, Duration)>;

fn ask(api: SocketAddr, raw: Vec<u8>) -> Asked {
    std::thread::spawn(move || {
        let sent = Instant::now();
        let r = try_raw(api, &raw);
        (r, sent.elapsed())
    })
}

#[track_caller]
fn reply(asked: Asked, what: &str) -> (Reply, Duration) {
    let (r, took) = asked.join().unwrap();
    (r.unwrap_or_else(|| panic!("{what}: no reply")), took)
}

/// The press running with its lamp on.
fn lit() -> Sim {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.wait_output("lamp", true);
    sim
}

/// The stop reply when every device took the zeros and it is saved.
fn stopped_saved() -> Value {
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
}

/// `POST /scan` takes exactly `{"hold": "store" | "step" | null}`; anything
/// else is 400 with the reason and leaves the hold as it was.
#[test]
fn a_body_that_is_not_a_hold_is_refused_and_holds_nothing() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    assert_eq!(sim.scan(), json!({ "hold": null, "waiting": null }));
    sim.hold(Some("store"));
    assert_eq!(sim.scan(), json!({ "hold": "store", "waiting": null }));
    for body in [
        "",
        "garbage",
        "null",
        "[]",
        "{}",
        r#"{"hold":"take"}"#,
        r#"{"hold":"apply"}"#,
        r#"{"hold":"Store"}"#,
        r#"{"hold":"store "}"#,
        r#"{"hold":1}"#,
        r#"{"hold":["step"]}"#,
        r#"{"hold":"step","for_ms":5}"#,
        r#"{"hlod":"step"}"#,
    ] {
        let r = sim.ctl("POST", "/scan", body);
        assert_eq!(r.status, 400, "{body}: {}", r.text());
        assert!(
            r.json()["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{body}: {}",
            r.text()
        );
        assert_eq!(sim.scan()["hold"], "store", "{body}");
    }
    sim.hold(Some("step"));
    assert_eq!(sim.scan()["hold"], "step");
    sim.hold(None);
    assert_eq!(sim.scan(), json!({ "hold": null, "waiting": null }));
}

/// With nothing asked, `store` holds nothing up: the program scans, the
/// API answers, the stream goes on, and nothing is waiting.
#[test]
fn at_store_the_scans_and_the_api_go_on() {
    let sim = lit();
    sim.hold(Some("store"));
    sim.wait_scans(30);
    assert_eq!(sim.events().take(3).len(), 3);
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.scan(), json!({ "hold": "store", "waiting": null }));
    sim.set("go", false);
    sim.wait_output("lamp", false);
}

/// A Stop zeroes the outputs and ends the scans in the lock hold that
/// takes it (sequence.rs `ask`, server.rs:526-563), before its write; the
/// reply waits for "stopped" to be on flash. Let go in time, it is 200 and
/// saved.
#[test]
fn a_stop_at_store_stops_at_once_and_is_answered_once_it_is_written() {
    let sim = lit();
    sim.hold(Some("store"));
    let stop = ask(sim.api, act("stop"));
    sim.wait_waiting("write");
    assert_eq!(sim.output("lamp"), false, "zeroed before it is written");
    assert_eq!(sim.state()["run"], "stopped");
    let scans = sim.scans();
    assert!(!stop.is_finished(), "answered before it was written");
    sim.hold(None);
    let (r, took) = reply(stop, "stop");
    assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
    assert_eq!(r.expect(200), stopped_saved());
    assert_eq!(sim.scans(), scans);
    sim.wait_stopped("asked", true);
}

/// Router.rs `stop_pending`: a Stop not written in five seconds is 202,
/// "stopped" and not saved, and the stop holds. Once the store is free it
/// is written down.
#[test]
fn a_stop_not_written_in_time_is_202_and_holds() {
    let sim = lit();
    sim.hold(Some("store"));
    let stop = ask(sim.api, act("stop"));
    sim.wait_waiting("write");
    let (r, took) = reply(stop, "stop");
    assert!(took >= APPLY_TIMEOUT, "{took:?}");
    assert_eq!(
        r.expect(202),
        json!({
            "module": "press",
            "action": "stop",
            "status": { "state": "stopped" },
            "saved": false,
            "error": "the program is stopped and its outputs are being set to zero, but the node has not confirmed yet that it wrote this down; if it restarts now it still comes back stopped",
        })
    );
    assert_eq!(sim.state()["run"], "stopped");
    assert_eq!(sim.output("lamp"), false);
    sim.hold(None);
    sim.wait_stopped("asked", true);
    assert_eq!(sim.scan(), json!({ "hold": null, "waiting": null }));
}

/// A Run waits on its write of "running"; a Stop that comes while it
/// waits cancels it (sequence.rs `stop_now`): the Run is answered 409
/// (router.rs `cancelled`), the Stop 200, and the program never ran.
#[test]
fn a_run_overtaken_by_a_stop_is_never_done() {
    // Stopped as every boot is, for the reason `recorded`.
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.wait_stopped("recorded", true);
    sim.hold(Some("store"));
    let scans = sim.scans();
    let run = ask(sim.api, act("run"));
    sim.wait_waiting("write");
    assert_eq!(sim.stopped(), json!({ "why": "recorded", "saved": true }));
    let stop = ask(sim.api, act("stop"));
    // The log has the Stop on arrival, before it is taken. Taking it makes
    // the reason `asked` (sequence.rs `ask`: `stop_now(Why::Asked)`):
    // wait for that.
    wait("the stop to be taken", || {
        let s = sim.stopped();
        when(s["why"] == "asked", s)
    });
    sim.hold(None);
    let (r, took) = reply(run, "run");
    assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
    assert_eq!(
        r.expect(409),
        json!({ "error": "a Stop came first: the run was not done and will not be; the program is stopped" })
    );
    let (r, _) = reply(stop, "stop");
    let j = r.expect(200);
    assert_eq!(
        (&j["saved"], &j["status"]["state"]),
        (&json!(true), &json!("stopped")),
        "{j}"
    );
    sim.events().take(5);
    assert_eq!(sim.scans(), scans, "it never ran");
    assert_eq!(sim.output("lamp"), false);
    assert_eq!(sim.state()["run"], "stopped");
    sim.wait_stopped("asked", true);
}

/// A Stop is not a job, so a Run after it is taken (sequence.rs `ask`):
/// once both are written the program runs, and both are answered 200.
#[test]
fn a_run_after_a_stop_that_waits_runs_once_both_are_written() {
    let sim = lit();
    sim.hold(Some("store"));
    let stop = ask(sim.api, act("stop"));
    sim.wait_waiting("write");
    assert_eq!(sim.output("lamp"), false);
    let run = ask(sim.api, act("run"));
    wait("the run to be logged", || {
        when(sim.logged("POST /api/modules/press/run null") == 1, sim.log())
    });
    sim.hold(None);
    let (r, took) = reply(stop, "stop");
    assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
    assert_eq!(r.expect(200)["saved"], true);
    let (r, _) = reply(run, "run");
    assert_eq!(r.expect(200)["status"]["state"], "running");
    sim.wait_run("running");
    sim.wait_output("lamp", true);
    assert_eq!(sim.stopped(), Value::Null);
}

/// A Stop while a deploy waits to compile cancels it: the deploy is 409,
/// the program before stays loaded and stopped, the new one never ran
/// (LIT would light the lamp) and flash keeps the old one.
#[test]
fn a_deploy_overtaken_by_a_stop_is_never_done() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.hold(Some("store"));
    let deploy = ask(sim.api, put("lit", LIT));
    sim.wait_waiting("compile");
    let stop = ask(sim.api, act("stop"));
    wait("the stop to be logged", || {
        when(sim.logged("POST /api/modules/press/stop null") == 1, sim.log())
    });
    sim.hold(None);
    let (r, took) = reply(deploy, "deploy");
    assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
    assert_eq!(
        r.expect(409),
        json!({ "error": "a Stop came first: the deploy was not done and will not be; the program is stopped" })
    );
    assert_eq!(reply(stop, "stop").0.expect(200)["saved"], true);
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("press"), &json!("stopped")),
        "{s}"
    );
    assert_eq!(sim.output("lamp"), false, "the new program never ran");
    assert_eq!(sim.source("press"), PRESS);
    sim.power_cycle();
    assert_eq!(sim.source("press"), PRESS, "flash keeps the old one");
    assert_eq!(sim.state()["run"], "stopped");
}

/// Two Stops from two connections are both taken and both answered
/// stopped and saved.
#[test]
fn two_stops_at_once_are_both_answered_stopped() {
    let sim = lit();
    sim.hold(Some("store"));
    let first = ask(sim.api, act("stop"));
    sim.wait_waiting("write");
    let second = ask(sim.api, act("stop"));
    wait("both stops to be logged", || {
        when(sim.logged("POST /api/modules/press/stop null") == 2, sim.log())
    });
    sim.hold(None);
    for (n, asked) in [first, second].into_iter().enumerate() {
        let (r, took) = reply(asked, "stop");
        assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
        assert_eq!(r.expect(200), stopped_saved(), "stop {n}");
    }
    assert_eq!(sim.state()["run"], "stopped");
}

/// One job at a time: while a Run waits, a deploy, a restart, a list
/// save and a settings save are refused 503 Busy, change nothing and stop
/// nothing (router.rs `refused`). A Stop is still taken.
#[test]
fn while_a_start_waits_other_starts_and_saves_are_busy() {
    let sim = lit();
    sim.control("press", "stop").expect(200);
    sim.pass_check(MAP_2);
    let name = sim.get("/api/settings")["name"].clone();
    sim.hold(Some("store"));
    let run = ask(sim.api, act("run"));
    sim.wait_waiting("write");
    let busy = |r: Reply, what: &str| {
        assert_eq!(r.status, 503, "{what}: {}", r.text());
        assert_eq!(r.json(), json!({ "error": BUSY }), "{what}");
    };
    busy(sim.deploy("press", LIT), "deploy");
    busy(sim.control("press", "restart"), "restart");
    busy(sim.control("press", "run"), "a second run");
    busy(sim.put_map(MAP_2), "list save");
    busy(
        sim.ask(
            "PUT",
            "/api/settings",
            Some(TOKEN),
            Some("application/json"),
            r#"{"name":"press-9"}"#,
        ),
        "settings save",
    );
    sim.hold(None);
    let (r, took) = reply(run, "run");
    assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
    assert_eq!(r.expect(200)["status"]["state"], "running");
    assert_eq!(sim.boots(), 1);
    assert_eq!(sim.map_text(), MAP);
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.get("/api/settings")["name"], name);
}

/// A Run whose write waits past five seconds is told 504: not done, may
/// still be (router.rs `not_finished`). Once the store is free it runs.
#[test]
fn a_run_that_waits_past_its_time_is_504_and_runs_later() {
    let sim = lit();
    sim.control("press", "stop").expect(200);
    sim.hold(Some("store"));
    let run = ask(sim.api, act("run"));
    sim.wait_waiting("write");
    let (r, took) = reply(run, "run");
    assert!(took >= APPLY_TIMEOUT, "{took:?}");
    assert_eq!(
        r.expect(504),
        json!({ "error": "the node did not finish the run in time; it may still happen, so read GET /api/modules before trying again" })
    );
    assert_eq!(sim.state()["run"], "stopped");
    sim.hold(None);
    sim.wait_run("running");
}

/// `step`: a deploy's compile begins and does not end, and nothing else
/// happens on the node meanwhile: no scan, and no reply to anyone.
/// Let go within its five seconds, the deploy is 201 and the reads come.
#[test]
fn at_step_the_node_is_silent_until_it_is_let_go() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.hold(Some("step"));
    let deploy = ask(sim.api, put("lit", LIT));
    sim.wait_waiting("compile");
    let scans = sim.scans();
    let read = ask(sim.api, request("GET", "/api/node", None, None, b""));
    // The control port is the stand-in's: it answers throughout.
    let held = Instant::now();
    wait("half a second of the hold", || {
        when(held.elapsed() >= Duration::from_millis(500), held.elapsed())
    });
    assert_eq!(sim.scans(), scans, "a scan ran during the step");
    assert!(!read.is_finished(), "a read was answered during the step");
    sim.hold(None);
    let (r, took) = reply(deploy, "deploy");
    assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
    assert_eq!(r.expect(201)["module"], "lit");
    assert_eq!(reply(read, "read").0.status, 200);
    assert_eq!(sim.output("lamp"), true);
}

/// `step` past five seconds: the deploy is done once let go (LIT runs and
/// is kept), but its answer is read after its time is up, so it is 504.
#[test]
fn a_deploy_held_at_step_past_its_time_is_done_and_told_504() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.hold(Some("step"));
    let deploy = ask(sim.api, put("lit", LIT));
    sim.wait_waiting("compile");
    let held = Instant::now();
    wait("well over the request's time", || {
        when(held.elapsed() >= WELL_OVER, held.elapsed())
    });
    sim.hold(None);
    let (r, _) = reply(deploy, "deploy");
    assert_eq!(
        r.expect(504),
        json!({ "error": "the node did not finish the deploy in time; it may still happen, so read GET /api/modules before trying again" })
    );
    let s = sim.wait_run("running");
    assert_eq!(s["module"], "lit");
    assert_eq!(sim.output("lamp"), true);
    sim.power_cycle();
    assert_eq!(sim.source("lit"), LIT);
}

/// A cut of the power ends the hold and what waited on it: the next boot
/// has no hold, the program stopped, and what was on flash.
#[test]
fn a_power_cut_clears_the_hold_and_what_waited() {
    let sim = lit();
    sim.control("press", "stop").expect(200);
    sim.hold(Some("store"));
    let deploy = ask(sim.api, put("lit", LIT));
    sim.wait_waiting("compile");
    sim.cut_power();
    assert!(deploy.join().unwrap().0.is_none(), "a reply from before the cut");
    sim.wait_boot(2);
    assert_eq!(sim.scan(), json!({ "hold": null, "waiting": null }));
    let s = sim.state();
    assert_eq!(
        (&s["module"], &s["run"]),
        (&json!("press"), &json!("stopped")),
        "{s}"
    );
    assert_eq!(sim.source("press"), PRESS);
    sim.wait_stopped("recorded", true);
}

/// docs/EDGE.md: "A Stop also calls off a Run, a Restart or a first
/// deploy that is still under way, as it always has; now anyone can send
/// it": a Stop with no token, and one from any page with Helmsman's
/// header, listed or not (docs/EDGE.md, "Pages that may control the
/// Skipper without sign-in": the Stop is open), call off a Run that
/// waits. One from a page without the header is turned away (403) and
/// calls off nothing: the Run is done.
#[test]
fn a_tokenless_stop_calls_off_a_run_and_one_turned_away_does_not() {
    for (head, calls_off) in [
        ("", true),
        (
            "Origin: http://helmsman.example:8081\r\nX-Helmsman-Request: 1\r\n",
            true,
        ),
        ("Origin: http://evil.example\r\nX-Helmsman-Request: 1\r\n", true),
        ("Origin: null\r\nX-Helmsman-Request: 1\r\n", true),
        ("Origin: http://helmsman.example:8081\r\n", false),
        ("Origin: http://evil.example\r\n", false),
    ] {
        let sim = Start::with(MAP, ("press", PRESS)).start();
        assert_eq!(
            sim.list_pages(&["http://helmsman.example:8081"]),
            json!(["http://helmsman.example:8081"])
        );
        sim.wait_stopped("recorded", true);
        sim.hold(Some("store"));
        let run = ask(sim.api, act("run"));
        sim.wait_waiting("write");
        let stop = format!(
            "POST /api/modules/press/stop HTTP/1.1\r\nHost: skipper\r\n{head}Content-Length: 0\r\n\r\n"
        );
        let mut stop = Some(ask(sim.api, stop.into_bytes()));
        if calls_off {
            wait("the stop to be taken", || {
                let s = sim.stopped();
                when(s["why"] == "asked", s)
            });
        } else {
            let (r, _) = reply(stop.take().unwrap(), "stop");
            assert_eq!(r.status, 403, "{head:?}: {}", r.text());
        }
        sim.hold(None);
        let (r, took) = reply(run, "run");
        assert!(took < APPLY_TIMEOUT, "{took:?}: let go too late to test this");
        if calls_off {
            assert_eq!(
                r.expect(409),
                json!({ "error": "a Stop came first: the run was not done and will not be; the program is stopped" }),
                "{head:?}"
            );
            let (r, _) = reply(stop.take().unwrap(), "stop");
            assert_eq!(r.expect(200)["saved"], true, "{head:?}");
            assert_eq!(sim.state()["run"], "stopped", "{head:?}");
        } else {
            assert_eq!(r.expect(200)["status"]["state"], "running", "{head:?}");
            sim.wait_run("running");
        }
    }
}
