//! Round 3: the start budget (sequence.rs `START_BURST`, 20, then one
//! every `START_EVERY_MS`, 60 000 ms). Only a start that writes to flash
//! spends it (sequence.rs `costs`): a deploy, and a Run or Restart while
//! flash says stopped. A Stop never does. The budget is the node's RAM:
//! every boot starts with a full one.
//!
//! The minute is the node's clock, the one requests are taken by
//! (server.rs:180, `embassy_time::Instant`); `POST /clock
//! {"advance_ms": N}` moves it on without waiting.

use serde_json::json;

use crate::fixtures::{MAP_SIM, PRESS};
use crate::harness::Start;

const TOO_SOON: &str = "too many starts in a short time; nothing was changed. Wait a minute and try again";

/// Twenty starts in a burst, then 429 with the node's words for Run,
/// Restart and Deploy alike, while a Stop is still taken. A minute on the
/// node's clock gives back one start, and only one. The test assumes the
/// burst takes less than a minute of real time.
#[test]
fn a_burst_of_starts_then_one_a_minute() {
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start();
    for n in 0..20 {
        let r = sim.control("press", "run");
        assert_eq!(r.status, 200, "start {n}: {}", r.text());
        sim.control("press", "stop").expect(200);
    }
    let too_soon = |status: u16, j: serde_json::Value, what: &str| {
        assert_eq!((status, j), (429, json!({ "error": TOO_SOON })), "{what}");
    };
    let r = sim.control("press", "run");
    too_soon(r.status, r.json(), "run");
    let r = sim.control("press", "restart");
    too_soon(r.status, r.json(), "restart");
    let r = sim.deploy("press", PRESS);
    too_soon(r.status, r.json(), "deploy");
    assert_eq!(sim.state()["run"], "stopped", "nothing was changed");
    sim.control("press", "stop").expect(200);

    // The minute is counted from the first request of the boot
    // (sequence.rs `refill`), and the burst took far less than a minute,
    // so one minute more gives back one start and no second one.
    sim.advance(60_000);
    sim.control("press", "run").expect(200);
    sim.control("press", "stop").expect(200);
    let r = sim.control("press", "run");
    too_soon(r.status, r.json(), "the second run in that minute");

    // A boot starts with the whole burst again.
    sim.power_cycle();
    sim.control("press", "run").expect(200);
}

/// A Restart of a running program writes nothing (flash says running
/// already), so it costs nothing: more than a burst of them all start.
#[test]
fn restarts_of_a_running_program_cost_no_start() {
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start_running();
    for n in 0..25 {
        let r = sim.control("press", "restart");
        assert_eq!(r.status, 200, "restart {n}: {}", r.text());
    }
    sim.control("press", "stop").expect(200);
    // The run that began it is the only one spent.
    for n in 0..19 {
        let r = sim.control("press", "run");
        assert_eq!(r.status, 200, "start {n}: {}", r.text());
        sim.control("press", "stop").expect(200);
    }
    assert_eq!(sim.control("press", "run").status, 429);
}

/// `POST /clock` takes exactly `{"advance_ms": N}`, N a whole number of
/// ms from 1 to a day; anything else is 400 and moves nothing.
#[test]
fn a_clock_body_that_is_not_one_is_refused() {
    let sim = Start::with(MAP_SIM, ("press", PRESS)).start();
    for body in [
        "",
        "{}",
        "null",
        r#"{"advance_ms":0}"#,
        r#"{"advance_ms":-1}"#,
        r#"{"advance_ms":1.5}"#,
        r#"{"advance_ms":"60000"}"#,
        r#"{"advance_ms":86400001}"#,
        r#"{"advance_ms":60000,"x":1}"#,
        r#"{"advance":60000}"#,
    ] {
        let r = sim.ctl("POST", "/clock", body);
        assert_eq!(r.status, 400, "{body}: {}", r.text());
    }
    sim.advance(86_400_000);
}
