//! The order a node does things in when it is asked to stop, start,
//! deploy, save or restart (design v2), as one step machine both firmwares
//! and the host stand-in run: `helmsman_nodecore::sequence`.
//!
//! The caller, under the lock that guards the outputs:
//!
//! - `ask` and `fault` take effect before they return. After a Stop or a
//!   fault `scans()` is false, and `poll` gives `Zero` next even while
//!   another step is under way. A Stop is never refused.
//! - `poll` gives the next step. `Zero`, `Start` and `Reset` are done in
//!   the same hold of the lock as the `poll` that gave them. The others
//!   take time and end with `done`; until then `poll` gives only `Zero`.
//! - `Zero` clears everything the next scan or a device could send: the
//!   scan's own output image, the outputs the device tasks copy, and the
//!   shared values. An output left in the scan's image comes back on the
//!   first scan after a start.
//! - The program is scanned, and its outputs published, only while
//!   `scans()` is true.
//! - After a write that failed, both slots are read again. If they cannot
//!   be, `recorded` is `None`, and `kept` is what it was: a flag or a map
//!   does not change which program is stored. After a deploy's frame it is
//!   false.
//! - `AwaitZeros` ends when every device was sent the zeros or the wait is
//!   over (`zeros.rs`). `Flush` ends when the replies were sent or that
//!   wait is over; it must not hold up a Stop.

use std::collections::BTreeMap;

use helmsman_nodecore::program::{self, Found, SLOT_LEN, choose, encode, select};
use helmsman_nodecore::runstate::{OnFlash, RunState};
use helmsman_nodecore::sequence::{
    Answer, Ask, Compiled, Done, Refused, START_BURST, START_EVERY_MS, Save, Sequence, Step, Ticket, What,
};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;
use proptest::sample::Index;

const SECTOR: usize = 4096;

#[derive(Debug, Clone, Copy)]
enum Flash {
    Lands,
    /// Failed, and the slot holds part of it.
    Torn(Index),
    /// Reported as failed, and all of it is on flash.
    FailsButLands,
    /// Failed, and flash cannot be read back; whether it landed.
    Unread(bool),
    /// The power goes part of the way through, or as it lands.
    CutTorn(Index),
    CutAfter,
}

/// What the world does next.
#[derive(Debug, Clone, Copy)]
enum Op {
    Ask(Ask),
    Fault,
    /// The caller takes one step (or ends the one under way, so).
    Go(Flash, u8),
    /// A crash, a watchdog or a power cut, then a boot.
    Reboot {
        usable: bool,
    },
    /// A reboot that finds one slot damaged.
    Damage {
        b: bool,
        at: Index,
        usable: bool,
    },
}

struct Node {
    slots: [Vec<u8>; 2],
    seq: Sequence,
    /// The program in memory, and the one a deploy put aside.
    loaded: Option<String>,
    before: Option<String>,
    texts: BTreeMap<Ticket, String>,
    open: BTreeMap<Ticket, (Ask, usize)>,
    under_way: Option<Step>,
    now_ms: u64,
    names: usize,
    /// An output may be on; the zeros since were waited for.
    driven: bool,
    quiet: bool,
    // What has been promised and done, for the invariants.
    starts_asked: usize,
    stop_saved: bool,
    last_ran: Option<String>,
    landed_start: Option<String>,
    writes: usize,
    resets: usize,
    answers: Vec<(Ask, Answer)>,
}

fn source(name: usize) -> String {
    format!("PROGRAM p{name}\nEND_PROGRAM\n")
}

impl Node {
    fn new(record: Option<bool>) -> Self {
        let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
        if let Some(stopped) = record {
            encode("p", &source(0), "# map\n", stopped, 1, &mut slots[0]).unwrap();
        }
        let found = select(&slots[0], &slots[1]);
        let mut n = Self {
            slots,
            seq: Sequence::boot(&found, true),
            loaded: None,
            before: None,
            texts: BTreeMap::new(),
            open: BTreeMap::new(),
            under_way: None,
            now_ms: 0,
            names: 0,
            driven: false,
            quiet: true,
            starts_asked: 0,
            stop_saved: false,
            last_ran: record.filter(|s| !s).map(|_| source(0)),
            landed_start: None,
            writes: 0,
            resets: 0,
            answers: Vec::new(),
        };
        n.boot(true);
        n
    }

    fn found(&self) -> Found {
        select(&self.slots[0], &self.slots[1])
    }

    fn stored(&self) -> Option<String> {
        choose(&self.slots[0], &self.slots[1])
            .map(|s| s.source)
            .filter(|s| !s.is_empty())
    }

    fn state(&self) -> RunState {
        self.seq.state()
    }

    /// Any restart: what is in memory is gone, flash is what it is.
    fn boot(&mut self, usable: bool) {
        let found = self.found();
        self.seq = Sequence::boot(&found, usable);
        self.loaded = self.stored().filter(|_| usable);
        (self.before, self.under_way) = (None, None);
        self.texts.clear();
        self.open.clear();
        (self.driven, self.quiet) = (false, true);
        if self.seq.scans() {
            assert!(
                matches!(&found, Found::Good(s) if !s.stopped),
                "a doubt started it: {found:?}"
            );
            assert!(usable, "a program that does not compile was started");
            assert!(!self.stop_saved, "a stop acknowledged as saved did not hold");
            assert!(
                self.loaded == self.last_ran || self.loaded == self.landed_start,
                "{:?} was started; {:?} ran, and {:?} was being started",
                self.loaded,
                self.last_ran,
                self.landed_start
            );
        }
        self.scan();
    }

    /// The scan loop's turn.
    fn scan(&mut self) {
        if !self.seq.scans() {
            return;
        }
        assert!(self.loaded.is_some(), "there is nothing to scan");
        let state = self.state();
        assert_eq!(state.kept, self.loaded == self.stored(), "{state:?}");
        let says = self.found().recorded();
        assert_eq!(says, Some(!state.kept), "it runs against its record: {state:?}");
        (self.driven, self.quiet) = (true, false);
        self.last_ran.clone_from(&self.loaded);
    }

    fn ask(&mut self, ask: Ask) -> Result<Ticket, Refused> {
        self.now_ms += 1;
        let got = self.seq.ask(ask, self.now_ms);
        if matches!(ask, Ask::Stop) {
            assert!(got.is_ok(), "a Stop was refused: {got:?}");
        }
        if let Ok(ticket) = got {
            match ask {
                Ask::Stop => self.must_be_zeroed(),
                Ask::Run | Ask::Restart | Ask::Deploy => {
                    self.starts_asked += 1;
                    self.stop_saved = false;
                }
                Ask::Save(_) => {}
            }
            self.names += 1;
            let text = if matches!(ask, Ask::Deploy) {
                source(self.names)
            } else {
                format!("# map {}\n", self.names)
            };
            self.texts.insert(ticket, text);
            let fresh = self.open.insert(ticket, (ask, self.starts_asked));
            assert!(fresh.is_none(), "ticket {ticket} was given out twice");
        }
        self.collect();
        got
    }

    fn fault(&mut self) {
        if self.seq.scans() {
            self.seq.fault();
            self.must_be_zeroed();
        }
    }

    /// After a Stop or a fault, whatever is under way.
    fn must_be_zeroed(&mut self) {
        assert!(!self.seq.scans(), "it still scans after a Stop or a fault");
        assert_eq!(self.seq.poll(), Some(Step::Zero), "during {:?}", self.under_way);
        (self.driven, self.quiet) = (false, false);
    }

    fn collect(&mut self) {
        let tickets: Vec<Ticket> = self.open.keys().copied().collect();
        for t in tickets {
            let Some(answer) = self.seq.answer(t) else {
                continue;
            };
            let (ask, starts) = self.open.remove(&t).unwrap();
            match (ask, answer) {
                (Ask::Stop, Answer::Stopped { saved }) => {
                    if starts == self.starts_asked {
                        assert!(!self.seq.scans());
                        self.stop_saved |= saved;
                    }
                    let says = self.state().recorded == Some(true);
                    assert!(!saved || says, "saved, and the record is not known to be");
                    if saved {
                        assert_eq!(self.found().recorded(), Some(true), "it claims a save");
                    }
                }
                (Ask::Run | Ask::Restart | Ask::Deploy, Answer::Running { kept }) => {
                    assert!(self.seq.scans(), "answered as running and it is not");
                    assert_eq!(kept, self.loaded == self.stored());
                }
                (
                    Ask::Run | Ask::Restart | Ask::Deploy | Ask::Save(_),
                    Answer::NotSaved { stopped_saved },
                ) => {
                    let since = starts != self.starts_asked;
                    assert!(since || !self.seq.scans(), "refused, and it runs");
                    if stopped_saved {
                        assert_eq!(self.found().recorded(), Some(true));
                    }
                }
                (Ask::Run | Ask::Restart | Ask::Deploy, Answer::Cancelled)
                | (Ask::Deploy, Answer::DeployRefused)
                | (Ask::Save(_), Answer::Restarting) => {}
                other => panic!("not an answer to what was asked: {other:?}"),
            }
            self.answers.push((ask, answer));
        }
    }

    /// Writes as esp-storage does: each sector the frame touches is erased
    /// and written back with what the frame does not cover.
    fn write(&mut self, what: What, stopped: bool, flash: Flash) {
        self.writes += 1;
        let current = choose(&self.slots[0], &self.slots[1]);
        let (slot, seq) = program::next(current.as_ref());
        let (mut src, mut map) = current.map_or_else(Default::default, |s| (s.source, s.map));
        match what {
            What::Stored => {}
            What::Deploy(t) => src.clone_from(&self.texts[&t]),
            What::Map(t) => map.clone_from(&self.texts[&t]),
        }
        let mut frame = vec![0xFF; SLOT_LEN];
        let len = encode("p", &src, &map, stopped, seq, &mut frame).unwrap();
        let old = &mut self.slots[usize::from(slot == Slot::B)];
        let (landed, until) = match flash {
            Flash::Lands | Flash::FailsButLands | Flash::Unread(true) | Flash::CutAfter => (true, len),
            Flash::Unread(false) => (false, len / 2),
            Flash::Torn(at) | Flash::CutTorn(at) => (false, at.index(len)),
        };
        old[..until].copy_from_slice(&frame[..until]);
        if landed {
            if !stopped && !src.is_empty() {
                self.landed_start = Some(src);
            }
        } else {
            let sector_end = (until / SECTOR + 1) * SECTOR;
            old[until..sector_end].fill(0xFF);
        }
    }

    /// Nothing may be written to flash, and the node may not reset, with
    /// an output on or before the zeros were waited for.
    fn must_be_quiet(&self, step: Step) {
        assert!(!self.driven, "{step:?} with the outputs on");
        assert!(self.quiet, "{step:?} before the zeros were waited for");
        assert!(!self.seq.scans(), "{step:?} while the program scans");
    }

    /// A restart now would start nothing, or only what was running.
    fn must_be_recorded(&self, step: Step) {
        let s = self.state();
        let says = self.found().recorded();
        assert_eq!(says, s.recorded, "{step:?} on a record it does not know");
        assert!(
            says == Some(true) || (says == Some(false) && !s.stopped && s.kept),
            "{step:?}: a restart would start what was not running: {s:?}"
        );
    }

    /// One step, or the end of the one under way. False: nothing to do.
    fn go(&mut self, flash: Flash, choice: u8) -> bool {
        if let Some(step) = self.under_way.take() {
            self.end(step, flash, choice);
        } else {
            let Some(step) = self.seq.poll() else {
                self.collect();
                return false;
            };
            self.begin(step);
        }
        self.collect();
        self.scan();
        true
    }

    fn begin(&mut self, step: Step) {
        match step {
            Step::Zero => (self.driven, self.quiet) = (false, false),
            Step::Start { .. } => {
                assert!(self.seq.scans());
                self.must_be_zero_before_start();
            }
            Step::Reset => {
                self.must_be_quiet(step);
                self.must_be_recorded(step);
                assert!(
                    self.open.values().all(|(ask, _)| !matches!(ask, Ask::Stop)),
                    "reset with a Stop not answered"
                );
                self.resets += 1;
                self.boot(true);
            }
            Step::Write { .. } => {
                self.must_be_quiet(step);
                self.under_way = Some(step);
            }
            // Once a new image's slot is selected any reset boots it, so
            // the record must be right before and not only at the reset.
            Step::Change(_) => {
                self.must_be_quiet(step);
                self.must_be_recorded(step);
                self.under_way = Some(step);
            }
            Step::AwaitZeros | Step::Compile(_) | Step::Restore | Step::Flush => self.under_way = Some(step),
        }
    }

    fn must_be_zero_before_start(&self) {
        let restart = self.last_ran == self.loaded;
        assert!(
            !self.driven || restart,
            "a program starts over another one's outputs"
        );
    }

    fn end(&mut self, step: Step, flash: Flash, choice: u8) {
        match step {
            Step::AwaitZeros => {
                self.quiet = !self.driven;
                self.seq.done(Done::Zeros);
            }
            Step::Compile(t) => {
                let compiled = match choice % 4 {
                    0 => Compiled::TooBig,
                    1 => Compiled::Refused { restored: true },
                    2 if choice > 200 => {
                        self.loaded = None;
                        Compiled::Refused { restored: false }
                    }
                    _ => Compiled::Fits,
                };
                if matches!(compiled, Compiled::Fits | Compiled::TooBig) {
                    self.before = self.loaded.replace(self.texts[&t].clone());
                }
                self.seq.done(Done::Compiled(compiled));
            }
            Step::Restore => {
                self.loaded = self.before.take().filter(|_| choice < 230);
                let kept = self.loaded.is_some() && self.loaded == self.stored();
                let loaded = self.loaded.is_some();
                self.seq.done(Done::Restored { loaded, kept });
            }
            Step::Write { what, stopped } => {
                self.write(what, stopped, flash);
                let kept = self.loaded.is_some() && self.loaded == self.stored();
                let recorded = self.found().recorded();
                let on_flash = match flash {
                    Flash::CutTorn(_) | Flash::CutAfter => return self.boot(true),
                    Flash::Lands => OnFlash {
                        ok: true,
                        recorded,
                        kept,
                    },
                    Flash::Torn(_) | Flash::FailsButLands => OnFlash {
                        ok: false,
                        recorded,
                        kept,
                    },
                    Flash::Unread(_) => OnFlash {
                        ok: false,
                        recorded: None,
                        kept: self.state().kept && !matches!(what, What::Deploy(_)),
                    },
                };
                self.seq.done(Done::Wrote(on_flash));
            }
            Step::Change(_) => self.seq.done(Done::Changed(choice < 200)),
            Step::Flush => self.seq.done(Done::Flushed),
            Step::Zero | Step::Start { .. } | Step::Reset => unreachable!(),
        }
    }

    fn reboot(&mut self, usable: bool, damaged: bool) {
        let steady = self.seq.scans() && self.under_way.is_none() && usable && !damaged;
        let (kept, ran) = (self.state().kept, self.loaded.clone());
        self.boot(usable);
        if steady {
            assert_eq!(self.seq.scans(), kept, "a running machine, and a good record");
            assert!(!kept || self.loaded == ran);
        }
    }

    fn op(&mut self, op: Op) {
        match op {
            Op::Ask(ask) => _ = self.ask(ask),
            Op::Fault => self.fault(),
            Op::Go(flash, choice) => _ = self.go(flash, choice),
            Op::Reboot { usable } => self.reboot(usable, false),
            Op::Damage { b, at, usable } => {
                let slot = &mut self.slots[usize::from(b)];
                let end = slot.iter().rposition(|x| *x != 0xFF).map_or(SLOT_LEN, |k| k + 1);
                slot[at.index(end)] ^= 0x04;
                let found = self.found();
                self.reboot(usable, true);
                let doubt = matches!(found, Found::Doubt(_) | Found::Bad);
                assert!(!doubt || !self.seq.scans(), "{found:?} was started");
            }
        }
    }

    /// Everything goes well from here on, until there is nothing to do.
    fn drain(&mut self) {
        for _ in 0..200 {
            if !self.go(Flash::Lands, 3) {
                assert!(self.open.is_empty(), "never answered: {:?}", self.open);
                return;
            }
        }
        panic!("it never came to rest: {:?}", self.state());
    }

    /// Asks, lets it finish, and gives the answer.
    fn ask_now(&mut self, ask: Ask) -> Answer {
        self.ask(ask).unwrap_or_else(|e| panic!("{ask:?}: {e:?}"));
        self.drain();
        self.answers.last().unwrap().1
    }

    /// Goes on until `at` is under way.
    fn until(&mut self, at: impl Fn(Step) -> bool) {
        for _ in 0..50 {
            if self.under_way.is_some_and(&at) {
                return;
            }
            assert!(self.go(Flash::Lands, 3), "it came to rest first");
        }
        panic!("never got there");
    }
}

const fn is_write(s: Step) -> bool {
    matches!(s, Step::Write { .. })
}

const SAVES: [Ask; 2] = [Ask::Save(Save::Map), Ask::Save(Save::Other)];
const STARTS: [Ask; 3] = [Ask::Run, Ask::Restart, Ask::Deploy];
const STOPPED: Answer = Answer::Stopped { saved: true };

#[test]
fn a_stop_is_zeros_then_their_wait_then_the_flag_then_the_answer() {
    let mut n = Node::new(Some(false));
    let t = n.ask(Ask::Stop).unwrap(); // took the Zero
    let mut steps = Vec::new();
    while let Some(step) = n.seq.poll() {
        n.collect();
        assert!(n.open.contains_key(&t), "answered before the flag was on flash");
        steps.push(step);
        n.begin(step);
        n.under_way = None;
        n.end(step, Flash::Lands, 3);
    }
    let flag = Step::Write {
        what: What::Stored,
        stopped: true,
    };
    assert_eq!(steps, [Step::AwaitZeros, flag]);
    n.collect();
    assert_eq!(n.answers, [(Ask::Stop, STOPPED)]);
    // Stopped already: zeroed and waited for again, and nothing to write.
    assert_eq!(n.ask_now(Ask::Stop), STOPPED);
    assert_eq!(n.writes, 1);
}

#[test]
fn a_planned_restart_is_zeros_wait_flag_change_replies_then_reset() {
    for (save, running, want) in [
        (Save::Map, true, "Zero AwaitZeros Write Flush Reset"),
        (Save::Map, false, "Zero AwaitZeros Write Flush Reset"),
        (Save::Other, true, "Zero AwaitZeros Change Flush Reset"),
        (Save::Other, false, "Zero AwaitZeros Change Flush Reset"),
    ] {
        let mut n = Node::new(Some(!running));
        let t = n.ask(Ask::Save(save)).unwrap();
        let mut names = Vec::new();
        while n.resets == 0 {
            let step = n.seq.poll().expect("a reset ends it");
            names.push(format!("{step:?}").split([' ', '(']).next().unwrap().to_string());
            if let Step::Write { what, stopped } = step {
                assert_eq!((what, stopped), (What::Map(t), !running));
            }
            n.begin(step);
            if let Some(step) = n.under_way.take() {
                n.end(step, Flash::Lands, 3);
            }
        }
        assert_eq!(names.join(" "), want, "{save:?}, running {running}");
        assert_eq!(n.seq.scans(), running, "{save:?}");
    }
}

/// A Stop zeroes the outputs while a write, a compile or a reply is under
/// way, and holds afterwards; the start it overtook does not happen.
#[test]
fn a_stop_overtakes_whatever_is_under_way() {
    for ask in STARTS {
        for stopped in [true, false] {
            for steps in 0..8 {
                let mut n = Node::new(Some(stopped));
                let ran = n.loaded.clone();
                n.ask(ask).unwrap();
                for _ in 0..steps {
                    n.go(Flash::Lands, 3);
                }
                let answered = !n.answers.is_empty();
                // A deploy whose frame was begun may be on flash, and stays.
                let begun = n.under_way.is_some_and(is_write) || n.writes > 0;
                n.ask(Ask::Stop).unwrap();
                n.drain();
                let what = format!("{ask:?}, stopped {stopped}, after {steps} steps");
                assert!(!n.seq.scans(), "{what}");
                assert_eq!(n.state().recorded, Some(true), "{what}");
                assert!(n.answers.contains(&(Ask::Stop, STOPPED)), "{what}");
                if !answered {
                    assert!(n.answers.contains(&(ask, Answer::Cancelled)), "{what}");
                    if !begun {
                        assert_eq!(n.loaded, ran, "{what}: the program before is back");
                    }
                }
                n.reboot(true, false);
                assert!(!n.seq.scans(), "{what}, then a power cut");
            }
        }
    }
}

#[test]
fn a_waiting_request_is_never_overwritten() {
    let mut n = Node::new(Some(true));
    n.ask(Ask::Run).unwrap();
    for ask in STARTS.into_iter().chain(SAVES) {
        assert_eq!(n.ask(ask), Err(Refused::Busy), "{ask:?}");
    }
    let first = n.ask(Ask::Stop).unwrap();
    let second = n.ask(Ask::Stop).unwrap();
    assert_ne!(first, second);
    n.drain();
    assert_eq!(n.answers.iter().filter(|(_, a)| *a == STOPPED).count(), 2);
    assert!(n.answers.contains(&(Ask::Run, Answer::Cancelled)));
    // A start asked for after the Stop is a start.
    n.ask(Ask::Stop).unwrap();
    n.ask(Ask::Run).unwrap();
    n.drain();
    assert!(n.seq.scans());
}

/// From the moment a save is taken up nothing can start, and a Stop still
/// gets in, up to the reset, and is on flash and answered before it.
#[test]
fn a_stop_during_a_planned_restart_holds_after_it() {
    for save in SAVES {
        for steps in 0..8 {
            let mut n = Node::new(Some(false));
            n.ask(save).unwrap();
            for _ in 0..steps {
                n.go(Flash::Lands, 3);
            }
            if n.resets > 0 {
                break;
            }
            if steps > 0 {
                for ask in STARTS.into_iter().chain(SAVES) {
                    assert_eq!(n.ask(ask), Err(Refused::Restarting), "{ask:?}");
                }
            }
            n.ask(Ask::Stop).unwrap();
            n.drain();
            assert_eq!(n.resets, 1, "{save:?}, after {steps} steps");
            assert!(!n.seq.scans(), "{save:?}, after {steps} steps");
            assert!(n.answers.contains(&(Ask::Stop, STOPPED)));
        }
    }
}

#[test]
fn a_stop_that_cannot_be_saved_holds_and_says_so() {
    let mut n = Node::new(Some(false));
    n.ask(Ask::Stop).unwrap();
    n.until(is_write);
    n.go(Flash::Unread(false), 3);
    n.drain();
    assert_eq!(n.answers, [(Ask::Stop, Answer::Stopped { saved: false })]);
    assert!(!n.seq.scans());
    // The next Stop tries again.
    assert_eq!(n.ask_now(Ask::Stop), STOPPED);
}

/// A Run or Restart whose record cannot be written is refused and stays
/// stopped, "stopped" is written back once, and the answer says whether
/// that worked. After a doubt, only a write that works lets it start.
#[test]
fn a_start_that_cannot_be_recorded_is_refused_and_stays_stopped() {
    for ask in [Ask::Run, Ask::Restart] {
        for first in [Flash::FailsButLands, Flash::Unread(true), Flash::Unread(false)] {
            for back in [Flash::Lands, Flash::Unread(false)] {
                let mut n = Node::new(Some(true));
                n.ask(ask).unwrap();
                n.until(is_write);
                n.go(first, 3);
                n.until(is_write);
                n.go(back, 3);
                n.drain();
                let stopped_saved = matches!(back, Flash::Lands);
                assert_eq!(n.answers, [(ask, Answer::NotSaved { stopped_saved })]);
                assert_eq!((n.seq.scans(), n.writes), (false, 2), "{first:?}, {back:?}");
                assert_eq!(n.ask_now(ask), Answer::Running { kept: true });
            }
        }
    }
}

/// A restart that cannot be recorded does not happen, and what was paused
/// for it does not start again by itself.
#[test]
fn a_save_that_fails_restarts_nothing_and_resumes_nothing() {
    for running in [true, false] {
        let mut n = Node::new(Some(!running));
        n.ask(Ask::Save(Save::Map)).unwrap();
        n.until(is_write);
        n.go(Flash::Unread(false), 3);
        n.drain();
        assert_eq!((n.resets, n.seq.scans()), (0, false));
        let saved = n.state().recorded == Some(true);
        let want = Answer::NotSaved { stopped_saved: saved };
        assert_eq!(n.answers, [(Ask::Save(Save::Map), want)]);

        // The settings, or the new image's slot, did not take.
        let mut n = Node::new(Some(!running));
        n.ask(Ask::Save(Save::Other)).unwrap();
        n.until(|s| matches!(s, Step::Change(_)));
        n.go(Flash::Lands, 255);
        n.drain();
        assert_eq!((n.resets, n.seq.scans()), (0, false));
        assert_eq!(n.state().recorded, Some(true));
    }
}

/// The same for a program that is not the stored one, where the record
/// says stopped already and there is nothing to write.
#[test]
fn a_save_that_fails_does_not_resume_an_unkept_program() {
    let mut n = Node::new(Some(false));
    n.ask(Ask::Deploy).unwrap();
    n.until(|s| matches!(s, Step::Compile(_)));
    n.go(Flash::Lands, 0); // too big
    n.drain();
    assert!(n.seq.scans() && !n.state().kept);
    n.ask(Ask::Save(Save::Other)).unwrap();
    n.until(|s| matches!(s, Step::Change(_)));
    n.go(Flash::Lands, 255);
    n.drain();
    assert_eq!((n.resets, n.seq.scans()), (0, false));
    let not_saved = Answer::NotSaved { stopped_saved: true };
    assert_eq!(n.answers.last(), Some(&(Ask::Save(Save::Other), not_saved)));
}

/// New settings and a new image's slot wait for the flag: after a Stop
/// that could not be saved, and when one comes in before the change. If
/// the flag cannot be written, they are not changed at all.
#[test]
fn settings_and_a_new_image_wait_for_the_flag() {
    for works in [true, false] {
        for stop_first in [true, false] {
            let mut n = Node::new(Some(false));
            if stop_first {
                n.ask(Ask::Stop).unwrap();
                n.until(is_write);
                n.go(Flash::Unread(false), 3);
                n.drain();
                n.ask(Ask::Save(Save::Other)).unwrap();
            } else {
                n.ask(Ask::Save(Save::Other)).unwrap();
                n.until(|s| s == Step::AwaitZeros);
                n.ask(Ask::Stop).unwrap();
            }
            let what = format!("flash works {works}, stopped before the save {stop_first}");
            let mut changed = false;
            for _ in 0..50 {
                let step = n.under_way;
                changed |= step.is_some_and(|s| matches!(s, Step::Change(_)));
                let flash = if works { Flash::Lands } else { Flash::Unread(false) };
                if !n.go(flash, 3) || n.resets > 0 {
                    break;
                }
            }
            assert_eq!((changed, n.resets), (works, usize::from(works)), "{what}");
            assert!(!n.seq.scans(), "{what}");
            let not_saved = Answer::NotSaved { stopped_saved: false };
            let refused = n.answers.contains(&(Ask::Save(Save::Other), not_saved));
            assert_eq!(refused, !works, "{what}: {:?}", n.answers);
        }
    }
}

/// A program too big to keep runs with the stored one recorded as stopped
/// first, and Run on it later leaves that record alone.
#[test]
fn an_unkept_program_never_lets_the_stored_one_start() {
    let mut n = Node::new(Some(false));
    n.ask(Ask::Deploy).unwrap();
    n.until(|s| matches!(s, Step::Compile(_)));
    n.go(Flash::Lands, 0); // too big
    n.drain();
    assert_eq!(n.answers.last().unwrap().1, Answer::Running { kept: false });
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 1));
    for ask in [Ask::Stop, Ask::Run, Ask::Restart] {
        n.ask_now(ask);
    }
    assert!(n.seq.scans());
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 1));
    n.reboot(true, false);
    assert!(!n.seq.scans());
}

#[test]
fn a_refused_deploy_leaves_a_running_machine_and_a_stopped_one_alone() {
    for running in [true, false] {
        let mut n = Node::new(Some(!running));
        n.ask(Ask::Deploy).unwrap();
        n.until(|s| matches!(s, Step::Compile(_)));
        n.go(Flash::Lands, 1);
        n.drain();
        assert_eq!(n.answers, [(Ask::Deploy, Answer::DeployRefused)]);
        assert_eq!((n.seq.scans(), n.writes), (running, 0));
        // And when the program before cannot be loaded again, that is
        // recorded as a stop.
        n.ask(Ask::Deploy).unwrap();
        n.until(|s| matches!(s, Step::Compile(_)));
        n.go(Flash::Lands, 202);
        n.drain();
        assert_eq!((n.seq.scans(), n.state().recorded), (false, Some(true)));
        assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
    }
}

#[test]
fn a_fault_and_a_program_that_does_not_compile_are_recorded_as_stops() {
    let mut n = Node::new(Some(false));
    n.fault();
    n.drain();
    n.reboot(true, false);
    assert_eq!((n.seq.scans(), n.writes), (false, 1));

    let mut n = Node::new(Some(false));
    n.reboot(false, false);
    n.drain();
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 1));
    n.reboot(true, false);
    assert!(!n.seq.scans(), "it compiles again, and nobody pressed Run");
}

/// A doubt is written down as a stop, so it is still one when the slot
/// that caused it reads well again. Two bad slots are left as they are:
/// what is on them may be read yet.
#[test]
fn a_doubt_at_boot_becomes_a_stop_and_bad_slots_are_not_written_over() {
    let mut n = Node::new(Some(true));
    n.ask_now(Ask::Run);
    let good = n.slots.clone();
    n.slots[0][60] ^= 1;
    n.reboot(true, true);
    assert!(!n.seq.scans());
    n.drain();
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 2));

    n.slots = good;
    n.slots.iter_mut().for_each(|s| s[60] ^= 1);
    let bad = n.slots.clone();
    n.reboot(true, true);
    n.drain();
    assert_eq!((n.slots == bad, n.writes), (true, 2));
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
}

#[test]
fn a_node_with_no_record_saves_restarts_and_takes_its_first_program() {
    let mut n = Node::new(None);
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
    n.ask_now(Ask::Save(Save::Other));
    assert_eq!((n.resets, n.writes), (1, 0));
    n.ask_now(Ask::Save(Save::Map));
    assert_eq!((n.resets, n.writes, n.seq.scans()), (2, 1, false));
    assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    n.reboot(true, false);
    assert!(n.seq.scans());
}

/// One write for each real change, and none for a request that changes
/// nothing.
#[test]
fn a_write_for_each_change_and_none_without_one() {
    let mut n = Node::new(Some(false));
    for ask in [Ask::Run, Ask::Restart, Ask::Run] {
        assert_eq!(n.ask_now(ask), Answer::Running { kept: true });
    }
    assert_eq!(n.writes, 0);
    for (ask, writes) in [
        (Ask::Stop, 1),
        (Ask::Stop, 1),
        (Ask::Run, 2),
        (Ask::Restart, 2),
        (Ask::Stop, 3),
    ] {
        n.ask_now(ask);
        assert_eq!(n.writes, writes, "{ask:?}");
    }
}

/// A client that alternates Run and Stop is held back at Run. A Stop is
/// never held back and is always saved, so a Stop only ever writes after a
/// start that was let through: that bounds both.
#[test]
fn alternating_run_and_stop_is_held_back_at_run_and_never_at_stop() {
    // Each start let through costs up to two writes, its own and the next
    // Stop's: an erase of each slot. Faster than one a minute wears a
    // sector out in weeks. The count is in memory, so a restart ends it.
    const { assert!(START_BURST >= 10 && START_BURST <= 50 && START_EVERY_MS >= 60_000) };
    let mut n = Node::new(Some(true));
    let alternate = |n: &mut Node, times: u32| {
        let mut started = 0;
        for k in 0..times {
            let ask = if k % 2 == 0 { Ask::Run } else { Ask::Restart };
            match n.ask(ask) {
                Ok(_) => started += 1,
                Err(e) => assert_eq!(e, Refused::TooSoon),
            }
            n.drain();
            assert_eq!(n.ask_now(Ask::Stop), STOPPED);
        }
        started
    };
    assert_eq!(alternate(&mut n, START_BURST + 50), START_BURST);
    assert_eq!(n.writes, 2 * START_BURST as usize);
    assert_eq!(n.ask(Ask::Deploy), Err(Refused::TooSoon), "a deploy writes too");
    n.now_ms += START_EVERY_MS;
    assert_eq!(alternate(&mut n, 5), 1, "one more for each wait");
    n.now_ms += START_EVERY_MS * 10 * u64::from(START_BURST);
    assert_eq!(alternate(&mut n, START_BURST + 5), START_BURST, "and no more");
    // What writes nothing is not counted.
    n.now_ms += START_EVERY_MS;
    n.ask_now(Ask::Run);
    for _ in 0..100 {
        assert_eq!(n.ask_now(Ask::Restart), Answer::Running { kept: true });
    }
}

fn flash() -> impl Strategy<Value = Flash> {
    prop_oneof![
        12 => Just(Flash::Lands),
        1 => any::<Index>().prop_map(Flash::Torn),
        1 => Just(Flash::FailsButLands),
        1 => any::<bool>().prop_map(Flash::Unread),
        1 => any::<Index>().prop_map(Flash::CutTorn),
        1 => Just(Flash::CutAfter),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    let ask = prop_oneof![
        4 => Just(Ask::Stop),
        3 => Just(Ask::Run),
        1 => Just(Ask::Restart),
        2 => Just(Ask::Deploy),
        1 => Just(Ask::Save(Save::Map)),
        1 => Just(Ask::Save(Save::Other)),
    ];
    let usable = || proptest::bool::weighted(0.9);
    prop_oneof![
        6 => ask.prop_map(Op::Ask),
        1 => Just(Op::Fault),
        30 => (flash(), any::<u8>()).prop_map(|(f, c)| Op::Go(f, c)),
        2 => usable().prop_map(|usable| Op::Reboot { usable }),
        1 => (any::<bool>(), any::<Index>(), usable()).prop_map(|(b, at, usable)| Op::Damage { b, at, usable }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3000))]

    /// Requests, faults, crashes, power cuts, damage and every kind of
    /// failed write, between any two steps. `Node` holds the invariants:
    /// a stop said to be saved holds (a); nothing starts but what was
    /// running or had just been recorded as starting (b); a doubt starts
    /// nothing (c); a Stop zeroes at once, and nothing is written or reset
    /// before the zeros were waited for (d); a running machine with a good
    /// record comes back running (e). Then it comes to rest, with every
    /// request answered.
    #[test]
    fn whatever_happens_the_rule_holds(
        record in prop::option::of(any::<bool>()),
        ops in proptest::collection::vec(op(), 1..120),
    ) {
        let mut n = Node::new(record);
        for op in ops {
            n.op(op);
        }
        n.drain();
        n.reboot(true, false);
    }

    /// From any history a Stop is answered as saved, once writes work, and
    /// then holds over a power cut.
    #[test]
    fn a_stop_can_always_be_saved_once_flash_works(
        record in prop::option::of(any::<bool>()),
        ops in proptest::collection::vec(op(), 1..60),
    ) {
        let mut n = Node::new(record);
        for op in ops {
            n.op(op);
        }
        n.drain();
        let loaded = n.loaded.is_some();
        prop_assert!(!loaded || n.ask_now(Ask::Stop) == STOPPED);
        n.reboot(true, false);
        prop_assert!(!loaded || !n.seq.scans());
    }
}
