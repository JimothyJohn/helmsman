//! Which Stop and which firmware update the router lets through (rules S2
//! and S4). What is loaded and running can change after the router looked,
//! so the step machine looks again (`sequence.rs`).

use helmsman_nodecore::api::{ModuleView, NodeView, State};
use helmsman_nodecore::http::{self, Read, Request, Response};
use helmsman_nodecore::ota::status::{Fetch, Firmware, Trial};
use helmsman_nodecore::router::{Control, Effect, Outcome, handle, nothing_to_stop};
use helmsman_nodecore::settings::Settings;
use serde_json::Value as Json;

fn view(state: Option<State>) -> NodeView {
    NodeView {
        module: state.map(|state| ModuleView {
            name: "press".into(),
            scan_ms: 10.0,
            state,
            scans: 1,
            overruns: 0,
            last_overrun_ms_ago: None,
            timing: None,
            source: "PROGRAM press\nEND_PROGRAM\n".into(),
        }),
        signals: Vec::new(),
        devices: Vec::new(),
        seq: 3,
        at_ms: 95_000,
        uptime_ms: 100_000,
        clock_offset_ms: None,
        heap_used: 0,
        heap_peak: 0,
        heap_size: 0,
        heap_external: None,
        mac: [0x02, 0, 0, 0, 0, 1],
        ip: Some([192, 168, 33, 56]),
        link_up: true,
        version: "test",
        board: "test",
        io_map: String::new(),
        shares: Vec::new(),
        one_block: false,
        check: None,
        firmware: Some(Firmware {
            version: "test",
            build: "",
            chip: "esp32p4",
            slot: Some(0),
            trial: Trial::Confirmed,
            fetch: Fetch::Idle,
        }),
        keeps_stop: true,
        stopped: None,
        map_error: None,
    }
}

const TOKEN: &str = "Authorization: Bearer tok\r\n";

fn node() -> Settings {
    Settings {
        token: "tok".into(),
        ..Settings::default()
    }
}

fn post(path: &str, auth: &str, body: &str) -> Request {
    let text = format!(
        "POST {path} HTTP/1.1\r\n{auth}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{path}: {other:?}"),
    }
}

fn status(o: &Outcome) -> u16 {
    match o {
        Outcome::Reply(r) => r.status,
        other => panic!("not a reply: {other:?}"),
    }
}

fn body(r: &Response) -> Json {
    serde_json::from_slice(&r.body).unwrap()
}

fn states() -> [State; 5] {
    [
        State::Starting,
        State::Running,
        State::Held,
        State::Stopped,
        State::Faulted("a fault".into()),
    ]
}

#[test]
fn a_stop_by_any_name_stops_what_is_loaded() {
    for state in states() {
        let v = view(Some(state.clone()));
        for name in [
            "press",
            "PRESS",
            "another",
            "press%20",
            "..",
            "a-name-that-was-deployed-before",
        ] {
            let path = format!("/api/modules/{name}/stop");
            let want = Effect::Control {
                name: "press".into(),
                action: Control::Stop,
            };
            let got = handle(&post(&path, TOKEN, ""), &v, &node());
            assert_eq!(got, Outcome::Effect(want), "{name}, {state:?}");
        }
    }
}

/// With nothing loaded a first deploy may still be on its way, and a Stop
/// calls it off: so the Stop goes through, and its answer claims no stop.
#[test]
fn a_stop_with_no_program_goes_through_and_claims_nothing() {
    let got = handle(&post("/api/modules/press/stop", TOKEN, ""), &view(None), &node());
    let stop = matches!(
        got,
        Outcome::Effect(Effect::Control {
            action: Control::Stop,
            ..
        })
    );
    assert!(stop, "{got:?}");
    let r = nothing_to_stop();
    assert_eq!(r.status, 404);
    let j = body(&r);
    assert!(j["error"].as_str().is_some_and(|e| !e.trim().is_empty()), "{j}");
    for claim in ["status", "saved", "module", "action", "outputs"] {
        assert!(j.get(claim).is_none(), "{claim}: {j}");
    }
}

#[test]
fn run_and_restart_still_need_the_name_of_what_is_loaded() {
    for (word, action) in [("run", Control::Run), ("restart", Control::Restart)] {
        let v = view(Some(State::Stopped));
        for name in ["PRESS", "another", "press%20"] {
            let path = format!("/api/modules/{name}/{word}");
            assert_eq!(
                status(&handle(&post(&path, TOKEN, ""), &v, &node())),
                404,
                "{path}"
            );
        }
        let path = format!("/api/modules/press/{word}");
        let name = "press".into();
        let want = Outcome::Effect(Effect::Control { name, action });
        assert_eq!(handle(&post(&path, TOKEN, ""), &v, &node()), want);
        assert_eq!(
            status(&handle(&post(&path, TOKEN, ""), &view(None), &node())),
            404
        );
    }
}

/// docs/EDGE.md, "A write over the Skipper's own API" (Nick, 2026-12-13:
/// Stop open, Run guarded): a Stop needs no token. No token, a wrong one,
/// one in the wrong scheme, and a node that has none set all stop what is
/// loaded, by any name. Run and Restart still take the token. This
/// replaces `a_stop_needs_the_token_whatever_its_name_and_whatever_is_loaded`,
/// which pinned the rule before that decision.
#[test]
fn a_stop_needs_no_token_whatever_its_name_and_whatever_is_loaded() {
    let auths = [
        "",
        "Authorization: Bearer tok2\r\n",
        "Authorization: tok\r\n",
        "Authorization: Basic tok\r\n",
        TOKEN,
    ];
    for v in [view(Some(State::Running)), view(None)] {
        for name in ["press", "another"] {
            let path = format!("/api/modules/{name}/stop");
            for settings in [node(), Settings::default()] {
                for auth in auths {
                    let got = handle(&post(&path, auth, ""), &v, &settings);
                    let stop = matches!(
                        got,
                        Outcome::Effect(Effect::Control {
                            action: Control::Stop,
                            ..
                        })
                    );
                    assert!(
                        stop,
                        "{name}, {auth:?}, token set {}: {got:?}",
                        !settings.token.is_empty()
                    );
                }
            }
        }
        for word in ["Stop", "stopp", "halt"] {
            let path = format!("/api/modules/press/{word}");
            assert_eq!(status(&handle(&post(&path, "", ""), &v, &node())), 404, "{word}");
        }
    }
    let v = view(Some(State::Stopped));
    for word in ["run", "restart"] {
        let path = format!("/api/modules/press/{word}");
        for auth in &auths[..4] {
            let got = handle(&post(&path, auth, ""), &v, &node());
            assert_eq!(status(&got), 401, "{word}, {auth:?}");
        }
        for auth in ["", TOKEN] {
            let got = handle(&post(&path, auth, ""), &v, &Settings::default());
            assert_eq!(status(&got), 403, "{word}, no token on the node: {auth:?}");
        }
    }
}

fn update() -> String {
    format!(
        r#"{{"url":"http://10.0.0.9:8000/n.bin","sha256":"{}"}}"#,
        "ab".repeat(32)
    )
}

#[test]
fn an_update_needs_the_program_stopped_faulted_or_not_there() {
    for state in states() {
        let v = view(Some(state.clone()));
        let got = handle(&post("/api/firmware", TOKEN, &update()), &v, &node());
        if matches!(state, State::Stopped | State::Faulted(_)) {
            let taken = matches!(got, Outcome::Effect(Effect::FirmwareFetch { .. }));
            assert!(taken, "{state:?}: {got:?}");
        } else {
            let Outcome::Reply(r) = got else {
                panic!("taken while {state:?}")
            };
            assert_eq!(r.status, 409, "{state:?}");
            let error = body(&r)["error"].as_str().unwrap_or("").to_lowercase();
            assert!(error.contains("stop"), "it says what to do: {error:?}");
        }
    }
    let got = handle(&post("/api/firmware", TOKEN, &update()), &view(None), &node());
    assert!(
        matches!(got, Outcome::Effect(Effect::FirmwareFetch { .. })),
        "{got:?}"
    );
}

/// Someone without the token learns nothing about the program from it.
#[test]
fn an_update_without_the_token_is_refused_as_before() {
    for v in [view(Some(State::Running)), view(Some(State::Stopped)), view(None)] {
        let got = handle(&post("/api/firmware", "", &update()), &v, &node());
        assert_eq!(status(&got), 401);
        let got = handle(&post("/api/firmware", TOKEN, &update()), &v, &Settings::default());
        assert_eq!(status(&got), 403);
        let mut one_slot = v;
        one_slot.firmware = None;
        let got = handle(&post("/api/firmware", TOKEN, &update()), &one_slot, &node());
        assert_eq!(status(&got), 404);
    }
}

/// The stored I/O list does not read, or is not for this board (rule T8).
fn bad_map(state: Option<State>) -> NodeView {
    let mut v = view(state);
    v.io_map = "device\n".into();
    v.map_error = Some("line 1: a device needs a name".into());
    v
}

fn put(path: &str, auth: &str, body: &str) -> Request {
    let text = format!(
        "PUT {path} HTTP/1.1\r\n{auth}Content-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    match http::parse(text.as_bytes()) {
        Ok(Read::Done(r, _)) => r,
        other => panic!("{path}: {other:?}"),
    }
}

#[test]
fn nothing_starts_on_an_unusable_list_and_the_refusal_says_so() {
    let program = "PROGRAM press\nEND_PROGRAM\n";
    let asks = |auth: &str| {
        [
            post("/api/modules/press/run", auth, ""),
            post("/api/modules/press/restart", auth, ""),
            put("/api/modules/press", auth, program),
            put("/api/modules/another", auth, program),
        ]
    };
    for v in [bad_map(Some(State::Stopped)), bad_map(None)] {
        for (k, ask) in asks(TOKEN).iter().enumerate() {
            let Outcome::Reply(r) = handle(ask, &v, &node()) else {
                panic!("{} {} was let through", ask.method, ask.path)
            };
            // With nothing loaded there is nothing of that name to run.
            if k < 2 && v.module.is_none() {
                assert!([404, 409].contains(&r.status));
                continue;
            }
            assert_eq!(r.status, 409, "{} {}", ask.method, ask.path);
            let error = body(&r)["error"].as_str().unwrap_or("").to_lowercase();
            assert!(error.contains("i/o list"), "it names what to fix: {error:?}");
        }
        for ask in asks("") {
            let got = handle(&ask, &v, &node());
            assert_eq!(status(&got), 401, "{} {}", ask.method, ask.path);
        }
    }
}

/// What gets the node out of it, and what is always taken, still works.
#[test]
fn a_stop_a_new_list_and_an_update_still_work_on_an_unusable_list() {
    let v = bad_map(Some(State::Stopped));
    let got = handle(&post("/api/modules/any/stop", TOKEN, ""), &v, &node());
    let name = "press".into();
    let action = Control::Stop;
    assert_eq!(got, Outcome::Effect(Effect::Control { name, action }));

    let good = "device rio modbus-tcp 192.168.3.60\nin estop bool rio di:0\n";
    let got = handle(&put("/api/io_map", TOKEN, good), &v, &node());
    let want = Effect::SaveIoMap {
        text: good.into(),
        page: false,
    };
    assert_eq!(got, Outcome::Effect(want));
    let got = handle(&put("/api/io_map", TOKEN, "device\n"), &v, &node());
    assert_eq!(status(&got), 422, "a list that does not read is not saved");

    let got = handle(&post("/api/firmware", TOKEN, &update()), &v, &node());
    assert!(
        matches!(got, Outcome::Effect(Effect::FirmwareFetch { .. })),
        "{got:?}"
    );
}

/// The page shows the saved list and why it is not used, so that it can be
/// put right. `error` is there either way.
#[test]
fn the_list_is_shown_with_why_it_is_not_used() {
    let get = |v: &NodeView| {
        let Ok(Read::Done(req, _)) = http::parse(b"GET /api/io_map HTTP/1.1\r\n\r\n") else {
            panic!("the request parses")
        };
        let Outcome::Reply(r) = handle(&req, v, &node()) else {
            panic!("a read is a reply")
        };
        assert_eq!(r.status, 200);
        body(&r)
    };
    let j = get(&bad_map(Some(State::Stopped)));
    assert_eq!(j["text"], "device\n");
    assert_eq!(j["error"], "line 1: a device needs a name");
    let j = get(&view(Some(State::Running)));
    assert_eq!(j.get("error"), Some(&Json::Null), "{j}");
}
