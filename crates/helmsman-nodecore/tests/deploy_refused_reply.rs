//! A deploy refused because its program does not compile, on a Skipper
//! whose program was running. The rule (CLAUDE.md, "Errors a user meets",
//! Nick 2026-12-01): every failure says what was not done and whether
//! anything was changed. Main session, 2026-12-12: such a refusal changes
//! something, and says so.
//!
//! - A deploy on a new list (`POST /api/deploy`) refused on a running node
//!   leaves the program that ran stopped.
//! - A plain deploy (`PUT /api/modules/{name}`) refused on a running node
//!   restarts the program that ran from its start: its outputs dropped and
//!   its memory cleared (v2 U6).
//!
//! So its 422 is not the one for a node where nothing changed
//! (`deploy_refused`, which stays as it is). It carries the module and its
//! state after the refusal, as `controlled` does, and its text says what
//! changed. The fields are pinned here; the words are not.
//!
//! `deploy_refused_after(name, errors, state)` is the interface the tester
//! proposes (2026-12-12). The main session may name or shape it otherwise:
//! the contract is the reply.

use helmsman_nodecore::http::Response;
use helmsman_nodecore::router::{deploy_refused, deploy_refused_after, deploy_refused_unloaded};
use serde_json::Value as Json;

fn body(r: &Response) -> Json {
    serde_json::from_slice(&r.body).unwrap()
}

fn text(j: &Json) -> &str {
    let s = j["error"]
        .as_str()
        .unwrap_or_else(|| panic!("no error text: {j}"));
    assert!(!s.trim().is_empty(), "an empty error text: {j}");
    s
}

fn errors() -> Vec<String> {
    vec![
        "line 3: `x` is not declared".to_owned(),
        "line 7: expected ';'".to_owned(),
    ]
}

/// What the reply says when nothing changed.
fn unchanged() -> String {
    text(&body(&deploy_refused(&errors()))).to_owned()
}

#[test]
fn a_refusal_that_left_the_program_stopped_says_so() {
    let r = deploy_refused_after("press", &errors(), "stopped");
    let j = body(&r);
    assert_eq!(r.status, 422, "{j}");
    assert_eq!(j["module"], "press", "{j}");
    assert_eq!(j["status"]["state"], "stopped", "{j}");
    assert_eq!(j["errors"], Json::from(errors()), "{j}");
    let said = text(&j);
    assert_ne!(said, unchanged(), "said as if nothing changed: {j}");
    assert!(
        said.to_lowercase().contains("stop"),
        "does not say the program was stopped: {j}"
    );
}

#[test]
fn a_refusal_that_restarted_the_program_says_so() {
    let r = deploy_refused_after("press", &errors(), "running");
    let j = body(&r);
    assert_eq!(r.status, 422, "{j}");
    assert_eq!(j["module"], "press", "{j}");
    assert_eq!(j["status"]["state"], "running", "{j}");
    assert_eq!(j["errors"], Json::from(errors()), "{j}");
    let said = text(&j);
    assert_ne!(said, unchanged(), "said as if nothing changed: {j}");
    let stopped = body(&deploy_refused_after("press", &errors(), "stopped"));
    assert_ne!(said, text(&stopped), "a restart said as a stop: {j}");
}

/// The checker's lines go through as they are, whatever they hold: no
/// line, an empty one, quotes, a backslash, newlines, a control character.
#[test]
fn the_checkers_lines_go_through_as_they_are() {
    let odd = [
        String::new(),
        "\"quoted\" and \\ back".to_owned(),
        "two\nlines\r\n".to_owned(),
        format!("bell {} escape {}[31m", char::from(7), char::from(27)),
        "ünïcödé ✓".to_owned(),
    ];
    for errors in [Vec::new(), odd.to_vec()] {
        for state in ["stopped", "running"] {
            let r = deploy_refused_after("press", &errors, state);
            let j = body(&r);
            assert_eq!(r.status, 422, "{j}");
            assert_eq!(j["errors"], Json::from(errors.clone()), "{state}: {j}");
            text(&j);
        }
    }
}

/// A refusal after which the program that ran could not be loaded again
/// (main session, 2026-12-12): nothing is loaded now. 422, `status.state`
/// "stopped", no `module` (there is none to name), the checker's lines as
/// they are, and an error that says no program is loaded and that a
/// deploy brings one, unlike the refusal where nothing changed and the
/// two where the program that ran is still there.
#[test]
fn a_refusal_that_left_no_program_loaded_says_so() {
    for errors in [errors(), Vec::new()] {
        let r = deploy_refused_unloaded(&errors);
        let j = body(&r);
        assert_eq!(r.status, 422, "{j}");
        assert_eq!(j["status"]["state"], "stopped", "{j}");
        assert!(
            j.get("module").is_none(),
            "names a module that is not loaded: {j}"
        );
        assert_eq!(j["errors"], Json::from(errors.clone()), "{j}");
        let said = text(&j).to_lowercase();
        assert!(said.contains("deploy"), "does not say a deploy brings one: {j}");
        assert_ne!(
            said,
            unchanged().to_lowercase(),
            "said as if nothing changed: {j}"
        );
        for state in ["stopped", "running"] {
            let other = body(&deploy_refused_after("press", &errors, state));
            assert_ne!(said, text(&other).to_lowercase(), "said as {state}: {j}");
        }
    }
}
