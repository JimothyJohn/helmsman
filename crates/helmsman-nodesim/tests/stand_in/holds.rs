//! The scan loop held where the firmware's can be, and what becomes of the
//! requests it has not seen, or has done and not said.
//!
//! The firmware runs every task on one executor, so a task goes on until it
//! waits. The scan loop waits in two places:
//!
//! - for its ticker (node.rs:527), which does not wait while it is behind
//!   (embassy-time 0.5.1 timer.rs:271-282: ready at once, with no yield);
//! - to send its report line, if there is a log sink (node.rs:744-746),
//!   with no limit on the wait: until the socket's buffer has room
//!   (embassy-net 0.9.1 udp.rs:260-266). It has room for two lines
//!   (node.rs:216-219 and 495), and a line whose sink answers no ARP keeps
//!   its place (smoltcp 0.13.1: `dispatch_ip` fails, so
//!   `PacketBuffer::dequeue_with` takes nothing out).
//!
//! **`take`** is the loop waiting there. It takes nothing and scans
//! nothing, the outputs stay as they were, and every other task runs.
//!
//! **`apply`** is the loop catching up after that. Its first scan takes the
//! request; then it runs each missed scan without a wait (2000 of them
//! after 20 s, at the 1 ms a scan of docs/EDGE.md's batch mixer), and until
//! it waits again **nothing else on the node runs**. So the firmware cannot
//! answer 503 at two seconds, or answer another read, while a request that
//! is done goes unseen: they are all answered when the loop waits. The
//! waiting request then looks at the time before it looks at the slot
//! (server.rs:307-308), and says 503 for what was done. A slow compile alone
//! is no way there: the longest measured is under 80 ms.
//!
//! UNSAFE TODAY marks what an operator is told or not told. Cards
//! `map-save-restart` and `skipper-stop-gets-through` change the firmware;
//! these tests change with it, and not before.

use std::net::SocketAddr;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::fixtures::{BROKEN, MAP, MAP_2, OTHER, PRESS};
use crate::harness::{Reply, Sim, Start, TOKEN, find, request, try_raw, wait, when};

/// server.rs:35.
const APPLY_TIMEOUT: Duration = Duration::from_secs(2);
/// Longer than that by enough for a busy machine to have started the
/// request's two seconds.
const WELL_OVER: Duration = Duration::from_secs(4);

const NOT_TAKEN: &str = "the scan loop did not take the control in time";
const NOT_TAKEN_PROGRAM: &str = "the scan loop did not take the program in time";

fn act(action: &str) -> Vec<u8> {
    let path = format!("/api/modules/press/{action}");
    request("POST", &path, Some(TOKEN), None, b"")
}

fn put(name: &str, source: &str) -> Vec<u8> {
    let path = format!("/api/modules/{name}");
    request("PUT", &path, Some(TOKEN), Some("text/plain"), source.as_bytes())
}

/// What a control that was seen is answered (router.rs:697-703).
fn answered(action: &str, state: &str) -> Value {
    json!({ "module": "press", "action": action, "status": { "state": state } })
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

/// The press running with its lamp on and `latched` set.
fn lit() -> Sim {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.set("go", true);
    sim.wait_signal("latched", true);
    sim.wait_output("lamp", true);
    sim
}

/// [`lit`] with `go` off again: the lamp is off, and only `latched` says
/// that the program has not started again.
fn latched() -> Sim {
    let sim = lit();
    sim.set("go", false);
    sim.wait_signal("lamp", false);
    sim.wait_output("lamp", false);
    sim
}

/// Sends a request to a loop held at `take`, and checks that it is
/// answered 503 after the node's two seconds, that it is still in the slot
/// and that nothing has been done.
#[track_caller]
fn left_in_the_slot(sim: &Sim, raw: Vec<u8>, pending: &str, error: &str) {
    sim.hold(Some("take"));
    let before = (sim.state(), sim.ctl("GET", "/outputs", "").expect(200));
    let (r, took) = ask(sim.api, raw).join().unwrap();
    let r = r.unwrap_or_else(|| panic!("{pending}: no reply"));
    assert_eq!(r.expect(503), json!({ "error": error }), "{pending}");
    assert!(took >= APPLY_TIMEOUT, "{pending}: 503 after only {took:?}");
    assert_eq!(sim.slot(), json!({ "hold": "take", "pending": pending }));
    let after = (sim.state(), sim.ctl("GET", "/outputs", "").expect(200));
    assert_eq!(before, after, "{pending}: something was done");
}

/// Lets the loop go and waits until it has taken what was in the slot.
#[track_caller]
fn let_go(sim: &Sim) {
    sim.hold(None);
    wait("the slot to be empty", || {
        let s = sim.slot();
        when(s == json!({ "hold": null, "pending": null }), s)
    });
}

/// The program has not been stopped since it started: a stop would have
/// cleared the located counter and left the other (node.rs:603).
#[track_caller]
fn never_stopped(sim: &Sim) {
    sim.wait_scans(20);
    let s = sim.get("/api/signals");
    assert_eq!(
        find(&s, "passes")["value"],
        find(&s, "tally")["value"],
        "a stop was done: {s}"
    );
}

/// Exactly `hold`, and exactly its three values: a typo must not look like
/// a hold, or like a release.
#[test]
fn a_body_that_is_not_a_hold_is_refused_and_holds_nothing() {
    let sim = lit();
    for body in [
        "",
        "null",
        "{}",
        "[]",
        "\"take\"",
        r#"{"hold":"Take"}"#,
        r#"{"hold":""}"#,
        r#"{"hold":"none"}"#,
        r#"{"hold":true}"#,
        r#"{"hold":1}"#,
        r#"{"hold":["take"]}"#,
        r#"{"hold":"take","for":5}"#,
        r#"{"hodl":"take"}"#,
    ] {
        let r = sim.ctl("POST", "/scan", body);
        assert_eq!(r.status, 400, "{body}: {}", r.text());
        assert!(r.json()["error"].is_string(), "{body}: {}", r.text());
        assert_eq!(
            sim.slot(),
            json!({ "hold": null, "pending": null }),
            "{body} held it"
        );
    }
    never_stopped(&sim);
    // And one of them does not let a held loop go.
    sim.hold(Some("take"));
    assert_eq!(sim.ctl("POST", "/scan", "{}").status, 400);
    assert_eq!(sim.slot()["hold"], "take");
    sim.hold(None);
    sim.hold(None);
    sim.wait_scans(10);
}

/// At `take` no scan runs and nothing is published, while reads, streams,
/// sim values and the check go on, as they are other tasks.
///
/// UNSAFE TODAY: the outputs stay as the last scan had them, and the
/// program still says it is running.
#[test]
fn at_take_the_scan_stands_still_and_the_rest_goes_on() {
    let sim = lit();
    let mut open = sim.events();
    open.next();
    sim.hold(Some("take"));
    let (scans, seq) = (sim.scans(), sim.events().next()["seq"].clone());
    sim.set("go", false);
    sim.set("setpt", 77);
    sim.pass_check(MAP_2);
    let from = sim.get("/api/node")["uptime_ms"].as_u64().unwrap();
    wait("half a second more of uptime", || {
        let n = sim.get("/api/node");
        when(n["uptime_ms"].as_u64() >= Some(from + 500), n)
    });
    assert_eq!(sim.scans(), scans);
    assert_eq!(sim.events().next()["seq"], seq, "nothing was published");
    assert_eq!(sim.output("lamp"), true, "held on");
    assert_eq!(sim.signal("echo")["value"], 0);
    let m = find(&sim.get("/api/modules"), "press");
    assert_eq!(m["status"]["state"], "running");
    assert_eq!(sim.source("press"), PRESS);

    let_go(&sim);
    sim.wait_output("lamp", false);
    sim.wait_signal("echo", 77);
    wait("the stream that was open to go on", || {
        let e = open.next();
        when(e["seq"].as_u64() > seq.as_u64(), &e["seq"])
    });
    never_stopped(&sim);
}

/// server.rs:292-314. UNSAFE TODAY (`skipper-stop-gets-through`): the
/// operator is told that the stop was not taken, and the machine stops
/// later, whenever the loop looks again. Until then its outputs stay on.
#[test]
fn a_stop_answered_503_is_done_later() {
    let sim = lit();
    left_in_the_slot(&sim, act("stop"), "stop", NOT_TAKEN);
    assert_eq!(sim.output("lamp"), true);
    let_go(&sim);
    sim.wait_run("stopped");
    assert_eq!(sim.output("lamp"), false);
    sim.power_cycle();
    sim.wait_run("running");
}

/// UNSAFE TODAY (`skipper-stop-gets-through`): the machine starts after
/// its operator was told that it had not.
#[test]
fn a_run_answered_503_is_done_later() {
    let sim = lit();
    sim.control("press", "stop").expect(200);
    left_in_the_slot(&sim, act("run"), "run", NOT_TAKEN);
    assert_eq!(sim.output("lamp"), false);
    let_go(&sim);
    sim.wait_run("running");
    sim.wait_output("lamp", true);
    sim.wait_signal("latched", true);
    sim.power_cycle();
    sim.wait_run("running");
}

/// UNSAFE TODAY (`skipper-stop-gets-through`), for a stopped program as
/// for a running one: it starts again from its first values.
#[test]
fn a_restart_answered_503_is_done_later() {
    for stopped in [false, true] {
        let sim = latched();
        if stopped {
            sim.control("press", "stop").expect(200);
        }
        left_in_the_slot(&sim, act("restart"), "restart", NOT_TAKEN);
        assert_eq!(sim.signal("latched")["value"], true);
        let_go(&sim);
        sim.wait_signal("latched", false);
        assert_eq!(sim.state()["run"], "running", "stopped: {stopped}");
        sim.power_cycle();
        sim.wait_run("running");
    }
}

/// server.rs:269-271 gives up before the flash is written (277-285).
///
/// UNSAFE TODAY: a deploy that was "not taken" runs later, also where the
/// program was stopped, and the next boot runs the program before it.
#[test]
fn a_deploy_answered_503_runs_later_and_is_not_kept() {
    for stopped in [false, true] {
        let sim = lit();
        if stopped {
            sim.control("press", "stop").expect(200);
        }
        left_in_the_slot(&sim, put("other", OTHER), "deploy other", NOT_TAKEN_PROGRAM);
        assert_eq!(sim.source("press"), PRESS);
        let_go(&sim);
        let s = sim.wait_run("running");
        assert_eq!(s["module"], "other", "stopped: {stopped}");
        assert_eq!(sim.source("other"), OTHER);
        sim.wait_signal("mark", true);
        // The lamp is on no program's account unless a stop turned it off.
        assert_eq!(sim.output("lamp"), !stopped);

        sim.power_cycle();
        assert_eq!(sim.wait_run("running")["module"], "press");
        assert_eq!(sim.source("press"), PRESS);
    }
}

/// node.rs:570-597. UNSAFE TODAY: a deploy that does not compile is
/// answered 503 too, and later starts the running program again from its
/// first values. The compiler's errors are told to no one, and the next
/// deploy is not answered with them (server.rs:263).
#[test]
fn a_bad_deploy_answered_503_restarts_the_program_later() {
    let sim = latched();
    left_in_the_slot(&sim, put("press", BROKEN), "deploy press", NOT_TAKEN_PROGRAM);
    assert_eq!(sim.signal("latched")["value"], true);
    let_go(&sim);
    sim.wait_signal("latched", false);
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.state()["run"], "running");
    sim.deploy("other", OTHER).expect(201);
    sim.power_cycle();
    assert_eq!(sim.source("other"), OTHER);
}

/// The slot and the hold are RAM (state.rs:164), so a restart loses both.
/// UNSAFE TODAY (`skipper-stop-gets-through`, `map-save-restart`): so a
/// stop that was answered 503 may never be done.
#[test]
fn a_restart_of_the_node_clears_the_hold_and_what_was_in_the_slot() {
    for by_save in [false, true] {
        let sim = lit();
        left_in_the_slot(&sim, act("stop"), "stop", NOT_TAKEN);
        if by_save {
            sim.save(MAP_2);
        } else {
            sim.power_cycle();
        }
        assert_eq!(
            sim.slot(),
            json!({ "hold": null, "pending": null }),
            "by_save: {by_save}"
        );
        sim.wait_run("running");
        never_stopped(&sim);
    }
    // At `apply` too, with nothing taken yet.
    let sim = lit();
    sim.hold(Some("apply"));
    sim.power_cycle();
    assert_eq!(sim.slot()["hold"], Value::Null);
    assert_eq!(sim.control("press", "stop").status, 200);
}

/// Sends `first`, then `second` once `first` is in the slot, and lets the
/// loop go once `second` is. Their replies; `None` if this machine was so
/// slow that one of them had its two seconds (which the reply proves),
/// and so shows nothing.
#[track_caller]
fn overlap(sim: &Sim, first: (Vec<u8>, &str), second: (Vec<u8>, &str)) -> Option<[Reply; 2]> {
    sim.hold(Some("take"));
    let waiting = || sim.log().iter().filter(|l| l.ends_with(" null")).count();
    let a = ask(sim.api, first.0);
    sim.wait_pending(first.1);
    let b = ask(sim.api, second.0);
    wait("both requests to be waiting, or to have timed out", || {
        let (slot, n) = (sim.slot(), waiting());
        when(
            slot["pending"] == second.1 && (n == 2 || a.is_finished() || b.is_finished()),
            (slot, n),
        )
    });
    let_go(sim);
    let mut slow = false;
    let replies = [a, b].map(|asked| {
        let (r, took) = asked.join().unwrap();
        let r = r.expect("a reply to each of two requests");
        if r.status == 503 {
            assert!(took >= APPLY_TIMEOUT, "503 after only {took:?}: {}", r.text());
            slow = true;
        }
        r
    });
    (!slow).then_some(replies)
}

/// Runs `f` on a fresh node until [`overlap`] was quick enough to show
/// something. What it shows is checked every time; only a machine too slow
/// to pose the question is asked again.
#[track_caller]
fn overlapping(f: impl Fn() -> Option<()>) {
    assert!(
        (0..5).any(|_| f().is_some()),
        "five times in a row two requests took over {APPLY_TIMEOUT:?} to meet"
    );
}

/// One slot, so the second request replaces the first (server.rs:293-296).
/// One outcome, which each of them reads without taking it
/// (server.rs:300), so each is told what the loop did for the other.
///
/// UNSAFE TODAY (`skipper-stop-gets-through`): the stop is never done. It
/// is answered 200, with the state "running".
#[test]
fn a_stop_replaced_by_a_run_is_answered_200_running_and_never_done() {
    overlapping(|| {
        let sim = lit();
        let [stop, run] = overlap(&sim, (act("stop"), "stop"), (act("run"), "run"))?;
        assert_eq!(stop.expect(200), answered("stop", "running"));
        assert_eq!(run.expect(200), answered("run", "running"));
        assert_eq!(sim.state()["run"], "running");
        assert_eq!(sim.output("lamp"), true);
        never_stopped(&sim);
        Some(())
    });
}

/// UNSAFE TODAY (`skipper-stop-gets-through`): the same for a stop that
/// had been answered 503 and would have been done: a later run takes its
/// place.
#[test]
fn a_run_after_a_stop_answered_503_means_it_is_never_done() {
    let sim = lit();
    left_in_the_slot(&sim, act("stop"), "stop", NOT_TAKEN);
    let run = ask(sim.api, act("run"));
    sim.wait_pending("run");
    let_go(&sim);
    let (r, took) = run.join().unwrap();
    let r = r.expect("a reply to the run");
    if r.status == 503 {
        assert!(took >= APPLY_TIMEOUT, "503 after only {took:?}");
    } else {
        assert_eq!(r.expect(200), answered("run", "running"));
    }
    assert_eq!(sim.state()["run"], "running");
    assert_eq!(sim.output("lamp"), true);
    never_stopped(&sim);
}

/// A deploy and a control each read their own outcome: the stop cleared
/// its own (server.rs:294), the loop did a deploy and left it so
/// (node.rs:541-597), and it is read as "unknown" (server.rs:300).
///
/// UNSAFE TODAY (`skipper-stop-gets-through`): the stop is never done and
/// is answered 200, with the state "unknown". The new program runs. It is
/// the same for a deploy that is refused: the program before it starts
/// again from its first values, not stopped.
#[test]
fn a_stop_replaced_by_a_deploy_is_answered_200_unknown_and_never_done() {
    overlapping(|| {
        let sim = lit();
        // An outcome of before, which must not be the stop's.
        sim.control("press", "run").expect(200);
        let deploy = (put("other", OTHER), "deploy other");
        let [stop, deployed] = overlap(&sim, (act("stop"), "stop"), deploy)?;
        assert_eq!(stop.expect(200), answered("stop", "unknown"));
        assert_eq!(deployed.expect(201)["module"], "other");
        let s = sim.state();
        assert_eq!((&s["module"], &s["run"]), (&json!("other"), &json!("running")));
        assert_eq!(sim.output("lamp"), true, "no stop cleared it");
        sim.power_cycle();
        assert_eq!(sim.source("other"), OTHER);
        Some(())
    });
    overlapping(|| {
        let sim = latched();
        let deploy = (put("press", BROKEN), "deploy press");
        let [stop, refused] = overlap(&sim, (act("stop"), "stop"), deploy)?;
        assert_eq!(stop.expect(200), answered("stop", "unknown"));
        assert_eq!(refused.status, 422, "{}", refused.text());
        assert_eq!(sim.state()["run"], "running");
        sim.wait_signal("latched", false);
        Some(())
    });
}

/// UNSAFE TODAY only in what it says: the stop wins, and the run is
/// answered 200 with the state "stopped".
#[test]
fn a_run_replaced_by_a_stop_is_answered_200_stopped() {
    overlapping(|| {
        let sim = lit();
        let [run, stop] = overlap(&sim, (act("run"), "run"), (act("stop"), "stop"))?;
        assert_eq!(run.expect(200), answered("run", "stopped"));
        assert_eq!(stop.expect(200), answered("stop", "stopped"));
        stays_stopped(&sim);
        Some(())
    });
}

#[test]
fn two_stops_at_once_are_both_answered_stopped() {
    overlapping(|| {
        let sim = lit();
        for r in overlap(&sim, (act("stop"), "stop"), (act("stop"), "stop"))? {
            assert_eq!(r.expect(200), answered("stop", "stopped"));
        }
        stays_stopped(&sim);
        Some(())
    });
}

#[track_caller]
fn stays_stopped(sim: &Sim) {
    let s = sim.state();
    assert_eq!((&s["module"], &s["run"]), (&json!("press"), &json!("stopped")));
    assert_eq!(sim.output("lamp"), false);
    assert_eq!(sim.output("tally"), 0);
    for e in sim.events().take(3) {
        assert_eq!(find(&e["modules"], "press")["stats"]["scans"], s["scans"]);
    }
    assert_eq!(sim.output("lamp"), false);
}

/// server.rs:272-276: a deploy whose outcome is not there says so, and
/// writes nothing.
#[test]
fn a_deploy_replaced_by_a_stop_is_answered_500_and_never_done() {
    overlapping(|| {
        let sim = lit();
        let deploy = (put("other", OTHER), "deploy other");
        let [deployed, stop] = overlap(&sim, deploy, (act("stop"), "stop"))?;
        assert_eq!(
            deployed.expect(500),
            json!({ "error": "the scan loop reported nothing" })
        );
        assert_eq!(stop.expect(200), answered("stop", "stopped"));
        stays_stopped(&sim);
        sim.power_cycle();
        assert_eq!(sim.source("press"), PRESS);
        Some(())
    });
}

/// server.rs:272-285: a deploy's outcome goes to the first that looks, and
/// that one writes its own program to flash. The second sent is the one
/// that runs; which of the two looks first is not said.
///
/// UNSAFE TODAY: so the first may be told 201 and be the one on flash,
/// while the second, told 500, runs until the next boot.
#[test]
fn of_two_deploys_the_second_runs_and_the_one_told_201_is_kept() {
    overlapping(|| {
        let sim = lit();
        let a = padded_press("a");
        let replies = overlap(&sim, (put("a", &a), "deploy a"), (put("b", OTHER), "deploy b"))?;
        let s = sim.state();
        assert_eq!((&s["module"], &s["run"]), (&json!("b"), &json!("running")));
        assert_eq!(sim.source("b"), OTHER);
        let kept = match [replies[0].status, replies[1].status] {
            [201, 500] => "a",
            [500, 201] => "b",
            other => panic!("one is accepted and one is told nothing: {other:?}"),
        };
        sim.power_cycle();
        assert_eq!(sim.state()["module"], kept, "{replies:?}");
        assert_eq!(sim.source(kept), if kept == "a" { a.as_str() } else { OTHER });
        Some(())
    });
}

fn padded_press(note: &str) -> String {
    format!("(* {note} *)\n{PRESS}")
}

/// A request done and not seen: it is sent to a loop held at `apply`, and
/// `done` waits until the control port shows that it was done. Until the
/// loop is let go the node answers no one, this request among them, for
/// longer than its two seconds. Then everyone is answered, and it is told
/// 503.
#[track_caller]
fn done_and_told_503(sim: &Sim, raw: Vec<u8>, error: &str, done: impl Fn(&Sim)) {
    sim.hold(Some("apply"));
    assert_eq!(
        sim.ask("GET", "/api/node", None, None, "").status,
        200,
        "until it takes one, the loop goes on"
    );
    let asked = ask(sim.api, raw);
    done(sim);
    let since = Instant::now();
    assert_eq!(sim.slot(), json!({ "hold": "apply", "pending": null }));
    let read = ask(sim.api, request("GET", "/api/modules", None, None, b""));
    wait("longer than the node's limit", || {
        when(since.elapsed() >= WELL_OVER, since.elapsed())
    });
    assert!(!read.is_finished(), "a read was answered while the loop ran on");
    assert!(
        !asked.is_finished(),
        "the request was answered while the loop ran on"
    );
    let log = sim.log();
    assert!(
        log.iter().any(|l| l.ends_with(" null")),
        "the log goes on, and it is in it: {log:?}"
    );

    sim.hold(None);
    let (r, _) = asked.join().unwrap();
    let r = r.expect("a reply to the request");
    assert_eq!(r.expect(503), json!({ "error": error }));
    let (r, _) = read.join().unwrap();
    assert_eq!(r.expect("a reply to the read").status, 200);
}

/// node.rs:541-569 and server.rs:269-285.
///
/// UNSAFE TODAY: a deploy is answered 503 while its program is running, and
/// flash still has the one before, which the next boot runs.
#[test]
fn a_deploy_done_too_late_to_be_seen_is_told_503_and_runs_unkept() {
    let sim = lit();
    done_and_told_503(&sim, put("other", OTHER), NOT_TAKEN_PROGRAM, |sim| {
        wait("the new program to have scanned", || {
            let s = sim.state();
            when(
                s["module"] == "other" && s["run"] == "running" && s["scans"].as_u64() >= Some(1),
                s,
            )
        });
    });
    assert_eq!(sim.source("other"), OTHER);
    sim.wait_signal("mark", true);
    sim.power_cycle();
    assert_eq!(sim.wait_run("running")["module"], "press");
    assert_eq!(sim.source("press"), PRESS);
}

/// UNSAFE TODAY (`skipper-stop-gets-through`): told 503, and stopped.
#[test]
fn a_stop_done_too_late_to_be_seen_is_told_503() {
    let sim = lit();
    done_and_told_503(&sim, act("stop"), NOT_TAKEN, |sim| {
        sim.wait_run("stopped");
        assert_eq!(sim.output("lamp"), false);
    });
    stays_stopped(&sim);
    sim.power_cycle();
    sim.wait_run("running");
}

/// UNSAFE TODAY (`skipper-stop-gets-through`): told 503, and running, with
/// the outputs of its first scan already sent (node.rs:634-689).
#[test]
fn a_run_or_a_restart_done_too_late_to_be_seen_is_told_503() {
    std::thread::scope(|s| {
        for action in ["run", "restart"] {
            s.spawn(move || {
                let sim = lit();
                sim.control("press", "stop").expect(200);
                done_and_told_503(&sim, act(action), NOT_TAKEN, |sim| {
                    sim.wait_run("running");
                    sim.wait_output("lamp", true);
                });
                assert_eq!(sim.state()["run"], "running", "{action}");
                sim.power_cycle();
                sim.wait_run("running");
            });
        }
    });
}

/// The same catch-up, over before the two seconds are: the request looks in
/// time, so the deploy is told 201 and kept. A machine too slow for that
/// must say 503 and keep nothing: never one without the other.
#[test]
fn a_deploy_seen_in_time_is_told_201_and_kept() {
    overlapping(|| {
        let sim = lit();
        sim.hold(Some("apply"));
        let asked = ask(sim.api, put("other", OTHER));
        wait("the new program to run", || {
            let s = sim.state();
            when(s["module"] == "other", s)
        });
        sim.hold(None);
        let (r, took) = asked.join().unwrap();
        let r = r.expect("a reply to the deploy");
        let kept = match r.status {
            201 => "other",
            503 => {
                assert!(took >= APPLY_TIMEOUT, "503 after only {took:?}");
                "press"
            }
            other => panic!("{other}: {}", r.text()),
        };
        sim.power_cycle();
        assert_eq!(sim.state()["module"], kept);
        (r.status == 201).then_some(())
    });
}

/// UNSAFE TODAY: the power goes while the new program runs and before its
/// request is seen: the client hears nothing, and the old program is back.
#[test]
fn a_power_cut_before_a_done_deploy_is_seen_brings_the_old_program_back() {
    let sim = lit();
    sim.hold(Some("apply"));
    let asked = ask(sim.api, put("other", OTHER));
    wait("the new program to run", || {
        let s = sim.state();
        when(s["module"] == "other", s)
    });
    sim.cut_power();
    let (r, _) = asked.join().unwrap();
    assert!(r.is_none(), "{r:?}");
    sim.wait_boot(2);
    assert_eq!(sim.wait_run("running")["module"], "press");
    assert_eq!(sim.source("press"), PRESS);
    assert_eq!(sim.slot(), json!({ "hold": null, "pending": null }));
}
