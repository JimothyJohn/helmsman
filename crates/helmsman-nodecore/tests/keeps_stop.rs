//! `GET /api/node` says whether the node keeps a stop over any restart
//! (card `map-save-restart`): `"keeps_stop"`, true or false. A page
//! that finds no such field is talking to older firmware and takes it as
//! no. Read through the router a node runs.

use helmsman_nodecore::api::NodeView;
use helmsman_nodecore::http::{self, Read};
use helmsman_nodecore::router::{Outcome, handle};
use helmsman_nodecore::runstate::{Stopped, Why};
use helmsman_nodecore::settings::Settings;
use serde_json::Value as Json;

fn view(keeps_stop: bool) -> NodeView {
    NodeView {
        module: None,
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
        firmware: None,
        keeps_stop,
        stopped: None,
        map_error: None,
    }
}

/// `GET /api/node` as a page with no token reads it.
fn node(view: &NodeView) -> Json {
    let Ok(Read::Done(req, _)) = http::parse(b"GET /api/node HTTP/1.1\r\n\r\n") else {
        panic!("the request parses")
    };
    let settings = Settings {
        token: "tok".into(),
        ..Settings::default()
    };
    let Outcome::Reply(r) = handle(&req, view, &settings) else {
        panic!("a read is a reply")
    };
    assert_eq!(r.status, 200, "{:?}", String::from_utf8_lossy(&r.body));
    serde_json::from_slice(&r.body).unwrap()
}

#[test]
fn the_node_says_whether_it_keeps_a_stop() {
    for keeps in [true, false] {
        let n = node(&view(keeps));
        assert_eq!(
            n.get("keeps_stop"),
            Some(&Json::Bool(keeps)),
            "a JSON true or false, there either way: {n}"
        );
    }
}

#[test]
fn nothing_else_in_the_answer_depends_on_it() {
    let rest = |keeps| {
        let mut n = node(&view(keeps));
        n.as_object_mut().unwrap().remove("keeps_stop");
        n
    };
    assert_eq!(rest(true), rest(false));
    // What the canvas reads of it today.
    assert_eq!(rest(true)["uptime_ms"], 100_000);
    assert_eq!(rest(true)["unix_ms"], Json::Null);
}

/// `GET /api/node` says why a program is stopped, so that a crash is not
/// taken for someone having pressed Stop, and whether that is `saved`: a
/// restart will not start it. `null`: it is not stopped.
///
/// - `asked`: Stop was pressed.
/// - `fault`: the program faulted.
/// - `unexpected_restart`: it was running, and the node restarted without
///   having planned to: a power cut, a crash, a watchdog, a dip in the
///   supply, an update that fell back, or the first start of this firmware.
///   No boot starts a program (A1, 2026-11-30), so this is the reason a
///   machine that was running is found stopped after one.
/// - `recorded`: it was stopped before the restart, for whichever reason.
///   A restart the node plans (a save, an update) stops it first, so it
///   says this after one.
/// - `doubt`: which program was running is in doubt.
/// - `map`: the stored I/O list does not read or is not for this board.
/// - `not_loaded`: the stored program does not compile, or the one before
///   a refused deploy could not be loaded again.
/// - `save_failed`: a start or a planned restart could not be saved.
/// - `no_program`: there is none.
#[test]
fn the_node_says_why_it_is_stopped_and_whether_that_is_saved() {
    let none = node(&view(true));
    assert_eq!(none.get("stopped"), Some(&Json::Null), "there either way: {none}");
    for (why, word) in [
        (Why::Asked, "asked"),
        (Why::Fault, "fault"),
        (Why::UnexpectedRestart, "unexpected_restart"),
        (Why::Recorded, "recorded"),
        (Why::Doubt, "doubt"),
        (Why::Map, "map"),
        (Why::NotLoaded, "not_loaded"),
        (Why::SaveFailed, "save_failed"),
        (Why::NoProgram, "no_program"),
    ] {
        for saved in [true, false] {
            let mut v = view(true);
            v.stopped = Some(Stopped { why, saved });
            let want = serde_json::json!({ "why": word, "saved": saved });
            assert_eq!(node(&v)["stopped"], want);
        }
    }
}
