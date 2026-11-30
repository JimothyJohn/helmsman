//! What a client is told after a Stop, and when a start is refused (design
//! v2). The fields and what they mean are pinned here, the words are not.
//!
//! - `status.state`: what the node does now.
//! - `saved`: the stop is on flash and holds over a restart. False: the
//!   program is stopped now, and a restart could start it.
//! - `outputs`: for each device, what is known of the zeros. `answered`:
//!   the device answered the write that carried them. `sent`: they were
//!   put on the network, and nothing says they arrived. `not_sent`: the
//!   wait ran out first. `link_down`. `no_outputs`. None of them says that
//!   a machine has stopped moving.
//! - `note`: text for a person, when there is something to say.

use helmsman_nodecore::http::Response;
use helmsman_nodecore::router::{Control, refused, start_not_saved, stopped};
use helmsman_nodecore::sequence::Refused;
use helmsman_nodecore::zeros::Took;
use serde_json::{Value as Json, json};

const WORDS: [(Took, &str); 5] = [
    (Took::Answered, "answered"),
    (Took::Sent, "sent"),
    (Took::NotSent, "not_sent"),
    (Took::LinkDown, "link_down"),
    (Took::NoOutputs, "no_outputs"),
];

fn body(r: &Response) -> Json {
    serde_json::from_slice(&r.body).unwrap()
}

fn has_text(j: &Json) -> bool {
    j.as_str().is_some_and(|s| !s.trim().is_empty())
}

#[test]
fn a_saved_stop_every_device_answered_needs_no_note() {
    let r = stopped(
        "press",
        true,
        &[("rio", Took::Answered), ("sensor", Took::NoOutputs)],
    );
    assert_eq!(r.status, 200);
    let j = body(&r);
    assert_eq!(j["module"], "press");
    assert_eq!(j["action"], "stop");
    assert_eq!(j["status"], json!({ "state": "stopped" }));
    assert_eq!(j["saved"], true);
    assert_eq!(
        j["outputs"],
        json!([
            { "device": "rio", "zeros": "answered" },
            { "device": "sensor", "zeros": "no_outputs" },
        ])
    );
    assert!(j["note"].is_null(), "{j}");
    assert_eq!(body(&stopped("press", true, &[]))["outputs"], json!([]));
}

#[test]
fn each_thing_that_is_not_known_is_said_and_gets_a_note() {
    for (took, word) in WORDS {
        for saved in [true, false] {
            let r = stopped("press", saved, &[("drive \"1\"\n", took)]);
            assert_eq!(r.status, 200, "the program is stopped either way");
            let j = body(&r);
            assert_eq!(j["status"]["state"], "stopped");
            assert_eq!(j["saved"], saved);
            let device = json!([{ "device": "drive \"1\"\n", "zeros": word }]);
            assert_eq!(j["outputs"], device);
            let known = matches!(took, Took::Answered | Took::NoOutputs);
            assert_eq!(has_text(&j["note"]), !(saved && known), "{j}");
        }
    }
    let note = |saved| body(&stopped("p", saved, &[("d", Took::LinkDown)]))["note"].clone();
    assert_ne!(note(true), note(false), "a stop that is not saved is said");
}

#[test]
fn a_start_whose_record_failed_is_an_error_that_says_stopped() {
    for action in [Control::Run, Control::Restart] {
        let mut errors = Vec::new();
        for stopped_saved in [true, false] {
            let r = start_not_saved("press", action, stopped_saved);
            assert_eq!(r.status, 500);
            let j = body(&r);
            assert_eq!(
                (&j["module"], &j["action"]),
                (&json!("press"), &json!(action.name()))
            );
            assert_eq!(j["status"], json!({ "state": "stopped" }));
            assert_eq!(j["saved"], stopped_saved);
            assert!(has_text(&j["error"]), "{j}");
            errors.push(j["error"].clone());
        }
        assert_ne!(errors[0], errors[1], "whether the stop holds is said");
    }
}

#[test]
fn each_refusal_has_its_status_and_a_reason() {
    for (why, status) in [
        (Refused::Busy, 503),
        (Refused::Restarting, 503),
        (Refused::Updating, 503),
        (Refused::Scanning, 409),
        (Refused::MapUnusable, 409),
        (Refused::TooSoon, 429),
        (Refused::NoProgram, 404),
    ] {
        let r = refused(why);
        assert_eq!(r.status, status, "{why:?}");
        assert!(has_text(&body(&r)["error"]), "{why:?}");
    }
}
