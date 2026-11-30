//! What a node may start, as pure rules (design v2): after any restart the
//! stored program starts only if its record says it was running. The order
//! in which things are done is `sequence.rs`.
//!
//! `recorded` is what a restart would do: `Some(true)` starts nothing,
//! `Some(false)` starts the stored program, `None` is not known. `kept`
//! says the loaded program is the stored one. The state `next` returns is
//! the one that holds once its write is on flash, and `settle` is the only
//! way to take it over.

use helmsman_nodecore::program::{Found, Stored};
use helmsman_nodecore::runstate::{Event, OnFlash, RunState, at_boot, may_restart, next, settle};
use helmsman_nodecore::settings::Slot;

const EVENTS: [Event; 8] = [
    Event::Stop,
    Event::Fault,
    Event::Run,
    Event::Restart,
    Event::DeployKept,
    Event::DeployNotKept,
    Event::DeployRefused,
    Event::SelfRestart,
];
const FLAGS: [Option<bool>; 3] = [None, Some(false), Some(true)];

const fn rs(stopped: bool, recorded: Option<bool>, kept: bool) -> RunState {
    RunState {
        stopped,
        recorded,
        kept,
    }
}

fn states() -> Vec<RunState> {
    let mut all = Vec::new();
    for stopped in [false, true] {
        for recorded in FLAGS {
            for kept in [false, true] {
                all.push(rs(stopped, recorded, kept));
            }
        }
    }
    all
}

fn stored(stopped: bool, source: &str) -> Stored {
    Stored {
        slot: Slot::A,
        seq: 1,
        name: "press".into(),
        source: source.into(),
        map: String::new(),
        stopped,
    }
}

#[test]
fn only_a_good_record_that_says_running_starts_at_boot() {
    let p = "PROGRAM p\nEND_PROGRAM\n";
    let running = at_boot(&Found::Good(stored(false, p)), true);
    assert_eq!(running, rs(false, Some(false), true));
    for (found, usable, recorded, kept) in [
        (Found::Good(stored(true, p)), true, Some(true), true),
        (Found::Good(stored(true, p)), false, Some(true), false),
        // It does not compile, or its map does not read: nothing is
        // loaded, and the record still says running until it is written.
        (Found::Good(stored(false, p)), false, Some(false), false),
        (Found::Doubt(stored(false, p)), true, None, true),
        (Found::Doubt(stored(true, p)), true, None, true),
        (Found::Doubt(stored(false, p)), false, None, false),
        // A map and no program: a restart has nothing to start.
        (Found::Good(stored(false, "")), true, Some(true), false),
        (Found::Blank, true, Some(true), false),
        (Found::Bad, true, None, false),
    ] {
        assert_eq!(
            at_boot(&found, usable),
            rs(true, recorded, kept),
            "{found:?}, usable {usable}"
        );
    }
}

#[test]
fn a_stop_and_a_fault_record_stopped() {
    for s in states() {
        for e in [Event::Stop, Event::Fault] {
            let write = (s.recorded != Some(true)).then_some(true);
            assert_eq!(next(s, e), (rs(true, Some(true), s.kept), write), "{s:?}, {e:?}");
        }
    }
}

/// Run on a program that is not the stored one leaves the stored one
/// recorded as stopped: a restart would start that one, not this.
#[test]
fn a_start_records_running_only_for_the_stored_program() {
    for s in states() {
        for e in [Event::Run, Event::Restart] {
            let flag = !s.kept;
            let write = (s.recorded != Some(flag)).then_some(flag);
            assert_eq!(next(s, e), (rs(false, Some(flag), s.kept), write), "{s:?}, {e:?}");
        }
        // The frame with the program in it is always written.
        assert_eq!(
            next(s, Event::DeployKept),
            (rs(false, Some(false), true), Some(false))
        );
        let write = (s.recorded != Some(true)).then_some(true);
        assert_eq!(
            next(s, Event::DeployNotKept),
            (rs(false, Some(true), false), write),
            "{s:?}"
        );
        assert_eq!(next(s, Event::DeployRefused), (s, None));
    }
}

/// A restart may go ahead when it starts nothing, or only the stored
/// program while that is running. It never records "running".
#[test]
fn a_planned_restart_never_starts_what_was_not_running() {
    for s in states() {
        let may = match s.recorded {
            None => false,
            Some(true) => true,
            Some(false) => !s.stopped && s.kept,
        };
        assert_eq!(may_restart(s), may, "{s:?}");
        let want = if may {
            (s, None)
        } else {
            (rs(s.stopped, Some(true), s.kept), Some(true))
        };
        assert_eq!(next(s, Event::SelfRestart), want, "{s:?}");
        assert!(may_restart(want.0), "{s:?}");
    }
}

#[test]
fn no_write_repeats_the_record_and_every_frame_has_a_known_flag() {
    for s in states() {
        for e in EVENTS {
            let (to, write) = next(s, e);
            if e != Event::DeployKept {
                assert!(write.is_none() || write != s.recorded, "{s:?}, {e:?}");
            }
            assert_eq!(to.recorded, write.or(s.recorded), "{s:?}, {e:?}");
        }
    }
}

/// After a write the record is what flash says it is. A program runs only
/// if that was the plan, the write worked, flash holds just what was
/// planned, and no Stop came in the meantime.
#[test]
fn settle_lets_nothing_run_on_a_doubt_or_past_a_stop() {
    for now in states() {
        for e in EVENTS {
            let (planned, _) = next(now, e);
            for stop_seen in [false, true] {
                for ok in [false, true] {
                    for recorded in FLAGS {
                        for kept in [false, true] {
                            let flash = OnFlash { ok, recorded, kept };
                            let got = settle(now, planned, stop_seen, flash);
                            let runs = !planned.stopped
                                && !stop_seen
                                && ok
                                && recorded == planned.recorded
                                && kept == planned.kept
                                && recorded.is_some();
                            let what = format!("{now:?}, {e:?}, stop {stop_seen}, {flash:?}");
                            assert_eq!(got, rs(!runs, recorded, kept), "{what}");
                        }
                    }
                }
            }
        }
    }
}
