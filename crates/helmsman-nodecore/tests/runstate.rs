//! What a node may start, as pure rules (design v2, and the owner's rule
//! A1 of 2026-11-30): no boot starts the program. After any boot (a
//! power-on, a planned restart, a software reset, a crash, a watchdog, a
//! dip in the supply, the button, anything unclear) the program is loaded
//! and stopped until Run. The order in which things are done is
//! `sequence.rs`.
//!
//! `recorded` is the record's flag: `Some(true)` says stopped,
//! `Some(false)` says the program was left running, `None` is not known.
//! No boot starts it either way; the flag is kept so that a pressed Stop
//! is on flash, and for autostart (A2 to A5, card `skipper-autostart`,
//! not in this fix). `kept` says the loaded program is the stored one. The
//! state `next` returns is the one that holds once its write is on flash,
//! and `settle` is the only way to take it over.

use helmsman_nodecore::program::{Found, Stored};
use helmsman_nodecore::restart::Cause;
use helmsman_nodecore::runstate::{
    Boot, Early, Event, OnFlash, RunState, at_boot, before_compile, may_restart, next, settle,
};
use helmsman_nodecore::settings::Slot;

const CAUSES: [Cause; 2] = [Cause::PowerOn, Cause::Other];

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

/// Every cause with every record: nothing starts, and the record and what
/// is loaded are read as they are.
#[test]
fn no_boot_starts_the_program() {
    let p = "PROGRAM p\nEND_PROGRAM\n";
    for cause in CAUSES {
        for loads in [true, false] {
            for map_ok in [true, false] {
                for was_running in [None, Some(false), Some(true)] {
                    let boot = Boot {
                        loads,
                        map_ok,
                        cause,
                        was_running,
                    };
                    for (found, recorded, program) in [
                        (Found::Good(stored(false, p)), Some(false), true),
                        (Found::Good(stored(true, p)), Some(true), true),
                        (Found::Doubt(stored(false, p)), None, true),
                        (Found::Doubt(stored(true, p)), None, true),
                        // A map and no program: there is nothing to start.
                        (Found::Good(stored(false, "")), Some(true), false),
                        (Found::Blank, Some(true), false),
                        (Found::Bad, None, false),
                    ] {
                        let got = at_boot(&found, boot);
                        assert_eq!(got, rs(true, recorded, program && loads), "{found:?}, {boot:?}");
                    }
                }
            }
        }
    }
}

/// What a boot writes before it compiles (rule T2): "stopped", whenever a
/// program is stored and its record does not say so already. No boot
/// starts it, so that is every boot that finds it left running or in
/// doubt, and a crash in the compile, or a later power cut, cannot leave
/// "running" on flash. What the record said before that write goes on into
/// `Boot`, so that the reason is not lost with it; `None` is a doubt.
#[test]
fn a_boot_says_stopped_on_flash_before_it_compiles() {
    let p = "PROGRAM p\nEND_PROGRAM\n";
    for cause in CAUSES {
        for map_ok in [true, false] {
            for (found, says) in [
                (Found::Good(stored(false, p)), Some(false)),
                (Found::Good(stored(true, p)), Some(true)),
                (Found::Doubt(stored(false, p)), None),
                (Found::Doubt(stored(true, p)), None),
                (Found::Good(stored(false, "")), Some(true)),
                (Found::Blank, Some(true)),
                (Found::Bad, None),
            ] {
                let want = Early {
                    write: says != Some(true) && found.stored().is_some(),
                    was_running: says.map(|stopped| !stopped),
                };
                let got = before_compile(&found, cause, map_ok);
                assert_eq!(got, want, "{found:?}, {cause:?}, map {map_ok}");
            }
        }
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

/// A planned restart never starts the program (T0, decided 2026-11-30):
/// it goes ahead only once the record says stopped, and asks for that
/// write when it does not. It never records "running". With "stopped" on
/// flash first, the record never says running after a restart the node
/// made itself (what autostart, A2, will read).
#[test]
fn a_planned_restart_goes_ahead_only_on_a_record_that_says_stopped() {
    for s in states() {
        let may = s.recorded == Some(true);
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
