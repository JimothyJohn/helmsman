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
//! - `Reset` is done in the hold of the lock of the `poll` that gave it,
//!   with what `planned::Memory` needs (rule T0).
//! - A boot finds its cause, reads the record and the map, and does what
//!   `before_compile` says before it compiles anything. It then reads the
//!   record again for `Sequence::boot`. What `poll` still gives then (that
//!   the program did not compile, or a write that failed) is done before
//!   the node waits for its network: without a cable that has no end.
//! - A write that worked and leaves the record unknown is given once more:
//!   the first save of a node takes two (rule T1). In between, the record
//!   is unknown, and nothing is said to be saved. A Stop in between takes
//!   the place of a second write that would say "running".
//! - `Fetch` only begins a download, in the hold of the lock of its `poll`
//!   and after a last look that nothing scans. It runs beside the other
//!   steps, so that a Stop during it is saved, and ends with `fetched`.
//!   Flash is held for a sector at a time, never across the network. An
//!   update is over when it is answered: until then only a Stop gets in.
//! - `AwaitZeros` ends when every device was sent the zeros or the wait is
//!   over (`zeros.rs`). `Flush` ends when the replies were sent or that
//!   wait is over; it must not hold up a Stop.

use std::collections::BTreeMap;

use helmsman_nodecore::program::{self, Found, SLOT_LEN, choose, encode, select};
use helmsman_nodecore::restart::{Cause, Reason};
use helmsman_nodecore::runstate::{Boot, OnFlash, RunState, Why, before_compile};
use helmsman_nodecore::sequence::{
    Answer, Ask, Compiled, Done, Refused, START_BURST, START_EVERY_MS, Save, Sequence, Step, Ticket, What,
};
use helmsman_nodecore::settings::Slot;
use proptest::prelude::*;
use proptest::sample::Index;

mod planned;

const SECTOR: usize = 4096;

#[derive(Debug, Clone, Copy)]
enum Flash {
    Lands,
    /// Failed, and the slot holds part of it.
    Torn(Index),
    /// Reported as failed, and all of it is on flash.
    FailsButLands,
    /// Failed before it touched the slot.
    Untouched,
    /// Failed, and flash cannot be read back; whether it landed.
    Unread(bool),
    /// The power goes part of the way through, or as it lands.
    CutTorn(Index),
    CutAfter,
    /// The power goes once the slot is erased.
    CutErased,
}

impl Flash {
    const fn cuts(self) -> bool {
        matches!(self, Self::CutTorn(_) | Self::CutAfter | Self::CutErased)
    }
}

/// What the world does next.
#[derive(Debug, Clone, Copy)]
enum Op {
    Ask(Ask),
    Fault,
    /// The caller takes one step (or ends the one under way, so).
    Go(Flash, u8),
    /// A crash, a watchdog or a power cut, then a boot.
    Reboot(Up),
    /// A reboot that finds one slot damaged.
    Damage {
        b: bool,
        at: Index,
        up: Up,
    },
    /// The download ends (or ends again, or there was none).
    Fetched(bool),
    /// How the next planned reset goes.
    NextReset(AtReset),
}

/// How the node comes up: why, and what it makes of what is stored. A
/// panic is `CoreSw`.
#[derive(Debug, Clone, Copy)]
struct Up {
    reason: Reason,
    loads: bool,
    map_ok: bool,
    /// The write before the compile, if there is one.
    early: Flash,
    /// Why each boot is cut off in its compile: a panic, a power cut.
    compiles: [Option<Reason>; 3],
}

const POWER: Up = Up {
    reason: Reason::PowerOn,
    loads: true,
    map_ok: true,
    early: Flash::Lands,
    compiles: [None; 3],
};
const PANIC: Up = Up {
    reason: Reason::CoreSw,
    ..POWER
};

/// What happens just before a planned reset, with its memory set (T0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AtReset {
    Resets,
    /// The panic handler clears the memory, and resets as a plan does.
    Panics,
    /// The memory is still set at the boot.
    Watchdog,
    PowerCut,
}

// What each bool tracks is independent of the others.
#[allow(clippy::struct_excessive_bools)]
struct Node {
    slots: [Vec<u8>; 2],
    seq: Sequence,
    /// The program in memory, and the one a deploy put aside.
    loaded: Option<String>,
    before: Option<String>,
    texts: BTreeMap<Ticket, String>,
    open: BTreeMap<Ticket, (Ask, usize)>,
    under_way: Option<Step>,
    /// A download runs; an update was taken up and has not ended.
    fetching: bool,
    updating: bool,
    /// Memory that outlives a reset.
    memory: planned::Memory,
    at_reset: AtReset,
    /// The stored map can be run: a planned restart finds it as it was,
    /// unless it saved another.
    map_ok: bool,
    new_map: bool,
    now_ms: u64,
    names: usize,
    /// An output may be on; the zeros since were waited for.
    driven: bool,
    quiet: bool,
    // What has been promised and done, for the invariants.
    starts_asked: usize,
    stop_saved: bool,
    /// It crashed and nobody has asked for a start since; and flash has
    /// said "stopped" since.
    crashed: bool,
    crash_saved: bool,
    last_ran: Option<String>,
    landed_start: Option<String>,
    writes: usize,
    resets: usize,
    answers: Vec<(Ask, Answer)>,
}

const OLD: &str = "PROGRAM old\nEND_PROGRAM\n";

fn source(name: usize) -> String {
    format!("PROGRAM p{name}\nEND_PROGRAM\n")
}

impl Node {
    /// Record 2 says this; record 1 is another program's, and running.
    fn new(record: Option<bool>) -> Self {
        let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
        if let Some(stopped) = record {
            encode("old", OLD, "# old\n", false, 1, &mut slots[0]).unwrap();
            encode("p", &source(0), "# map\n", stopped, 2, &mut slots[1]).unwrap();
        }
        Self::of(slots, record)
    }

    /// A node whose one record today's firmware wrote.
    fn with_one_record(stopped: bool) -> Self {
        let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
        encode("p", &source(0), "# map\n", stopped, 1, &mut slots[0]).unwrap();
        Self::of(slots, None)
    }

    fn of(slots: [Vec<u8>; 2], record: Option<bool>) -> Self {
        let found = select(&slots[0], &slots[1]);
        let mut n = Self {
            slots,
            seq: Sequence::boot(
                &found,
                Boot {
                    loads: true,
                    map_ok: true,
                    cause: Cause::PowerOn,
                    was_running: Some(false),
                },
            ),
            loaded: None,
            before: None,
            texts: BTreeMap::new(),
            open: BTreeMap::new(),
            under_way: None,
            fetching: false,
            updating: false,
            memory: planned::Memory::new(),
            map_ok: true,
            new_map: false,
            at_reset: AtReset::Resets,
            now_ms: 0,
            names: 0,
            driven: false,
            quiet: true,
            starts_asked: 0,
            stop_saved: false,
            crashed: false,
            crash_saved: false,
            last_ran: record.filter(|s| !s).map(|_| source(0)),
            landed_start: None,
            writes: 0,
            resets: 0,
            answers: Vec::new(),
        };
        n.boot(POWER);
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
    fn boot(&mut self, mut up: Up) {
        self.map_ok = up.map_ok;
        self.at_reset = AtReset::Resets;
        let mut compiles = up.compiles.into_iter().flatten();
        let boot = loop {
            let cause = self.memory.cause(up.reason);
            self.crashed |= cause == Cause::Other;
            let found = self.found();
            let early = before_compile(&found, cause, up.map_ok);
            if early.write {
                assert!(
                    !matches!(found, Found::Blank | Found::Bad),
                    "a boot wrote over {found:?}"
                );
                self.write(What::Stored, true, up.early);
                if up.early.cuts() {
                    (up.reason, up.early) = (Reason::PowerOn, Flash::Lands);
                    self.saved();
                    continue;
                }
            }
            self.saved();
            if let Some(reason) = compiles.next() {
                // A panic, or the power goes, in the compile.
                self.memory.panic();
                up.reason = reason;
                continue;
            }
            break Boot {
                loads: up.loads,
                map_ok: up.map_ok,
                cause,
                was_running: early.was_running,
            };
        };
        let (found, cause) = (self.found(), boot.cause);
        self.seq = Sequence::boot(&found, boot);
        self.loaded = self.stored().filter(|_| up.loads);
        (self.before, self.under_way) = (None, None);
        (self.fetching, self.updating) = (false, false);
        self.texts.clear();
        self.open.clear();
        (self.driven, self.quiet) = (false, true);
        if self.seq.scans() {
            assert!(
                matches!(&found, Found::Good(s) if !s.stopped),
                "a doubt started it: {found:?}"
            );
            assert!(up.loads, "a program that does not compile was started");
            assert!(up.map_ok, "a program was started on another map");
            assert_ne!(cause, Cause::Other, "started by a crash");
            // The one way a crash is forgotten: "stopped" never got to
            // flash, and then the power was cut.
            assert!(!self.crash_saved, "a crash written down did not hold");
            assert!(
                !self.crashed || cause == Cause::PowerOn,
                "{cause:?} after a crash"
            );
            self.crashed = false;
            assert!(!self.stop_saved, "a stop acknowledged as saved did not hold");
            assert!(
                self.loaded == self.last_ran || self.loaded == self.landed_start,
                "{:?} was started; {:?} ran, and {:?} was being started",
                self.loaded,
                self.last_ran,
                self.landed_start
            );
        }
        self.look();
        self.scan();
    }

    /// Flash says "stopped", which a crash waits for.
    fn saved(&mut self) -> bool {
        let on_flash = self.found().recorded() == Some(true);
        self.crash_saved |= self.crashed && on_flash;
        on_flash
    }

    /// What the node says of a stop is what is on flash.
    fn look(&mut self) {
        let on_flash = self.saved();
        let says = self.seq.stopped();
        assert_eq!(says.is_some(), self.state().stopped, "{says:?}");
        if let Some(stopped) = says {
            let known = self.state().recorded == Some(true);
            assert_eq!(stopped.saved, known, "{stopped:?}");
            assert!(
                !stopped.saved || on_flash,
                "{stopped:?}, and flash does not say so"
            );
        }
    }

    /// The scan loop's turn.
    fn scan(&mut self) {
        if !self.seq.scans() {
            return;
        }
        assert!(self.loaded.is_some(), "there is nothing to scan");
        assert!(!self.updating && !self.fetching, "it scans during an update");
        assert!(self.map_ok, "it scans on a map that cannot be run");
        let state = self.state();
        assert_eq!(state.kept, self.loaded == self.stored(), "{state:?}");
        let says = self.found().recorded();
        assert_eq!(says, Some(!state.kept), "it runs against its record: {state:?}");
        (self.driven, self.quiet) = (true, false);
        self.last_ran.clone_from(&self.loaded);
    }

    fn ask(&mut self, ask: Ask) -> Result<Ticket, Refused> {
        self.now_ms += 1;
        let updating = self.updating;
        let got = self.seq.ask(ask, self.now_ms);
        if updating && !matches!(ask, Ask::Stop) {
            assert_eq!(got, Err(Refused::Updating), "{ask:?}");
        }
        if !self.map_ok && STARTS.contains(&ask) {
            assert!(got.is_err(), "{ask:?} on a map that cannot be run");
        }
        if matches!(ask, Ask::Stop) {
            assert!(got.is_ok(), "a Stop was refused: {got:?}");
        }
        if let Ok(ticket) = got {
            match ask {
                Ask::Stop => self.must_be_zeroed(),
                Ask::Run | Ask::Restart | Ask::Deploy => {
                    self.starts_asked += 1;
                    self.stop_saved = false;
                    (self.crashed, self.crash_saved) = (false, false);
                }
                Ask::Update => {
                    assert!(!self.seq.scans(), "an update of a running machine");
                    self.updating = true;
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
                    Ask::Run | Ask::Restart | Ask::Deploy | Ask::Save(_) | Ask::Update,
                    Answer::NotSaved { stopped_saved },
                ) => {
                    self.updating &= !matches!(ask, Ask::Update);
                    let since = starts != self.starts_asked;
                    assert!(since || !self.seq.scans(), "refused, and it runs");
                    if stopped_saved {
                        assert_eq!(self.found().recorded(), Some(true));
                    }
                }
                (Ask::Run | Ask::Restart | Ask::Deploy, Answer::Cancelled)
                | (Ask::Deploy, Answer::DeployRefused)
                | (Ask::Save(_) | Ask::Update, Answer::Restarting) => {}
                (Ask::Update, Answer::UpdateFailed) => {
                    self.updating = false;
                    let since = starts != self.starts_asked;
                    assert!(since || !self.seq.scans(), "a failed update started it");
                }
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
            Flash::Untouched => return,
            Flash::CutErased => (false, 0),
            Flash::Unread(false) => (false, len / 2),
            Flash::Torn(at) | Flash::CutTorn(at) => (false, at.index(len)),
        };
        old[..until].copy_from_slice(&frame[..until]);
        if landed {
            self.new_map |= matches!(what, What::Map(_));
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
            says == Some(true) || (planned::RESUMES && says == Some(false) && !s.stopped && s.kept),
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
            // One poll can answer a Stop and begin the Run asked for after it.
            self.collect();
            self.begin(step);
        }
        self.collect();
        self.look();
        self.scan();
        true
    }

    /// The download is over. A second end, or one with no download, is
    /// nothing.
    fn fetched(&mut self, ok: bool) {
        self.fetching = false;
        self.seq.fetched(ok);
        self.collect();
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
                assert!(!self.fetching, "reset during the download");
                self.resets += 1;
                let updated = self.updating;
                // An unkept program's record says stopped.
                let resumes = planned::RESUMES && !self.state().stopped && self.state().kept;
                let (runs, at) = (resumes, self.at_reset);
                self.memory.plan();
                let reason = match at {
                    AtReset::Resets => Reason::CoreSw,
                    AtReset::Panics => {
                        self.memory.panic();
                        Reason::CoreSw
                    }
                    AtReset::Watchdog => Reason::Watchdog,
                    AtReset::PowerCut => Reason::PowerOn,
                };
                let map_ok = self.map_ok || std::mem::take(&mut self.new_map);
                self.boot(Up {
                    reason,
                    map_ok,
                    ..POWER
                });
                let crashed = matches!(at, AtReset::Panics | AtReset::Watchdog);
                assert_eq!(self.seq.scans(), runs && !crashed, "{at:?}");
                assert!(!updated || !self.seq.scans(), "an update started it");
                assert!(self.memory.is_clear());
            }
            Step::Fetch(_) => {
                self.must_be_quiet(step);
                assert!(self.updating && !self.fetching);
                self.fetching = true;
            }
            Step::Write { stopped, .. } => {
                let unanswered = self.open.values().any(|(ask, _)| matches!(ask, Ask::Stop));
                assert!(stopped || !unanswered, "{step:?} with a Stop not answered");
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
                    f if f.cuts() => {
                        return self.boot(Up {
                            map_ok: self.map_ok,
                            ..POWER
                        });
                    }
                    Flash::CutTorn(_) | Flash::CutAfter | Flash::CutErased => unreachable!(),
                    Flash::Lands => OnFlash {
                        ok: true,
                        recorded,
                        kept,
                    },
                    Flash::Torn(_) | Flash::FailsButLands | Flash::Untouched => OnFlash {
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
            Step::Zero | Step::Start { .. } | Step::Fetch(_) | Step::Reset => unreachable!(),
        }
    }

    fn reboot(&mut self, up: Up, damaged: bool) {
        let cut_off = up.compiles.iter().any(Option::is_some);
        let usable = up.loads && up.map_ok && !damaged && !cut_off;
        let steady = self.seq.scans() && self.under_way.is_none() && usable;
        let (kept, ran) = (self.state().kept, self.loaded.clone());
        self.boot(up);
        if steady {
            let power = up.reason == Reason::PowerOn;
            assert_eq!(self.seq.scans(), kept && power, "a running machine, {up:?}");
            assert!(!kept || self.loaded == ran);
        }
    }

    fn op(&mut self, op: Op) {
        match op {
            Op::Ask(ask) => _ = self.ask(ask),
            Op::Fault => self.fault(),
            Op::Go(flash, choice) => _ = self.go(flash, choice),
            Op::Reboot(up) => self.reboot(up, false),
            Op::Fetched(ok) => self.fetched(ok),
            Op::NextReset(at) => self.at_reset = at,
            Op::Damage { b, at, up } => {
                let slot = &mut self.slots[usize::from(b)];
                let end = slot.iter().rposition(|x| *x != 0xFF).map_or(SLOT_LEN, |k| k + 1);
                slot[at.index(end)] ^= 0x04;
                let found = self.found();
                self.reboot(up, true);
                let doubt = matches!(found, Found::Doubt(_) | Found::Bad);
                assert!(!doubt || !self.seq.scans(), "{found:?} was started");
            }
        }
    }

    /// Everything goes well from here on, until there is nothing to do.
    fn drain(&mut self) {
        for _ in 0..200 {
            if !self.go(Flash::Lands, 3) {
                if self.fetching {
                    self.fetched(true);
                    continue;
                }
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
    // With T0 "never", a running program's record says stopped first.
    let other = if planned::RESUMES {
        "Zero AwaitZeros Change Flush Reset"
    } else {
        "Zero AwaitZeros Write Change Flush Reset"
    };
    for (save, running, want) in [
        (Save::Map, true, "Zero AwaitZeros Write Flush Reset"),
        (Save::Map, false, "Zero AwaitZeros Write Flush Reset"),
        (Save::Other, true, other),
        (Save::Other, false, "Zero AwaitZeros Change Flush Reset"),
    ] {
        let resumes = running && planned::RESUMES;
        let mut n = Node::new(Some(!running));
        let t = n.ask(Ask::Save(save)).unwrap();
        let mut names = Vec::new();
        while n.resets == 0 {
            let step = n.seq.poll().expect("a reset ends it");
            names.push(format!("{step:?}").split([' ', '(']).next().unwrap().to_string());
            if let Step::Write { what, stopped } = step {
                let want = if save == Save::Map {
                    What::Map(t)
                } else {
                    What::Stored
                };
                assert_eq!((what, stopped), (want, !resumes));
            }
            n.begin(step);
            if let Some(step) = n.under_way.take() {
                n.end(step, Flash::Lands, 3);
            }
        }
        assert_eq!(names.join(" "), want, "{save:?}, running {running}");
        assert_eq!(n.seq.scans(), resumes, "{save:?}");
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
                n.reboot(POWER, false);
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
    n.reboot(POWER, false);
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
    n.reboot(POWER, false);
    assert_eq!((n.seq.scans(), n.writes), (false, 1));

    let mut n = Node::new(Some(false));
    n.reboot(
        Up {
            loads: false,
            ..POWER
        },
        false,
    );
    n.drain();
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 1));
    n.reboot(POWER, false);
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
    n.reboot(POWER, true);
    assert!(!n.seq.scans());
    n.drain();
    assert_eq!((n.found().recorded(), n.writes), (Some(true), 2));

    n.slots = good;
    n.slots.iter_mut().for_each(|s| s[60] ^= 1);
    let bad = n.slots.clone();
    n.reboot(POWER, true);
    n.drain();
    assert_eq!((n.slots == bad, n.writes), (true, 2));
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
}

/// A first save is written twice, whatever it is, and then counts. What a
/// node has saved before costs one.
#[test]
fn a_node_with_no_record_saves_restarts_and_takes_its_first_program() {
    let mut n = Node::new(None);
    assert_eq!(n.ask(Ask::Run), Err(Refused::NoProgram));
    n.ask_now(Ask::Save(Save::Other));
    assert_eq!((n.resets, n.writes), (1, 0));
    n.ask_now(Ask::Save(Save::Map));
    assert_eq!((n.resets, n.writes, n.seq.scans()), (2, 2, false));
    assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    assert_eq!(n.writes, 3);
    n.reboot(POWER, false);
    assert!(n.seq.scans());

    let mut n = Node::new(None);
    assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    assert_eq!((n.writes, n.found().recorded()), (2, Some(false)));
    n.reboot(POWER, false);
    assert!(n.seq.scans(), "from its first save on");
}

/// A power cut at every step of a node's first deploy, and a Stop: it
/// starts only from two whole writes, and the second never says "running"
/// once a Stop is in.
#[test]
fn a_first_deploy_cut_or_stopped_at_any_step_never_starts_by_half() {
    for steps in 0..14 {
        let mut n = Node::new(None);
        n.ask(Ask::Deploy).unwrap();
        for _ in 0..steps {
            n.go(Flash::Lands, 3);
        }
        let (writes, under_way) = (n.writes, n.under_way);
        n.reboot(POWER, false);
        assert_eq!(n.seq.scans(), writes == 2, "{steps} steps, at {under_way:?}");
        if writes < 2 {
            assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
        }
    }
    for cut in [Flash::CutErased, Flash::CutAfter] {
        for nth in 1..=2 {
            let mut n = Node::new(None);
            n.ask(Ask::Deploy).unwrap();
            for k in 1..=nth {
                n.until(is_write);
                n.go(if k == nth { cut } else { Flash::Lands }, 3);
            }
            let whole = nth == 2 && matches!(cut, Flash::CutAfter);
            assert_eq!(n.seq.scans(), whole, "{cut:?} in write {nth}");
        }
    }
    // During the first write, and between the two.
    for between in [false, true] {
        let mut n = Node::new(None);
        n.ask(Ask::Deploy).unwrap();
        n.until(is_write);
        if between {
            n.go(Flash::Lands, 3);
            assert_eq!((n.writes, n.under_way), (1, None));
        }
        n.ask(Ask::Stop).unwrap();
        if !between {
            n.go(Flash::Lands, 3);
        }
        n.until(is_write);
        let stopped = matches!(n.under_way, Some(Step::Write { stopped: true, .. }));
        assert!(stopped, "between: {between}, {:?}", n.under_way);
        n.drain();
        assert!(n.answers.contains(&(Ask::Deploy, Answer::Cancelled)));
        assert_eq!((n.seq.scans(), n.state().recorded), (false, Some(true)));
        n.reboot(POWER, false);
        assert!(!n.seq.scans(), "between: {between}");
    }
}

/// A write that works and leaves a doubt is made once more, and no more
/// often than that, whatever it is for.
#[test]
fn a_write_that_leaves_a_doubt_is_made_once_more_and_not_for_ever() {
    let unknown = OnFlash {
        ok: true,
        recorded: None,
        kept: true,
    };
    for ask in [Ask::Run, Ask::Save(Save::Map), Ask::Stop] {
        let mut n = Node::new(Some(!matches!(ask, Ask::Stop)));
        n.ask(ask).unwrap();
        let mut writes = Vec::new();
        for _ in 0..60 {
            match n.seq.poll() {
                None => break,
                Some(Step::AwaitZeros) => n.seq.done(Done::Zeros),
                Some(Step::Write { what, stopped }) => {
                    writes.push((what, stopped));
                    n.seq.done(Done::Wrote(unknown));
                }
                Some(Step::Zero) => {}
                other => panic!("{ask:?}: {other:?} on a record it does not know"),
            }
        }
        assert!((2..=4).contains(&writes.len()), "{ask:?}: {writes:?}");
        assert_eq!(writes[0], writes[1], "{ask:?}: the same again");
        assert!(!n.seq.scans());
    }
}

/// A node that only ever had one record, today's firmware's: it comes up
/// stopped, once, and costs one write. From then on it is like any other.
#[test]
fn a_node_with_one_record_comes_up_stopped_once() {
    for stopped in [false, true] {
        let mut n = Node::with_one_record(stopped);
        assert!(!n.seq.scans());
        assert!(n.loaded.is_some());
        assert_eq!((says(&n), n.writes), ((Why::Doubt, true), 1));
        n.reboot(POWER, false);
        assert_eq!((says(&n), n.writes), ((Why::Recorded, true), 1));
        assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true });
        n.reboot(POWER, false);
        assert_eq!((n.seq.scans(), n.writes), (true, 2));
    }
}

/// The two ways a stop was lost while a blank slot could stand beside
/// record 1: record 2 bad (a), or its write cut off (b), and then a power
/// cut just after the recovery write had erased it.
#[test]
fn a_cut_after_the_recovery_erased_its_slot_starts_nothing() {
    let recovery_cut = Up {
        early: Flash::CutErased,
        ..POWER
    };
    for (a, stopped) in [(true, true), (true, false), (false, false)] {
        let mut n = if a {
            let mut n = Node::new(Some(stopped));
            n.slots[1][60] ^= 1;
            n
        } else {
            let mut slots = [vec![0xFF; SLOT_LEN], vec![0xFF; SLOT_LEN]];
            encode("p", &source(0), "", false, 1, &mut slots[0]).unwrap();
            let mut two = vec![0xFF; SLOT_LEN];
            encode("p", &source(0), "", true, 2, &mut two).unwrap();
            slots[1][..30].copy_from_slice(&two[..30]);
            Node::of(slots, None)
        };
        // First as it was left, and then as the cut erase leaves it.
        for again in [false, true, true] {
            if again {
                n.slots[1].fill(0xFF);
            }
            n.reboot(recovery_cut, true);
            assert!(!n.seq.scans(), "record 2 bad: {a}, it said stopped: {stopped}");
        }
        n.drain();
        n.reboot(POWER, false);
        assert!(!n.seq.scans() && n.state().recorded == Some(true));
    }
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

fn names_to_reset(n: &mut Node) -> String {
    let mut names = Vec::new();
    let resets = n.resets;
    while n.resets == resets {
        let step = n.seq.poll().expect("a reset ends it");
        names.push(format!("{step:?}").split([' ', '(']).next().unwrap().to_string());
        n.begin(step);
        if let Some(step) = n.under_way.take() {
            n.end(step, Flash::Lands, 3);
        }
        n.collect();
    }
    names.join(" ")
}

#[test]
fn an_update_is_taken_only_while_nothing_scans() {
    let mut n = Node::new(Some(false));
    assert_eq!(n.ask(Ask::Update), Err(Refused::Scanning));
    n.fault();
    assert!(n.ask(Ask::Update).is_ok(), "faulted");
    assert!(Node::new(Some(true)).ask(Ask::Update).is_ok(), "stopped");
    assert!(Node::new(None).ask(Ask::Update).is_ok(), "no program");

    // The router saw it stopped, and a Run was faster.
    let mut n = Node::new(Some(true));
    n.ask(Ask::Run).unwrap();
    assert_eq!(n.ask(Ask::Update), Err(Refused::Busy), "a start is on its way");
    n.drain();
    assert_eq!(n.ask(Ask::Update), Err(Refused::Scanning));
}

/// From the moment it is taken up until it ends, through every step of it,
/// only a Stop gets in: no start can come between the look and the first
/// sector.
#[test]
fn an_update_holds_every_start_off_until_it_ends() {
    for record in [None, Some(true)] {
        let mut n = Node::new(record);
        n.ask(Ask::Update).unwrap();
        let mut fetched = false;
        while n.resets == 0 {
            for ask in STARTS.into_iter().chain(SAVES).chain([Ask::Update]) {
                assert_eq!(n.ask(ask), Err(Refused::Updating), "{ask:?}");
            }
            if !n.go(Flash::Lands, 3) {
                assert!(n.fetching && !fetched, "only the download is waited for");
                n.fetched(true);
                fetched = true;
            }
        }
        assert!(fetched && !n.seq.scans());
    }
}

#[test]
fn an_update_fetches_then_zeros_waits_selects_and_resets_into_a_stop() {
    let mut n = Node::new(Some(true));
    n.ask(Ask::Update).unwrap();
    assert!(matches!(n.seq.poll(), Some(Step::Fetch(_))), "nothing before it");
    n.fetching = true;
    assert_eq!(n.seq.poll(), None);
    n.fetched(true);
    assert_eq!(names_to_reset(&mut n), "Zero AwaitZeros Change Flush Reset");
    assert!(!n.seq.scans());
    n.reboot(POWER, false);
    assert!(!n.seq.scans());
}

/// The download may take minutes. A Stop in it is zeroed, saved and
/// answered while it goes on, and what was not saved before is now.
#[test]
fn a_stop_during_the_download_is_saved_before_it_ends() {
    let mut n = Node::new(Some(false));
    n.ask(Ask::Stop).unwrap();
    n.until(is_write);
    n.go(Flash::Untouched, 3);
    n.drain();
    assert_eq!(n.answers, [(Ask::Stop, Answer::Stopped { saved: false })]);
    n.ask(Ask::Update).unwrap();
    while n.go(Flash::Lands, 3) {}
    assert!(n.fetching);
    n.ask(Ask::Stop).unwrap();
    while n.go(Flash::Lands, 3) {}
    assert!(n.fetching, "the download still runs");
    assert_eq!(n.answers.last(), Some(&(Ask::Stop, STOPPED)));
    n.drain();
    assert_eq!((n.resets, n.seq.scans()), (1, false));
}

/// The image is in and the stop cannot be written: no slot is selected.
#[test]
fn a_new_image_is_not_selected_until_the_stop_is_on_flash() {
    for works in [true, false] {
        let mut n = Node::new(Some(false));
        n.ask(Ask::Stop).unwrap();
        n.until(is_write);
        n.go(Flash::Untouched, 3);
        n.drain();
        n.ask(Ask::Update).unwrap();
        let mut changed = false;
        for _ in 0..50 {
            changed |= n.under_way.is_some_and(|s| matches!(s, Step::Change(_)));
            let flash = if works { Flash::Lands } else { Flash::Untouched };
            if n.resets > 0 || (!n.go(flash, 3) && !n.fetching) {
                break;
            }
            if n.fetching && n.under_way.is_none() {
                n.fetched(true);
            }
        }
        assert_eq!((changed, n.resets), (works, usize::from(works)));
        assert!(!n.seq.scans());
        let failed = (Ask::Update, Answer::NotSaved { stopped_saved: false });
        assert_eq!(n.answers.contains(&failed), !works, "{:?}", n.answers);
    }
}

/// However an update fails, the node is stopped, says so, and can be
/// started, or updated, again.
#[test]
fn a_failed_update_ends_stopped_and_in_order() {
    for download_fails in [true, false] {
        let mut n = Node::new(Some(true));
        n.ask(Ask::Update).unwrap();
        while n.go(Flash::Lands, 3) {}
        n.fetched(!download_fails);
        if !download_fails {
            n.until(|s| matches!(s, Step::Change(_)));
            n.go(Flash::Lands, 255);
        }
        n.drain();
        let want = if download_fails {
            Answer::UpdateFailed
        } else {
            Answer::NotSaved { stopped_saved: true }
        };
        assert_eq!(n.answers, [(Ask::Update, want)]);
        assert_eq!((n.resets, n.writes, n.seq.scans()), (0, 0, false));
        // It ended: another end changes nothing.
        n.fetched(true);
        assert_eq!((n.seq.poll(), n.resets), (None, 0));
        assert!(n.ask(Ask::Update).is_ok());
        n.drain();
        assert_eq!(n.resets, 1);

        let mut n = Node::new(Some(true));
        n.ask(Ask::Update).unwrap();
        while n.go(Flash::Lands, 3) {}
        n.fetched(false);
        n.drain();
        assert_eq!(n.ask_now(Ask::Run), Answer::Running { kept: true });
    }
}

const CRASHES: [Up; 4] = [
    PANIC,
    Up {
        reason: Reason::Watchdog,
        ..POWER
    },
    Up {
        reason: Reason::BrownOut,
        ..POWER
    },
    Up {
        reason: Reason::Unknown,
        ..POWER
    },
];

fn says(n: &Node) -> (Why, bool) {
    let s = n.seq.stopped().expect("it is stopped");
    (s.why, s.saved)
}

#[test]
fn after_a_crash_it_stays_stopped_until_someone_starts_it() {
    for crash in CRASHES {
        let mut n = Node::new(Some(false));
        assert!(n.seq.scans());
        n.reboot(crash, false);
        assert!(!n.seq.scans(), "{crash:?}");
        assert!(n.loaded.is_some() && n.state().kept, "it is loaded, and shown");
        // Written before the compile: there is nothing left to do.
        assert_eq!((says(&n), n.writes), ((Why::UnexpectedRestart, true), 1));
        assert_eq!(n.seq.poll(), None);
        for up in [POWER, crash, POWER] {
            n.reboot(up, false);
            n.drain();
            assert_eq!((says(&n), n.writes), ((Why::Recorded, true), 1), "{up:?}");
        }
        for ask in STARTS {
            assert_eq!(n.ask_now(ask), Answer::Running { kept: true });
            assert_eq!(n.seq.stopped(), None);
            n.reboot(POWER, false);
            assert!(n.seq.scans(), "a running machine, and a power cut");
            n.reboot(crash, false);
            n.drain();
            assert!(!n.seq.scans());
        }
    }
}

/// The one way a crash is forgotten: no write of "stopped" so much as
/// touched flash, and then the power was cut. Until one lands the node
/// says it is not saved.
#[test]
fn a_crash_is_forgotten_only_if_stopped_never_reached_flash_and_the_power_went() {
    let untouched = Up {
        early: Flash::Untouched,
        ..PANIC
    };
    for crashes in 1..4 {
        let mut n = Node::new(Some(false));
        for _ in 0..crashes {
            n.reboot(untouched, false);
        }
        assert_eq!(says(&n), (Why::UnexpectedRestart, false));
        // It is tried again, before anything else.
        n.until(is_write);
        n.go(Flash::Untouched, 3);
        n.drain();
        assert_eq!(says(&n), (Why::UnexpectedRestart, false));
        n.reboot(POWER, false);
        assert!(n.seq.scans(), "{crashes} crashes");
    }
    // Not if the write got as far as the erase, wherever it stopped.
    for early in [
        Flash::CutErased,
        Flash::CutAfter,
        Flash::FailsButLands,
        Flash::Unread(true),
        Flash::Unread(false),
    ] {
        let mut n = Node::new(Some(false));
        n.reboot(Up { early, ..PANIC }, false);
        n.reboot(POWER, false);
        assert!(!n.seq.scans(), "{early:?}");
    }
    let mut frame = vec![0xFF; SLOT_LEN];
    let len = encode("p", &source(0), "# map\n", true, 3, &mut frame).unwrap();
    for part in 0..=len {
        let mut n = Node::new(Some(false));
        n.slots[0].fill(0xFF);
        n.slots[0][..part].copy_from_slice(&frame[..part]);
        n.boot(POWER);
        assert!(!n.seq.scans(), "{part} of {len} bytes");
    }
    // Nor without the power cut: a planned restart writes it first.
    for save in SAVES.into_iter().chain([Ask::Update]) {
        let mut n = Node::new(Some(false));
        n.reboot(untouched, false);
        n.until(is_write);
        n.go(Flash::Untouched, 3);
        n.drain();
        n.ask(save).unwrap();
        n.drain();
        assert_eq!((n.resets, n.seq.scans()), (1, false), "{save:?}");
        n.reboot(POWER, false);
        assert!(!n.seq.scans(), "{save:?}");
    }
}

/// The program crashes the node in its compile, at every boot, with power
/// cuts in between (rule T2). After the first crash "stopped" is written
/// before the next compile, so no power-on finds "running" again, also
/// when the program compiles in the end.
#[test]
fn a_crash_in_every_compile_is_written_down_before_the_next_one() {
    let (panic, power) = (Some(Reason::CoreSw), Some(Reason::PowerOn));
    for compiles in [
        [panic, None, None],
        [panic, power, None],
        [panic, panic, power],
        [power, panic, power],
        [panic, power, power],
    ] {
        let mut n = Node::new(Some(false));
        n.reboot(Up { compiles, ..POWER }, false);
        assert!(!n.seq.scans(), "{compiles:?}");
        assert_eq!((n.state().recorded, n.writes), (Some(true), 1), "{compiles:?}");
        assert!(says(&n).1);
        n.reboot(POWER, false);
        assert!(!n.seq.scans(), "{compiles:?}");
    }
    // A power cut in a compile that did not crash is a power cut.
    let mut n = Node::new(Some(false));
    let compiles = [power, power, power];
    n.reboot(Up { compiles, ..POWER }, false);
    assert_eq!((n.seq.scans(), n.writes), (true, 0));
}

/// A Run right after a crash waits for "stopped" to be tried first, when
/// the write before the compile had failed.
#[test]
fn the_crash_is_written_down_before_anything_starts() {
    let mut n = Node::new(Some(false));
    let early = Flash::Untouched;
    n.reboot(Up { early, ..PANIC }, false);
    n.ask(Ask::Run).unwrap();
    let mut flags = Vec::new();
    while !n.seq.scans() {
        let between = n.under_way.is_none();
        assert!(n.go(Flash::Lands, 3), "it came to rest and did not start");
        if let (true, Some(Step::Write { stopped, .. })) = (between, n.under_way) {
            flags.push(stopped);
        }
    }
    assert_eq!(flags, [true, false]);
}

/// Rule T8. The map can be put right, and then a person starts it.
#[test]
fn nothing_starts_on_an_unusable_map_until_another_is_saved() {
    let bad = Up {
        map_ok: false,
        ..POWER
    };
    for record in [Some(false), Some(true), None] {
        let mut n = Node::new(record);
        n.reboot(bad, false);
        n.drain();
        let writes = n.writes;
        for ask in STARTS {
            // Refused for the map, and not counted as a start.
            for _ in 0..=START_BURST {
                assert_eq!(n.ask(ask), Err(Refused::MapUnusable), "{ask:?}, {record:?}");
            }
        }
        if record.is_some() {
            assert_eq!(n.ask_now(Ask::Stop), STOPPED);
        }
        assert_eq!(n.writes, writes);
        // Settings do not change the map.
        n.ask_now(Ask::Save(Save::Other));
        assert_eq!(n.ask(Ask::Deploy), Err(Refused::MapUnusable));
        n.ask_now(Ask::Save(Save::Map));
        assert!(!n.seq.scans(), "a new map starts nothing by itself");
        assert_eq!(n.ask_now(Ask::Deploy), Answer::Running { kept: true });
    }
}

/// What tells a planned restart from a crash counts once (T0). Without it,
/// no planned restart starts the program.
#[test]
fn a_planned_restart_is_told_from_a_crash_once() {
    for save in SAVES {
        for (at, runs) in [
            (AtReset::Resets, true),
            (AtReset::PowerCut, true),
            (AtReset::Panics, false),
            (AtReset::Watchdog, false),
        ] {
            let mut n = Node::new(Some(false));
            n.at_reset = at;
            n.ask(save).unwrap();
            names_to_reset(&mut n);
            assert_eq!(n.seq.scans(), runs && planned::RESUMES, "{save:?}, {at:?}");
            assert!(n.memory.is_clear(), "used or not, the boot clears it");
            n.reboot(PANIC, false);
            assert!(!n.seq.scans(), "{save:?}, {at:?}: it counted twice");
        }
    }
}

#[test]
fn the_node_says_why_it_is_stopped() {
    let mut n = Node::new(Some(false));
    n.ask(Ask::Stop).unwrap();
    assert_eq!(says(&n), (Why::Asked, false), "at once");
    n.drain();
    assert_eq!(says(&n), (Why::Asked, true));

    let mut n = Node::new(Some(false));
    n.fault();
    n.drain();
    assert_eq!(says(&n), (Why::Fault, true));

    // A Stop after a crash is someone's, from then on.
    let mut n = Node::new(Some(false));
    n.reboot(PANIC, false);
    n.ask_now(Ask::Stop);
    assert_eq!(says(&n), (Why::Asked, true));

    let mut n = Node::new(Some(true));
    assert_eq!(says(&n), (Why::Recorded, true));
    n.ask(Ask::Run).unwrap();
    n.until(is_write);
    n.go(Flash::Untouched, 3);
    n.drain();
    assert_eq!(says(&n).0, Why::SaveFailed);

    let no_map = Up {
        map_ok: false,
        ..POWER
    };
    let no_load = Up {
        loads: false,
        ..POWER
    };
    for (up, why) in [(no_map, Why::Map), (no_load, Why::NotLoaded)] {
        let mut n = Node::new(Some(false));
        n.reboot(up, false);
        n.drain();
        assert_eq!(says(&n), (why, true), "it is written down");
        n.reboot(POWER, false);
        assert!(!n.seq.scans(), "it is right again, and nobody pressed Run");
    }
    assert_eq!(says(&Node::new(None)), (Why::NoProgram, true));
    let mut n = Node::new(Some(false));
    n.slots[1][0] ^= 0xFF;
    for up in [POWER, PANIC] {
        n.reboot(up, true);
        n.drain();
        assert_eq!(says(&n), (Why::Doubt, true), "{up:?}: written down");
        n.slots[1][0] ^= 0xFF;
    }
}

fn flash() -> impl Strategy<Value = Flash> {
    prop_oneof![
        12 => Just(Flash::Lands),
        1 => any::<Index>().prop_map(Flash::Torn),
        1 => Just(Flash::FailsButLands),
        1 => Just(Flash::Untouched),
        1 => any::<bool>().prop_map(Flash::Unread),
        1 => any::<Index>().prop_map(Flash::CutTorn),
        1 => Just(Flash::CutAfter),
        1 => Just(Flash::CutErased),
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
        2 => Just(Ask::Update),
    ];
    let reason = || {
        prop_oneof![
            3 => Just(Reason::PowerOn),
            2 => Just(Reason::CoreSw), // a panic
            1 => Just(Reason::Watchdog),
            1 => Just(Reason::BrownOut),
            1 => Just(Reason::Unknown),
        ]
    };
    let good = || proptest::bool::weighted(0.9);
    let up = || {
        let compile = || prop::option::weighted(0.15, reason());
        let compiles = [compile(), compile(), compile()];
        (reason(), good(), good(), flash(), compiles).prop_map(|(reason, loads, map_ok, early, compiles)| {
            Up {
                reason,
                loads,
                map_ok,
                early,
                compiles,
            }
        })
    };
    let at_reset = prop_oneof![
        Just(AtReset::Resets),
        Just(AtReset::Panics),
        Just(AtReset::Watchdog),
        Just(AtReset::PowerCut),
    ];
    prop_oneof![
        7 => ask.prop_map(Op::Ask),
        1 => Just(Op::Fault),
        30 => (flash(), any::<u8>()).prop_map(|(f, c)| Op::Go(f, c)),
        3 => up().prop_map(Op::Reboot),
        1 => (any::<bool>(), any::<Index>(), up()).prop_map(|(b, at, up)| Op::Damage { b, at, up }),
        2 => any::<bool>().prop_map(Op::Fetched),
        1 => at_reset.prop_map(Op::NextReset),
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
    /// record comes back running (e). After a crash nothing starts until
    /// someone asks for a start, but for one case: "stopped" never got to
    /// flash, which the node says, and then the power was cut. Nothing
    /// scans during an update. Then it comes to rest, with every request
    /// answered.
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
        n.reboot(POWER, false);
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
        n.reboot(POWER, false);
        prop_assert!(!loaded || !n.seq.scans());
    }
}
