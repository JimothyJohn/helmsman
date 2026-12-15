//! Card `skipper-list-save-stateless-rule` (Nick, 2026-12-13): a list save
//! is taken only when flash holds the program that is loaded, on the list
//! the node booted with. Otherwise it is 500 with the node's words, nothing
//! is written, and (refused up front) nothing is stopped.

use serde_json::json;

use crate::fixtures::{BROKEN, MAP, MAP_2, OTHER, PRESS, padded};
use crate::harness::Start;

/// The words of the refusal, whole.
const NOT_LOADED: &str = "the list was not saved and nothing was changed: the stored program is not the one this node is running, since a deploy did not fit or a save could not be confirmed. Deploy a program that fits, or restart the node, then save the list again";

/// A program one byte too big to keep beside the list.
fn too_big() -> String {
    padded(OTHER, helmsman_nodecore::program::MAX_SOURCE - MAP.len() + 1)
}

/// A running node on [`MAP`] after a deploy that ran but was not stored.
fn after_a_deploy_that_did_not_fit() -> crate::harness::Sim {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.deploy("big", &too_big()).expect(202);
    sim.pass_check(MAP_2);
    sim
}

#[test]
fn a_list_save_after_a_deploy_that_did_not_fit_is_refused_and_writes_nothing() {
    let sim = after_a_deploy_that_did_not_fit();
    let r = sim.put_map(MAP_2);
    assert_eq!(r.status, 500, "{}", r.text());
    assert_eq!(r.json(), json!({ "error": NOT_LOADED }));
    // Refused up front: the program that runs goes on running, no restart.
    sim.wait_scans(10);
    let s = sim.state();
    assert_eq!(
        (&s["boots"], &s["module"], &s["run"]),
        (&json!(1), &json!("big"), &json!("running")),
        "{s}"
    );
    assert_eq!(sim.map_text(), MAP);
    // Flash: the list as it was, and the program before the big one.
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP, "nothing was written");
    assert_eq!(sim.source("press"), PRESS);
}

#[test]
fn the_refusal_holds_for_every_try_and_a_restart_lifts_it() {
    let sim = after_a_deploy_that_did_not_fit();
    for _ in 0..3 {
        assert_eq!(sim.put_map(MAP_2).expect(500), json!({ "error": NOT_LOADED }));
    }
    sim.power_cycle();
    assert_eq!(sim.state()["module"], "press");
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
}

#[test]
fn a_list_save_after_a_deploy_that_was_kept_is_taken() {
    let sim = Start::with(MAP, ("press", PRESS)).start_running();
    sim.deploy("other", OTHER).expect(201);
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("other"), OTHER);
    // And it is the stored pair.
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("other"), OTHER);
}

#[test]
fn a_list_save_on_a_node_that_has_not_been_touched_is_taken() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
}

#[test]
fn a_deploy_that_fits_after_a_refusal_makes_the_list_save_possible_again() {
    // A kept deploy after the refusal makes flash hold what runs again.
    let sim = after_a_deploy_that_did_not_fit();
    assert_eq!(sim.put_map(MAP_2).status, 500);
    sim.deploy("other", OTHER).expect(201);
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("other"), OTHER);
}

#[test]
fn list_saves_one_after_another_are_each_taken() {
    let sim = Start::with(MAP, ("press", PRESS)).start();
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    sim.save(MAP);
    assert_eq!(sim.map_text(), MAP);
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    assert_eq!(sim.source("press"), PRESS);
}

#[test]
fn a_list_save_is_taken_when_the_stored_program_no_longer_compiles_at_boot() {
    // Nothing is loaded because flash holds a program that does not
    // compile: the list save is the way out, so it is let through.
    let sim = Start::with(MAP, ("press", BROKEN)).start();
    assert_eq!(sim.stopped()["why"], "not_loaded");
    sim.save(MAP_2);
    assert_eq!(sim.map_text(), MAP_2);
    sim.power_cycle();
    assert_eq!(sim.map_text(), MAP_2, "the list is what is stored");
    assert_eq!(
        sim.stopped()["why"],
        "not_loaded",
        "the stored program is left as it was"
    );
    // And a second save is taken too.
    sim.save(MAP);
    assert_eq!(sim.map_text(), MAP);
}

#[test]
fn a_first_save_of_the_list_flash_already_holds_is_refused_while_the_program_differs() {
    let sim = after_a_deploy_that_did_not_fit();
    sim.pass_check(MAP);
    let r = sim.put_map(MAP);
    assert_eq!(r.status, 500, "{}", r.text());
    assert_eq!(r.json(), json!({ "error": NOT_LOADED }));
    assert_eq!(sim.state()["run"], "running");
}
